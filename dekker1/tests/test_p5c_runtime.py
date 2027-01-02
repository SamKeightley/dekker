#!/usr/bin/env python3
"""End-to-end Stage 1 P5.4 (Zero-C Native Runtime & CF=1 Error-ABI) test suite."""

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
        os.path.join(REPO, "build", "p5d_fixpoint", "dekker2_clang.exe"),
        os.path.join(REPO, "build", "p5d_fixpoint", "dekker2_msvc.exe"),
    ]
    for c in candidates:
        if os.path.isfile(c):
            return c
    raise RuntimeError("Pass path to dekker2 binary as argv[1]")


def run_cli(exe, args, expect_ok=True):
    p = subprocess.run([exe, *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if expect_ok and p.returncode != 0:
        raise AssertionError(
            f"Command failed ({p.returncode}): {args}\nSTDOUT:\n{p.stdout}\nSTDERR:\n{p.stderr}"
        )
    if not expect_ok and p.returncode == 0:
        raise AssertionError(f"Expected failure, got 0 for {args}\nSTDOUT:\n{p.stdout}")
    return p.stdout, p.stderr, p.returncode


def parse_json_out(out):
    line = out.strip().splitlines()[-1]
    return json.loads(line)


HELLO_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace HelloRt;

pub i32 Main() {
    PrintStr("Hello, Dekker!\\n");
    return 0;
}
"""

FALLIBLE_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace FallibleRt;

enum MathErr {
    Overflow,
    DivZero,
}

u32 ! MathErr CheckedAdd(u32 a, u32 b) {
    if (a > 1000) {
        return err MathErr.Overflow;
    }
    return ok a + b;
}

u32 ! MathErr SafeDiv(u32 a, u32 b) {
    if (b == 0) {
        return err MathErr.DivZero;
    }
    return ok a / b;
}

pub i32 Main() {
    var v = switch (CheckedAdd(10, 20)) {
        case ok var x: x;
        case err var e: 0;
    };
    var q = switch (SafeDiv(v, 5)) {
        case ok var y: y;
        case err var e: 0;
    };
    if (q > 0) {
        return 0;
    }
    return 1;
}
"""

FALLIBLE_BCK = """@profile(systems)
module fallible.bck exports [main]

variant MathErr {
    TooLarge
}

fn checked_inc(x : u32) -> u32 ! MathErr {
    must x <= 1000 else fail TooLarge
    return x + 1
}

fn main() -> u32 ! MathErr {
    let v := checked_inc(41)?
    return v
}
"""

PROVEN_SAFE_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace ProvenSafeRt;

u32 BoundedAdd(u32 x)
    requires (x <= 100)
{
    return x + 1;
}

pub i32 Main() {
    u32 v = BoundedAdd(10);
    if (v == 11) {
        return 0;
    }
    return 1;
}
"""


def main():
    exe = find_bin()
    print(f"Testing Stage 1 P5.4 zero-C runtime using: {exe}")

    with tempfile.TemporaryDirectory() as td:
        hello_path = os.path.join(td, "hello.dk")
        fall_dk = os.path.join(td, "fallible.dk")
        fall_bck = os.path.join(td, "fallible.bck")
        safe_dk = os.path.join(td, "proven_safe.dk")
        for p, txt in (
            (hello_path, HELLO_DK),
            (fall_dk, FALLIBLE_DK),
            (fall_bck, FALLIBLE_BCK),
            (safe_dk, PROVEN_SAFE_DK),
        ):
            with open(p, "w", encoding="utf-8", newline="\n") as f:
                f.write(txt)

        # 1. Hello World B1/B5 demand pruning across all 4 native targets
        for tgt, exp_iat in (("linux-x64", 0), ("win-x64", 3), ("linux-arm64", 0), ("macos-arm64", 0)):
            out, _, _ = run_cli(exe, ["inspect", "--runtime", f"--target={tgt}", "--json", hello_path])
            rt = parse_json_out(out)["runtime"]
            assert rt["ok"] is True and rt["verify_errors"] == 0, f"{tgt}: {rt}"
            assert rt["target"] == tgt
            assert rt["iat_count"] == exp_iat, f"{tgt} IAT mismatch: {rt}"
            assert rt["live_rt_syms"] == 3, f"{tgt} live_rt_syms != 3: {rt}"
            assert rt["stripped_rt_syms"] == 29, f"{tgt} stripped_rt_syms != 29: {rt}"
            assert rt["unwind_table_bytes"] == 0
            assert rt["trap_sites"] == 0 and rt["breadcrumb_code_bytes"] == 0
        print("[PASS] 1. Hello World B1/B5 pruning (0 Linux/ARM64 IAT, 3 Win64 IAT, 3 live syms)")

        # 2. T ! E --error-abi=struct vs carry-flag on Classic .dk, Clean .bck, and --emit=c-lib
        for label, fpath in (("Classic .dk", fall_dk), ("Clean .bck", fall_bck)):
            out_s, _, _ = run_cli(
                exe, ["inspect", "--runtime", "--error-abi=struct", "--target=linux-x64", "--json", fpath]
            )
            rt_s = parse_json_out(out_s)["runtime"]
            assert rt_s["ok"] is True and rt_s["error_abi"] == "struct"
            assert rt_s["fallible_fns"] >= 1 and rt_s["carry_flag_fns"] == 0 and rt_s["struct_err_fns"] >= 1

            out_c, _, _ = run_cli(
                exe, ["inspect", "--runtime", "--error-abi=carry-flag", "--target=linux-x64", "--json", fpath]
            )
            rt_c = parse_json_out(out_c)["runtime"]
            assert rt_c["ok"] is True and rt_c["error_abi"] == "carry-flag"
            assert rt_c["fallible_fns"] >= 1 and rt_c["carry_flag_fns"] >= 1, f"{label} CF=1: {rt_c}"
            if label == "Classic .dk":
                assert rt_c["boundary_adapters"] >= 1, f"{label} expected C-ABI boundary adapter: {rt_c}"

            out_lib, _, _ = run_cli(
                exe,
                [
                    "inspect",
                    "--runtime",
                    "--error-abi=carry-flag",
                    "--emit=c-lib",
                    "--target=win-x64",
                    "--json",
                    fpath,
                ],
            )
            rt_lib = parse_json_out(out_lib)["runtime"]
            assert rt_lib["ok"] is True and rt_lib["carry_flag_fns"] == 0, f"{label} c-lib pin: {rt_lib}"
        print("[PASS] 2. T ! E --error-abi=struct|carry-flag on .dk & .bck + --emit=c-lib pinning")

        # 3. B7 trap stub byte budgets & U5 --prove-elide stub reduction
        for tgt, max_b in (("linux-x64", 5), ("win-x64", 5), ("linux-arm64", 8), ("macos-arm64", 8)):
            for smode in ("breadcrumb", "shared", "bare"):
                out, _, _ = run_cli(
                    exe,
                    ["inspect", "--runtime", f"--target={tgt}", f"--trap-stubs={smode}", "--json", fall_dk],
                )
                rt = parse_json_out(out)["runtime"]
                assert rt["ok"] is True and rt["trap_sites"] >= 1 and rt["trap_stubs"] >= 1
                assert 2 <= rt["max_trap_stub_bytes"] <= max_b, f"{tgt}/{smode}: {rt}"
        out_sz, _, _ = run_cli(
            exe, ["inspect", "--runtime", "--opt=size", "--target=linux-x64", "--json", fall_dk]
        )
        rt_sz = parse_json_out(out_sz)["runtime"]
        assert rt_sz["ok"] is True and rt_sz["max_trap_stub_bytes"] <= 4, f"--opt=size stub: {rt_sz}"
        out_np, _, _ = run_cli(exe, ["inspect", "--runtime", "--target=linux-x64", "--json", safe_dk])
        out_pe, _, _ = run_cli(
            exe, ["inspect", "--runtime", "--opt=speed", "--prove-elide", "--target=linux-x64", "--json", safe_dk]
        )
        rt_np = parse_json_out(out_np)["runtime"]
        rt_pe = parse_json_out(out_pe)["runtime"]
        assert rt_pe["ok"] is True and rt_pe["trap_sites"] <= rt_np["trap_sites"]
        print("[PASS] 3. B7 trap stub budgets (2-5B x64 / 4-8B ARM64) & U5 --prove-elide")

        # 4. S5 crash breadcrumb (<1 KiB handler, 64B record, 64 KiB guard gap, 0B unwind)
        out_bc, _, _ = run_cli(exe, ["inspect", "--runtime", "--target=linux-x64", "--json", fall_dk])
        rt_bc = parse_json_out(out_bc)["runtime"]
        assert 0 < rt_bc["breadcrumb_code_bytes"] < 1024, f"S5 budget: {rt_bc}"
        assert rt_bc["breadcrumb_record_bytes"] == 64
        assert rt_bc["guard_gap_bytes"] == 65536
        assert rt_bc["unwind_table_bytes"] == 0
        print("[PASS] 4. S5 <1 KiB crash breadcrumb, 64B record, 64 KiB guard gap, 0B unwind")

        # 5. Byte-identical determinism across all 4 targets + --single-thread-deterministic
        for tgt in ("linux-x64", "win-x64", "linux-arm64", "macos-arm64"):
            args = [
                "inspect",
                "--runtime",
                f"--target={tgt}",
                "--error-abi=carry-flag",
                "--single-thread-deterministic",
                "--json",
                fall_dk,
            ]
            o1, _, _ = run_cli(exe, args)
            o2, _, _ = run_cli(exe, args)
            assert o1 == o2, f"Non-deterministic runtime JSON on {tgt}"
        print("[PASS] 5. Byte-identical runtime determinism across all 4 targets")

    # 6. Full 50-module dekker1 self-runtime-plan across all 4 targets
    for tgt in ("win-x64", "linux-x64", "linux-arm64", "macos-arm64"):
        out6, _, _ = run_cli(
            exe,
            ["inspect", "--runtime", "--error-abi=carry-flag", f"--target={tgt}", "--json", DEKKER1_TOML],
        )
        rt6 = parse_json_out(out6)["runtime"]
        assert rt6["ok"] is True and rt6["verify_errors"] == 0, f"50-mod {tgt}: {rt6}"
        assert rt6["unwind_table_bytes"] == 0
        if tgt == "win-x64":
            print(
                f"[PASS] 6. 50-module dekker1 self-runtime ({tgt}): "
                f"live_syms={rt6['live_rt_syms']} iat={rt6['iat_count']} "
                f"trap_stubs={rt6['trap_stubs']} rt_bytes={rt6['rt_code_bytes']}B "
                f"bc_bytes={rt6['breadcrumb_code_bytes']}B"
            )

    # 7. Fail-closed malformed flags
    for bad in ("--error-abi=bogus", "--trap-stubs=bogus", "--target=bogus"):
        run_cli(exe, ["inspect", "--runtime", bad, DEKKER1_TOML], expect_ok=False)
    print("[PASS] 7. Fail-closed rejection of invalid --error-abi / --trap-stubs / --target")
    print("ALL 7 P5.4 RUNTIME SUITES PASSED!")


if __name__ == "__main__":
    main()
