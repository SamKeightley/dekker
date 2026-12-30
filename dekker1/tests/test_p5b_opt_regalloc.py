#!/usr/bin/env python3
"""End-to-end Stage 1 P5.2 (LIR Optimizer + Roofline) & P5.3 (Linear-Scan RegAlloc) test suite."""

import json
import os
import subprocess
import sys
import tempfile

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
DEKKER1_TOML = os.path.join(REPO, "dekker1", "dekker.toml")


def find_bin():
    if len(sys.argv) > 1 and os.path.isfile(sys.argv[1]):
        return sys.argv[1]
    candidates = [
        os.path.join(REPO, "build", "p5b_fixpoint", "dekker2_clang.exe"),
        os.path.join(REPO, "build", "p5b_fixpoint", "dekker2_msvc.exe"),
        r"D:\-dev\dekker\build\p5b_fixpoint\dekker2_clang.exe",
    ]
    for c in candidates:
        if os.path.isfile(c):
            return c
    raise RuntimeError("Pass path to dekker2 binary as argv[1]")


def run_cli(exe, args, expect_ok=True):
    p = subprocess.run([exe, *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if expect_ok and p.returncode != 0:
        raise AssertionError(f"Command failed ({p.returncode}): {args}\nSTDOUT:\n{p.stdout}\nSTDERR:\n{p.stderr}")
    if not expect_ok and p.returncode == 0:
        raise AssertionError(f"Expected failure, got 0 for {args}\nSTDOUT:\n{p.stdout}")
    return p.stdout, p.stderr, p.returncode


def parse_json_out(out):
    line = out.strip().splitlines()[-1]
    return json.loads(line)


SAMPLE_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace TestOpt;

u32 HelperA(u32 a, u32 b) {
    u32 c1 = 10 + 20;
    u32 id0 = a + 0;
    u32 z = a ^ a;
    u32 sup = (a & b) + (a ^ b);
    u32 cse1 = a + b;
    u32 cse2 = a + b;
    return c1 + id0 + z + sup + cse1 + cse2;
}

u32 HelperB(u32 a, u32 b) {
    u32 c1 = 10 + 20;
    u32 id0 = a + 0;
    u32 z = a ^ a;
    u32 sup = (a & b) + (a ^ b);
    u32 cse1 = a + b;
    u32 cse2 = a + b;
    return c1 + id0 + z + sup + cse1 + cse2;
}

[LowPower]
u32 QuietFn(u32 x) {
    return x + 1;
}

u32 SubAB(u32 a, u32 b) {
    return a - b;
}

u32 SubBA(u32 a, u32 b) {
    return b - a;
}

u32 RetOne() {
    return 1;
}

u32 RetTwo() {
    return 2;
}

u32 LoopCallTest(u32 n, f64 scale, u32 base) {
    u32 acc = base;
    u32 i = 0;
    while (i < n) {
        u32 t = RetOne();
        acc = acc + t;
        i = i + 1;
    }
    if (scale > 0.0) {
        return acc;
    }
    return acc + 1;
}

pub i32 Main() {
    u32 r = HelperA(7, 11) + HelperB(7, 11) + QuietFn(3) + SubAB(9, 4) + SubBA(4, 9) + RetTwo() + LoopCallTest(3, 1.5, 2);
    if (r > 0) {
        return 0;
    }
    return 1;
}
"""


def main():
    exe = find_bin()
    print(f"Testing Stage 1 P5.2/P5.3 using: {exe}")

    with tempfile.TemporaryDirectory() as td:
        dk_path = os.path.join(td, "sample_opt.dk")
        with open(dk_path, "w", encoding="utf-8", newline="\n") as f:
            f.write(SAMPLE_DK)

        # 1. --opt=speed (const-fold, strength-reduce, superopt, CSE, post-opt LirVerifyModule)
        out1, _, _ = run_cli(exe, ["inspect", "--opt=speed", "--prove-elide", "--json", dk_path])
        d1 = parse_json_out(out1)
        assert d1["opt"]["ok"] is True
        assert d1["opt"]["mode"] == "speed"
        assert d1["opt"]["const_folded"] >= 2, f"Expected const_folded >= 2: {d1}"
        assert d1["opt"]["strength_reduced"] >= 2, f"Expected strength_reduced >= 2: {d1}"
        assert d1["opt"]["superopt"] >= 1, f"Expected superopt >= 1: {d1}"
        assert d1["opt"]["cse_elims"] >= 1, f"Expected cse_elims >= 1: {d1}"
        print("[PASS] 1. --opt=speed (const-fold, strength-reduce, U4 superopt, CSE, post-opt LirVerify)")

        # 2. --opt=size SHA-256 ICF folding (HelperA==HelperB folds, SubAB!=SubBA & RetOne!=RetTwo MUST NOT fold)
        out2, _, _ = run_cli(exe, ["inspect", "--opt=size", "--json", dk_path])
        d2 = parse_json_out(out2)
        assert d2["opt"]["ok"] is True
        assert d2["opt"]["mode"] == "size"
        assert d2["opt"]["icf_folded"] == 1, f"Expected exact ICF folded == 1 (only HelperA/HelperB): {d2}"
        print("[PASS] 2. --opt=size SHA-256 ICF folding (exact=1; no false collisions)")

        # 3. --opt=lowpower mode & determinism
        out3a, _, _ = run_cli(exe, ["inspect", "--opt=lowpower", "--json", dk_path])
        out3b, _, _ = run_cli(exe, ["inspect", "--opt=lowpower", "--json", dk_path])
        assert out3a == out3b, "Non-deterministic --opt=lowpower output"
        d3 = parse_json_out(out3a)
        assert d3["opt"]["ok"] is True and d3["opt"]["mode"] == "lowpower"
        print("[PASS] 3. --opt=lowpower deterministic mode")

        # 4. --pgo=<file> valid (line + JSON) & fail-closed malformed rejection
        pgo_good = os.path.join(td, "good.pgo")
        with open(pgo_good, "w", encoding="utf-8", newline="\n") as f:
            f.write("fn=HelperA block=0 count=10000\nfn=Main block=0 count=1\n")
        out4, _, _ = run_cli(exe, ["inspect", "--opt=speed", f"--pgo={pgo_good}", "--json", dk_path])
        d4 = parse_json_out(out4)
        assert d4["opt"]["pgo_entries"] == 2, f"Expected 2 PGO entries: {d4}"
        pgo_bad = os.path.join(td, "bad.pgo")
        with open(pgo_bad, "w", encoding="utf-8", newline="\n") as f:
            f.write("{not valid json")
        run_cli(exe, ["inspect", "--opt=speed", f"--pgo={pgo_bad}", dk_path], expect_ok=False)
        print("[PASS] 4. --pgo valid loading & fail-closed malformed rejection")

        # 5. --regalloc across Win64 / SysV / AAPCS64 + C-lib vs RegCall
        for abi in ("win64", "sysv", "aapcs64"):
            out5, _, _ = run_cli(exe, ["inspect", "--opt=speed", "--regalloc", f"--target={abi}", "--json", dk_path])
            d5 = parse_json_out(out5)
            ra = d5["regalloc"]
            assert ra["ok"] is True and ra["verify_errors"] == 0, f"RegAlloc failed for {abi}: {ra}"
            assert ra["target"] == abi
            assert ra["fns"] == 9
            assert ra["regcall_fns"] >= 8, f"Expected internal RegCall fns >= 8 on {abi}: {ra}"
            assert ra["c_abi_fns"] >= 1, f"Expected Main pinned to C ABI on {abi}: {ra}"
        out_lib, _, _ = run_cli(exe, ["inspect", "--regalloc", "--target=win64", "--emit=c-lib", "--json", dk_path])
        d_lib = parse_json_out(out_lib)
        assert d_lib["regalloc"]["regcall_fns"] == 0, f"Library mode must pin all fns to C ABI: {d_lib}"
        print("[PASS] 5. --regalloc across Win64/SysV/AAPCS64 + U2 RegCall vs C-lib pinning")

        # 6. inspect perf roofline text + deterministic JSON
        out6a, _, _ = run_cli(exe, ["inspect", "perf", "--json", dk_path])
        out6b, _, _ = run_cli(exe, ["inspect", "perf", "--json", dk_path])
        assert out6a == out6b, "Non-deterministic inspect perf JSON"
        d6 = parse_json_out(out6a)
        assert d6["perf"]["ok"] is True and d6["perf"]["fns"] == 9
        assert d6["perf"]["lowpower_fns"] >= 1
        out6t, _, _ = run_cli(exe, ["inspect", "perf", dk_path])
        assert "Roofline Performance Estimate" in out6t
        print("[PASS] 6. inspect perf roofline text + deterministic JSON")

    # 7. Self-optimize + self-regalloc + roofline on all 45 modules of dekker1 itself!
    out7, _, _ = run_cli(
        exe,
        ["inspect", "perf", "--opt=speed", "--target=win64", "--json", DEKKER1_TOML],
    )
    d7 = parse_json_out(out7)
    assert d7["opt"]["ok"] is True
    assert d7["regalloc"]["ok"] is True and d7["regalloc"]["verify_errors"] == 0
    assert d7["perf"]["ok"] is True
    print(
        f"[PASS] 7. 45-module dekker1 self-opt+regalloc+perf: "
        f"fns={d7['regalloc']['fns']} vregs={d7['regalloc']['vregs']} "
        f"gpr={d7['regalloc']['gpr']} spills={d7['regalloc']['spills']} "
        f"regcall={d7['regalloc']['regcall_fns']} max_frame={d7['regalloc']['max_frame_bytes']}B "
        f"const_folded={d7['opt']['const_folded']} cse={d7['opt']['cse_elims']}"
    )
    print("ALL 7 P5.2/P5.3 SUITES PASSED!")


if __name__ == "__main__":
    main()
