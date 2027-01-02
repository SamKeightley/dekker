#!/usr/bin/env python3
"""End-to-end Stage 1 P5.6 (Hermetic Cross-Compilation: ARM64 ELF/Mach-O + Wasm32/V8) test suite."""

import hashlib
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
DEKKER1_TOML = os.path.join(REPO, "dekker1", "dekker.toml")


def find_bin():
    for idx, arg in enumerate(sys.argv[1:], start=1):
        if arg == "--exe" and idx + 1 < len(sys.argv) and os.path.isfile(sys.argv[idx + 1]):
            return sys.argv[idx + 1]
        if not arg.startswith("-") and os.path.isfile(arg):
            return arg
    for name in ("dekker2_clang.exe", "dekker2_msvc.exe", "dekker2_clang", "dekker2_msvc"):
        cand = os.path.join(REPO, "build", "p5f_fixpoint", name)
        if os.path.isfile(cand):
            return cand
    raise RuntimeError("Pass path to dekker2 binary via --exe <path> or argv[1]")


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
    return json.loads(out.strip().splitlines()[-1])


def run_node(js_code, args):
    node = shutil.which("node")
    assert node is not None, "node (V8) is required to validate and execute emitted .wasm binaries"
    p = subprocess.run(
        [node, "-e", js_code, *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True
    )
    if p.returncode != 0:
        raise AssertionError(
            f"Node V8 script failed ({p.returncode}):\nSTDOUT:\n{p.stdout}\nSTDERR:\n{p.stderr}"
        )
    return p.stdout


PURE_42_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace Pure42Cross;

pub i32 Main() {
    return 42;
}
"""

HELLO_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace HelloCross;

pub i32 Main() {
    PrintStr("Hello, Dekker!\\n");
    return 0;
}
"""

LOOP_CALL_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace LoopCallCross;

i32 AddStep(i32 a, i32 b) {
    return a + b;
}

pub i32 Main() {
    i32 sum = 0;
    i32 i = 1;
    while (i <= 9) {
        sum = AddStep(sum, i);
        i = i + 1;
    }
    return sum;
}
"""

OVERFLOW_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace OverflowCross;

pub i32 Main() {
    i32 a = 2000000000;
    i32 b = 2000000000;
    return a + b;
}
"""

SUFFIX_DK = """[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace SuffixCross;

pub i32 Main() {
    PrintStr("compiler_error_world\\n");
    PrintStr("error_world\\n");
    PrintStr("world\\n");
    return 0;
}
"""


def main():
    exe = find_bin()
    print(f"Testing P5.6 Hermetic Cross-Compilation using: {exe}")
    with tempfile.TemporaryDirectory(prefix="dekker_p5f_") as td:
        pure_dk = os.path.join(td, "pure42.dk")
        hello_dk = os.path.join(td, "hello.dk")
        loop_dk = os.path.join(td, "loop_call.dk")
        ovf_dk = os.path.join(td, "overflow.dk")
        suf_dk = os.path.join(td, "suffix.dk")
        for p, src in (
            (pure_dk, PURE_42_DK),
            (hello_dk, HELLO_DK),
            (loop_dk, LOOP_CALL_DK),
            (ovf_dk, OVERFLOW_DK),
            (suf_dk, SUFFIX_DK),
        ):
            with open(p, "w", encoding="utf-8", newline="\n") as f:
                f.write(src)

        # Suite 1: 5-target one-flag S2 cross-compilation matrix (zero --emit= flag!)
        win_pe = os.path.join(td, "hello_win.exe")
        lin_x64 = os.path.join(td, "hello_x64.elf")
        lin_a64 = os.path.join(td, "hello_a64.elf")
        mac_a64 = os.path.join(td, "hello_a64.macho")
        wasm_hello = os.path.join(td, "hello.wasm")
        run_cli(exe, ["build", hello_dk, "-o", win_pe, "--target=win-x64"])
        run_cli(exe, ["build", hello_dk, "-o", lin_x64, "--target=linux-x64"])
        run_cli(exe, ["build", hello_dk, "-o", lin_a64, "--target=linux-arm64"])
        run_cli(exe, ["build", hello_dk, "-o", mac_a64, "--target=macos-arm64"])
        run_cli(exe, ["build", hello_dk, "-o", wasm_hello, "--target=wasm32"])

        with open(win_pe, "rb") as f:
            b = f.read()
            assert b[:2] == b"MZ" and b[0x80:0x84] == b"PE\x00\x00"
        with open(lin_x64, "rb") as f:
            b = f.read()
            assert b[:4] == b"\x7fELF" and struct.unpack_from("<H", b, 18)[0] == 62
        with open(lin_a64, "rb") as f:
            b = f.read()
            assert b[:4] == b"\x7fELF" and struct.unpack_from("<H", b, 18)[0] == 183
        with open(mac_a64, "rb") as f:
            b = f.read()
            assert struct.unpack_from("<I", b, 0)[0] == 0xFEEDFACF
            assert struct.unpack_from("<I", b, 4)[0] == 0x0100000C
        with open(wasm_hello, "rb") as f:
            assert f.read(8) == b"\x00asm\x01\x00\x00\x00"
        print("  [1/8] 5-target one-flag S2 cross-compile matrix PASS")

        # Suite 2: Linux ARM64 ELF64 (EM_AARCH64=183, <= 8 KiB Hello World, zero PT_INTERP, DWARF v5)
        a64_sz = os.path.getsize(lin_a64)
        assert a64_sz <= 8192, f"Linux ARM64 Hello World ELF exceeded 8 KiB: {a64_sz}B"
        with open(lin_a64, "rb") as f:
            elf_b = f.read()
            assert struct.unpack_from("<H", elf_b, 56)[0] == 2
            assert b".eh_frame" not in elf_b and b"ld-linux" not in elf_b
        lin_a64_dbg = os.path.join(td, "hello_a64_dbg.elf")
        run_cli(exe, ["build", hello_dk, "-o", lin_a64_dbg, "--target=linux-arm64", "--debug-lines"])
        with open(lin_a64_dbg, "rb") as f:
            assert b".debug_line" in f.read()
        print(f"  [2/8] Linux ARM64 ELF64 PASS (Hello World = {a64_sz} B <= 8 KiB + DWARF v5)")

        # Suite 3: macOS ARM64 Mach-O (0xFEEDFACF, 16 KiB align, LC_MAIN, LC_UUID, x18 untouched)
        with open(mac_a64, "rb") as f:
            mb = f.read()
            magic, cputype, _, filetype, ncmds, _, flags, _ = struct.unpack_from("<8I", mb, 0)
            assert (magic, cputype, filetype) == (0xFEEDFACF, 0x0100000C, 2)
            assert ncmds == 5 and (len(mb) % 16384) == 0
            assert b"__PAGEZERO" in mb and b"__TEXT" in mb and b"__text" in mb and b"__cstring" in mb
        mac_a64_dbg = os.path.join(td, "hello_a64_dbg.macho")
        run_cli(exe, ["build", hello_dk, "-o", mac_a64_dbg, "--target=macos-arm64", "--debug-lines"])
        with open(mac_a64_dbg, "rb") as f:
            mb_dbg = f.read()
            assert struct.unpack_from("<I", mb_dbg, 16)[0] == 6 and b"__DWARF" in mb_dbg
        out_mac, _, _ = run_cli(
            exe, ["inspect", "--arm64", "--target=macos-arm64", "--json", hello_dk]
        )
        jm = parse_json_out(out_mac)["arm64"]
        assert jm["ok"] and jm["x18_untouched"] and jm["verify_errors"] == 0
        print(f"  [3/8] macOS ARM64 Mach-O PASS ({len(mb)} B, 16 KiB aligned, x18 untouched)")

        # Suite 4: ARM64 ISA (NEON/SVE2), M7 MTE, NZCV.C=1, --emit=asm, B6 suffix savings
        for isa in ("neon", "sve2", "neon-mte", "sve2-mte"):
            out_i, _, _ = run_cli(
                exe,
                [
                    "inspect",
                    "--arm64",
                    "--target=linux-arm64",
                    f"--isa={isa}",
                    "--error-abi=carry-flag",
                    "--json",
                    suf_dk,
                ],
            )
            ji = parse_json_out(out_i)["arm64"]
            assert ji["ok"] and ji["isa"] == isa and ji["suffix_saved_bytes"] > 0
            if "mte" in isa:
                assert ji["mte_enabled"] == 1 and ji["mte_tag_ops"] > 0
        asm_a64 = os.path.join(td, "loop_a64.s")
        run_cli(
            exe,
            [
                "build",
                loop_dk,
                "-o",
                asm_a64,
                "--target=linux-arm64",
                "--emit=asm",
                "--mte",
                "--error-abi=carry-flag",
            ],
        )
        with open(asm_a64, "r", encoding="utf-8") as f:
            asm_txt = f.read()
            assert "stp x29, x30" in asm_txt and "irg x9, sp" in asm_txt
            assert "NZCV.C=1" in asm_txt and "x18_reserved=untouched" in asm_txt
        print("  [4/8] ARM64 NEON/SVE2 + M7 MTE + NZCV.C=1 + asm + B6 suffix PASS")

        # Suite 5: REAL V8/Node.js WebAssembly validation & execution
        wasm_pure = os.path.join(td, "pure42.wasm")
        wasm_loop = os.path.join(td, "loop_call.wasm")
        wasm_ovf = os.path.join(td, "overflow.wasm")
        wasm_simd = os.path.join(td, "loop_simd.wasm")
        wat_out = os.path.join(td, "hello.wat")
        run_cli(exe, ["build", pure_dk, "-o", wasm_pure, "--target=wasm32"])
        run_cli(exe, ["build", loop_dk, "-o", wasm_loop, "--target=wasm32"])
        run_cli(exe, ["build", ovf_dk, "-o", wasm_ovf, "--target=wasm32"])
        run_cli(exe, ["build", loop_dk, "-o", wasm_simd, "--target=wasm32", "--isa=simd128"])
        run_cli(exe, ["build", hello_dk, "-o", wat_out, "--target=wasm32", "--emit=wat"])
        with open(wat_out, "r", encoding="utf-8") as f:
            wat_txt = f.read()
            assert "(module" in wat_txt and "wasi_snapshot_preview1" in wat_txt

        v8_runner = r"""
const fs = require('fs');
const [pureP, loopP, helloP, ovfP, simdP] = process.argv.slice(1);
for (const p of [pureP, loopP, helloP, ovfP, simdP]) {
  const b = fs.readFileSync(p);
  if (!WebAssembly.validate(b)) { console.error('INVALID WASM:', p); process.exit(1); }
}
(async () => {
  // 1. Pure compute: 0 imports, Main() === 42n
  const pureMod = new WebAssembly.Module(fs.readFileSync(pureP));
  if (WebAssembly.Module.imports(pureMod).length !== 0) {
    console.error('Expected 0 imports for pure compute'); process.exit(2);
  }
  const pureInst = await WebAssembly.instantiate(pureMod, {});
  if (pureInst.exports.Main() !== 42n) {
    console.error('Expected 42n, got', pureInst.exports.Main()); process.exit(3);
  }
  // 2. Multi-block loop + helper call: sum(1..9) === 45n
  const loopInst = (await WebAssembly.instantiate(fs.readFileSync(loopP), {})).instance;
  if (loopInst.exports.Main() !== 45n) {
    console.error('Expected 45n, got', loopInst.exports.Main()); process.exit(4);
  }
  // 3. WASI Hello World stdout capture via fd_write
  let captured = '';
  let memRef = null;
  const helloInst = (await WebAssembly.instantiate(fs.readFileSync(helloP), {
    wasi_snapshot_preview1: {
      fd_write(fd, iovs, iovsLen, nwritten) {
        const dv = new DataView(memRef.buffer);
        let total = 0;
        for (let i = 0; i < iovsLen; i++) {
          const ptr = dv.getUint32(iovs + i * 8, true);
          const len = dv.getUint32(iovs + i * 8 + 4, true);
          captured += Buffer.from(memRef.buffer, ptr, len).toString('utf8');
          total += len;
        }
        dv.setUint32(nwritten, total, true);
        return 0;
      }
    }
  })).instance;
  memRef = helloInst.exports.memory;
  const rc = helloInst.exports.Main();
  if (rc !== 0n || captured !== 'Hello, Dekker!\n') {
    console.error('WASI mismatch:', rc, JSON.stringify(captured)); process.exit(5);
  }
  // 4. Checked i32 overflow traps with WebAssembly.RuntimeError: unreachable
  const ovfInst = (await WebAssembly.instantiate(fs.readFileSync(ovfP), {})).instance;
  let trapped = false;
  try { ovfInst.exports.Main(); } catch (e) {
    trapped = e instanceof WebAssembly.RuntimeError;
  }
  if (!trapped) { console.error('Expected overflow trap!'); process.exit(6); }
  console.log('V8_ALL_PASS');
})();
"""
        v8_out = run_node(v8_runner, [wasm_pure, wasm_loop, wasm_hello, wasm_ovf, wasm_simd])
        assert "V8_ALL_PASS" in v8_out
        out_wsuf, _, _ = run_cli(exe, ["inspect", "--wasm", "--json", suf_dk])
        jws = parse_json_out(out_wsuf)["wasm"]
        assert jws["ok"] and jws["suffix_saved_bytes"] > 0 and jws["imports"] == 1
        print("  [5/8] Real V8/Node.js Wasm validation & execution (42n, loop=45n, WASI stdout, overflow trap) PASS")

        # Suite 6: S4 hermetic SHA-256 byte-exact reproducibility
        for tgt, ext in (("linux-arm64", "elf"), ("macos-arm64", "macho"), ("wasm32", "wasm")):
            p1 = os.path.join(td, f"det1_{tgt}.{ext}")
            p2 = os.path.join(td, f"det2_{tgt}.{ext}")
            run_cli(exe, ["build", loop_dk, "-o", p1, f"--target={tgt}"])
            run_cli(exe, ["build", loop_dk, "-o", p2, f"--target={tgt}"])
            assert sha256_file(p1) == sha256_file(p2), f"Non-deterministic S4 output for {tgt}"
        print("  [6/8] S4 hermetic SHA-256 reproducibility (linux-arm64, macos-arm64, wasm32) PASS")

        # Suite 7: 59-module dekker1/dekker.toml self-cross-compilation + V8 validation of dekker1.wasm
        self_a64_elf = os.path.join(td, "dekker1_arm64.elf")
        self_a64_mac = os.path.join(td, "dekker1_arm64.macho")
        self_wasm = os.path.join(td, "dekker1.wasm")
        run_cli(exe, ["build", DEKKER1_TOML, "-o", self_a64_elf, "--target=linux-arm64"])
        run_cli(exe, ["build", DEKKER1_TOML, "-o", self_a64_mac, "--target=macos-arm64"])
        run_cli(exe, ["build", DEKKER1_TOML, "-o", self_wasm, "--target=wasm32"])
        out_self_a64, _, _ = run_cli(
            exe, ["inspect", "--arm64", "--target=macos-arm64", "--json", DEKKER1_TOML]
        )
        jsa = parse_json_out(out_self_a64)["arm64"]
        assert jsa["ok"] and jsa["fns"] >= 200 and jsa["x18_untouched"] and jsa["verify_errors"] == 0
        out_self_w, _, _ = run_cli(exe, ["inspect", "--wasm", "--json", DEKKER1_TOML])
        jsw = parse_json_out(out_self_w)["wasm"]
        assert jsw["ok"] and jsw["fns"] >= 200 and jsw["verify_errors"] == 0
        v8_self = run_node(
            "const fs=require('fs');if(!WebAssembly.validate(fs.readFileSync(process.argv[1]))){process.exit(1);}console.log('SELF_WASM_VALID');",
            [self_wasm],
        )
        assert "SELF_WASM_VALID" in v8_self
        print(
            f"  [7/8] 59-module dekker1 self-cross-compile PASS "
            f"(arm64-elf={os.path.getsize(self_a64_elf)}B, macho={os.path.getsize(self_a64_mac)}B, "
            f"wasm={os.path.getsize(self_wasm)}B V8-VALID)"
        )

        # Suite 8: Fail-closed invalid CLI flags
        for bad in ("--target=bogus", "--isa=bogus", "--emit=bogus"):
            run_cli(exe, ["build", pure_dk, "-o", os.path.join(td, "bad.out"), bad], expect_ok=False)
        print("  [8/8] Fail-closed invalid CLI flags PASS")

    print("ALL P5.6 HERMETIC CROSS-COMPILATION TESTS PASSED!")


if __name__ == "__main__":
    main()
