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
