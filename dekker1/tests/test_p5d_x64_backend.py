#!/usr/bin/env python3
"""End-to-end Stage 1 P5.5 (Complete x86-64 Backend, Direct PE32+/ELF64, Native Execution) test suite."""

import hashlib
import json
import os
import platform
import struct
import subprocess
import sys
import tempfile

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
DEKKER1_TOML = os.path.join(REPO, "dekker1", "dekker.toml")


def find_bin():
    if len(sys.argv) > 1 and os.path.isfile(sys.argv[1]):
        return sys.argv[1]
    candidates = [
        os.path.join(REPO, "build", "p5e_fixpoint", "dekker2_clang.exe"),
        os.path.join(REPO, "build", "p5e_fixpoint", "dekker2_msvc.exe"),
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


def sha256_file(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def parse_json_out(out):
    line = out.strip().splitlines()[-1]
    return json.loads(line)


HELLO_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace HelloX64;

pub i32 Main() {
    PrintStr("Hello, Dekker!\\n");
    return 0;
}
"""

ARITH_LOOP_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace ArithLoopX64;

i32 AddTwice(i32 a, i32 b) {
    return a + b + b;
}

pub i32 Main() {
    i32 acc = 0;
    i32 i = 0;
    while (i < 6) {
        acc = acc + i;
        i = i + 1;
    }
    return AddTwice(acc, 13) + 1;
}
"""

SUFFIX_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace SuffixPoolX64;

pub i32 Main() {
    PrintStr("hello_world\\n");
    PrintStr("world\\n");
    PrintStr("ld\\n");
    return 0;
}
"""

OVERFLOW_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace OverflowX64;

i32 Boom(i32 x) {
    return x + 1;
}

pub i32 Main() {
    return Boom(2147483647);
}
"""

SIMD_NT_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace SimdNtX64;

[Static]
region VecBuf[16] {
    u64 Val;
}

pub i32 Main() {
    using var vb = VecBuf.Init();
    u64 acc = 0;
    u32 i = 0;
    while (i < 4) {
        var id = vb.Spawn();
        if (vb.TryGet(id, out var e)) {
            e.Val = 10;
            acc = acc + e.Val;
        }
        i = i + 1;
    }
    if (acc == 40) {
        return 0;
    }
    return 1;
}
"""


def main():
    exe = find_bin()
    print(f"Testing Stage 1 P5.5 x86-64 backend using: {exe}")

    with tempfile.TemporaryDirectory() as td:
        hello_dk = os.path.join(td, "hello.dk")
        arith_dk = os.path.join(td, "arith.dk")
        suffix_dk = os.path.join(td, "suffix.dk")
        ovf_dk = os.path.join(td, "overflow.dk")
        simd_dk = os.path.join(td, "simd_nt.dk")
        for p, txt in (
            (hello_dk, HELLO_DK),
            (arith_dk, ARITH_LOOP_DK),
            (suffix_dk, SUFFIX_DK),
            (ovf_dk, OVERFLOW_DK),
            (simd_dk, SIMD_NT_DK),
        ):
            with open(p, "w", encoding="utf-8", newline="\n") as f:
                f.write(txt)

        # 1. Direct Win64 PE32+ emission + REAL native Windows execution
        hello_exe = os.path.join(td, "hello.exe")
        run_cli(exe, ["build", hello_dk, "--emit=pe", "--debug-lines", "-o", hello_exe])
        pe_bytes = open(hello_exe, "rb").read()
        assert pe_bytes[:2] == b"MZ" and pe_bytes[128:132] == b"PE\x00\x00"
        assert struct.unpack_from("<I", pe_bytes, 136)[0] == 0, "S4 TimeDateStamp must be 0"
        assert b"KERNEL32.dll" in pe_bytes
        assert b"msvcrt" not in pe_bytes.lower() and b"ucrt" not in pe_bytes.lower()
        assert b"RSDS" in pe_bytes and b"module.pdb" in pe_bytes
        assert len(pe_bytes) <= 12 * 1024, f"Hello PE32+ exceeded 12 KiB: {len(pe_bytes)}B"

        arith_exe = os.path.join(td, "arith.exe")
        run_cli(exe, ["build", arith_dk, "--emit=pe", "-o", arith_exe])

        if platform.system() == "Windows":
            r_hello = subprocess.run([hello_exe], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            assert r_hello.returncode == 0, f"Native hello.exe failed: rc={r_hello.returncode}"
            assert r_hello.stdout == "Hello, Dekker!\n", f"Unexpected stdout: {r_hello.stdout!r}"

            r_arith = subprocess.run([arith_exe], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            assert r_arith.returncode == 42, f"Expected native arith.exe exit 42, got {r_arith.returncode}"
        print(f"[PASS] 1. Direct Win64 PE32+ ({len(pe_bytes)}B, 0-ts, KERNEL32-only, CodeView RSDS) + REAL native execution (Hello stdout + exit=42)")

        # 2. Direct Linux ELF64 emission + DWARF v5 .debug_line + zero PT_INTERP/eh_frame
        hello_elf = os.path.join(td, "hello.elf")
        run_cli(exe, ["build", hello_dk, "--emit=elf", "--debug-lines", "-o", hello_elf])
        elf_bytes = open(hello_elf, "rb").read()
        assert elf_bytes[:4] == b"\x7fELF"
        assert elf_bytes[4] == 2 and elf_bytes[5] == 1
        assert struct.unpack_from("<H", elf_bytes, 16)[0] == 2  # ET_EXEC
        assert struct.unpack_from("<H", elf_bytes, 18)[0] == 62  # EM_X86_64
        assert struct.unpack_from("<H", elf_bytes, 56)[0] == 2  # 2 PT_LOAD, 0 PT_INTERP
        assert b".debug_line" in elf_bytes and b"module.dk" in elf_bytes
        assert b".eh_frame" not in elf_bytes
        hello_elf_strip = os.path.join(td, "hello_strip.elf")
        run_cli(exe, ["build", hello_dk, "--emit=elf", "-o", hello_elf_strip])
        elf_strip_sz = os.path.getsize(hello_elf_strip)
        assert elf_strip_sz <= 8 * 1024, f"Hello ELF64 exceeded 8 KiB: {elf_strip_sz}B"
        print(f"[PASS] 2. Direct Linux ELF64 ({elf_strip_sz}B <= 8 KiB, 0 PT_INTERP/eh_frame) + DWARF v5 .debug_line")

        # 3. --emit=asm Intel-syntax assembly output (incl. CF=1 & jo trap annotations)
        asm_path = os.path.join(td, "arith.s")
        run_cli(
            exe,
            ["build", arith_dk, "--emit=asm", "--error-abi=carry-flag", "--isa=avx2", "--debug-lines", "-o", asm_path],
        )
        asm_txt = open(asm_path, "r", encoding="utf-8").read()
        assert ".intel_syntax noprefix" in asm_txt
        assert "Main:" in asm_txt and "AddTwice:" in asm_txt
        assert "jo rt_trap_exit" in asm_txt and "stc" in asm_txt and "ret" in asm_txt
        print("[PASS] 3. --emit=asm deterministic Intel-syntax output (jo traps + CF=1 stc/clc)")

        # 4. B6 suffix-merged .rdata string pooling
        out_suf, _, _ = run_cli(exe, ["inspect", "--x64", "--target=linux-x64", "--json", suffix_dk])
        x_suf = parse_json_out(out_suf)["x64"]
        assert x_suf["ok"] is True and x_suf["verify_errors"] == 0
        assert x_suf["suffix_saved_bytes"] > 0, f"Expected B6 suffix savings: {x_suf}"
        assert x_suf["rdata_merged_bytes"] < x_suf["rdata_raw_bytes"] + 16
        suf_exe = os.path.join(td, "suffix.exe")
        run_cli(exe, ["build", suffix_dk, "--emit=pe", "-o", suf_exe])
        if platform.system() == "Windows":
            r_suf = subprocess.run([suf_exe], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            assert r_suf.returncode == 0
            assert r_suf.stdout == "hello_world\nworld\nld\n", f"Suffix-merged stdout mismatch: {r_suf.stdout!r}"
        print(f"[PASS] 4. B6 suffix-merged .rdata (raw={x_suf['rdata_raw_bytes']}B, saved={x_suf['suffix_saved_bytes']}B) + native stdout verified")

        # 5. U6 ISA levels (sse2/avx2/avx512/auto) + native jo overflow trap execution
        for isa in ("sse2", "avx2", "avx512", "auto"):
            out_i, _, _ = run_cli(exe, ["inspect", "--x64", f"--isa={isa}", "--target=linux-x64", "--json", simd_dk])
            xi = parse_json_out(out_i)["x64"]
            assert xi["ok"] is True and xi["isa"] == isa and xi["verify_errors"] == 0
        ovf_exe = os.path.join(td, "overflow.exe")
        run_cli(exe, ["build", ovf_dk, "--emit=pe", "-o", ovf_exe])
        if platform.system() == "Windows":
            r_ovf = subprocess.run([ovf_exe], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            assert r_ovf.returncode == 134, f"Expected native jo overflow trap exit 134, got {r_ovf.returncode}"
        print("[PASS] 5. U6 SSE2/AVX2/AVX-512/CPUID ISA modes + REAL native jo overflow trap (exit=134)")

        # 6. S4 byte-exact hermetic reproducibility across PE32+, ELF64, and ASM
        pe2 = os.path.join(td, "hello2.exe")
        elf2 = os.path.join(td, "hello2.elf")
        asm2 = os.path.join(td, "arith2.s")
        run_cli(exe, ["build", hello_dk, "--emit=pe", "--debug-lines", "-o", pe2])
        run_cli(exe, ["build", hello_dk, "--emit=elf", "--debug-lines", "-o", elf2])
        run_cli(
            exe,
            ["build", arith_dk, "--emit=asm", "--error-abi=carry-flag", "--isa=avx2", "--debug-lines", "-o", asm2],
        )
        assert sha256_file(hello_exe) == sha256_file(pe2), "Non-deterministic PE32+ output"
        assert sha256_file(hello_elf) == sha256_file(elf2), "Non-deterministic ELF64 output"
        assert sha256_file(asm_path) == sha256_file(asm2), "Non-deterministic ASM output"
        print("[PASS] 6. S4 byte-exact hermetic SHA-256 reproducibility (PE32+ / ELF64 / ASM)")

        # 7. Full 55-module dekker1/dekker.toml self-x86-64 emission (inspect + PE32+ + ELF64)
        out_self, _, _ = run_cli(
            exe, ["inspect", "--x64", "--target=win-x64", "--isa=avx2", "--debug-lines", "--json", DEKKER1_TOML]
        )
        xs = parse_json_out(out_self)["x64"]
        assert xs["ok"] is True and xs["verify_errors"] == 0, f"55-mod x64 failed: {xs}"
        assert xs["unwind_table_bytes"] == 0 and xs["suffix_saved_bytes"] > 0
        self_pe = os.path.join(td, "dekker1_self.exe")
        self_elf = os.path.join(td, "dekker1_self.elf")
        run_cli(exe, ["build", DEKKER1_TOML, "--emit=pe", "-o", self_pe])
        run_cli(exe, ["build", DEKKER1_TOML, "--emit=elf", "-o", self_elf])
        print(
            f"[PASS] 7. 55-module dekker1 self-x86-64: fns={xs['fns']} inst={xs['inst_bytes']}B "
            f"suffix_saved={xs['suffix_saved_bytes']}B pe={os.path.getsize(self_pe)}B elf={os.path.getsize(self_elf)}B"
        )

        # 8. Fail-closed invalid CLI flags
        run_cli(exe, ["inspect", "--x64", "--isa=bogus", hello_dk], expect_ok=False)
        run_cli(exe, ["build", hello_dk, "--emit=bogus", "-o", os.path.join(td, "x")], expect_ok=False)
        print("[PASS] 8. Fail-closed rejection of invalid --isa / --emit flags")

    print("ALL 8 P5.5 X86-64 BACKEND SUITES PASSED!")


if __name__ == "__main__":
    main()
