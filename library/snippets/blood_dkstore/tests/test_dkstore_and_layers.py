from pathlib import Path
import shutil
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "prototype"))

import dkstore_and_layers_sim as sim


class DkStoreAndServiceLayersTests(unittest.TestCase):
    def setUp(self) -> None:
        self.ws = sim.DkStoreWorkspace()
        self.ws.register_service(sim.ServiceDef("Fs", ("ReadText", "WriteAtomic")))
        self.ws.register_service(sim.ServiceDef("Clock", ("NowMillis",)))
        self.ws.register_layer(sim.LayerDef("FsOs", "Fs", frozenset({"Fs"})))
        self.ws.register_layer(sim.LayerDef("FsMem", "Fs", frozenset(), stateful=True))
        self.ws.register_layer(sim.LayerDef("ClockOs", "Clock", frozenset({"Clock"})))
        self.ws.register_layer(sim.LayerDef("ClockVirtual", "Clock", frozenset(), stateful=True))

        self.ws.upsert_function(
            sim.FnDef(
                name="MathHelper",
                params_layout=("u64",),
                ret_layout="u64",
                services_used=frozenset(),
                direct_caps=frozenset(),
                contracts=("ensure result >= x",),
                body_source="return x + 1",
                postcondition=lambda: True,
            )
        )
        self.ws.upsert_function(
            sim.FnDef(
                name="UnrelatedPureFn",
                params_layout=("u64",),
                ret_layout="u64",
                services_used=frozenset(),
                direct_caps=frozenset(),
                contracts=(),
                body_source="return x * 2",
            )
        )
        self.ws.upsert_function(
            sim.FnDef(
                name="AppHandler",
                params_layout=("Str",),
                ret_layout="u64!IoErr",
                services_used=frozenset({"Fs", "Clock"}),
                direct_caps=frozenset(),
                contracts=(),
                body_source="let s := Fs.ReadText(path)?\nreturn MathHelper(10)",
                callees=("MathHelper",),
            )
        )

    def test_four_tier_digest_isolation_and_comment_insensitivity(self) -> None:
        delta_ws = self.ws.upsert_function(
            sim.FnDef(
                name="MathHelper",
                params_layout=("u64",),
                ret_layout="u64",
                services_used=frozenset(),
                direct_caps=frozenset(),
                contracts=("ensure result >= x",),
                body_source="  // pure fast increment\n  return   x + 1  ",
            )
        )
        self.assertEqual(delta_ws, {"abi": False, "effect": False, "contract": False, "body": False})

        delta_body = self.ws.upsert_function(
            sim.FnDef(
                name="MathHelper",
                params_layout=("u64",),
                ret_layout="u64",
                services_used=frozenset(),
                direct_caps=frozenset(),
                contracts=("ensure result >= x",),
                body_source="return x + 2",
            )
        )
        self.assertEqual(delta_body, {"abi": False, "effect": False, "contract": False, "body": True})

    def test_slack_padded_in_place_patch_and_overflow_trampoline(self) -> None:
        env = {"Fs": "FsMem", "Clock": "ClockVirtual"}
        initial = self.ws.build_entrypoint("AppHandler", env)
        self.assertEqual(self.ws.exe.full_relinks, 1)
        self.assertTrue(all(v == "INITIAL_COLD_EMIT" for v in initial.values()))

        self.ws.upsert_function(
            sim.FnDef(
                name="MathHelper",
                params_layout=("u64",),
                ret_layout="u64",
                services_used=frozenset(),
                direct_caps=frozenset(),
                contracts=("ensure result >= x",),
                body_source="let y := x + 3\nreturn y",
            )
        )
        patch1 = self.ws.build_entrypoint("AppHandler", env)
        self.assertEqual(self.ws.exe.full_relinks, 1)
        self.assertIn("IN_PLACE_SLACK_OVERWRITE", patch1.values())
        self.assertEqual(len(self.ws.last_compiled_thunks), 1)

        huge_body = "\n".join(f"let v{i} := x + {i}" for i in range(40)) + "\nreturn v39"
        self.ws.upsert_function(
            sim.FnDef(
                name="MathHelper",
                params_layout=("u64",),
                ret_layout="u64",
                services_used=frozenset(),
                direct_caps=frozenset(),
                contracts=("ensure result >= x",),
                body_source=huge_body,
            )
        )
        patch2 = self.ws.build_entrypoint("AppHandler", env)
        self.assertIn("OVERFLOW_TRAMPOLINE_JMP_REL32", patch2.values())
        math_spec, _ = self.ws._spec_identity("MathHelper", env)
        slot = self.ws.exe.slots[math_spec]
        self.assertEqual(self.ws.exe.image[slot.file_off], 0xE9)
        self.assertGreater(slot.overflow_rva, slot.rva)

    def test_pure_callee_thunk_deduplication_and_layout_folding(self) -> None:
        self.ws.build_entrypoint("AppHandler", {"Fs": "FsOs", "Clock": "ClockOs"})
        self.ws.build_entrypoint("AppHandler", {"Fs": "FsMem", "Clock": "ClockVirtual"})
        s_live, _ = self.ws._spec_identity("MathHelper", {"Fs": "FsOs", "Clock": "ClockOs"})
        s_virt, _ = self.ws._spec_identity("MathHelper", {"Fs": "FsMem", "Clock": "ClockVirtual"})
        self.assertEqual(s_live, s_virt)

        self.ws.upsert_function(
            sim.FnDef(
                name="ListPush_IdUsers",
                params_layout=("inout_List_u64", "u64"),
                ret_layout="Unit",
                services_used=frozenset(),
                direct_caps=frozenset(),
                contracts=(),
                body_source="buf.Push64(item)",
                generic_layout_tag="ListPush[Id64]",
            )
        )
        self.ws.upsert_function(
            sim.FnDef(
                name="ListPush_IdOrders",
                params_layout=("inout_List_u64", "u64"),
                ret_layout="Unit",
                services_used=frozenset(),
                direct_caps=frozenset(),
                contracts=(),
                body_source="buf.Push64(item)",
                generic_layout_tag="ListPush[Id64]",
            )
        )
        self.ws.build_entrypoint("ListPush_IdUsers", {})
        self.ws.build_entrypoint("ListPush_IdOrders", {})
        self.assertEqual(self.ws.last_compiled_thunks, [])

    def test_module_policy_capability_attenuation_and_sandbox_derivation(self) -> None:
        self.ws.upsert_function(
            sim.FnDef(
                name="UntrustedPkg.ParseConfig",
                params_layout=("Str",),
                ret_layout="u64!IoErr",
                services_used=frozenset({"Fs"}),
                direct_caps=frozenset(),
                contracts=(),
                body_source="let t := Fs.ReadText(p)?\nreturn 1",
            )
        )
        self.ws.set_module_policy("UntrustedPkg.", set())

        with self.assertRaises(sim.CapabilityPolicyError) as ctx:
            self.ws.build_entrypoint("UntrustedPkg.ParseConfig", {"Fs": "FsOs"})
        self.assertEqual(ctx.exception.code, "DK-E702")

        self.ws.build_entrypoint("UntrustedPkg.ParseConfig", {"Fs": "FsMem"})
        caps = self.ws.effective_os_capabilities("UntrustedPkg.ParseConfig", {"Fs": "FsMem"})
        self.assertEqual(caps, frozenset())

    def test_test_ledger_selective_skipping_and_live_os_rerun_rule(self) -> None:
        runs = {"virt": 0, "pure": 0, "live": 0}
        t_virt = sim.TestSpec(
            "t_virt",
            "AppHandler",
            {"Fs": "FsMem", "Clock": "ClockVirtual"},
            lambda: runs.__setitem__("virt", runs["virt"] + 1),
        )
        t_pure = sim.TestSpec(
            "t_pure",
            "UnrelatedPureFn",
            {},
            lambda: runs.__setitem__("pure", runs["pure"] + 1),
        )
        t_live = sim.TestSpec(
            "t_live",
            "AppHandler",
            {"Fs": "FsOs", "Clock": "ClockOs"},
            lambda: runs.__setitem__("live", runs["live"] + 1),
        )

        res1 = self.ws.run_tests([t_virt, t_pure, t_live])
        self.assertEqual(res1["t_virt"], "EXECUTED_AND_MEMOIZED")
        self.assertEqual(res1["t_pure"], "EXECUTED_AND_MEMOIZED")
        self.assertEqual(res1["t_live"], "EXECUTED_LIVE_OS")

        res2 = self.ws.run_tests([t_virt, t_pure, t_live])
        self.assertEqual(res2["t_virt"], "SKIPPED_MEMOIZED_PASS")
        self.assertEqual(res2["t_pure"], "SKIPPED_MEMOIZED_PASS")
        self.assertEqual(res2["t_live"], "EXECUTED_LIVE_OS")

        self.ws.upsert_function(
            sim.FnDef(
                name="MathHelper",
                params_layout=("u64",),
                ret_layout="u64",
                services_used=frozenset(),
                direct_caps=frozenset(),
                contracts=("ensure result >= x",),
                body_source="return x + 99",
            )
        )
        res3 = self.ws.run_tests([t_virt, t_pure])
        self.assertEqual(res3["t_virt"], "EXECUTED_AND_MEMOIZED")
        self.assertEqual(res3["t_pure"], "SKIPPED_MEMOIZED_PASS")
        self.assertEqual(runs["pure"], 1)

    def test_anti_goodhart_release_contract_refutes_buggy_shortcut(self) -> None:
        self.ws.upsert_function(
            sim.FnDef(
                name="BuggyPageCount",
                params_layout=("u64",),
                ret_layout="u64",
                services_used=frozenset(),
                direct_caps=frozenset(),
                contracts=("ensure result * 25 >= rows",),
                body_source="return rows / 25",
                postcondition=lambda: all((r // 25) * 25 >= r for r in (0, 1, 25, 26)),
            )
        )
        with self.assertRaises(ValueError) as ctx:
            self.ws.build_entrypoint("BuggyPageCount", {}, release_mode=True)
        self.assertIn("DK-E501", str(ctx.exception))

    def test_reference_dk_example_and_c11_header(self) -> None:
        dk_file = ROOT / "examples" / "09_service_layers_and_sim.dk"
        summary = sim.verify_precision_c_brace_service_module(dk_file.read_text(encoding="utf-8"), dk_file.name)
        self.assertEqual(summary["services"], ["Fs", "Clock"])
        self.assertEqual(len(summary["layers"]), 3)
        self.assertEqual(summary["provides"], ["FsMem(), ClockVirtual()"])

        with self.assertRaises(SyntaxError):
            sim.verify_precision_c_brace_service_module("let x = 1", "bad.dk")
        with self.assertRaises(SyntaxError):
            sim.verify_precision_c_brace_service_module("let x := 1;", "bad2.dk")

        cc = shutil.which("clang") or shutil.which("gcc") or shutil.which("cc")
        if cc:
            hdr = ROOT / "poc" / "dkstore_thunk_header.h"
            proc = subprocess.run(
                [cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-fsyntax-only", str(hdr)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)


if __name__ == "__main__":
    unittest.main()
