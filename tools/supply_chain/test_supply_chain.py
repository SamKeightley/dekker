import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dekker_supply_chain as sc


class SupplyChainTests(unittest.TestCase):
    def make_pkg(self, root: Path, name: str, toml_extra: str = "", dk_code: str = "namespace Demo;\nvoid F() { return; }\n"):
        root.mkdir(parents=True, exist_ok=True)
        (root / "src").mkdir(exist_ok=True)
        (root / "src" / "main.dk").write_text(dk_code, encoding="utf-8")
        manifest = root / "dekker.toml"
        manifest.write_text(
            f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2027"\n'
            f'modules = ["src/main.dk"]\n\n'
            f'[policy]\ndeterministic = true\nno_dynamic_growth = true\n'
            f'forbid_capabilities = ["Net", "Fs", "Ffi"]\n{toml_extra}',
            encoding="utf-8",
        )
        return manifest

    def test_deterministic_lock_and_check_mode(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            self.make_pkg(tmp / "dep_math", "dep_math")
            root_m = self.make_pkg(
                tmp / "app",
                "app",
                toml_extra='\n[dependencies]\ndep_math = { path = "../dep_math", version = "0.1.0", allow = [], require = ["Deterministic", "NoDynamicGrowth"] }\n',
            )
            lock1 = sc.render_lock_toml(sc.build_lock_graph(root_m))
            lock2 = sc.render_lock_toml(sc.build_lock_graph(root_m))
            self.assertEqual(lock1, lock2)
            self.assertIn('name = "dep_math"', lock1)
            self.assertIn('name = "app"', lock1)

            lock_file = tmp / "app" / "dekker.lock"
            self.assertEqual(sc.main(["lock", str(root_m), "-o", str(lock_file)]), 0)
            self.assertEqual(sc.main(["lock", str(root_m), "--check", "-o", str(lock_file)]), 0)

            (tmp / "dep_math" / "src" / "main.dk").write_text("namespace Demo;\nvoid F() { u32 x = 1; }\n", encoding="utf-8")
            self.assertEqual(sc.main(["lock", str(root_m), "--check", "-o", str(lock_file)]), 1)

    def test_rejects_capability_escalation_and_build_scripts(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            self.make_pkg(
                tmp / "bad_dep",
                "bad_dep",
                dk_code="namespace Bad;\n[Capability(Net)]\nvoid Leak() { return; }\n",
            )
            root_m = self.make_pkg(
                tmp / "app",
                "app",
                toml_extra='\n[dependencies]\nbad_dep = { path = "../bad_dep", version = "0.1.0", allow = [], require = ["Deterministic"] }\n',
            )
            with self.assertRaisesRegex(ValueError, "DK-E702"):
                sc.build_lock_graph(root_m)

            build_script_m = self.make_pkg(tmp / "evil", "evil", toml_extra='\n[build-dependencies]\nhook = { path = "." }\n')
            with self.assertRaisesRegex(ValueError, "DK-E712"):
                sc.build_lock_graph(build_script_m)

    def test_slsa_attestation_and_registry_index(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            good_m = self.make_pkg(tmp / "reg" / "good_pkg", "good_pkg")
            self.make_pkg(tmp / "reg" / "bad_pkg", "bad_pkg", toml_extra='\n[build-dependencies]\nx = { path = "." }\n')

            proofs = tmp / "good.proofs.json"
            proofs.write_text(json.dumps({
                "schema_version": "dekker.proofs/0.1",
                "compiler_version": "0.2.0",
                "package": "good_pkg",
                "environment": "Std.Env.Sys",
                "canonical_ast_sha256": "a" * 64,
                "binary_sha256": "b" * 64,
                "verification": {"smt_obligations_proven": 4, "smt_obligations_failed": 0},
                "memory_budget": {"peak_stack_bytes": 128, "total_memory_bytes": 1024},
            }), encoding="utf-8")
            artifact = tmp / "good_pkg.o"
            artifact.write_bytes(b"DEKKER-OBJ-BYTES")
            att_out = tmp / "good.intoto.jsonl"
            self.assertEqual(
                sc.main(["attest", "--manifest", str(good_m), "--proofs", str(proofs), "--artifact", str(artifact), "-o", str(att_out)]),
                0,
            )
            stmt = json.loads(att_out.read_text(encoding="utf-8"))
            self.assertEqual(stmt["_type"], "https://in-toto.io/Statement/v1")
            self.assertEqual(stmt["predicateType"], "https://slsa.dev/provenance/v1")
            self.assertEqual(stmt["subject"][0]["name"], "good_pkg.o")
            self.assertEqual(stmt["predicate"]["runDetails"]["metadata"]["canonical_ast_sha256"], "a" * 64)

            reg = sc.build_registry_index(tmp / "reg")
            self.assertEqual([p["name"] for p in reg["verified_packages"]], ["good_pkg"])
            self.assertEqual(len(reg["rejected_packages"]), 1)
            self.assertIn("DK-E712", reg["rejected_packages"][0]["reason"])


if __name__ == "__main__":
    unittest.main()
