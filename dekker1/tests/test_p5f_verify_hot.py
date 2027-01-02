#!/usr/bin/env python3
"""End-to-end Stage 1 P5.7 (WCET, CT-ISA, Translation Validation & Hot Reload) test suite."""

from concurrent.futures import ThreadPoolExecutor
import ctypes
import hashlib
import json
import os
import struct
import subprocess
import sys
import tempfile
import time

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
DEKKER1_TOML = os.path.join(REPO, "dekker1", "dekker.toml")


def find_bin():
    for idx, arg in enumerate(sys.argv[1:], start=1):
        if arg in ("--dekker1", "--exe") and idx + 1 < len(sys.argv):
            if os.path.isfile(sys.argv[idx + 1]):
                return sys.argv[idx + 1]
        if not arg.startswith("-") and os.path.isfile(arg):
            return arg
    for name in ("dekker2_clang.exe", "dekker2_msvc.exe", "dekker2_clang", "dekker2_msvc"):
        cand = os.path.join(REPO, "build", "p5g_fixpoint", name)
        if os.path.isfile(cand):
            return cand
    raise RuntimeError("Pass path to dekker2 binary via --dekker1 <path> or --exe <path>")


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
    for line in reversed(out.strip().splitlines()):
        s = line.strip()
        if s.startswith("{") and s.endswith("}"):
            return json.loads(s)
    raise AssertionError(f"No JSON object found in output:\n{out}")


def sha256_file(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def write_src(tmp, name, text):
    p = os.path.join(tmp, name)
    with open(p, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    return p


def parse_dkhot(path):
    with open(path, "rb") as f:
        data = f.read()
    assert len(data) >= 64, f"Bundle too short: {len(data)}"
    assert data[:8] == b"DKHOT01\x00", f"Bad DKHOT magic: {data[:8]!r}"
    ver, tgt, changed, code_bytes = struct.unpack_from("<IIII", data, 8)
    layout_digest = data[24:56]
    _res, tot_hdr = struct.unpack_from("<II", data, 56)
    assert ver == 1, f"Unexpected version: {ver}"
    assert tot_hdr == len(data), f"Header total {tot_hdr} != {len(data)}"
    assert 64 + changed * 24 + code_bytes == len(data), "Bundle size invariant failed"
    descs = []
    blob_off = 64 + changed * 24
    for i in range(changed):
        fn_id, old_off, old_len, patch_off, patch_len, flags = struct.unpack_from(
            "<IIIIII", data, 64 + i * 24
        )
        descs.append(
            {
                "fn_id": fn_id,
                "old_off": old_off,
                "old_len": old_len,
                "patch_off": patch_off,
                "patch_len": patch_len,
                "flags": flags,
                "code": data[blob_off + patch_off : blob_off + patch_off + patch_len],
            }
        )
    return {"target": tgt, "layout_digest": layout_digest, "descs": descs}


POL = "[ModulePolicy(Environment = Std.Env.Sys, Deterministic = true, NoDynamicGrowth = true, MaxStackBytes = 4096)]\n"

WCET_PASS_DK = POL + "namespace WcetPass;\n[MaxCycles(200)]\nu64 BoundedAdd(u64 a, u64 b) { return a +% b; }\npub i32 Main() { u64 r = BoundedAdd(20, 22); return r.ClampTo<i32>(); }\n"

WCET_PASS_BCK = (
    "@profile(systems)\nmodule wcet_bck exports [sum_bounded, main]\n"
    "@max_cycles(500)\n@loop_bound(8)\n"
    "fn sum_bounded(x : u64) -> u64 {\n"
    "    var acc := 0\n    var i := 0\n"
    "    while i < 8 {\n        acc <- acc + x\n        i <- i + 1\n    }\n"
    "    return acc\n}\n"
    "fn main() -> i32 {\n    let r := sum_bounded(3)\n    when r == 24 => return 0\n    return 1\n}\n"
)

WCET_OVER_DK = POL + "namespace WcetOver;\n[MaxCycles(1)]\nu64 TooTight(u64 a, u64 b) { return (a +% b) ^ (a *% b); }\npub i32 Main() { u64 r = TooTight(3, 4); return r.ClampTo<i32>(); }\n"

WCET_REC_DK = POL + "namespace WcetRec;\n[MaxCycles(500)]\nu64 Rec(u64 n) { if (n == 0) { return 1; } return Rec(n -% 1); }\npub i32 Main() { u64 r = Rec(4); return r.ClampTo<i32>(); }\n"

WCET_UNBOUNDED_DK = POL + "namespace WcetUnbounded;\n[MaxCycles(500)]\nu64 Spin(u64 n) { u64 acc = 0; u64 i = n; while (i > 0) { acc = acc +% 1; i = i -% 1; } return acc; }\npub i32 Main() { u64 r = Spin(5); return r.ClampTo<i32>(); }\n"

CT_PASS_DK = POL + "namespace CtPass;\n[ConstantTime]\nu64 CtMix(u64 a, u64 b) { return (a ^ b) +% (a & b); }\npub i32 Main() { u64 r = CtMix(15, 27); return r.ClampTo<i32>(); }\n"

CT_PASS_BCK = (
    "@profile(systems)\nmodule ct_bck exports [ct_add, main]\n"
    "@constant_time\nfn ct_add(a : secret u64, b : secret u64) -> secret u64 {\n    return a + b\n}\n"
    "fn main() -> i32 {\n    let s : secret u64 := ct_add(10, 20)\n    return 0\n}\n"
)

CT_FAIL_DIV_DK = POL + "namespace CtFailDiv;\n[ConstantTime]\nu64 BadDiv(u64 a, u64 b) { return a / b; }\npub i32 Main() { u64 r = BadDiv(42, 7); return r.ClampTo<i32>(); }\n"

CT_FAIL_BR_DK = POL + "namespace CtFailBr;\n[ConstantTime]\nu64 BadBranch(u64 a, u64 b) { if (a == b) { return 1; } return 0; }\npub i32 Main() { u64 r = BadBranch(1, 2); return r.ClampTo<i32>(); }\n"

TV_SAMPLE_DK = (
    POL
    + "namespace TvSample;\nu64 PureMix(u64 a, u64 b) { return (a +% b) ^ (a & b); }\n"
    + "i64 CheckedAdd(i64 a, i64 b) { return a + b; }\n"
    + "pub i32 Main() { u64 x = PureMix(20, 22); i64 y = CheckedAdd(10, 32); return (x +% y.ClampTo<u64>()).ClampTo<i32>(); }\n"
)

HOT_STUB_DK = (
    POL
    + "namespace HotDemo;\n[Static]\nregion State[8] { u64 Value; }\n"
    + "u64 Step(u64 x) { return 0; }\n"
    + "pub i32 Main() { u64 y = Step(10); return y.ClampTo<i32>(); }\n"
)

HOT_V1_DK = HOT_STUB_DK.replace("return 0;", "return x +% 1;")
HOT_V2_DK = HOT_STUB_DK.replace("return 0;", "return x +% 10;")
HOT_BREAK_DK = HOT_V1_DK.replace("region State[8]", "region State[16]")


def test_1_wcet(exe, tmp):
    p_ok = write_src(tmp, "wcet_ok.dk", WCET_PASS_DK)
    out, _, _ = run_cli(exe, ["verify", "--wcet", "--json", p_ok])
    j = parse_json_out(out)
    assert j["ok"] and j["wcet"]["proven_fns"] == 1 and j["wcet"]["failed_fns"] == 0

    p_bck = write_src(tmp, "wcet_ok.bck", WCET_PASS_BCK)
    out, _, _ = run_cli(exe, ["verify", "--wcet", "--json", p_bck])
    j = parse_json_out(out)
    assert j["ok"] and j["wcet"]["annotated_fns"] == 1 and j["wcet"]["proven_fns"] == 1

    for name, src, err_kind in (
        ("wcet_over.dk", WCET_OVER_DK, 2),
        ("wcet_rec.dk", WCET_REC_DK, 3),
        ("wcet_unb.dk", WCET_UNBOUNDED_DK, 4),
    ):
        pf = write_src(tmp, name, src)
        out, _, _ = run_cli(exe, ["verify", "--wcet", "--json", pf], expect_ok=False)
        jf = parse_json_out(out)
        assert not jf["ok"] and jf["wcet"]["first_err_kind"] == err_kind, (name, jf)
    print("[PASS] Suite 1: F9 Static WCET pass/fail (.dk + .bck, budget/recursion/unbounded)")


def test_2_ct_isa(exe, tmp):
    p_ok = write_src(tmp, "ct_ok.dk", CT_PASS_DK)
    for tgt in ("linux-x64", "linux-arm64"):
        out, _, _ = run_cli(exe, ["verify", "--ct-isa", f"--target={tgt}", "--json", p_ok])
        j = parse_json_out(out)
        ct = j["ct_isa"]
        assert j["ok"] and ct["ct_fns"] >= 1 and ct["machine_insns_scanned"] > 0 and ct["banned_insns"] == 0

    p_bck = write_src(tmp, "ct_ok.bck", CT_PASS_BCK)
    out, _, _ = run_cli(exe, ["verify", "--ct-isa", "--target=linux-x64", "--json", p_bck])
    j = parse_json_out(out)
    assert j["ok"] and j["ct_isa"]["ct_fns"] >= 1

    p_div = write_src(tmp, "ct_div.dk", CT_FAIL_DIV_DK)
    out, _, _ = run_cli(exe, ["verify", "--ct-isa", "--target=linux-x64", "--json", p_div], expect_ok=False)
    jd = parse_json_out(out)
    assert not jd["ok"] and jd["ct_isa"]["first_err_kind"] in (1, 4)

    p_br = write_src(tmp, "ct_br.dk", CT_FAIL_BR_DK)
    out, _, _ = run_cli(exe, ["verify", "--ct-isa", "--target=linux-arm64", "--json", p_br], expect_ok=False)
    jb = parse_json_out(out)
    assert not jb["ok"] and jb["ct_isa"]["first_err_kind"] == 2
    print("[PASS] Suite 2: U4 CT ISA whitelist (x64 + ARM64, .dk + .bck, div/branch fail-closed)")


def test_3_translation_validation(exe, tmp):
    p_tv = write_src(tmp, "tv_sample.dk", TV_SAMPLE_DK)
    for tgt in ("win-x64", "linux-x64", "linux-arm64", "macos-arm64", "wasm32"):
        out, _, _ = run_cli(exe, ["verify", "--verify-codegen", f"--target={tgt}", "--json", p_tv])
        j = parse_json_out(out)
        tv = j["verify_codegen"]
        assert j["ok"] and tv["verified_fns"] >= 3 and tv["traps_verified"] >= 1, (tgt, tv)
        assert len(tv["cert_sha256"]) == 64
        if tgt != "wasm32":
            assert tv["sym_fns_verified"] >= 1 and tv["sym_vectors_passed"] >= 5, (tgt, tv)

    for tgt, fname, magic in (
        ("win-x64", "tv.exe", b"MZ"),
        ("linux-arm64", "tv_arm64.elf", b"\x7fELF"),
        ("wasm32", "tv.wasm", b"\x00asm"),
    ):
        out_p = os.path.join(tmp, fname)
        run_cli(exe, ["build", f"--target={tgt}", "--verify-codegen", p_tv, "-o", out_p])
        with open(out_p, "rb") as f:
            assert f.read(len(magic)) == magic
    print("[PASS] Suite 3: F10 Translation Validation across all 5 targets + build --verify-codegen")


def test_4_hot_reload_live(exe, tmp):
    p_stub = write_src(tmp, "hot_stub.dk", HOT_STUB_DK)
    p_v1 = write_src(tmp, "hot_v1.dk", HOT_V1_DK)
    p_v2 = write_src(tmp, "hot_v2.dk", HOT_V2_DK)
    p_brk = write_src(tmp, "hot_brk.dk", HOT_BREAK_DK)
    b_v1 = os.path.join(tmp, "v1.dkhot")
    b_v2 = os.path.join(tmp, "v2.dkhot")
    b_brk = os.path.join(tmp, "broken.dkhot")

    out1, _, _ = run_cli(exe, ["watch", "--hot", p_stub, p_v1, "-o", b_v1, "--target=win-x64", "--json"])
    j1 = parse_json_out(out1)
    assert j1["ok"] and j1["layout_compatible"] and j1["changed_fns"] >= 1
    out2, _, _ = run_cli(exe, ["watch", "--hot", p_v1, p_v2, "-o", b_v2, "--target=win-x64", "--json"])
    j2 = parse_json_out(out2)
    assert j2["ok"] and j2["layout_compatible"] and j2["changed_fns"] >= 1

    outb, _, _ = run_cli(
        exe, ["watch", "--hot", p_v1, p_brk, "-o", b_brk, "--target=win-x64", "--json"], expect_ok=False
    )
    jb = parse_json_out(outb)
    assert not jb["ok"] and not jb["layout_compatible"] and jb["error_code"] == 1
    assert not os.path.exists(b_brk), "Breaking layout must not emit .dkhot bundle"

    d1 = parse_dkhot(b_v1)
    d2 = parse_dkhot(b_v2)
    assert d1["layout_digest"] == d2["layout_digest"]
    step_v1 = next((d["code"] for d in d1["descs"] if d["fn_id"] == 0), d1["descs"][0]["code"])
    step_v2 = next((d["code"] for d in d2["descs"] if d["fn_id"] == 0), d2["descs"][0]["code"])
    assert len(step_v1) >= 5 and len(step_v2) >= 5 and step_v1 != step_v2

    if sys.platform == "win32":
        k32 = ctypes.windll.kernel32
        k32.VirtualAlloc.restype = ctypes.c_void_p
        k32.VirtualAlloc.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_uint32, ctypes.c_uint32]
        k32.VirtualFree.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_uint32]
        k32.GetCurrentProcess.restype = ctypes.c_void_p
        k32.FlushInstructionCache.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t]
        base = k32.VirtualAlloc(None, 8192, 0x3000, 0x40)
        assert base, "VirtualAlloc failed"
        try:
            ctypes.memmove(base, step_v1, len(step_v1))
            ctypes.memmove(base + 4096, step_v2, len(step_v2))
            fn_step = ctypes.CFUNCTYPE(ctypes.c_uint64, ctypes.c_uint64)(base)
            state = fn_step(10)
            assert state == 11, f"Expected v1 Step(10)==11, got {state}"
            t0 = time.perf_counter()
            tramp = b"\xE9" + struct.pack("<i", 4096 - 5)
            ctypes.memmove(base, tramp, 5)
            k32.FlushInstructionCache(k32.GetCurrentProcess(), base, 5)
            patch_ms = (time.perf_counter() - t0) * 1000.0
            state2 = fn_step(state)
            assert state2 == 21, f"Expected hot-swapped v2 Step(11)==21, got {state2}"
            assert patch_ms < 10.0, f"Patch latency too high: {patch_ms:.3f} ms"
        finally:
            k32.VirtualFree(base, 0, 0x8000)
        print(f"[PASS] Suite 4: F12 Hot Reload + LIVE Win64 x86-64 trampoline swap (10->11->21 in {patch_ms:.3f} ms)")
    else:
        print("[PASS] Suite 4: F12 Hot Reload DKHOT01 layout & patch verification")


def test_5_determinism(exe, tmp):
    p_tv = os.path.join(tmp, "tv_sample.dk")
    o1, _, _ = run_cli(exe, ["verify", "--verify-codegen", "--target=linux-x64", "--json", p_tv])
    o2, _, _ = run_cli(exe, ["verify", "--verify-codegen", "--target=linux-x64", "--json", p_tv])
    assert parse_json_out(o1)["verify_codegen"]["cert_sha256"] == parse_json_out(o2)["verify_codegen"]["cert_sha256"]
    p1 = os.path.join(tmp, "det1.dkhot")
    p2 = os.path.join(tmp, "det2.dkhot")
    run_cli(exe, ["watch", "--hot", os.path.join(tmp, "hot_v1.dk"), os.path.join(tmp, "hot_v2.dk"), "-o", p1, "--target=win-x64"])
    run_cli(exe, ["watch", "--hot", os.path.join(tmp, "hot_v1.dk"), os.path.join(tmp, "hot_v2.dk"), "-o", p2, "--target=win-x64"])
    assert sha256_file(p1) == sha256_file(p2)
    print("[PASS] Suite 5: S4 Bit-identical TV cert_sha256 and DKHOT01 bundle determinism")


def test_6_self_verify_63_modules(exe):
    cmds = [
        ("linux-x64", ["verify", "--wcet", "--ct-isa", "--verify-codegen", "--target=linux-x64", "--json", DEKKER1_TOML]),
        ("linux-arm64", ["verify", "--verify-codegen", "--target=linux-arm64", "--json", DEKKER1_TOML]),
        ("wasm32", ["verify", "--verify-codegen", "--target=wasm32", "--json", DEKKER1_TOML]),
    ]
    with ThreadPoolExecutor(max_workers=3) as pool:
        futs = [(t, pool.submit(run_cli, exe, args)) for t, args in cmds]
        results = {t: parse_json_out(f.result()[0]) for t, f in futs}
    for t, jt in results.items():
        tv = jt["verify_codegen"]
        assert jt["ok"] and tv["verified_fns"] > 500 and tv["verify_errors"] == 0, (t, jt)
    x64_tv = results["linux-x64"]["verify_codegen"]
    print(f"[PASS] Suite 6: 63-module dekker1 self-verification ({x64_tv['verified_fns']} fns, {x64_tv['lifted_mach_insns']} x64 insns)")


def test_7_watch_once(exe, tmp):
    p_v1 = os.path.join(tmp, "hot_v1.dk")
    out, _, _ = run_cli(exe, ["watch", "--hot", p_v1, "--once", "--json"])
    j = parse_json_out(out)
    assert j["ok"] and j["layout_compatible"] and j["changed_fns"] == 0 and len(j["layout_sha256"]) == 64
    print("[PASS] Suite 7: watch --hot --once single-snapshot layout verification")


def test_8_invalid_flags(exe, tmp):
    p_v1 = os.path.join(tmp, "hot_v1.dk")
    for args in (
        ["verify", "--bogus-flag", p_v1],
        ["watch", "--bogus-flag", p_v1],
        ["build", "--bogus-flag", p_v1, os.path.join(tmp, "bad.bin")],
    ):
        _, _, rc = run_cli(exe, args, expect_ok=False)
        assert rc == 2, f"Expected exit 2 for {args}, got {rc}"
    print("[PASS] Suite 8: Fail-closed invalid CLI flag rejection (exit code 2)")


def main():
    exe = find_bin()
    with tempfile.TemporaryDirectory(prefix="dekker_p57_") as tmp:
        test_1_wcet(exe, tmp)
        test_2_ct_isa(exe, tmp)
        test_3_translation_validation(exe, tmp)
        test_4_hot_reload_live(exe, tmp)
        test_5_determinism(exe, tmp)
        test_6_self_verify_63_modules(exe)
        test_7_watch_once(exe, tmp)
        test_8_invalid_flags(exe, tmp)
    print("=== ALL 8/8 P5.7 VERIFICATION & HOT-RELOAD SUITES PASSED ===")


if __name__ == "__main__":
    main()
