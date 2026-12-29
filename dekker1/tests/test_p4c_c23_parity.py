#!/usr/bin/env python3
"""Focused Phase 4 PR C (P4.3 Stage 1 full C23 parity: .dk, .bck, --emit=c-lib, B3, B4/F24, R036) tests."""

import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile


compiler = pathlib.Path(sys.argv[1]).resolve()
repo_root = pathlib.Path(__file__).resolve().parent.parent.parent
poc_dir = repo_root / "poc"


def find_cc():
    for name in ("clang", "gcc"):
        found = shutil.which(name)
        if found:
            return found
    raise RuntimeError("Neither clang nor gcc found in PATH")


CC = find_cc()
CL = shutil.which("cl")


def run(exe, *args, cwd=None, timeout=60):
    return subprocess.run(
        [str(exe), *map(str, args)],
        cwd=cwd,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )


def cc_compile(src_c, out_bin, extra=()):
    cmd = [
        CC,
        "-std=c11",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Wpedantic",
        "-Werror",
        "-I",
        str(poc_dir),
        *map(str, extra),
        str(src_c),
        "-o",
        str(out_bin),
    ]
    r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=120)
    assert r.returncode == 0, f"C11 compile failed for {src_c}:\n{r.stdout}\n{r.stderr}"


def parse_dk_expect(path):
    exp_exit = 0
    exp_stdout = None
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("// EXPECT_EXIT:"):
            exp_exit = int(line.split(":", 1)[1].strip())
        elif line.startswith("// EXPECT_STDOUT:"):
            raw = line.split(":", 1)[1]
            if raw.startswith(" "):
                raw = raw[1:]
            exp_stdout = json.loads('"' + raw + '"')
    return exp_exit, exp_stdout


with tempfile.TemporaryDirectory(prefix="dekker1_p4c_") as td:
    tmp = pathlib.Path(td)

    # ------------------------------------------------------------------
    # 1. All 24 newly closed .dk C23 conformance fixtures
    # ------------------------------------------------------------------
    dk_targets = [
        ("pass", "tests/conformance/pass/comptime_const.dk"),
        ("run", "tests/conformance/run_output/comptime_const.dk"),
        ("run", "tests/conformance/run_output/arithmetic.dk"),
        ("run", "tests/conformance/run_output/p14_entry_print_arena_mark.dk"),
        ("run", "tests/conformance/run_output/p14_range_for_defer_defaults.dk"),
        ("run", "tests/conformance/run_output/p14_switch_expr_bidir.dk"),
        ("run", "tests/conformance/run_output/p15_interp_string.dk"),
        ("run", "tests/conformance/run_output/p15_generics_const_generics.dk"),
        ("run", "tests/conformance/run_output/p15_closures.dk"),
        ("run", "tests/conformance/run_output/p16_units.dk"),
        ("run", "tests/conformance/run_output/p16_pub_qualified.dk"),
        ("run", "tests/conformance/run_output/p16_wire_struct.dk"),
        ("run", "tests/conformance/run_output/p17_refinement_types.dk"),
        ("run", "tests/conformance/run_output/p17_protocol.dk"),
        ("run", "tests/conformance/run_output/p21_proven_id_and_sugar.dk"),
        ("run", "tests/conformance/run_output/p22_monotonic_stack_frame_resizable.dk"),
        ("run", "tests/conformance/run_output/p23_spawn_full_traps.dk"),
        ("run", "tests/conformance/run_output/p23_try_spawn_and_strict_epoch.dk"),
        ("run", "tests/conformance/run_output/p24_quiescent_compaction.dk"),
        ("run", "tests/conformance/run_output/p25_owned_span_island_pageflip.dk"),
        ("run", "tests/conformance/run_output/p26_relational_memory_primitives.dk"),
        ("run", "tests/conformance/run_output/p27_silicon_layout_engine.dk"),
        ("run", "tests/conformance/run_output/p29_reduce_channel_query_crdt.dk"),
        ("run", "tests/conformance/run_output/p31_ghost_erasure.dk"),
    ]
    for kind, rel in dk_targets:
        src = repo_root / rel
        out_c = tmp / f"dk_{kind}_{src.stem}.c"
        r = run(compiler, "build", src, "-o", out_c)
        assert r.returncode == 0, f"dekker1 build failed for {rel}:\n{r.stdout}\n{r.stderr}"
        if kind == "pass":
            cc_compile(out_c, tmp / f"dk_{kind}_{src.stem}.o", extra=("-c",))
        else:
            exe = tmp / f"dk_{kind}_{src.stem}.exe"
            cc_compile(out_c, exe)
            exp_exit, exp_stdout = parse_dk_expect(src)
            ev = run(exe)
            assert ev.returncode == exp_exit, f"{rel}: exit={ev.returncode} expected={exp_exit} stderr={ev.stderr!r}"
            got = ev.stdout.replace("\r\n", "\n")
            if exp_stdout is not None:
                assert got == exp_stdout, f"{rel}: stdout={got!r} expected={exp_stdout!r}"

    # ------------------------------------------------------------------
    # 2. All 12 positive + rosetta .bck fixtures (compile, run, CLI, secret)
    # ------------------------------------------------------------------
    bck_files = sorted((repo_root / "tests" / "conformance" / "binchkn" / "positive").glob("*.bck")) + sorted(
        (repo_root / "tests" / "conformance" / "binchkn" / "rosetta").glob("*.bck")
    )
    assert len(bck_files) == 12, len(bck_files)
    for bck_src in bck_files:
        stem = bck_src.stem
        out_c = tmp / f"bck_{stem}.c"
        out_exe = tmp / f"bck_{stem}.exe"
        r = run(compiler, "build", bck_src, "-o", out_c)
        assert r.returncode == 0, f"dekker1 build failed for {bck_src.name}:\n{r.stdout}\n{r.stderr}"
        c_text = out_c.read_text(encoding="utf-8")
        if stem == "04_wire_parser":
            assert "dk_bck_zeroize(&mac_key" in c_text, "missing volatile secret zeroize on mac_key"
            assert "dk_bck_secret_eq_bytes" in c_text, "missing constant-time secret_eq_bytes"
        cc_compile(out_c, out_exe)
        if stem in ("w4_cli", "07_scavenge_logs"):
            cli_dir = tmp / f"cli_{stem}"
            cli_dir.mkdir(exist_ok=True)
            log_file = cli_dir / "sample.log"
            log_file.write_text("line one ok\nline two ok\n", encoding="utf-8")
            out_dir = cli_dir / "out"
            out_dir.mkdir(exist_ok=True)
            ev = run(out_exe, str(log_file), str(out_dir), "--min-bytes", "10")
            assert ev.returncode == 0, f"{stem} CLI failed: exit={ev.returncode} out={ev.stdout!r} err={ev.stderr!r}"
            summary = out_dir / "summary.tsv"
            assert summary.exists(), f"{stem} did not produce summary.tsv"
            sum_txt = summary.read_text(encoding="utf-8")
            assert "line one ok" in sum_txt and "line two ok" in sum_txt, sum_txt
            assert "lines=2" in ev.stdout, ev.stdout
        else:
            ev = run(out_exe)
            assert ev.returncode == 0, f"{stem} failed: exit={ev.returncode} out={ev.stdout!r} err={ev.stderr!r}"

    # ------------------------------------------------------------------
    # 3. --emit=c-lib --header for BOTH .dk AND .bck (compile, external link, same-TU)
    # ------------------------------------------------------------------
    dk_lib_src = tmp / "math_lib.dk"
    dk_lib_src.write_text(
        "namespace Test.CLib;\n\n"
        "pub struct Vec2 {\n"
        "    u32 X;\n"
        "    u32 Y;\n"
        "}\n\n"
        "pub u32 AddVec(Vec2 v) {\n"
        "    return v.X + v.Y;\n"
        "}\n\n"
        "void Main() {\n"
        "    Vec2 v = Vec2 { X = 1, Y = 2 };\n"
        "    Print(AddVec(v));\n"
        "}\n",
        encoding="utf-8",
        newline="\n",
    )
    dk_lib_c = tmp / "math_lib.c"
    dk_lib_h = tmp / "math_lib.h"
    r = run(compiler, "build", dk_lib_src, "--emit=c-lib", "--header", dk_lib_h, "-o", dk_lib_c)
    assert r.returncode == 0, (r.stdout, r.stderr)
    lib_c_txt = dk_lib_c.read_text(encoding="utf-8")
    lib_h_txt = dk_lib_h.read_text(encoding="utf-8")
    assert "int main(" not in lib_c_txt, "--emit=c-lib must omit int main()"
    assert "extern \"C\"" in lib_h_txt, "header missing extern C guard"
    assert "dk_AddVec" in lib_h_txt, "header missing pub fn dk_AddVec"
    dk_lib_o = tmp / "math_lib.o"
    cc_compile(dk_lib_c, dk_lib_o, extra=("-c",))
    dk_caller = tmp / "dk_caller.c"
    dk_caller.write_text(
        '#include "math_lib.h"\n'
        '#include "math_lib.h"\n'
        "int main(void) {\n"
        "    Vec2 v = { 19u, 23u };\n"
        "    return (dk_AddVec(v) == 42u) ? 0 : 1;\n"
        "}\n",
        encoding="utf-8",
        newline="\n",
    )
    dk_linked = tmp / "dk_linked.exe"
    cc_compile(dk_caller, dk_linked, extra=("-I", str(tmp), str(dk_lib_o)))
    assert run(dk_linked).returncode == 0

    # Same-TU header + implementation guard check
    dk_same_tu = tmp / "dk_same_tu.c"
    dk_same_tu.write_text('#include "math_lib.h"\n#include "math_lib.c"\n', encoding="utf-8", newline="\n")
    cc_compile(dk_same_tu, tmp / "dk_same_tu.o", extra=("-c", "-I", str(tmp)))

    # .bck --emit=c-lib --header
    bck_lib_src = repo_root / "tests" / "conformance" / "binchkn" / "positive" / "w2_packet.bck"
    bck_lib_c = tmp / "bck_lib.c"
    bck_lib_h = tmp / "bck_lib.h"
    r = run(compiler, "build", bck_lib_src, "--emit=c-lib", "--header", bck_lib_h, "-o", bck_lib_c)
    assert r.returncode == 0, (r.stdout, r.stderr)
    assert "int main(" not in bck_lib_c.read_text(encoding="utf-8"), ".bck --emit=c-lib must omit int main()"
    assert "extern \"C\"" in bck_lib_h.read_text(encoding="utf-8"), ".bck header missing extern C"
    bck_lib_o = tmp / "bck_lib.o"
    cc_compile(bck_lib_c, bck_lib_o, extra=("-c",))
    bck_same_tu = tmp / "bck_same_tu.c"
    bck_same_tu.write_text('#include "bck_lib.h"\n#include "bck_lib.c"\n', encoding="utf-8", newline="\n")
    cc_compile(bck_same_tu, tmp / "bck_same_tu.o", extra=("-c", "-I", str(tmp)))

    # ------------------------------------------------------------------
    # 4. B3 whole-program dead-function & dead-column + ghost stripping
    # ------------------------------------------------------------------
    b3_src = tmp / "b3_strip.dk"
    b3_src.write_text(
        "namespace Test.B3Strip;\n\n"
        "region Records[16] {\n"
        "    u64 LiveCol;\n"
        "    u64 UnusedDeadCol;\n"
        "    ghost u64 GhostAudit;\n"
        "}\n\n"
        "u64 UnusedDeadHelper(u64 x) {\n"
        "    return x + 1;\n"
        "}\n\n"
        "pub u64 PubKeepMe(u64 x) {\n"
        "    return x + 2;\n"
        "}\n\n"
        "void Main() {\n"
        "    using var r = Records.Init();\n"
        "    var id = r.Spawn();\n"
        "    r[id].LiveCol = 77;\n"
        "    Print(r[id].LiveCol);\n"
        "}\n",
        encoding="utf-8",
        newline="\n",
    )
    b3_bin_c = tmp / "b3_bin.c"
    r = run(compiler, "build", b3_src, "-o", b3_bin_c)
    assert r.returncode == 0, (r.stdout, r.stderr)
    b3_bin_txt = b3_bin_c.read_text(encoding="utf-8")
    assert "dk_UnusedDeadHelper" not in b3_bin_txt, "B3 failed to prune dead function in binary mode"
    assert "DK_Records_COL_GhostAudit" not in b3_bin_txt, "ghost column leaked into DkColSpec"
    assert "DK_Records_COL_UnusedDeadCol" not in b3_bin_txt, "B3 failed to strip dead column in binary mode"
    assert "DK_Records_COL_LiveCol" in b3_bin_txt, "live column missing"
    b3_exe = tmp / "b3_bin.exe"
    cc_compile(b3_bin_c, b3_exe)
    ev = run(b3_exe)
    assert ev.returncode == 0 and ev.stdout.strip() == "77", (ev.returncode, ev.stdout)

    b3_lib_c = tmp / "b3_lib.c"
    r = run(compiler, "build", b3_src, "--emit=c-lib", "-o", b3_lib_c)
    assert r.returncode == 0, (r.stdout, r.stderr)
    b3_lib_txt = b3_lib_c.read_text(encoding="utf-8")
    assert "dk_PubKeepMe" in b3_lib_txt, "LibraryMode must preserve pub functions"
    assert "DK_Records_COL_UnusedDeadCol" in b3_lib_txt, "LibraryMode must preserve non-ghost columns"
    assert "DK_Records_COL_GhostAudit" not in b3_lib_txt, "LibraryMode must still erase ghost columns"

    # ------------------------------------------------------------------
    # 5. B4 / F24 / Binchkn U3 Size-Class Polymorphism vs [Hot] mono
    # ------------------------------------------------------------------
    b4_src = tmp / "b4_size_class.dk"
    b4_src.write_text(
        "namespace Test.B4SizeClass;\n\n"
        "T Identity<T>(T x) {\n"
        "    return x;\n"
        "}\n\n"
        "[Hot]\n"
        "T FastId<T>(T x) {\n"
        "    return x;\n"
        "}\n\n"
        "void Main() {\n"
        "    u32 a = Identity<u32>(11);\n"
        "    i32 b = Identity<i32>(-22);\n"
        "    f32 c = Identity<f32>(3.5);\n"
        "    u64 d = Identity<u64>(44);\n"
        "    i64 e = Identity<i64>(-55);\n"
        "    u32 f = FastId<u32>(66);\n"
        "    i32 g = FastId<i32>(-77);\n"
        "    Print(a);\n"
        "    Print(b);\n"
        "    Print(c);\n"
        "    Print(d);\n"
        "    Print(e);\n"
        "    Print(f);\n"
        "    Print(g);\n"
        "}\n",
        encoding="utf-8",
        newline="\n",
    )
    b4_c = tmp / "b4_size_class.c"
    r = run(compiler, "build", b4_src, "--opt=size", "-o", b4_c)
    assert r.returncode == 0, (r.stdout, r.stderr)
    b4_txt = b4_c.read_text(encoding="utf-8")
    assert "dk_Identity__sc_b4_a4" in b4_txt, "B4/F24 missing shared b4_a4 size-class body"
    assert "dk_Identity__sc_b8_a8" in b4_txt, "B4/F24 missing shared b8_a8 size-class body"
    assert "dk_FastId_u32" in b4_txt and "dk_FastId_i32" in b4_txt, "[Hot] must monomorphize separately"
    assert "dk_FastId__sc_" not in b4_txt, "[Hot] must NOT collapse into size-class body"
    b4_exe = tmp / "b4_size_class.exe"
    cc_compile(b4_c, b4_exe)
    ev = run(b4_exe)
    assert ev.returncode == 0, (ev.returncode, ev.stderr)
    assert ev.stdout.replace("\r\n", "\n") == "11\n-22\n3.5\n44\n-55\n66\n-77\n", repr(ev.stdout)

    # ------------------------------------------------------------------
    # 6. R036 --prove-elide / --release (GM div, pow2 shift, superopt)
    # ------------------------------------------------------------------
    r036_src = tmp / "r036_elide.dk"
    r036_src.write_text(
        "namespace Test.R036;\n\n"
        "u32 Div3(u32 x) { return x / 3; }\n"
        "u32 Rem3(u32 x) { return x % 3; }\n"
        "u32 Div7(u32 x) { return x / 7; }\n"
        "u32 Rem7(u32 x) { return x % 7; }\n"
        "u32 Div8(u32 x) { return x / 8; }\n"
        "u32 Rem8(u32 x) { return x % 8; }\n"
        "u32 SubSelf(u32 x) { return x - x; }\n"
        "u32 MulZero(u32 x) { return x * 0; }\n\n"
        "void CheckOne(u32 n) {\n"
        "    u32 d3 = 3;\n"
        "    u32 d7 = 7;\n"
        "    u32 d8 = 8;\n"
        "    Assert(Div3(n) == n / d3);\n"
        "    Assert(Rem3(n) == n % d3);\n"
        "    Assert(Div7(n) == n / d7);\n"
        "    Assert(Rem7(n) == n % d7);\n"
        "    Assert(Div8(n) == n / d8);\n"
        "    Assert(Rem8(n) == n % d8);\n"
        "    Assert(SubSelf(n) == 0);\n"
        "    Assert(MulZero(n) == 0);\n"
        "}\n\n"
        "void Main() {\n"
        "    CheckOne(0);\n"
        "    CheckOne(1);\n"
        "    CheckOne(2);\n"
        "    CheckOne(3);\n"
        "    CheckOne(6);\n"
        "    CheckOne(7);\n"
        "    CheckOne(8);\n"
        "    CheckOne(42);\n"
        "    CheckOne(65535);\n"
        "    CheckOne(2147483647);\n"
        "    CheckOne(4294967294);\n"
        "    CheckOne(4294967295);\n"
        "    Print(1);\n"
        "}\n",
        encoding="utf-8",
        newline="\n",
    )
    r036_c = tmp / "r036_elide.c"
    r = run(compiler, "build", r036_src, "--prove-elide", "-o", r036_c)
    assert r.returncode == 0, (r.stdout, r.stderr)
    r036_txt = r036_c.read_text(encoding="utf-8")
    assert "dk_div_magic_u32" in r036_txt, "R036 missing GM non-add u32 div (/ 3)"
    assert "dk_div_magic_add_u32" in r036_txt, "R036 missing GM add u32 div (/ 7)"
    assert "dk_rem_magic_u32" in r036_txt and "dk_rem_magic_add_u32" in r036_txt, "R036 missing GM rem"
    assert ">> 3u" in r036_txt and "& (8ULL - 1ULL)" in r036_txt, "R036 missing pow2 div/rem strength reduction"
    r036_exe = tmp / "r036_elide.exe"
    cc_compile(r036_c, r036_exe)
    ev = run(r036_exe)
    assert ev.returncode == 0 and ev.stdout.strip() == "1", (ev.returncode, ev.stdout, ev.stderr)

    # ------------------------------------------------------------------
    # 7. --single-thread-deterministic parallel determinism
    # ------------------------------------------------------------------
    p29_src = repo_root / "tests" / "conformance" / "run_output" / "p29_reduce_channel_query_crdt.dk"
    p29_det_c = tmp / "p29_det.c"
    r = run(compiler, "build", p29_src, "--single-thread-deterministic", "-o", p29_det_c)
    assert r.returncode == 0, (r.stdout, r.stderr)
    assert "DK_SINGLE_THREAD_DETERMINISTIC 1" in p29_det_c.read_text(encoding="utf-8")
    p29_det_exe = tmp / "p29_det.exe"
    cc_compile(p29_det_c, p29_det_exe)
    exp_exit, exp_stdout = parse_dk_expect(p29_src)
    ev = run(p29_det_exe)
    assert ev.returncode == exp_exit and ev.stdout.replace("\r\n", "\n") == exp_stdout

    # ------------------------------------------------------------------
    # 8. Wave 2 Adversarial Regressions (B-1..B-4, H-1..H-9)
    # ------------------------------------------------------------------
    # [B-1] R036 must NOT elide shift-overflow traps on `<<` under --prove-elide
    b1_src = tmp / "w2_b1_shl_trap.dk"
    b1_src.write_text(
        "namespace Test.W2B1;\n\n"
        "u8 BadShift(u8 x) { return x << 1; }\n\n"
        "void Main() {\n"
        "    u8 y = BadShift(200);\n"
        "    Print(y);\n"
        "}\n",
        encoding="utf-8",
        newline="\n",
    )
    b1_c = tmp / "w2_b1_shl_trap.c"
    r = run(compiler, "build", b1_src, "--prove-elide", "-o", b1_c)
    assert r.returncode == 0, (r.stdout, r.stderr)
    assert "dk_shl_trap_u" in b1_c.read_text(encoding="utf-8"), "[B-1] << must retain dk_shl_trap_u"
    b1_exe = tmp / "w2_b1_shl_trap.exe"
    cc_compile(b1_c, b1_exe)
    ev = run(b1_exe)
    assert ev.returncode != 0, f"[B-1] expected shift-overflow trap exit != 0, got {ev.returncode} out={ev.stdout!r}"

    # [B-2] & [B-3] Size-Class ABI safety (bool/u8, f32/u32, fail-closed for-loop arithmetic)
    b23_src = tmp / "w2_b23_size_class.dk"
    b23_src.write_text(
        "namespace Test.W2B23;\n\n"
        "T IdVal<T>(T x) { return x; }\n\n"
        "T Sum3<T>(T x) {\n"
        "    T acc = x;\n"
        "    for (u32 i = 0; i < 2; i = i + 1) {\n"
        "        acc = acc + x;\n"
        "    }\n"
        "    return acc;\n"
        "}\n\n"
        "void Main() {\n"
        "    bool b0 = IdVal<bool>(true);\n"
        "    u8 u0 = IdVal<u8>(42);\n"
        "    f32 f0 = IdVal<f32>(2.5);\n"
        "    u32 snanBits = IdVal<u32>(2139095041);\n"
        "    u32 su = Sum3<u32>(10);\n"
        "    f32 sf = Sum3<f32>(1.5);\n"
        "    Assert(b0);\n"
        "    Assert(u0 == 42);\n"
        "    Assert(f0 > 2.0);\n"
        "    Assert(snanBits == 2139095041);\n"
        "    Assert(su == 30);\n"
        "    Assert(sf > 4.0 && sf < 5.0);\n"
        "    Print(u0);\n"
        "}\n",
        encoding="utf-8",
        newline="\n",
    )
    b23_c = tmp / "w2_b23_size_class.c"
    r = run(compiler, "build", b23_src, "--opt=size", "-o", b23_c)
    assert r.returncode == 0, (r.stdout, r.stderr)
    b23_txt = b23_c.read_text(encoding="utf-8")
    assert "dk_Sum3__sc_" not in b23_txt, "[B-3] non-structural for-loop arithmetic collapsed into size-class!"
    b23_exe = tmp / "w2_b23_size_class.exe"
    cc_compile(b23_c, b23_exe)
    ev = run(b23_exe)
    assert ev.returncode == 0 and ev.stdout.strip() == "42", (ev.returncode, ev.stdout, ev.stderr)

    # [H-1], [H-2], [H-4], [H-5], [H-6], [H-9] combined classic adversarial regression
    h_src = tmp / "w2_h_all.dk"
    h_src.write_text(
        "namespace Test.W2High;\n\n"
        "enum FailErr : u32 { Boom = 1 }\n\n"
        "region Targets[16] {\n"
        "    u64 Val;\n"
        "}\n\n"
        "region Others[16] {\n"
        "    Id<Targets> UnusedFk;\n"
        "    u64 LiveCol;\n"
        "}\n\n"
        "u32 PrivateFromLambda(u32 x) { return x + 10; }\n\n"
        "u32 ! FailErr MustNotRun() { return err FailErr.Boom; }\n\n"
        "u32 ! FailErr LazyCheck(u32? opt, bool flag) {\n"
        "    u32 v = opt ?? MustNotRun()?;\n"
        "    bool shortCirc = flag && (MustNotRun()? == 0);\n"
        "    Assert(!shortCirc);\n"
        "    return ok v;\n"
        "}\n\n"
        "u32 ReadArenaLen(in Arena a) {\n"
        "    fn(u32) -> u32 f = (u32 k) => a.UsedBytes + PrivateFromLambda(k);\n"
        "    return f(5);\n"
        "}\n\n"
        "[Entry]\n"
        "void RunEntry() {\n"
        "    using var t = Targets.Init();\n"
        "    using var o = Others.Init();\n"
        "    var tid = t.Spawn();\n"
        "    t[tid].Val = 9;\n"
        "    var oid = o.Spawn();\n"
        "    if (o.TryGet(oid, out var c)) {\n"
        "        var c2 = c;\n"
        "        c2.LiveCol = 77;\n"
        "        Assert(c2.LiveCol == 77);\n"
        "    }\n"
        "    t.Compact(ref o);\n"
        "    u32 sum = 0;\n"
        "    for (u32 i = 0; i < 6; i = i + 1) {\n"
        "        if (i == 3) { continue; }\n"
        "        sum = sum + i;\n"
        "    }\n"
        "    Assert(sum == 12);\n"
        "    var r = LazyCheck(42, false);\n"
        "    if (r is ok var rv) {\n"
        "        Assert(rv == 42);\n"
        "    } else {\n"
        "        Assert(false);\n"
        "    }\n"
        "    using var a = Arena.Scratch(1.KB);\n"
        "    a.AppendStr(\"abc\");\n"
        "    Assert(ReadArenaLen(a) == 18);\n"
        "    Print(sum);\n"
        "}\n",
        encoding="utf-8",
        newline="\n",
    )
    h_c = tmp / "w2_h_all.c"
    r = run(compiler, "build", h_src, "-o", h_c)
    assert r.returncode == 0, (r.stdout, r.stderr)
    h_c_txt = h_c.read_text(encoding="utf-8")
    assert "DK_Others_COL_UnusedFk" not in h_c_txt, "[H-2] B3 did not strip UnusedFk or leaked it into compact"
    assert "DK_Others_COL_LiveCol" in h_c_txt, "[H-4] B3 stripped LiveCol accessed via cursor alias c2"
    h_exe = tmp / "w2_h_all.exe"
    cc_compile(h_c, h_exe)
    ev = run(h_exe)
    assert ev.returncode == 0 and ev.stdout.strip() == "12", (ev.returncode, ev.stdout, ev.stderr)

    # [H-2] explicit void Main() twin proving B3 FK strip + Compact compiles & runs
    h2_src = tmp / "w2_h2_main_compact.dk"
    h2_src.write_text(
        "namespace Test.W2H2Main;\n\n"
        "region Targets[16] {\n"
        "    u64 Val;\n"
        "}\n\n"
        "region Others[16] {\n"
        "    Id<Targets> UnusedFk;\n"
        "    u64 LiveCol;\n"
        "}\n\n"
        "void Main() {\n"
        "    using var t = Targets.Init();\n"
        "    using var o = Others.Init();\n"
        "    var tid = t.Spawn();\n"
        "    t[tid].Val = 15;\n"
        "    var oid = o.Spawn();\n"
        "    o[oid].LiveCol = 27;\n"
        "    t.Compact(ref o);\n"
        "    Print(t.Sum(Val) + o[oid].LiveCol);\n"
        "}\n",
        encoding="utf-8",
        newline="\n",
    )
    h2_c = tmp / "w2_h2_main_compact.c"
    r = run(compiler, "build", h2_src, "-o", h2_c)
    assert r.returncode == 0, (r.stdout, r.stderr)
    h2_txt = h2_c.read_text(encoding="utf-8")
    assert "DK_Others_COL_UnusedFk" not in h2_txt, "[H-2] void Main() leaked stripped FK col"
    assert "DK_Others_COL_LiveCol" in h2_txt, "[H-2] live col missing"
    h2_exe = tmp / "w2_h2_main_compact.exe"
    cc_compile(h2_c, h2_exe)
    ev = run(h2_exe)
    assert ev.returncode == 0 and ev.stdout.strip() == "42", (ev.returncode, ev.stdout, ev.stderr)

    # [B-4] & [H-8] .bck secret Option CT eq, nested while/and/or/?> scopes, secret Slice[u32] & padded struct
    bck_sec_src = tmp / "w2_bck_sec.bck"
    bck_sec_src.write_text(
        "@profile(systems)\n"
        "module w2.bcksec exports [PaddedSecret, check_secret]\n\n"
        "schema PaddedSecret {\n"
        "    tag : u8\n"
        "    key : secret u64\n"
        "}\n\n"
        "fn check_secret(a : secret u64, b : secret u64, flag : bool) -> bool {\n"
        "    var i : u32 := 0\n"
        "    while (i < 2) and secret_eq(a, b) {\n"
        "        i <- i + 1\n"
        "    }\n"
        "    let p1 : PaddedSecret := PaddedSecret(@tag 1, @key a)\n"
        "    let p2 : PaddedSecret := PaddedSecret(@tag 1, @key b)\n"
        "    let eq_struct : bool := secret_eq(p1, p2)\n"
        "    let opt_a : Option[secret u64] := some(a)\n"
        "    let opt_b : Option[secret u64] := some(b)\n"
        "    let eq_opt_sec : secret bool := opt_a == opt_b\n"
        "    let eq_opt : bool := secret_eq(eq_opt_sec, true)\n"
        "    return (flag and eq_struct) and eq_opt\n"
        "}\n\n"
        "verify \"secret nested scopes and CT equality\" {\n"
        "    check check_secret(12345, 12345, true)\n"
        "    check not check_secret(12345, 99999, true)\n"
        "}\n",
        encoding="utf-8",
        newline="\n",
    )
    bck_sec_c = tmp / "w2_bck_sec.c"
    r = run(compiler, "build", bck_sec_src, "-o", bck_sec_c)
    assert r.returncode == 0, (r.stdout, r.stderr)
    bck_sec_txt = bck_sec_c.read_text(encoding="utf-8")
    assert "dk_bck_zeroize(" in bck_sec_txt, "[B-4] missing dk_bck_zeroize in .bck secret test"
    assert "dk_bck_secret_eq_u64" in bck_sec_txt, "[B-4]/[H-8] missing constant-time u64 equality"
    bck_sec_exe = tmp / "w2_bck_sec.exe"
    cc_compile(bck_sec_c, bck_sec_exe)
    ev = run(bck_sec_exe)
    assert ev.returncode == 0, (ev.returncode, ev.stdout, ev.stderr)

print(
    "Phase 4 PR C Stage 1 C23 parity checks passed "
    "(24/24 .dk XFAILs + 12/12 .bck + --emit=c-lib .dk/.bck + B3 strip + B4/F24 Size-Class + R036 GM-div/superopt + --single-thread-deterministic + Wave 2 adversarial regressions)"
)
