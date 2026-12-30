#!/usr/bin/env python3
"""Phase 4 PR D (P4.4) Stage 1 Native SMT Prover Parity & Self-Verification Suite."""

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CORPUS = ROOT / "tests" / "conformance"
HEX64_RE = re.compile(r"^[0-9a-f]{64}$")


def run(cmd, *args, timeout=120):
    return subprocess.run(
        [str(cmd), *map(str, args)],
        cwd=ROOT,
        capture_output=True,
        text=True,
        timeout=timeout,
    )


def find_cc():
    cc = os.environ.get("CC") or shutil.which("clang") or shutil.which("gcc")
    if cc:
        return cc
    cl = shutil.which("cl")
    if cl:
        return cl
    raise RuntimeError("No C compiler found on PATH")


def main():
    if len(sys.argv) < 2:
        print("usage: test_p4d_smt_parity.py <path/to/dekker1>", file=sys.stderr)
        return 2
    compiler = Path(sys.argv[1]).resolve()
    assert compiler.exists(), f"compiler not found: {compiler}"

    # ------------------------------------------------------------------
    # 1. All 26 conformance prove_pass & prove_fail fixtures (0 XFAILs!)
    # ------------------------------------------------------------------
    pass_fixtures = sorted((CORPUS / "prove_pass").glob("*.dk"))
    fail_fixtures = sorted((CORPUS / "prove_fail").glob("*.dk"))
    assert len(pass_fixtures) >= 12, f"unexpected prove_pass count: {len(pass_fixtures)}"
    assert len(fail_fixtures) >= 14, f"unexpected prove_fail count: {len(fail_fixtures)}"

    for fx in pass_fixtures:
        r = run(compiler, "prove", fx)
        assert r.returncode == 0 and re.search(r"\bVERIFIED\b", r.stdout), (
            f"prove_pass FAILED for {fx.name}: rc={r.returncode}\n{r.stdout}\n{r.stderr}"
        )

    for fx in fail_fixtures:
        r = run(compiler, "prove", fx)
        assert r.returncode != 0 and re.search(r"\b(FAILED|UNIMPLEMENTED|FAIL)\b", r.stdout), (
            f"prove_fail UNEXPECTED PASS for {fx.name}: rc={r.returncode}\n{r.stdout}\n{r.stderr}"
        )
    print(f"[PASS] All {len(pass_fixtures)} prove_pass + {len(fail_fixtures)} prove_fail fixtures verified")

    with tempfile.TemporaryDirectory(prefix="dekker_p4d_") as td:
        tmp = Path(td)

        # ------------------------------------------------------------------
        # 2. Two-speed verification: --mode=dev vs --mode=release + --json
        # ------------------------------------------------------------------
        unguarded = CORPUS / "prove_fail" / "unguarded.dk"
        r_dev = run(compiler, "prove", unguarded, "--mode=dev")
        assert r_dev.returncode == 0 and "DEV_TRAPPED" in r_dev.stdout, (
            f"--mode=dev expected DEV_TRAPPED exit 0: rc={r_dev.returncode}\n{r_dev.stdout}"
        )
        assert "Obligations trapped: 0" not in r_dev.stdout, r_dev.stdout

        r_rel = run(compiler, "prove", unguarded, "--mode=release")
        assert r_rel.returncode != 0 and "FAILED" in r_rel.stdout, (
            f"--mode=release expected FAILED exit != 0: rc={r_rel.returncode}\n{r_rel.stdout}"
        )

        r_json = run(compiler, "prove", CORPUS / "prove_pass" / "guarded_transfer.dk", "--json")
        assert r_json.returncode == 0, (r_json.stdout, r_json.stderr)
        rep = json.loads(r_json.stdout)
        assert rep["schema_version"] == "dekker.smt/0.1", rep
        assert rep["mode"] == "release", rep
        assert rep["status"] == "VERIFIED", rep
        assert HEX64_RE.match(rep["canonical_ast_sha256"]), rep
        assert len(rep["obligations"]) >= 3, rep
        for ob in rep["obligations"]:
            assert ob["status"] == "PROVEN", ob
            assert HEX64_RE.match(ob["smt2_sha256"]), ob
        print("[PASS] Two-speed --mode=dev/release and --json dekker.smt/0.1 report")

        # ------------------------------------------------------------------
        # 3. --solver=builtin|auto|z3 (fail-closed) & C4 --max-solver-ms
        # ------------------------------------------------------------------
        r_b = run(compiler, "prove", CORPUS / "prove_pass" / "policy.dk", "--solver=builtin")
        assert r_b.returncode == 0, r_b.stdout + r_b.stderr
        r_a = run(compiler, "prove", CORPUS / "prove_pass" / "policy.dk", "--solver=auto")
        assert r_a.returncode == 0, r_a.stdout + r_a.stderr
        r_z3 = run(compiler, "prove", CORPUS / "prove_pass" / "policy.dk", "--solver=z3")
        assert r_z3.returncode != 0, f"--solver=z3 must fail closed: {r_z3.stdout}"

        r_fuel = run(
            compiler,
            "prove",
            CORPUS / "prove_pass" / "p32_ssa_wp_arith_bounds.dk",
            "--max-solver-ms",
            "0",
        )
        assert r_fuel.returncode != 0 and "fuel exhausted" in r_fuel.stdout.lower(), (
            f"--max-solver-ms 0 must fail closed with fuel exhausted: rc={r_fuel.returncode}\n{r_fuel.stdout}"
        )
        print("[PASS] Solver selection fail-closed (--solver=z3) and C4 --max-solver-ms fuel cap")

        # ------------------------------------------------------------------
        # 4. R043 Runnable .dk and .bck Counterexample Synthesis
        # ------------------------------------------------------------------
        cex_dk = tmp / "cex_fail.dk"
        cex_dk.write_text(
            "namespace Test.CexDk;\n\n"
            "u64 BadSub(u64 a, u64 b) {\n"
            "    return a - b;\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_cex_dk = run(compiler, "prove", cex_dk)
        assert r_cex_dk.returncode != 0, r_cex_dk.stdout
        assert "witness:" in r_cex_dk.stdout, r_cex_dk.stdout
        assert "void ReproCounterexample()" in r_cex_dk.stdout, r_cex_dk.stdout

        cex_bck = tmp / "cex_fail.bck"
        cex_bck.write_text(
            "module test.cex_bck\n\n"
            "fn bad_sub(a: u64, b: u64) -> u64 {\n"
            "    return a - b\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_cex_bck = run(compiler, "prove", cex_bck)
        assert r_cex_bck.returncode != 0, r_cex_bck.stdout
        assert "witness:" in r_cex_bck.stdout, r_cex_bck.stdout
        assert "fn repro_counterexample()" in r_cex_bck.stdout, r_cex_bck.stdout
        print("[PASS] R043 runnable .dk and .bck counterexample synthesis")

        # ------------------------------------------------------------------
        # 5. F1 verify equivalence (positive & negative) + .bck verify/check
        # ------------------------------------------------------------------
        eq_pass = tmp / "equiv_pass.dk"
        eq_pass.write_text(
            "[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]\n"
            "namespace Test.EquivPass;\n\n"
            "u32 RefDouble(u32 x) {\n"
            "    return x +% x;\n"
            "}\n\n"
            "u32 OptDouble(u32 x) {\n"
            "    return x *% 2;\n"
            "}\n\n"
            'claim "wrapping mul 2 equals wrapping double" {\n'
            "    verify equivalence(RefDouble, OptDouble);\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_eqp = run(compiler, "prove", eq_pass)
        assert r_eqp.returncode == 0 and "VERIFIED" in r_eqp.stdout, r_eqp.stdout + r_eqp.stderr

        eq_trap_diff = tmp / "equiv_trap_diff.dk"
        eq_trap_diff.write_text(
            "[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]\n"
            "namespace Test.EquivTrapDiff;\n\n"
            "u32 RefDouble(u32 x) {\n"
            "    return x +% x;\n"
            "}\n\n"
            "u32 TrappingOpt(u32 x) {\n"
            "    return x << 1;\n"
            "}\n\n"
            'claim "trapping shift must not verify equivalent to wrapping add" {\n'
            "    verify equivalence(RefDouble, TrappingOpt);\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_eqtd = run(compiler, "prove", eq_trap_diff)
        assert r_eqtd.returncode != 0 and "FAILED" in r_eqtd.stdout, r_eqtd.stdout + r_eqtd.stderr

        eq_fail = tmp / "equiv_fail.dk"
        eq_fail.write_text(
            "[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]\n"
            "namespace Test.EquivFail;\n\n"
            "u32 RefDouble(u32 x) {\n"
            "    return x +% x;\n"
            "}\n\n"
            "u32 BadOpt(u32 x) {\n"
            "    return x +% 1;\n"
            "}\n\n"
            'claim "broken opt must fail" {\n'
            "    verify equivalence(RefDouble, BadOpt);\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_eqf = run(compiler, "prove", eq_fail)
        assert r_eqf.returncode != 0 and "FAILED" in r_eqf.stdout, r_eqf.stdout + r_eqf.stderr

        bck_v_pass = tmp / "bck_verify_pass.bck"
        bck_v_pass.write_text(
            "module test.bck_verify_pass\n\n"
            "fn add_one(x: u32) -> u32 {\n"
            "    if x == 4294967295 {\n"
            "        return 4294967295\n"
            "    }\n"
            "    return x + 1\n"
            "}\n\n"
            'verify "basic arithmetic holds" {\n'
            "    let a: u32 := 10\n"
            "    check a + 5 == 15\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_bvp = run(compiler, "prove", bck_v_pass)
        assert r_bvp.returncode == 0 and "VERIFIED" in r_bvp.stdout, r_bvp.stdout + r_bvp.stderr

        bck_v_fail = tmp / "bck_verify_fail.bck"
        bck_v_fail.write_text(
            "module test.bck_verify_fail\n\n"
            'verify "false check must fail" {\n'
            "    let a: u32 := 10\n"
            "    check a == 99\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_bvf = run(compiler, "prove", bck_v_fail)
        assert r_bvf.returncode != 0 and "FAILED" in r_bvf.stdout, r_bvf.stdout + r_bvf.stderr
        print("[PASS] F1 verify equivalence (pass/fail) and Clean .bck verify/check")

        # ------------------------------------------------------------------
        # 6. R044 / M12 WCMC MaxMemoryBytes (positive + 4 fail-closed cases)
        # ------------------------------------------------------------------
        wcmc_ok = tmp / "wcmc_ok.dk"
        wcmc_ok.write_text(
            "[ModulePolicy(Deterministic = true, NoDynamicGrowth = true, MaxStackBytes = 1024, MaxMemoryBytes = 65536)]\n"
            "namespace Test.WcmcOk;\n\n"
            "[Static]\n"
            "region Items[64] {\n"
            "    u64 Value;\n"
            "}\n\n"
            "u64 ReadFirst(in Items r) {\n"
            "    using var scratch = Arena.Scratch(4.KB);\n"
            "    if (scratch.UsedBytes > 0) {\n"
            "        return 1;\n"
            "    }\n"
            "    return r.LiveCount.ProvenTo<u64>();\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        wcmc_json = tmp / "wcmc_ok.proofs.json"
        r_wok = run(compiler, "prove", wcmc_ok, "--out", wcmc_json)
        assert r_wok.returncode == 0 and "VERIFIED" in r_wok.stdout, r_wok.stdout + r_wok.stderr
        wj = json.loads(wcmc_json.read_text(encoding="utf-8"))
        assert wj["memory_budget"]["max_memory_limit"] == 65536, wj["memory_budget"]
        assert wj["memory_budget"]["total_memory_bytes"] <= 65536, wj["memory_budget"]
        assert wj["memory_budget"]["has_recursion"] is False, wj["memory_budget"]

        wcmc_over = tmp / "wcmc_over.dk"
        wcmc_over.write_text(
            "[ModulePolicy(Deterministic = true, NoDynamicGrowth = true, MaxMemoryBytes = 128)]\n"
            "namespace Test.WcmcOver;\n\n"
            "[Static]\n"
            "region Big[1024] {\n"
            "    u64 Value;\n"
            "}\n\n"
            "u64 Count(in Big b) {\n"
            "    return b.LiveCount.ProvenTo<u64>();\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_wover = run(compiler, "prove", wcmc_over)
        assert r_wover.returncode != 0 and "FAILED" in r_wover.stdout, r_wover.stdout

        wcmc_rec = tmp / "wcmc_rec.dk"
        wcmc_rec.write_text(
            "[ModulePolicy(Deterministic = true, NoDynamicGrowth = true, MaxMemoryBytes = 1.MB)]\n"
            "namespace Test.WcmcRec;\n\n"
            "u64 LoopRec(u64 n) {\n"
            "    if (n == 0) {\n"
            "        return 0;\n"
            "    }\n"
            "    return LoopRec(n - 1);\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_wrec = run(compiler, "prove", wcmc_rec)
        assert r_wrec.returncode != 0 and "FAILED" in r_wrec.stdout, r_wrec.stdout

        wcmc_resiz = tmp / "wcmc_resizable.dk"
        wcmc_resiz.write_text(
            "[ModulePolicy(Deterministic = true, MaxMemoryBytes = 1.MB)]\n"
            "namespace Test.WcmcResiz;\n\n"
            "[Resizable]\n"
            "region DynReg[16] {\n"
            "    u64 Value;\n"
            "}\n\n"
            "u64 Count(in DynReg d) {\n"
            "    return d.LiveCount.ProvenTo<u64>();\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_wres = run(compiler, "prove", wcmc_resiz)
        assert r_wres.returncode != 0 and "FAILED" in r_wres.stdout, r_wres.stdout

        wcmc_dyn = tmp / "wcmc_dyn_scratch.dk"
        wcmc_dyn.write_text(
            "[ModulePolicy(Deterministic = true, NoDynamicGrowth = true, MaxMemoryBytes = 1.MB)]\n"
            "namespace Test.WcmcDyn;\n\n"
            "u32 AllocDyn(u32 sz) {\n"
            "    using var a = Arena.Scratch(sz);\n"
            "    return a.UsedBytes;\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_wdyn = run(compiler, "prove", wcmc_dyn)
        assert r_wdyn.returncode != 0 and "FAILED" in r_wdyn.stdout, r_wdyn.stdout
        print("[PASS] R044/M12 WCMC MaxMemoryBytes (positive + 4 fail-closed cases)")

        # ------------------------------------------------------------------
        # 7. R036 SMT-driven trap elision (--prove-elide)
        # ------------------------------------------------------------------
        elide_dk = tmp / "smt_elide.dk"
        elide_dk.write_text(
            "namespace Test.SmtElide;\n\n"
            "u64 SafeAdd(u64 a, u64 b) {\n"
            "    if (a > u64.MaxValue - b) {\n"
            "        return u64.MaxValue;\n"
            "    }\n"
            "    return a + b;\n"
            "}\n\n"
            "u64 UnsafeAdd(u64 a, u64 b) {\n"
            "    return a + b;\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        elide_c = tmp / "smt_elide.c"
        r_el = run(compiler, "build", elide_dk, "--prove-elide", "-o", elide_c)
        assert r_el.returncode == 0, r_el.stdout + r_el.stderr
        el_txt = elide_c.read_text(encoding="utf-8")
        safe_body = el_txt.split("dk_SafeAdd(", 1)[1].split("dk_UnsafeAdd(", 1)[0]
        unsafe_body = el_txt.split("dk_UnsafeAdd(", 1)[1]
        assert "dk_add_trap_u(" not in safe_body, f"SMT-proven SafeAdd should elide add trap:\n{safe_body}"
        assert "dk_add_trap_u(" in unsafe_body, f"Unproven UnsafeAdd must retain add trap:\n{unsafe_body}"
        print("[PASS] R036 SMT-driven trap elision (proven elided, unproven trapped)")

        # ------------------------------------------------------------------
        # 8. Stage 1 Self-Verification (`dekker1 prove dekker1/dekker.toml`)
        #    + Deterministic RFC-6962 `proof_merkle_root`
        # ------------------------------------------------------------------
        proofs_1 = tmp / "dekker1_run1.proofs.json"
        proofs_2 = tmp / "dekker1_run2.proofs.json"
        r_self1 = run(
            compiler,
            "prove",
            ROOT / "dekker1" / "dekker.toml",
            "--mode=dev",
            "--out",
            proofs_1,
            timeout=180,
        )
        assert r_self1.returncode == 0 and (
            "VERIFIED" in r_self1.stdout or "DEV_TRAPPED" in r_self1.stdout
        ), (
            f"Stage 1 self-verification FAILED: rc={r_self1.returncode}\n{r_self1.stdout}\n{r_self1.stderr}"
        )
        r_self2 = run(
            compiler,
            "prove",
            ROOT / "dekker1" / "dekker.toml",
            "--mode=dev",
            "--out",
            proofs_2,
            timeout=180,
        )
        assert r_self2.returncode == 0 and (
            "VERIFIED" in r_self2.stdout or "DEV_TRAPPED" in r_self2.stdout
        ), r_self2.stdout

        p1_raw = proofs_1.read_text(encoding="utf-8")
        p2_raw = proofs_2.read_text(encoding="utf-8")
        assert p1_raw == p2_raw, "dekker.proofs.json must be byte-for-byte deterministic across runs!"
        p1 = json.loads(p1_raw)
        assert p1["schema_version"] == "dekker.proofs/0.1", p1
        assert p1["compiler_version"] == "0.4.0-dekker1", p1
        assert p1["policy"]["status"] in ("VERIFIED", "DEV_TRAPPED"), p1["policy"]
        assert p1["policy"]["smt_obligations_failed"] == 0, p1["policy"]
        assert p1["policy"]["smt_obligations_proven"] > 0, p1["policy"]
        assert HEX64_RE.match(p1["own_obligations_merkle_root"]), p1
        assert HEX64_RE.match(p1["proof_merkle_root"]), p1
        assert p1["memory_budget"]["max_stack_limit"] == 4096, p1["memory_budget"]
        assert p1["memory_budget"]["peak_stack_bytes"] <= 4096, p1["memory_budget"]
        assert len(p1["claims"]) >= 3, p1["claims"]
        for cl in p1["claims"]:
            assert cl["status"] == "PROVEN", cl
        print(
            f"[PASS] Stage 1 self-verification {p1['policy']['status']} "
            f"(proven={p1['policy']['smt_obligations_proven']}, "
            f"trapped={p1['policy']['smt_obligations_trapped']}, "
            f"peak_stack={p1['memory_budget']['peak_stack_bytes']}B/4096B, "
            f"merkle_root={p1['proof_merkle_root'][:16]}...)"
        )

        # Also verify a multi-module dekker.toml package in strict --mode=release
        pkg_dir = tmp / "release_pkg"
        (pkg_dir / "src").mkdir(parents=True, exist_ok=True)
        (pkg_dir / "src" / "math.dk").write_text(
            "[ModulePolicy(Deterministic = true, NoDynamicGrowth = true, MaxStackBytes = 1024)]\n"
            "namespace RelPkg.Math;\n\n"
            "pub u64 SafeAdd(u64 a, u64 b) {\n"
            "    if (a > u64.MaxValue - b) {\n"
            "        return u64.MaxValue;\n"
            "    }\n"
            "    return a + b;\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        (pkg_dir / "src" / "main.dk").write_text(
            "[ModulePolicy(Deterministic = true, NoDynamicGrowth = true, MaxStackBytes = 1024)]\n"
            "namespace RelPkg.App;\n"
            "using RelPkg.Math;\n\n"
            "u64 Run(u64 x) {\n"
            "    return SafeAdd(x, 1);\n"
            "}\n\n"
            'claim "RelPkg verified under release mode" {\n'
            "    verify static_proof(Run);\n"
            "    verify policy(RelPkg.App, Deterministic && NoDynamicGrowth);\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        pkg_toml = pkg_dir / "dekker.toml"
        pkg_toml.write_text(
            '[package]\nname = "rel_pkg"\nversion = "0.1.0"\nedition = "2027"\n'
            'environment = "Std.Env.Sys"\nentry = "src/main.dk"\n'
            'modules = ["src/math.dk", "src/main.dk"]\n\n'
            '[policy]\ndeterministic = true\nno_dynamic_growth = true\nmax_stack_bytes = 1024\n',
            encoding="utf-8",
            newline="\n",
        )
        rel_proofs = tmp / "rel_pkg.proofs.json"
        r_relpkg = run(compiler, "prove", pkg_toml, "--mode=release", "--out", rel_proofs)
        assert r_relpkg.returncode == 0 and "VERIFIED" in r_relpkg.stdout, r_relpkg.stdout + r_relpkg.stderr
        rpj = json.loads(rel_proofs.read_text(encoding="utf-8"))
        assert rpj["policy"]["status"] == "VERIFIED", rpj["policy"]
        assert rpj["policy"]["smt_obligations_failed"] == 0, rpj["policy"]
        assert HEX64_RE.match(rpj["proof_merkle_root"]), rpj
        print("[PASS] Multi-module dekker.toml strict --mode=release proof + RFC-6962 Merkle root")

        # ------------------------------------------------------------------
        # 9. Wave 2 Adversarial Soundness Regressions (B4-B8, B10-B14, H2, M2)
        # ------------------------------------------------------------------
        # [B4] Checked left shift `<<` must verify shift-overflow in release mode
        b4_fail = tmp / "w2_b4_shl_fail.dk"
        b4_fail.write_text(
            "namespace Test.W2B4Fail;\n\n"
            "u32 BadShl(u32 x) {\n"
            "    return x << 1;\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_b4f = run(compiler, "prove", b4_fail)
        assert r_b4f.returncode != 0 and "FAILED" in r_b4f.stdout, r_b4f.stdout
        b4_ok = tmp / "w2_b4_shl_ok.dk"
        b4_ok.write_text(
            "namespace Test.W2B4Ok;\n\n"
            "u32 GoodShl(u32 x) {\n"
            "    if (x <= 100) {\n"
            "        return x << 1;\n"
            "    }\n"
            "    return 0;\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_b4ok = run(compiler, "prove", b4_ok)
        assert r_b4ok.returncode == 0 and "VERIFIED" in r_b4ok.stdout, r_b4ok.stdout

        # [B5] Pure bool predicate with early `return false;` must NOT erase guard
        b5_fail = tmp / "w2_b5_pred.dk"
        b5_fail.write_text(
            "namespace Test.W2B5;\n\n"
            "bool SafeGe(u64 a, u64 b) {\n"
            "    if (a < b) {\n"
            "        return false;\n"
            "    }\n"
            "    return true;\n"
            "}\n\n"
            "u64 Exploit(u64 a, u64 b) {\n"
            "    if (SafeGe(a, b)) {\n"
            "        return 0;\n"
            "    }\n"
            "    return a - b;\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_b5 = run(compiler, "prove", b5_fail)
        assert r_b5.returncode != 0 and "FAILED" in r_b5.stdout, r_b5.stdout

        # [B6] Loop `continue` must check invariant/decreases & `break` must not assume invariant
        b6_cont = tmp / "w2_b6_cont.dk"
        b6_cont.write_text(
            "namespace Test.W2B6Cont;\n\n"
            "u64 BadCont(u64 n, bool flag) {\n"
            "    u64 i = 0;\n"
            "    while (i < n)\n"
            "        invariant(i <= n)\n"
            "        decreases(n - i)\n"
            "    {\n"
            "        if (flag) {\n"
            "            continue;\n"
            "        }\n"
            "        i += 1;\n"
            "    }\n"
            "    return i;\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_b6c = run(compiler, "prove", b6_cont)
        assert r_b6c.returncode != 0 and "FAILED" in r_b6c.stdout, r_b6c.stdout

        b6_brk = tmp / "w2_b6_brk.dk"
        b6_brk.write_text(
            "namespace Test.W2B6Brk;\n\n"
            "u64 BadBrk(u64 n) {\n"
            "    if (n > 100) {\n"
            "        return 0;\n"
            "    }\n"
            "    u64 i = 0;\n"
            "    while (i < n)\n"
            "        invariant(i <= n)\n"
            "        decreases(n - i)\n"
            "    {\n"
            "        if (i == 0) {\n"
            "            i = 1000;\n"
            "            break;\n"
            "        }\n"
            "        i += 1;\n"
            "    }\n"
            "    return n - i;\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_b6b = run(compiler, "prove", b6_brk)
        assert r_b6b.returncode != 0 and "FAILED" in r_b6b.stdout, r_b6b.stdout

        # [B7] Call with `ref` argument must havoc caller variable
        b7_ref = tmp / "w2_b7_ref.dk"
        b7_ref.write_text(
            "namespace Test.W2B7;\n\n"
            "void SetBig(ref u64 x) {\n"
            "    x = 1000;\n"
            "}\n\n"
            "u64 BadRef(u64 a) {\n"
            "    if (a < 10) {\n"
            "        return 0;\n"
            "    }\n"
            "    u64 b = 0;\n"
            "    SetBig(ref b);\n"
            "    return a - b;\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_b7 = run(compiler, "prove", b7_ref)
        assert r_b7.returncode != 0 and "FAILED" in r_b7.stdout, r_b7.stdout

        # [B10] [MaxUlp] must join both branches of IfStmt
        b10_ulp = tmp / "w2_b10_ulp.dk"
        b10_ulp.write_text(
            "namespace Test.W2B10;\n\n"
            "[MaxUlp(0)]\n"
            "f64 BadUlp(f64 x, bool flag)\n"
            "    requires(x >= 1.0 && x <= 2.0)\n"
            "{\n"
            "    f64 y = x;\n"
            "    if (flag) {\n"
            "        y = (x + 10000000000000000.0) - 10000000000000000.0;\n"
            "    } else {\n"
            "        y = x;\n"
            "    }\n"
            "    return y;\n"
            "}\n\n"
            "f64 DriveUlp() {\n"
            "    return BadUlp(1.5, true);\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_b10 = run(compiler, "prove", b10_ulp)
        assert r_b10.returncode != 0 and "FAILED" in r_b10.stdout, r_b10.stdout

        # [B11/B12/B13] F1 equivalence: TryGetAt index, ref helper, ClampTo, >2^63 u64 lit
        b13_eq = tmp / "w2_b13_eq.dk"
        b13_eq.write_text(
            "[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]\n"
            "namespace Test.W2B13;\n\n"
            "u8 RefClamp(u32 x) {\n"
            "    return x.ClampTo<u8>();\n"
            "}\n\n"
            "u8 BadMask(u32 x) {\n"
            "    return (x & 255).ProvenTo<u8>();\n"
            "}\n\n"
            'claim "ClampTo must not equal bitmask truncation" {\n'
            "    verify equivalence(RefClamp, BadMask);\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_b13 = run(compiler, "prove", b13_eq)
        assert r_b13.returncode != 0 and "FAILED" in r_b13.stdout, r_b13.stdout

        # [B14] .bck verify block must execute assignments and reject trapping lets / unsupported stmts
        b14_assign = tmp / "w2_b14_assign.bck"
        b14_assign.write_text(
            "module test.w2_b14_assign\n\n"
            'verify "assign must update var" {\n'
            "    let mut a: u32 := 10\n"
            "    a <- 99\n"
            "    check a == 10\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_b14a = run(compiler, "prove", b14_assign)
        assert r_b14a.returncode != 0 and "FAILED" in r_b14a.stdout, r_b14a.stdout

        b14_trap = tmp / "w2_b14_trap.bck"
        b14_trap.write_text(
            "module test.w2_b14_trap\n\n"
            'verify "trapping let must fail" {\n'
            "    let x: u32 := 1 / 0\n"
            "    check 1 == 1\n"
            "}\n",
            encoding="utf-8",
            newline="\n",
        )
        r_b14t = run(compiler, "prove", b14_trap)
        assert r_b14t.returncode != 0 and "FAILED" in r_b14t.stdout, r_b14t.stdout

        # [H2] prove CLI must reject invalid/unknown flags (never treat as output path)
        bogus_out = tmp / "--mode=bogus"
        r_h2 = run(compiler, "prove", CORPUS / "prove_pass" / "policy.dk", "--mode=bogus")
        assert r_h2.returncode != 0 and not bogus_out.exists(), (r_h2.returncode, r_h2.stdout)
        r_h2b = run(compiler, "prove", CORPUS / "prove_pass" / "policy.dk", "--unknown-flag")
        assert r_h2b.returncode != 0, (r_h2b.returncode, r_h2b.stdout)
        r_h2c = run(compiler, "prove", CORPUS / "prove_pass" / "policy.dk", "--mode")
        assert r_h2c.returncode != 0, (r_h2c.returncode, r_h2c.stdout)

        print("[PASS] Wave 2 adversarial soundness regressions (B4-B7, B10, B13, B14, H2)")

    print("[ALL PASS] Phase 4 PR D (P4.4) Stage 1 Native SMT Prover Parity Suite!")
    return 0


if __name__ == "__main__":
    sys.exit(main())
