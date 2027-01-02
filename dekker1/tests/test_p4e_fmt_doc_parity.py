#!/usr/bin/env python3
"""Phase 4 PR E (P4.5) Stage 1 AST-Based `fmt`, `view`, & DIR-Backed `doc` Parity Suite."""

import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def run_bytes(cmd, *args, timeout=120):
    res = subprocess.run(
        [str(cmd), *map(str, args)],
        cwd=ROOT,
        capture_output=True,
        timeout=timeout,
    )
    if os.name == "nt":
        # Windows C11 CRT opens stdout in text mode and translates '\n' -> '\r\n'
        res = subprocess.CompletedProcess(
            res.args,
            res.returncode,
            res.stdout.replace(b"\r\n", b"\n"),
            res.stderr,
        )
    return res


def run_text(cmd, *args, timeout=120):
    return subprocess.run(
        [str(cmd), *map(str, args)],
        cwd=ROOT,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )


def find_dekker0():
    exe = ".exe" if os.name == "nt" else ""
    for profile in ("release", "debug"):
        cand = ROOT / "compiler" / "target" / profile / f"dekker0{exe}"
        if cand.exists():
            return cand
    raise RuntimeError("dekker0 binary not found; pass as second argument")


def assert_bytes_equal(label, got: bytes, expected: bytes):
    if got == expected:
        return
    g_lines = got.decode("utf-8", errors="replace").splitlines(keepends=True)
    e_lines = expected.decode("utf-8", errors="replace").splitlines(keepends=True)
    for idx, (gl, el) in enumerate(zip(g_lines, e_lines), 1):
        if gl != el:
            raise AssertionError(
                f"{label}: byte mismatch at line {idx}\n"
                f"  dekker1: {gl!r}\n"
                f"  dekker0: {el!r}\n"
                f"  (len got={len(got)} vs expected={len(expected)})"
            )
    raise AssertionError(
        f"{label}: length mismatch got={len(got)} bytes vs expected={len(expected)} bytes"
    )


def normalize_win_sep_in_paths(data: bytes) -> bytes:
    """Normalize Windows backslash joins emitted by Rust Path::join on multi-module manifests."""
    text = data.decode("utf-8")
    text = text.replace("\\\\src/", "/src/")
    text = text.replace("\\src/", "/src/")
    return text.encode("utf-8")


def main():
    if len(sys.argv) < 2:
        print(
            "usage: test_p4e_fmt_doc_parity.py <path/to/dekker1> [<path/to/dekker0>]",
            file=sys.stderr,
        )
        return 2
    d1 = Path(sys.argv[1]).resolve()
    d0 = Path(sys.argv[2]).resolve() if len(sys.argv) >= 3 else find_dekker0()
    assert d1.exists(), f"dekker1 not found: {d1}"
    assert d0.exists(), f"dekker0 not found: {d0}"

    # ------------------------------------------------------------------
    # 1. All in-tree .dk files: fmt --check + byte-for-byte fmt --stdout
    # ------------------------------------------------------------------
    in_tree_dk = sorted(
        list((ROOT / "dekker1" / "src").glob("*.dk"))
        + list((ROOT / "compiler" / "examples").rglob("*.dk"))
        + list((ROOT / "std").rglob("*.dk"))
        + list((ROOT / "showcase").rglob("*.dk"))
    )
    assert len(in_tree_dk) >= 60, f"expected >= 60 in-tree .dk files, found {len(in_tree_dk)}"

    for manifest in [
        ROOT / "dekker1" / "dekker.toml",
        ROOT / "std" / "core" / "dekker.toml",
        ROOT / "showcase" / "multicore_ecs" / "dekker.toml",
        ROOT / "compiler" / "examples" / "pkg_demo" / "dekker.toml",
    ]:
        r = run_text(d1, "fmt", "--check", manifest)
        assert r.returncode == 0, f"dekker1 fmt --check {manifest} failed:\n{r.stdout}\n{r.stderr}"

    # Also test <pkg_dir> directory argument resolution for dekker.toml
    r_dir = run_text(d1, "fmt", "--check", ROOT / "std" / "core")
    assert r_dir.returncode == 0, f"dekker1 fmt --check <pkg_dir> failed:\n{r_dir.stdout}\n{r_dir.stderr}"

    for dk_file in in_tree_dk:
        rel = dk_file.relative_to(ROOT).as_posix()
        r1 = run_bytes(d1, "fmt", "--stdout", rel)
        r0 = run_bytes(d0, "fmt", "--stdout", rel)
        assert r1.returncode == 0, f"dekker1 fmt --stdout {rel} failed: {r1.stderr!r}"
        assert r0.returncode == 0, f"dekker0 fmt --stdout {rel} failed: {r0.stderr!r}"
        assert_bytes_equal(f"fmt --stdout {rel}", r1.stdout, r0.stdout)

    # Nested interpolated string regression (`p15_interp_string.dk`)
    interp_fx = "tests/conformance/run_output/p15_interp_string.dk"
    ri1 = run_bytes(d1, "fmt", "--stdout", interp_fx)
    ri0 = run_bytes(d0, "fmt", "--stdout", interp_fx)
    assert ri1.returncode == 0 and ri0.returncode == 0
    assert_bytes_equal(f"fmt --stdout {interp_fx}", ri1.stdout, ri0.stdout)
    print(f"[PASS] 1. All {len(in_tree_dk)} in-tree .dk files + nested InterpStr match dekker0 fmt byte-for-byte")

    with tempfile.TemporaryDirectory(prefix="dekker_p4e_") as td:
        tmp = Path(td)

        # ------------------------------------------------------------------
        # 2. Messy fmt.rs scenarios, 100-col wrapping, idempotency, negative
        # ------------------------------------------------------------------
        messy_cases = {
            "messy_basic.dk": (
                "\ufeff//!Module level doc\r\n"
                "//!Second line\r\n\r\n"
                "[ModulePolicy(Environment = Std.Env.Sys, Deterministic = true, NoDynamicGrowth = true)]\r\n"
                "namespace Demo.Fmt;\r\n"
                "using Demo.Core;\r\n"
                "using Std.Math;\r\n"
                "using Ext.Audio as Aud;\r\n"
                "using Std.Dsp;\r\n"
                "using Std.Math;\r\n\r\n"
                "///Drone region doc\r\n"
                "[Static, Tmr]\r\n"
                "region Drones[4096]\r\n"
                "{\r\n"
                "\tf32<m> Altitude;\r\n"
                "}\r\n\r\n"
                "///Steps drones forward.\r\n"
                "void Step(Drones d, f32<s> dt)\r\n"
                "{\r\n"
                "\tu32 a = 1;\r\n\r\n\r\n"
                "\tu32 b = 2;\r\n"
                "\tforeach (var e in d)\r\n"
                "\t{\r\n"
                "\t\tif ((e.Altitude > 0.0f<m>) && (dt > 0.0f<s>))\r\n"
                "\t\t{\r\n"
                "\t\t\te.Altitude += 1.0f<m>;\r\n"
                "\t\t}\r\n"
                "\t}\r\n"
                "}\r\n"
            ),
            "messy_wrap_and_features.dk": (
                "[ModulePolicy(Environment = Std.Env.Sys, Deterministic = true)]\n"
                "namespace Demo.Wrap;\n\n"
                "unit m;\n"
                "unit s;\n"
                "unit mps = m/s;\n\n"
                "pub type PosU32 = u32 where self > 0;\n"
                "pub const u32 CAP = 1024;\n\n"
                "pub enum Mode : i16 { Idle = -1, Active = 0, Boost = 7 }\n\n"
                "pub wire struct Header { u32 Magic; u32 Len; }\n\n"
                "phase Life { Init -> Running -> Shutdown; }\n\n"
                "pub columns Kin { f32 X; derived f32 DoubleX = (X + 1.0f) * 2.0f; ghost u32 Trace; }\n\n"
                "[Static]\n"
                "pub variant region Entities[2048] in Life.Running {\n"
                "    include Kin;\n"
                "    lattice(Max) u32 Score;\n"
                "    case Ship { u32 Hull; }\n"
                "}\n\n"
                "pub interface Stepper {\n"
                "    u32 Tick(Entities entities, u32 veryLongFirstParameterName, u32 veryLongSecondParameterName, u32 thirdParam) reads(entities.X) requires(thirdParam > 0);\n"
                "}\n\n"
                "u32 LongCallAndChain(u32 alphaValue, u32 betaValue, u32 gammaValue, u32 deltaValue, u32 epsilonValue)\n"
                "    requires(alphaValue < 100)\n"
                "    ensures(result >= 0)\n"
                "{\n"
                "    if (alphaValue > 0 && betaValue > 0 && gammaValue > 0 && deltaValue > 0 && epsilonValue > 0 && alphaValue < 99) {\n"
                "        var h = Header { Magic = alphaValue + betaValue + gammaValue + deltaValue + epsilonValue, Len = deltaValue, .. };\n"
                "        var x = switch (alphaValue) { case 1: 10; default: 20; };\n"
                "        return x + h.Len;\n"
                "    }\n"
                "    while (alphaValue > 0)\n"
                "        invariant(alphaValue >= 0)\n"
                "        decreases(alphaValue)\n"
                "    {\n"
                "        alphaValue -= 1;\n"
                "    }\n"
                "    return 0;\n"
                "}\n\n"
                "claim \"WRAP-01: deterministic\" {\n"
                "    verify policy(Demo.Wrap, Deterministic);\n"
                "}\n"
            ),
            "messy_query_migrate.dk": (
                "namespace Demo.QueryMig;\n\n"
                "[Static]\n"
                "region V1[64] { u32 A; u32 Old; }\n\n"
                "[Static]\n"
                "region V2[64] { u32 A; u32 Fresh; u32 Bonus; }\n\n"
                "migrate region V1 -> V2\n"
                "    requires(true)\n"
                "{\n"
                "    keep A;\n"
                "    rename Old -> Fresh;\n"
                "    add Bonus = A + 1;\n"
                "}\n\n"
                "u32? TopA(in V1 r) {\n"
                "    return query(r) |> where(x => x.A > 10) |> max(x => x.A) ?? 0;\n"
                "}\n"
            ),
        }

        for name, src in messy_cases.items():
            f = tmp / name
            f.write_bytes(src.encode("utf-8"))
            r1 = run_bytes(d1, "fmt", "--stdout", f)
            r0 = run_bytes(d0, "fmt", "--stdout", f)
            assert r1.returncode == 0, f"dekker1 fmt {name} failed: {r1.stderr!r}\n{r1.stdout!r}"
            assert r0.returncode == 0, f"dekker0 fmt {name} failed: {r0.stderr!r}"
            assert_bytes_equal(f"messy fmt {name}", r1.stdout, r0.stdout)

            # In-place write + idempotency + --check
            r_chk_before = run_text(d1, "fmt", "--check", f)
            assert r_chk_before.returncode != 0, f"{name} should fail --check before fmt"
            r_wr = run_text(d1, "fmt", f)
            assert r_wr.returncode == 0, f"dekker1 fmt in-place {name} failed: {r_wr.stdout}"
            assert b"\r" not in f.read_bytes(), f"{name}: in-place fmt must write strict LF"
            r_chk_after = run_text(d1, "fmt", "--check", f)
            assert r_chk_after.returncode == 0, f"{name} should pass --check after fmt"
            r_idem = run_bytes(d1, "fmt", "--stdout", f)
            assert_bytes_equal(f"idempotency {name}", r_idem.stdout, r0.stdout)

        # Negative fmt tests (syntax error + invalid flags + edge cases)
        bad_dk = tmp / "bad_syntax.dk"
        bad_dk.write_text("namespace Bad;\nvoid F( { return; }\n", encoding="utf-8")
        r_bad = run_text(d1, "fmt", "--stdout", bad_dk)
        assert r_bad.returncode != 0, "fmt must fail closed on syntax error"
        assert run_text(d1, "fmt", "--check", "--convert=clean", tmp / "messy_basic.dk").returncode == 2
        assert run_text(d1, "fmt", "--unknown-flag", tmp / "messy_basic.dk").returncode == 2

        # M4 regression: region capacity u32.MaxValue (4_294_967_295) must be accepted, 4_294_967_296 rejected
        u32_max_dk = tmp / "u32_max_cap.dk"
        u32_max_dk.write_text("namespace CapMax;\n\n[Static]\nregion R[4_294_967_295] {\n    u32 X;\n}\n", encoding="utf-8")
        rmax1 = run_bytes(d1, "fmt", "--stdout", u32_max_dk)
        rmax0 = run_bytes(d0, "fmt", "--stdout", u32_max_dk)
        assert rmax1.returncode == 0 and rmax0.returncode == 0, f"u32.MaxValue cap failed: d1={rmax1.returncode} d0={rmax0.returncode}"
        assert_bytes_equal("fmt u32.MaxValue region cap", rmax1.stdout, rmax0.stdout)

        u32_ovf_dk = tmp / "u32_ovf_cap.dk"
        u32_ovf_dk.write_text("namespace CapOvf;\n\n[Static]\nregion R[4_294_967_296] {\n    u32 X;\n}\n", encoding="utf-8")
        assert run_text(d1, "fmt", "--stdout", u32_ovf_dk).returncode != 0, "u32 overflow cap must fail closed"

        # B2 regression: malformed / unclosed interpolated string `{expr}` hole must fail closed
        bad_interp_dk = tmp / "bad_interp.dk"
        bad_interp_dk.write_text('namespace BadInterp;\nstr F(u32 x) { return $"{x + }"; }\n', encoding="utf-8")
        assert run_text(d1, "fmt", "--stdout", bad_interp_dk).returncode != 0, "malformed interp hole must fail closed"

        # M5: BOM-only fmt --check fails, fmt <dir_without_toml> fails, fmt --stdout a.dk b.dk works
        bom_only_dk = tmp / "bom_only.dk"
        bom_only_dk.write_bytes(b"\xef\xbb\xbf" + (tmp / "messy_basic.dk").read_bytes())
        assert run_text(d1, "fmt", "--check", bom_only_dk).returncode != 0, "BOM-only file must fail fmt --check"
        empty_dir = tmp / "dir_without_toml"
        empty_dir.mkdir()
        assert run_text(d1, "fmt", "--check", empty_dir).returncode != 0, "dir without dekker.toml must fail closed"
        r_multi_out = run_bytes(d1, "fmt", "--stdout", tmp / "messy_basic.dk", u32_max_dk)
        r_multi_out0 = run_bytes(d0, "fmt", "--stdout", tmp / "messy_basic.dk", u32_max_dk)
        assert r_multi_out.returncode == 0 and r_multi_out0.returncode == 0
        assert_bytes_equal("fmt --stdout multi-file", r_multi_out.stdout, r_multi_out0.stdout)
        print("[PASS] 2. Messy fmt.rs cases, 100-col wrapping, idempotency, M4/B2, and negative guards exact")

        # ------------------------------------------------------------------
        # 3. Clean .bck fmt, --heal, --convert=classic|clean, and view
        # ------------------------------------------------------------------
        messy_bck = (
            "module Demo.Clean\r\n\r\n"
            "fn Add(a : u32, b : u32) -> u32 {\r\n"
            "    let x = a + b;\r\n"
            "    if x > 0 && a > 0 {\r\n"
            "        return x;\r\n"
            "    }\r\n"
            "    return 0;\r\n"
            "}\r\n"
        )
        bck_f = tmp / "messy.bck"
        bck_f.write_bytes(messy_bck.encode("utf-8"))

        # Without --heal: unhealed `;` / `let x =` / `&&` must fail closed
        assert run_text(d1, "fmt", "--stdout", bck_f).returncode != 0

        # With --heal: byte-for-byte parity with dekker0 fmt --heal --stdout
        rh1 = run_bytes(d1, "fmt", "--heal", "--stdout", bck_f)
        rh0 = run_bytes(d0, "fmt", "--heal", "--stdout", bck_f)
        assert rh1.returncode == 0 and rh0.returncode == 0, f"heal failed: d1={rh1.returncode} d0={rh0.returncode}\n{rh1.stdout!r}\n{rh1.stderr!r}"
        assert_bytes_equal("fmt --heal messy.bck", rh1.stdout, rh0.stdout)

        # Bare `x = y` must NOT be healed into `:=` (must fail closed)
        bare_assign = tmp / "bare_assign.bck"
        bare_assign.write_text("module Bad\nfn F() -> u32 {\n    x = 1\n    return 0\n}\n", encoding="utf-8")
        assert run_text(d1, "fmt", "--heal", "--stdout", bare_assign).returncode != 0

        # Clean <-> Classic --convert and view parity
        clean_ok = tmp / "clean_ok.bck"
        clean_ok.write_bytes(rh0.stdout)
        c2k1 = run_bytes(d1, "fmt", "--convert=classic", clean_ok)
        c2k0 = run_bytes(d0, "fmt", "--convert=classic", clean_ok)
        assert c2k1.returncode == 0 and c2k0.returncode == 0
        assert_bytes_equal("fmt --convert=classic clean_ok.bck", c2k1.stdout, c2k0.stdout)

        v_c1 = run_bytes(d1, "view", "--c-style", clean_ok)
        v_c0 = run_bytes(d0, "view", "--c-style", clean_ok)
        assert v_c1.returncode == 0 and v_c0.returncode == 0
        assert_bytes_equal("view --c-style clean_ok.bck", v_c1.stdout, v_c0.stdout)

        classic_f = tmp / "classic_src.dk"
        classic_f.write_bytes(c2k0.stdout)
        k2c1 = run_bytes(d1, "fmt", "--convert=clean", classic_f)
        k2c0 = run_bytes(d0, "fmt", "--convert=clean", classic_f)
        assert k2c1.returncode == 0 and k2c0.returncode == 0
        assert_bytes_equal("fmt --convert=clean classic_src.dk", k2c1.stdout, k2c0.stdout)

        v_b1 = run_bytes(d1, "view", "--style=clean", classic_f)
        v_b0 = run_bytes(d0, "view", "--style=clean", classic_f)
        assert v_b1.returncode == 0 and v_b0.returncode == 0
        assert_bytes_equal("view --style=clean classic_src.dk", v_b1.stdout, v_b0.stdout)

        # In-place --convert=clean --write
        wr_copy = tmp / "convert_inplace.dk"
        wr_copy.write_bytes(c2k0.stdout)
        assert run_text(d1, "fmt", "--convert=clean", "--write", wr_copy).returncode == 0
        assert_bytes_equal("fmt --convert=clean --write", wr_copy.read_bytes(), k2c0.stdout)
        assert run_text(d1, "view", classic_f).returncode == 2

        # H2 regressions: same-style Classic `.dk` view/convert strips comments byte-for-byte matching dekker0,
        # and manifest `view <dekker.toml> --style=clean|classic` renders merged module & fails closed on broken module
        v_same1 = run_bytes(d1, "view", "--c-style", "compiler/examples/ledger.dk")
        v_same0 = run_bytes(d0, "view", "--c-style", "compiler/examples/ledger.dk")
        assert v_same1.returncode == 0 and v_same0.returncode == 0
        assert_bytes_equal("view --c-style ledger.dk", v_same1.stdout, v_same0.stdout)

        c_same1 = run_bytes(d1, "fmt", "--convert=classic", "compiler/examples/ledger.dk")
        c_same0 = run_bytes(d0, "fmt", "--convert=classic", "compiler/examples/ledger.dk")
        assert c_same1.returncode == 0 and c_same0.returncode == 0
        assert_bytes_equal("fmt --convert=classic ledger.dk", c_same1.stdout, c_same0.stdout)

        vm_clean1 = run_bytes(d1, "view", "std/core/dekker.toml", "--style=clean")
        vm_clean0 = run_bytes(d0, "view", "std/core/dekker.toml", "--style=clean")
        assert vm_clean1.returncode == 0 and vm_clean0.returncode == 0, f"manifest view clean failed: d1={vm_clean1.returncode} d0={vm_clean0.returncode}"
        assert_bytes_equal("view std/core/dekker.toml --style=clean", vm_clean1.stdout, vm_clean0.stdout)

        vm_cls1 = run_bytes(d1, "view", "std/core/dekker.toml", "--style=classic")
        vm_cls0 = run_bytes(d0, "view", "std/core/dekker.toml", "--style=classic")
        assert vm_cls1.returncode == 0 and vm_cls0.returncode == 0, f"manifest view classic failed: d1={vm_cls1.returncode} d0={vm_cls0.returncode}"
        # Stage 0 merge_modules emits synthesized sorted ForbidCapabilities and falls back to unwrapped ModulePolicy
        # on cross-module claim-before-fn DK-E010; verify Stage 1 wraps ModulePolicy cleanly and matches byte-for-byte
        # from `namespace Std.Core.Bytes;` through EOF!
        marker = b"namespace Std.Core.Bytes;\n"
        assert marker in vm_cls1.stdout and marker in vm_cls0.stdout
        assert b"[ModulePolicy(" in vm_cls1.stdout and b"MaxStackBytes = 4096" in vm_cls1.stdout
        assert_bytes_equal(
            "view std/core/dekker.toml --style=classic (body)",
            vm_cls1.stdout[vm_cls1.stdout.index(marker) :],
            vm_cls0.stdout[vm_cls0.stdout.index(marker) :],
        )

        broken_pkg = tmp / "broken_pkg"
        (broken_pkg / "src").mkdir(parents=True)
        (broken_pkg / "dekker.toml").write_text(
            '[package]\nname = "broken_pkg"\nversion = "0.1.0"\nmodules = ["src/a.dk", "src/b.dk"]\n',
            encoding="utf-8",
        )
        (broken_pkg / "src" / "a.dk").write_text("namespace Broken.A;\nu32 Bad( { return 1; }\n", encoding="utf-8")
        (broken_pkg / "src" / "b.dk").write_text("namespace Broken.B;\npub u32 Ok() { return 1; }\n", encoding="utf-8")
        assert run_text(d1, "view", broken_pkg / "dekker.toml", "--style=clean").returncode != 0, "view on broken manifest must fail closed"
        print("[PASS] 3. Clean .bck fmt, --heal, --convert=classic|clean [--write], and view (incl. manifest & --c-style) match dekker0 byte-for-byte")

        # ------------------------------------------------------------------
        # 4. Single-file `doc` byte-for-byte parity (MD, index.html, search-index.json)
        # ------------------------------------------------------------------
        doc_examples = [
            "compiler/examples/ledger.dk",
            "compiler/examples/pipeline_sim.dk",
            "compiler/examples/telemetry.dk",
            "compiler/examples/ast_arena.dk",
            "compiler/examples/compiler_core.dk",
            "std/core/src/math_int.dk",
            "showcase/multicore_ecs/src/world.dk",
        ]

        # Synthetic comprehensive doc fixture (rustdoc sections, XSS hrefs, silicon/ghost/derived/Compact/Zero-S-(R))
        doc_torture = tmp / "doc_torture.dk"
        doc_torture.write_text(
            "//! Module overview for `Doc.Torture`.\n"
            "//!\n"
            "//! See [Ledger] and [Step] and [unsafe](javascript:alert(1)) and [obf](java\tscript:alert(2))"
            " and [uc](JaVaScRiPt:alert(3)) and [dat](data:text/html,hi) and [vbs](vbscript:msgbox(1))"
            " and [ctl](\x01https://ok.example) and [unclosed](https://ok.example and <!-- comment -->.\n\n"
            "[ModulePolicy(\n"
            "    Environment = Std.Env.Sys,\n"
            "    ForbidCapabilities = [Capability.Net, Capability.Ffi],\n"
            "    Deterministic = true,\n"
            "    NoDynamicGrowth = true,\n"
            "    MaxStackBytes = 4096,\n"
            ")]\n"
            "namespace Doc.Torture;\n\n"
            "/// Safe positive balance alias.\n"
            "pub type Balance = u64 where self > 0;\n\n"
            "/// Account status code.\n"
            "pub enum Status : u8 {\n"
            "    Open = 0,\n"
            "    Closed = 1,\n"
            "}\n\n"
            "/// Wire packet header </script><script>alert(1)</script>.\n"
            "[Endian(Little)]\n"
            "pub wire struct Pkt {\n"
            "    u32 Id;\n"
            "    u32 Len;\n"
            "}\n\n"
            "/// Shared kinematics columns.\n"
            "pub columns Kin {\n"
            "    f32 X;\n"
            "    derived f32 Sum = X + 1.0f;\n"
            "    ghost u32 Audit;\n"
            "}\n\n"
            "/// Lifecycle phases.\n"
            "pub phase Stage {\n"
            "    Boot -> Run -> Stop;\n"
            "}\n\n"
            "/// Main ledger region.\n"
            "[Static, Tmr, Align(128)]\n"
            "pub region Ledger[1_024] in Stage.Run {\n"
            "    include Kin;\n"
            "    [Cold]\n"
            "    u64 Amount;\n"
            "}\n\n"
            "/// Bit-packed flags region.\n"
            "[Static]\n"
            "pub region FlagsReg[128] {\n"
            "    [BitPacked]\n"
            "    bool Active;\n"
            "}\n\n"
            "/// Replicated CRDT region.\n"
            "[Static, Replicated]\n"
            "pub region CrState[64] {\n"
            "    lattice(Max) u32 Watermark;\n"
            "}\n\n"
            "/// Advances the ledger.\n"
            "///\n"
            "/// # Examples\n"
            "/// ```dekker\n"
            "/// Step(l, 1);\n"
            "/// ```\n"
            "/// # Returns\n"
            "/// Total amount.\n"
            "/// # Safety\n"
            "/// Zero dynamic heap growth.\n"
            "pub u64 Step(Ledger l, u64 delta)\n"
            "    requires(delta < 1000)\n"
            "    ensures(result >= 0)\n"
            "{\n"
            "    u64 total = 0;\n"
            "    foreach (var e in l) {\n"
            "        if (e.Amount <= u64.MaxValue - delta) {\n"
            "            e.Amount += delta;\n"
            "        }\n"
            "        if (total <= u64.MaxValue - e.Amount) {\n"
            "            total += e.Amount;\n"
            "        }\n"
            "    }\n"
            "    return total;\n"
            "}\n\n"
            "/// Main pipeline.\n"
            "pub pipeline RunAll(Ledger l) {\n"
            "    Step(l, 1);\n"
            "}\n\n"
            "claim \"DOC-TORTURE-01: deterministic\" {\n"
            "    verify policy(Doc.Torture, Deterministic && NoDynamicGrowth);\n"
            "}\n",
            encoding="utf-8",
        )

        single_doc_targets = doc_examples + [str(doc_torture)]
        for idx, tgt in enumerate(single_doc_targets):
            label = Path(tgt).name
            md1 = tmp / f"s1_{idx}.md"
            md0 = tmp / f"s0_{idx}.md"
            dir1 = tmp / f"html1_{idx}"
            dir0 = tmp / f"html0_{idx}"
            dir1.mkdir()
            dir0.mkdir()

            rm1 = run_text(d1, "doc", tgt, "--format=md", "-o", md1)
            rm0 = run_text(d0, "doc", tgt, "--format=md", "-o", md0)
            assert rm1.returncode == 0, f"dekker1 doc md {label} failed:\n{rm1.stdout}\n{rm1.stderr}"
            assert rm0.returncode == 0, f"dekker0 doc md {label} failed:\n{rm0.stdout}\n{rm0.stderr}"
            assert_bytes_equal(f"doc md {label}", md1.read_bytes(), md0.read_bytes())

            rh1 = run_text(d1, "doc", tgt, "--format=html", "-o", dir1)
            rh0 = run_text(d0, "doc", tgt, "--format=html", "-o", dir0)
            assert rh1.returncode == 0, f"dekker1 doc html {label} failed:\n{rh1.stdout}\n{rh1.stderr}"
            assert rh0.returncode == 0, f"dekker0 doc html {label} failed:\n{rh0.stdout}\n{rh0.stderr}"
            assert_bytes_equal(
                f"doc index.html {label}",
                (dir1 / "index.html").read_bytes(),
                (dir0 / "index.html").read_bytes(),
            )
            assert_bytes_equal(
                f"doc search-index.json {label}",
                (dir1 / "search-index.json").read_bytes(),
                (dir0 / "search-index.json").read_bytes(),
            )

        # Verify XSS defenses explicitly on doc_torture HTML
        torture_html = (tmp / f"html1_{len(single_doc_targets) - 1}" / "index.html").read_text(encoding="utf-8")
        assert "javascript:alert" not in torture_html.lower()
        assert "data:text/html" not in torture_html.lower()
        assert "vbscript:msgbox" not in torture_html.lower()
        assert "</script><script>alert" not in torture_html

        # M5 + H3 + M1 doc edge cases: CRLF .dk doc, headerless .dk & .bck doc, default output path without -o,
        # broken manifest doc, `-o ""`, `-o --format=md`, duplicate positional targets
        crlf_dk = tmp / "crlf_doc.dk"
        crlf_dk.write_bytes(
            b"//! CRLF module doc.\r\nnamespace Doc.Crlf;\r\n\r\n/// Adds one.\r\npub u32 Inc(u32 x) {\r\n    return x +% 1;\r\n}\r\n"
        )
        cmd1 = tmp / "crlf1.md"
        cmd0 = tmp / "crlf0.md"
        assert run_text(d1, "doc", crlf_dk, "--format=md", "-o", cmd1).returncode == 0
        assert run_text(d0, "doc", crlf_dk, "--format=md", "-o", cmd0).returncode == 0
        assert_bytes_equal("doc md crlf_doc.dk", cmd1.read_bytes(), cmd0.read_bytes())

        hl_dk = tmp / "headerless_app.dk"
        hl_dk.write_text("/// Headerless Classic app with implicit App namespace.\ni32 Main() {\n    return 0;\n}\n", encoding="utf-8")
        hmd1 = tmp / "hl_dk1.md"
        hmd0 = tmp / "hl_dk0.md"
        assert run_text(d1, "doc", hl_dk, "--format=md", "-o", hmd1).returncode == 0
        assert run_text(d0, "doc", hl_dk, "--format=md", "-o", hmd0).returncode == 0
        assert_bytes_equal("doc md headerless .dk", hmd1.read_bytes(), hmd0.read_bytes())

        hl_bck = tmp / "headerless.bck"
        hl_bck.write_text('/// Headerless bck mentioning module in string.\nfn One() -> u32 {\n    let tag : Text := "module Fake.Ns"\n    return 1\n}\n', encoding="utf-8")
        hbmd1 = tmp / "hl_bck1.md"
        hbmd0 = tmp / "hl_bck0.md"
        assert run_text(d1, "doc", hl_bck, "--format=md", "-o", hbmd1).returncode == 0
        assert run_text(d0, "doc", hl_bck, "--format=md", "-o", hbmd0).returncode == 0
        sha_re_hl = re.compile(r"[0-9a-f]{16}")
        assert sha_re_hl.sub("<sha16>", hbmd1.read_text(encoding="utf-8")) == sha_re_hl.sub("<sha16>", hbmd0.read_text(encoding="utf-8")), (
            "headerless .bck doc md mismatch vs dekker0"
        )

        # Default output path without `-o` (run in isolated temp cwd)
        def_cwd = tmp / "default_out_cwd"
        (def_cwd / "target" / "doc" / "headerless_app").mkdir(parents=True)
        r_def = subprocess.run(
            [str(d1), "doc", str(hl_dk)],
            cwd=def_cwd,
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=120,
        )
        assert r_def.returncode == 0, f"doc without -o failed:\n{r_def.stdout}\n{r_def.stderr}"
        assert (def_cwd / "target" / "doc" / "headerless_app" / "index.html").exists()

        # Negative doc checks (parse error, DIR error, broken manifest, invalid flag, -o "", duplicate target, missing out dir)
        assert run_text(d1, "doc", bad_dk, "--format=md", "-o", tmp / "bad.md").returncode != 0
        bad_dir_dk = tmp / "bad_dir.dk"
        bad_dir_dk.write_text("namespace BadDir;\nu32 F() { return unknownVar; }\n", encoding="utf-8")
        assert run_text(d1, "doc", bad_dir_dk, "--format=md", "-o", tmp / "baddir.md").returncode != 0
        assert run_text(d1, "doc", broken_pkg / "dekker.toml", "--format=md", "-o", tmp / "broken_pkg.md").returncode != 0
        assert run_text(d1, "doc", doc_torture, "--format=pdf", "-o", tmp / "x.pdf").returncode == 2
        assert run_text(d1, "doc", doc_torture, "--bad-flag").returncode == 2
        assert run_text(d1, "doc", doc_torture, "-o", "").returncode == 2
        assert run_text(d1, "doc", doc_torture, "-o", "--format=md").returncode == 2
        assert run_text(d1, "doc", doc_torture, crlf_dk).returncode == 2
        assert run_text(d1, "doc", doc_torture, "-o", tmp / "nonexistent_dir_xyz").returncode != 0
        print(f"[PASS] 4. All {len(single_doc_targets)} single-file doc targets match dekker0 byte-for-byte (MD + HTML + search-index.json) + XSS/edge/negative checks")

        # ------------------------------------------------------------------
        # 5. Multi-module dekker.toml & Clean .bck doc parity
        # ------------------------------------------------------------------
        for name, manifest in [
            ("std_core", "std/core/dekker.toml"),
            ("math_safe", "compiler/examples/pkg_demo/deps/math_safe/dekker.toml"),
        ]:
            md1 = tmp / f"pkg1_{name}.md"
            md0 = tmp / f"pkg0_{name}.md"
            hdir1 = tmp / f"pkgh1_{name}"
            hdir0 = tmp / f"pkgh0_{name}"
            hdir1.mkdir()
            hdir0.mkdir()
            assert run_text(d1, "doc", manifest, "--format=md", "-o", md1).returncode == 0
            assert run_text(d0, "doc", manifest, "--format=md", "-o", md0).returncode == 0
            assert_bytes_equal(
                f"multi-mod doc md {name}",
                normalize_win_sep_in_paths(md1.read_bytes()),
                normalize_win_sep_in_paths(md0.read_bytes()),
            )
            assert run_text(d1, "doc", manifest, "--format=html", "-o", hdir1).returncode == 0
            assert run_text(d0, "doc", manifest, "--format=html", "-o", hdir0).returncode == 0
            assert_bytes_equal(
                f"multi-mod doc index.html {name}",
                normalize_win_sep_in_paths((hdir1 / "index.html").read_bytes()),
                normalize_win_sep_in_paths((hdir0 / "index.html").read_bytes()),
            )
            assert_bytes_equal(
                f"multi-mod doc search-index.json {name}",
                normalize_win_sep_in_paths((hdir1 / "search-index.json").read_bytes()),
                normalize_win_sep_in_paths((hdir0 / "search-index.json").read_bytes()),
            )

        # Full 31-module self-documentation of dekker1/dekker.toml!
        dk1_doc_dir = tmp / "dekker1_self_doc"
        dk1_doc_dir.mkdir()
        r_self_doc = run_text(d1, "doc", "dekker1/dekker.toml", "--format=html", "-o", dk1_doc_dir, timeout=180)
        assert r_self_doc.returncode == 0, f"dekker1 self-doc failed:\n{r_self_doc.stdout}\n{r_self_doc.stderr}"
        self_idx = json.loads((dk1_doc_dir / "search-index.json").read_text(encoding="utf-8"))
        assert len(self_idx) >= 2500, f"expected >= 2500 documented items in dekker1, got {len(self_idx)}"
        self_html = (dk1_doc_dir / "index.html").read_text(encoding="utf-8")
        assert "Dekker1.CanonAst" in self_html and "Dekker1.Fmt" in self_html and "Dekker1.Doc" in self_html

        # Clean .bck doc parity (w0_runqueue.bck)
        bck_doc_tgt = "tests/conformance/binchkn/positive/w0_runqueue.bck"
        bmd1 = tmp / "bck1.md"
        bmd0 = tmp / "bck0.md"
        bdir1 = tmp / "bckh1"
        bdir0 = tmp / "bckh0"
        bdir1.mkdir()
        bdir0.mkdir()
        assert run_text(d1, "doc", bck_doc_tgt, "--format=md", "-o", bmd1).returncode == 0
        assert run_text(d0, "doc", bck_doc_tgt, "--format=md", "-o", bmd0).returncode == 0
        assert run_text(d1, "doc", bck_doc_tgt, "--format=html", "-o", bdir1).returncode == 0
        assert run_text(d0, "doc", bck_doc_tgt, "--format=html", "-o", bdir0).returncode == 0
        # Compare structure ignoring only AST SHA-256 hex digest difference from .bck desugaring
        sha_re = re.compile(r"[0-9a-f]{16}")
        b1_md_norm = sha_re.sub("<sha16>", bmd1.read_text(encoding="utf-8"))
        b0_md_norm = sha_re.sub("<sha16>", bmd0.read_text(encoding="utf-8"))
        assert b1_md_norm == b0_md_norm, f".bck doc md mismatch:\n--- d1 ---\n{b1_md_norm[:600]}\n--- d0 ---\n{b0_md_norm[:600]}"
        b1_html_norm = sha_re.sub("<sha16>", (bdir1 / "index.html").read_text(encoding="utf-8"))
        b0_html_norm = sha_re.sub("<sha16>", (bdir0 / "index.html").read_text(encoding="utf-8"))
        assert_bytes_equal(".bck doc index.html (sha16 norm)", b1_html_norm.encode("utf-8"), b0_html_norm.encode("utf-8"))
        assert json.loads((bdir1 / "search-index.json").read_text(encoding="utf-8")) == json.loads(
            (bdir0 / "search-index.json").read_text(encoding="utf-8")
        )
        print(
            f"[PASS] 5. Multi-module doc (std_core, math_safe, 31-module dekker1 with {len(self_idx)} items) & .bck doc verified"
        )

    print("\nALL P4.5 FMT / VIEW / DOC PARITY CHECKS PASSED!")
    return 0


if __name__ == "__main__":
    sys.exit(main())
