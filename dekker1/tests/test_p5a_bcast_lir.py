#!/usr/bin/env python3
"""Phase 5 PR A (P5.1 / Binchkn U4) Stage 1 16-Byte BCAST RVSDG, SSA LIR & Dyn<Proto, @G> Suite."""

import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def run_cmd(cmd, *args, timeout=180):
    return subprocess.run(
        [str(cmd), *map(str, args)],
        cwd=ROOT,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )


def find_c_compiler():
    for name in ("clang", "gcc"):
        p = shutil.which(name)
        if p:
            return p
    if os.name == "nt":
        cand = Path(r"C:\Program Files\LLVM\bin\clang.exe")
        if cand.exists():
            return str(cand)
    raise RuntimeError("No Clang/GCC C11 compiler found on PATH")


def compile_c11(cc, c_path: Path, exe_path: Path):
    res = subprocess.run(
        [
            cc,
            "-std=c11",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Wpedantic",
            "-Werror",
            "-I",
            str(ROOT / "poc"),
            str(c_path),
            "-o",
            str(exe_path),
        ],
        cwd=ROOT,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=120,
    )
    assert res.returncode == 0, f"Strict C11 compile failed for {c_path}:\n{res.stderr}\n{res.stdout}"


def compile_and_run_c11(cc, c_path: Path, exe_path: Path):
    compile_c11(cc, c_path, exe_path)
    run = subprocess.run(
        [str(exe_path)],
        cwd=ROOT,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=60,
    )
    assert run.returncode == 0, f"Compiled binary {exe_path} exited {run.returncode}:\n{run.stderr}\n{run.stdout}"
    return run.stdout.replace("\r\n", "\n")


def compile_and_run_c11_expect_trap(cc, c_path: Path, exe_path: Path, expect_substr: str = ""):
    compile_c11(cc, c_path, exe_path)
    run = subprocess.run(
        [str(exe_path)],
        cwd=ROOT,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=60,
    )
    combined = (run.stdout + "\n" + run.stderr).replace("\r\n", "\n")
    assert run.returncode != 0, (
        f"Expected runtime trap (non-zero exit) for {exe_path}, but exited 0:\n{combined}"
    )
    if expect_substr:
        assert expect_substr in combined, (
            f"Expected trap diagnostic {expect_substr!r} in output for {exe_path}:\n{combined}"
        )
    return combined


def verify_bcast_binary(bin_path: Path):
    assert struct.calcsize("<BBHIII") == 16, "BcastNode16 packed layout must be exactly 16 bytes"
    data = bin_path.read_bytes()
    assert len(data) >= 16, f"BCAST128 binary too short: {len(data)}"
    assert data[:8] == b"BCAST128", f"Bad BCAST128 magic: {data[:8]!r}"
    ver, node_count = struct.unpack_from("<II", data, 8)
    assert ver == 1, f"Unexpected BCAST128 version: {ver}"
    expected_len = 16 + node_count * 16
    assert len(data) == expected_len, f"Size mismatch: {len(data)} != 16 + {node_count}*16 ({expected_len})"
    for i in range(node_count):
        op, _fl, _ty, _a, _b, _c = struct.unpack_from("<BBHIII", data, 16 + i * 16)
        assert op <= 31, f"Invalid BCAST opcode {op} at node {i}"
    return node_count


def assert_bcast_binary_rejected(bin_path: Path, label: str):
    try:
        verify_bcast_binary(bin_path)
    except AssertionError:
        return
    raise AssertionError(f"Corrupt/tampered BCAST128 binary ({label}) was unexpectedly accepted!")


def extract_lir_fn_body(lir_txt: str, fn_name: str) -> str:
    marker = f"fn @{fn_name} "
    start = lir_txt.find(marker)
    assert start != -1, f"Function @{fn_name} not found in LIR output:\n{lir_txt[:1000]}"
    end = lir_txt.find("\n}\n", start)
    if end == -1:
        end = len(lir_txt)
    else:
        end += 3
    return lir_txt[start:end]


def write_lf(path: Path, text: str):
    path.write_text(text, encoding="utf-8", newline="\n")


def main():
    if len(sys.argv) < 2:
        print("usage: test_p5a_bcast_lir.py <path/to/dekker1>", file=sys.stderr)
        return 2
    d1 = Path(sys.argv[1]).resolve()
    assert d1.exists(), f"dekker1 not found: {d1}"
    cc = find_c_compiler()
    exe_ext = ".exe" if os.name == "nt" else ""

    with tempfile.TemporaryDirectory(prefix="dekker_p5a_") as td:
        tmp = Path(td)

        # ------------------------------------------------------------------
        # 1. BCAST128 16-byte binary codec, determinism, tamper rejection & SSA LIR
        # ------------------------------------------------------------------
        assert struct.calcsize("<BBHIII") == 16, "BcastNode16 must be exactly 16 bytes"
        sample_valid_bytes = None
        for label, tgt in [
            ("ledger", "compiler/examples/ledger.dk"),
            ("std_core", "std/core/dekker.toml"),
            ("ecs", "showcase/multicore_ecs/dekker.toml"),
            ("bck_rq", "tests/conformance/binchkn/positive/w0_runqueue.bck"),
        ]:
            b1 = tmp / f"{label}_1.bcastbin"
            b2 = tmp / f"{label}_2.bcastbin"
            t1 = tmp / f"{label}.bcast"
            l1 = tmp / f"{label}.lir"

            r1 = run_cmd(d1, "build", tgt, "--emit=bcast-bin", "-o", b1)
            assert r1.returncode == 0, f"build --emit=bcast-bin {label} failed:\n{r1.stdout}\n{r1.stderr}"
            r2 = run_cmd(d1, "build", tgt, "--emit=bcast-bin", "-o", b2)
            assert r2.returncode == 0
            raw1 = b1.read_bytes()
            assert raw1 == b2.read_bytes(), f"BCAST128 binary not deterministic on {label}"
            nc = verify_bcast_binary(b1)
            assert nc > 0, f"Expected >0 BCAST nodes for {label}"
            if sample_valid_bytes is None:
                sample_valid_bytes = raw1

            rt = run_cmd(d1, "build", tgt, "--emit=bcast", "-o", t1)
            assert rt.returncode == 0, f"build --emit=bcast {label} failed:\n{rt.stdout}\n{rt.stderr}"
            assert "; BCAST128 RVSDG v1 (16-byte nodes)" in t1.read_text(encoding="utf-8")

            rl = run_cmd(d1, "build", tgt, "--emit=lir", "-o", l1)
            assert rl.returncode == 0, f"build --emit=lir {label} failed:\n{rl.stdout}\n{rl.stderr}"
            lir_txt = l1.read_text(encoding="utf-8")
            assert "; Dekker Stage 1 Flat SoA SSA LIR v1" in lir_txt
            assert "idom=" in lir_txt

        # Tampered / corrupt BCAST128 binary codec rejection
        assert sample_valid_bytes is not None and len(sample_valid_bytes) >= 32
        tampered_cases = [
            ("bad_magic", b"BCAST999" + sample_valid_bytes[8:]),
            ("bad_version_0", sample_valid_bytes[:8] + struct.pack("<I", 0) + sample_valid_bytes[12:]),
            ("bad_version_2", sample_valid_bytes[:8] + struct.pack("<I", 2) + sample_valid_bytes[12:]),
            ("truncated_header", sample_valid_bytes[:15]),
            ("truncated_payload", sample_valid_bytes[:-1]),
            ("trailing_garbage", sample_valid_bytes + b"\x00"),
            (
                "invalid_opcode",
                sample_valid_bytes[:16] + bytes([255]) + sample_valid_bytes[17:],
            ),
        ]
        for tlabel, tbytes in tampered_cases:
            tp = tmp / f"tampered_{tlabel}.bcastbin"
            tp.write_bytes(tbytes)
            assert_bcast_binary_rejected(tp, tlabel)

        print(
            "[PASS] 1. BCAST128 16B binary round-trip/determinism, tamper rejection "
            f"({len(tampered_cases)} corrupt cases) & SSA LIR emission verified"
        )

        # ------------------------------------------------------------------
        # 2. RVSDG Strata S0..S3, DPS, OMEGA_SIMD, U1 StoreColNT, U5 Trap Elision,
        #    B3/C7 Stripping, Variant Columns (A-B2), Const Kinds (A-B1) & CLI Reset (A-M1)
        # ------------------------------------------------------------------
        rich_dk = tmp / "rich_ir.dk"
        write_lf(
            rich_dk,
            "[ModulePolicy(Environment = Std.Env.Sys, Deterministic = true, NoDynamicGrowth = true, MaxStackBytes = 4096)]\n"
            "namespace Test.RichIr;\n\n"
            "[Static]\n"
            "region Particles[64] {\n"
            "    u32 Pos;\n"
            "    u32 OutStream;\n"
            "    u32 DeadCol;\n"
            "    ghost u32 AuditGhost;\n"
            "}\n\n"
            "u32 DeadHelper(u32 a) {\n"
            "    return a + 7;\n"
            "}\n\n"
            "ghost u32 GhostHelper(u32 a) {\n"
            "    return a + 1;\n"
            "}\n\n"
            "pub u32 SafeInc(u32 x) {\n"
            "    if (x < 100) {\n"
            "        return x + 1;\n"
            "    }\n"
            "    return 100;\n"
            "}\n\n"
            "void Sweep(Particles p, u32 delta, out u32 total) {\n"
            "    u32 acc = 0;\n"
            "    foreach (var e in p) {\n"
            "        u32 v = e.Pos;\n"
            "        e.OutStream = v +% delta;\n"
            "        acc = acc +% v;\n"
            "    }\n"
            "    u32 i = 0;\n"
            "    while (i < 4) {\n"
            "        using var scratch = Arena.Scratch(256);\n"
            "        scratch.AppendByte(65);\n"
            "        acc = acc +% scratch.UsedBytes;\n"
            "        i = i +% 1;\n"
            "    }\n"
            "    total = acc;\n"
            "}\n\n"
            "i32 Main() {\n"
            "    using var p = Particles.Init();\n"
            "    var id = p.Spawn();\n"
            "    if (p.TryGet(id, out var row)) {\n"
            "        row.Pos = SafeInc(10);\n"
            "    }\n"
            "    u32 total = 0;\n"
            "    Sweep(p, 5, out total);\n"
            "    return 0;\n"
            "}\n",
        )

        # Without --prove-elide
        r_ins = run_cmd(d1, "inspect", rich_dk, "--json")
        assert r_ins.returncode == 0, f"inspect rich_ir failed:\n{r_ins.stdout}\n{r_ins.stderr}"
        j_no = json.loads(r_ins.stdout.strip())
        assert j_no["bcast"]["ok"] is True and j_no["bcast"]["node_size_bytes"] == 16
        assert j_no["bcast"]["stripped_fns"] >= 2, f"Expected DeadHelper+GhostHelper stripped: {j_no}"
        assert j_no["bcast"]["stripped_cols"] >= 2, f"Expected DeadCol+AuditGhost stripped: {j_no}"
        assert j_no["bcast"]["omega_simd_nodes"] >= 1, f"Expected OMEGA_SIMD node: {j_no}"
        assert j_no["bcast"]["dps_nodes"] >= 1, f"Expected DPS node: {j_no}"
        assert j_no["lir"]["verify"]["ok"] is True and j_no["lir"]["verify"]["errors"] == 0
        assert j_no["lir"]["stream_stores"] >= 1, f"Expected U1 StoreColNT stream store: {j_no}"
        assert j_no["lir"]["elided_traps"] == 0

        # With --prove-elide (U5 SMT trap elision flows into BCAST ProvenNoTrap -> LIR)
        r_ins_elide = run_cmd(d1, "inspect", rich_dk, "--prove-elide", "--json")
        assert r_ins_elide.returncode == 0, f"inspect --prove-elide failed:\n{r_ins_elide.stdout}\n{r_ins_elide.stderr}"
        j_el = json.loads(r_ins_elide.stdout.strip())
        assert j_el["lir"]["verify"]["ok"] is True
        assert j_el["lir"]["elided_traps"] >= 1, f"Expected >= 1 SMT-elided trap in LIR: {j_el}"

        # Confirm stripped symbols are absent from emitted BCAST & LIR text
        rich_bcast = tmp / "rich.bcast"
        rich_lir = tmp / "rich.lir"
        assert run_cmd(d1, "build", rich_dk, "--emit=bcast", "-o", rich_bcast).returncode == 0
        assert run_cmd(d1, "build", rich_dk, "--emit=lir", "--prove-elide", "-o", rich_lir).returncode == 0
        btxt = rich_bcast.read_text(encoding="utf-8")
        ltxt = rich_lir.read_text(encoding="utf-8")
        for dead in ("DeadHelper", "GhostHelper", "DeadCol", "AuditGhost"):
            assert dead not in btxt, f"Stripped symbol {dead} leaked into BCAST!"
            assert dead not in ltxt, f"Stripped symbol {dead} leaked into LIR!"
        assert "store.col.nt" in ltxt, "Expected U1 store.col.nt in LIR output"
        assert "scratch.mark" in ltxt and "scratch.rewind" in ltxt, "Expected S0 scratch.mark/rewind in LIR"

        # Library mode preserves pub exports while still stripping ghost
        r_ins_lib = run_cmd(d1, "inspect", rich_dk, "--emit=c-lib", "--json")
        assert r_ins_lib.returncode == 0
        j_lib = json.loads(r_ins_lib.stdout.strip())
        assert j_lib["lir"]["verify"]["ok"] is True

        # A-B2: Variant region with live + dead common and payload columns
        variant_dk = tmp / "variant_cols.dk"
        write_lf(
            variant_dk,
            "[ModulePolicy(Environment = Std.Env.Sys, Deterministic = true, NoDynamicGrowth = true, MaxStackBytes = 4096)]\n"
            "namespace Test.VariantCols;\n\n"
            "[Static]\n"
            "variant region Items[32] {\n"
            "    u32 LiveCommon;\n"
            "    u32 DeadCommon;\n"
            "    case KindA {\n"
            "        u32 LivePayloadA;\n"
            "        u32 DeadPayloadA;\n"
            "    }\n"
            "    case KindB {\n"
            "        u32 LivePayloadB;\n"
            "    }\n"
            "}\n\n"
            "u32 EvalItem(in Items it, Id<Items> id) {\n"
            "    if (!it.TryGet(id, out var row)) {\n"
            "        return 0;\n"
            "    }\n"
            "    switch (row.Tag) {\n"
            "        case ItemsTag.KindA: {\n"
            "            return row.LiveCommon +% row.LivePayloadA;\n"
            "        }\n"
            "        case ItemsTag.KindB: {\n"
            "            return row.LiveCommon +% row.LivePayloadB;\n"
            "        }\n"
            "    }\n"
            "}\n\n"
            "i32 Main() {\n"
            "    using var it = Items.Init();\n"
            "    var aId = it.Spawn(ItemsTag.KindA);\n"
            "    var bId = it.Spawn(ItemsTag.KindB);\n"
            "    if (it.TryGet(aId, out var ra)) {\n"
            "        ra.LiveCommon = 10;\n"
            "        ra.LivePayloadA = 22;\n"
            "    }\n"
            "    if (it.TryGet(bId, out var rb)) {\n"
            "        rb.LiveCommon = 100;\n"
            "        rb.LivePayloadB = 55;\n"
            "    }\n"
            "    PrintU64(\"va\", EvalItem(it, aId));\n"
            "    PrintU64(\"vb\", EvalItem(it, bId));\n"
            "    return 0;\n"
            "}\n",
        )
        var_bcast = tmp / "variant_cols.bcast"
        var_lir = tmp / "variant_cols.lir"
        var_c = tmp / "variant_cols.c"
        assert run_cmd(d1, "build", variant_dk, "--emit=bcast", "-o", var_bcast).returncode == 0
        assert run_cmd(d1, "build", variant_dk, "--emit=lir", "-o", var_lir).returncode == 0
        r_var_ins = run_cmd(d1, "inspect", variant_dk, "--json")
        assert r_var_ins.returncode == 0, f"inspect variant_cols failed:\n{r_var_ins.stdout}\n{r_var_ins.stderr}"
        j_var = json.loads(r_var_ins.stdout.strip())
        assert j_var["bcast"]["ok"] is True and j_var["lir"]["verify"]["ok"] is True
        assert j_var["bcast"]["live_cols"] >= 4, f"Expected >=4 live variant cols (Tag+3 live): {j_var}"
        assert j_var["bcast"]["stripped_cols"] >= 2, f"Expected >=2 stripped variant cols: {j_var}"
        vb_txt = var_bcast.read_text(encoding="utf-8")
        vl_txt = var_lir.read_text(encoding="utf-8")
        for live_col in ("Items.LiveCommon", "Items.LivePayloadA", "Items.LivePayloadB", "Items.Tag"):
            assert live_col in vb_txt, f"Live variant column {live_col} was wrongly stripped from BCAST:\n{vb_txt}"
        for dead_col in ("DeadCommon", "DeadPayloadA"):
            assert dead_col not in vb_txt, f"Dead variant column {dead_col} leaked into BCAST!"
            assert dead_col not in vl_txt, f"Dead variant column {dead_col} leaked into LIR!"
        assert run_cmd(d1, "build", variant_dk, var_c).returncode == 0
        out_var = compile_and_run_c11(cc, var_c, tmp / f"variant_cols{exe_ext}")
        assert "va: 32" in out_var and "vb: 155" in out_var, f"Unexpected variant_cols output:\n{out_var}"

        # A-B1: Float / String / Bool constants lowered accurately from BCAST -> LIR
        consts_dk = tmp / "consts_ir.dk"
        write_lf(
            consts_dk,
            "[ModulePolicy(Environment = Std.Env.Sys, Deterministic = true, NoDynamicGrowth = true, MaxStackBytes = 4096)]\n"
            "namespace Test.ConstsIr;\n\n"
            "f64 GetPi() {\n"
            "    return 3.14159;\n"
            "}\n\n"
            "str GetLabel() {\n"
            "    return \"hello_bcast_lir\";\n"
            "}\n\n"
            "bool GetFlag() {\n"
            "    return true;\n"
            "}\n\n"
            "i32 Main() {\n"
            "    f64 p = GetPi();\n"
            "    str s = GetLabel();\n"
            "    bool flag = GetFlag();\n"
            "    if (flag && p > 3.0) {\n"
            "        PrintStr(s);\n"
            "    }\n"
            "    return 0;\n"
            "}\n",
        )
        consts_lir = tmp / "consts_ir.lir"
        assert run_cmd(d1, "build", consts_dk, "--emit=lir", "-o", consts_lir).returncode == 0
        cl_txt = consts_lir.read_text(encoding="utf-8")
        pi_fn = extract_lir_fn_body(cl_txt, "GetPi")
        lbl_fn = extract_lir_fn_body(cl_txt, "GetLabel")
        flg_fn = extract_lir_fn_body(cl_txt, "GetFlag")
        assert "const.f64" in pi_fn and "const.str" not in pi_fn, (
            f"Expected const.f64 in @GetPi LIR (A-B1):\n{pi_fn}"
        )
        assert "const.str" in lbl_fn and "const.f64" not in lbl_fn, (
            f"Expected const.str in @GetLabel LIR (A-B1):\n{lbl_fn}"
        )
        assert "const.i" in flg_fn and "const.f64" not in flg_fn and "const.str" not in flg_fn, (
            f"Expected const.i in @GetFlag LIR (A-B1):\n{flg_fn}"
        )
        r_c_ins = run_cmd(d1, "inspect", consts_dk, "--json")
        assert r_c_ins.returncode == 0
        j_c = json.loads(r_c_ins.stdout.strip())
        assert j_c["bcast"]["ok"] is True and j_c["lir"]["verify"]["ok"] is True
        assert j_c["lir"]["verify"]["errors"] == 0

        # A-M1: CLI `--emit=bcast --emit=c23` resets emitTarget cleanly to C23
        reset_c = tmp / "consts_reset.c"
        r_reset = run_cmd(d1, "build", consts_dk, "--emit=bcast", "--emit=c23", "-o", reset_c)
        assert r_reset.returncode == 0, f"--emit=bcast --emit=c23 failed:\n{r_reset.stdout}\n{r_reset.stderr}"
        reset_txt = reset_c.read_text(encoding="utf-8")
        assert "; BCAST128" not in reset_txt, "--emit=c23 failed to reset emitTarget after --emit=bcast!"
        out_reset = compile_and_run_c11(cc, reset_c, tmp / f"consts_reset{exe_ext}")
        assert "hello_bcast_lir" in out_reset, f"Unexpected consts_reset output:\n{out_reset}"

        print(
            "[PASS] 2. Strata S0..S3, DPS, OMEGA_SIMD, U1 StoreColNT, U5 trap elision, "
            "B3/C7 stripping, variant cols (A-B2), float/str/bool consts (A-B1) & --emit=c23 reset verified"
        )

        # ------------------------------------------------------------------
        # 3. End-to-End Bounded Slab-Backed Dyn<Proto, @G> (Classic .dk)
        #    + Multi-Brand (@A + @B) + Advanced Optional/Region/Struct/Void/Dual-Proto/.Pack
        # ------------------------------------------------------------------
        dyn_dk = tmp / "dyn_classic.dk"
        write_lf(
            dyn_dk,
            "[ModulePolicy(Environment = Std.Env.Sys, Deterministic = true, NoDynamicGrowth = true, MaxStackBytes = 4096)]\n"
            "namespace Test.DynClassic;\n\n"
            "interface Worker {\n"
            "    u32 Score(u32 bonus);\n"
            "}\n\n"
            "[Static]\n"
            "region Alpha[8] {\n"
            "    u32 Weight;\n"
            "}\n\n"
            "[Static]\n"
            "region Beta[8] {\n"
            "    u32 Power;\n"
            "}\n\n"
            "implement Worker for Alpha {\n"
            "    u32 Score(Id<Alpha> id, u32 bonus) {\n"
            "        if (self.TryGet(id, out var e)) {\n"
            "            return e.Weight +% bonus;\n"
            "        }\n"
            "        return 0;\n"
            "    }\n"
            "}\n\n"
            "implement Worker for Beta {\n"
            "    u32 Score(Id<Beta> id, u32 bonus) {\n"
            "        if (self.TryGet(id, out var e)) {\n"
            "            return (e.Power *% 2) +% bonus;\n"
            "        }\n"
            "        return 0;\n"
            "    }\n"
            "}\n\n"
            "u32 EvalOne(Dyn<Worker, @G> h, in Alpha a, in Beta b, u32 bonus) {\n"
            "    return h.Score(bonus);\n"
            "}\n\n"
            "i32 Main() {\n"
            "    using var a = Alpha.Init();\n"
            "    using var b = Beta.Init();\n"
            "    var aid = a.Spawn();\n"
            "    if (a.TryGet(aid, out var ra)) {\n"
            "        ra.Weight = 30;\n"
            "    }\n"
            "    var bid = b.Spawn();\n"
            "    if (b.TryGet(bid, out var rb)) {\n"
            "        rb.Power = 25;\n"
            "    }\n"
            "    Dyn<Worker, @G> h1 = DynPack<Worker, @G>(a, aid);\n"
            "    Dyn<Worker, @G> h2 = DynPack<Worker, @G>(b, bid);\n"
            "    u32 s1 = EvalOne(h1, a, b, 5);\n"
            "    u32 s2 = EvalOne(h2, a, b, 7);\n"
            "    u32 same = 0;\n"
            "    if (h1 == h1 && h1 != h2) {\n"
            "        same = 1;\n"
            "    }\n"
            "    PrintU64(\"s1\", s1);\n"
            "    PrintU64(\"s2\", s2);\n"
            "    PrintU64(\"eq\", same);\n"
            "    return 0;\n"
            "}\n",
        )

        dyn_c = tmp / "dyn_classic.c"
        r_dyn_b = run_cmd(d1, "build", dyn_dk, dyn_c)
        assert r_dyn_b.returncode == 0, f"build dyn_classic.dk failed:\n{r_dyn_b.stdout}\n{r_dyn_b.stderr}"
        dyn_c_txt = dyn_c.read_text(encoding="utf-8")
        assert "_Static_assert(sizeof(DkDynHandle) == 8u" in dyn_c_txt, "Missing 8B DkDynHandle _Static_assert"
        assert "malloc(" not in dyn_c_txt, "Zero malloc law violated in Dyn C23 output!"
        out_dk = compile_and_run_c11(cc, dyn_c, tmp / f"dyn_classic{exe_ext}")
        assert "s1: 35" in out_dk and "s2: 57" in out_dk and "eq: 1" in out_dk, f"Unexpected dyn_classic output:\n{out_dk}"

        r_dyn_ins = run_cmd(d1, "inspect", dyn_dk, "--json")
        assert r_dyn_ins.returncode == 0, f"inspect dyn_classic.dk failed:\n{r_dyn_ins.stdout}\n{r_dyn_ins.stderr}"
        j_dyn = json.loads(r_dyn_ins.stdout.strip())
        assert j_dyn["bcast"]["ok"] is True and j_dyn["lir"]["verify"]["ok"] is True
        assert len(j_dyn["bcast"]["dyn_tables"]) == 1
        assert j_dyn["bcast"]["dyn_tables"][0]["proto"] == "Worker"
        assert j_dyn["bcast"]["dyn_tables"][0]["impl_count"] == 2
        assert j_dyn["bcast"]["dyn_calls"] >= 1

        # 3b. Multi-brand (@A + @B) dispatch in a single Classic .dk module
        mb_dk = tmp / "dyn_multibrand.dk"
        write_lf(
            mb_dk,
            "[ModulePolicy(Environment = Std.Env.Sys, Deterministic = true, NoDynamicGrowth = true, MaxStackBytes = 4096)]\n"
            "namespace Test.DynMultiBrand;\n\n"
            "interface Worker {\n"
            "    u32 Score(u32 bonus);\n"
            "}\n\n"
            "[Static]\n"
            "region Alpha[8] {\n"
            "    u32 Weight;\n"
            "}\n\n"
            "[Static]\n"
            "region Beta[8] {\n"
            "    u32 Power;\n"
            "}\n\n"
            "implement Worker for Alpha {\n"
            "    u32 Score(Id<Alpha> id, u32 bonus) {\n"
            "        if (self.TryGet(id, out var e)) {\n"
            "            return e.Weight +% bonus;\n"
            "        }\n"
            "        return 0;\n"
            "    }\n"
            "}\n\n"
            "implement Worker for Beta {\n"
            "    u32 Score(Id<Beta> id, u32 bonus) {\n"
            "        if (self.TryGet(id, out var e)) {\n"
            "            return (e.Power *% 2) +% bonus;\n"
            "        }\n"
            "        return 0;\n"
            "    }\n"
            "}\n\n"
            "u32 EvalA(Dyn<Worker, @A> h, in Alpha a, in Beta b, u32 bonus) {\n"
            "    return h.Score(bonus);\n"
            "}\n\n"
            "u32 EvalB(Dyn<Worker, @B> h, in Alpha a, in Beta b, u32 bonus) {\n"
            "    return h.Score(bonus);\n"
            "}\n\n"
            "i32 Main() {\n"
            "    using var a1 = Alpha.Init();\n"
            "    using var b1 = Beta.Init();\n"
            "    using var a2 = Alpha.Init();\n"
            "    using var b2 = Beta.Init();\n"
            "    var aid1 = a1.Spawn();\n"
            "    if (a1.TryGet(aid1, out var ra1)) {\n"
            "        ra1.Weight = 10;\n"
            "    }\n"
            "    var bid1 = b1.Spawn();\n"
            "    if (b1.TryGet(bid1, out var rb1)) {\n"
            "        rb1.Power = 20;\n"
            "    }\n"
            "    var aid2 = a2.Spawn();\n"
            "    if (a2.TryGet(aid2, out var ra2)) {\n"
            "        ra2.Weight = 100;\n"
            "    }\n"
            "    var bid2 = b2.Spawn();\n"
            "    if (b2.TryGet(bid2, out var rb2)) {\n"
            "        rb2.Power = 200;\n"
            "    }\n"
            "    Dyn<Worker, @A> ha1 = DynPack<Worker, @A>(a1, aid1);\n"
            "    Dyn<Worker, @A> ha2 = DynPack<Worker, @A>(b1, bid1);\n"
            "    Dyn<Worker, @B> hb1 = DynPack<Worker, @B>(a2, aid2);\n"
            "    Dyn<Worker, @B> hb2 = DynPack<Worker, @B>(b2, bid2);\n"
            "    u32 eqOk = 0;\n"
            "    if (ha1 == ha1 && ha1 != ha2 && hb1 == hb1 && hb1 != hb2) {\n"
            "        eqOk = 1;\n"
            "    }\n"
            "    PrintU64(\"a1\", EvalA(ha1, a1, b1, 1));\n"
            "    PrintU64(\"a2\", EvalA(ha2, a1, b1, 2));\n"
            "    PrintU64(\"b1\", EvalB(hb1, a2, b2, 3));\n"
            "    PrintU64(\"b2\", EvalB(hb2, a2, b2, 4));\n"
            "    PrintU64(\"eq\", eqOk);\n"
            "    return 0;\n"
            "}\n",
        )
        mb_dk_c = tmp / "dyn_multibrand.c"
        r_mb_dk = run_cmd(d1, "build", mb_dk, mb_dk_c)
        assert r_mb_dk.returncode == 0, f"build dyn_multibrand.dk failed:\n{r_mb_dk.stdout}\n{r_mb_dk.stderr}"
        out_mb_dk = compile_and_run_c11(cc, mb_dk_c, tmp / f"dyn_multibrand{exe_ext}")
        for tok in ("a1: 11", "a2: 42", "b1: 103", "b2: 404", "eq: 1"):
            assert tok in out_mb_dk, f"Missing {tok!r} in dyn_multibrand.dk output:\n{out_mb_dk}"
        r_mb_ins = run_cmd(d1, "inspect", mb_dk, "--json")
        assert r_mb_ins.returncode == 0
        j_mb = json.loads(r_mb_ins.stdout.strip())
        assert j_mb["bcast"]["ok"] is True and j_mb["lir"]["verify"]["ok"] is True
        assert len(j_mb["bcast"]["dyn_tables"]) == 2, f"Expected 2 brand tables (@A,@B): {j_mb}"

        # 3c. Advanced Classic .dk Dyn suite:
        #     Dyn<Worker, @G>? optional + `is some var x`, region column Queue.Task,
        #     struct Box.Item, void returning Sink.Bump, dual-interface Alpha (ProtoA.Run + ProtoB.Run),
        #     and Dyn<Proto, @G>.Pack(...) syntax
        adv_dk = tmp / "dyn_advanced.dk"
        write_lf(
            adv_dk,
            "[ModulePolicy(Environment = Std.Env.Sys, Deterministic = true, NoDynamicGrowth = true, MaxStackBytes = 4096)]\n"
            "namespace Test.DynAdvanced;\n\n"
            "interface Worker {\n"
            "    u32 Score(u32 bonus);\n"
            "}\n\n"
            "interface ProtoA {\n"
            "    u32 Run(u32 x);\n"
            "}\n\n"
            "interface ProtoB {\n"
            "    u32 Run(u32 x);\n"
            "}\n\n"
            "interface Sink {\n"
            "    void Bump(u32 delta);\n"
            "}\n\n"
            "[Static]\n"
            "region Alpha[8] {\n"
            "    u32 Weight;\n"
            "}\n\n"
            "[Static]\n"
            "region Beta[8] {\n"
            "    u32 Power;\n"
            "}\n\n"
            "[Static]\n"
            "region Queue[8] {\n"
            "    Dyn<Worker, @G> Task;\n"
            "}\n\n"
            "struct Box {\n"
            "    Dyn<Worker, @G> Item;\n"
            "    u32 Extra;\n"
            "}\n\n"
            "implement Worker for Alpha {\n"
            "    u32 Score(Id<Alpha> id, u32 bonus) {\n"
            "        if (self.TryGet(id, out var e)) {\n"
            "            return e.Weight +% bonus;\n"
            "        }\n"
            "        return 0;\n"
            "    }\n"
            "}\n\n"
            "implement Worker for Beta {\n"
            "    u32 Score(Id<Beta> id, u32 bonus) {\n"
            "        if (self.TryGet(id, out var e)) {\n"
            "            return (e.Power *% 2) +% bonus;\n"
            "        }\n"
            "        return 0;\n"
            "    }\n"
            "}\n\n"
            "implement ProtoA for Alpha {\n"
            "    u32 Run(Id<Alpha> id, u32 x) {\n"
            "        if (self.TryGet(id, out var e)) {\n"
            "            return e.Weight +% x;\n"
            "        }\n"
            "        return 0;\n"
            "    }\n"
            "}\n\n"
            "implement ProtoB for Alpha {\n"
            "    u32 Run(Id<Alpha> id, u32 x) {\n"
            "        if (self.TryGet(id, out var e)) {\n"
            "            return (e.Weight *% 10) +% x;\n"
            "        }\n"
            "        return 0;\n"
            "    }\n"
            "}\n\n"
            "implement Sink for Alpha {\n"
            "    void Bump(Id<Alpha> id, u32 delta) {\n"
            "        if (self.TryGet(id, out var e)) {\n"
            "            e.Weight = e.Weight +% delta;\n"
            "        }\n"
            "    }\n"
            "}\n\n"
            "implement Sink for Beta {\n"
            "    void Bump(Id<Beta> id, u32 delta) {\n"
            "        if (self.TryGet(id, out var e)) {\n"
            "            e.Power = e.Power +% (delta *% 2);\n"
            "        }\n"
            "    }\n"
            "}\n\n"
            "Dyn<Worker, @G>? MaybeWorker(bool flag, in Alpha a, Id<Alpha> aid) {\n"
            "    if (flag) {\n"
            "        return Dyn<Worker, @G>.Pack(a, aid);\n"
            "    }\n"
            "    return none;\n"
            "}\n\n"
            "u32 RunWorker(Dyn<Worker, @G> h, in Alpha a, in Beta b, u32 bonus) {\n"
            "    return h.Score(bonus);\n"
            "}\n\n"
            "void DoBump(Dyn<Sink, @G> s, Alpha a, Beta b, u32 delta) {\n"
            "    s.Bump(delta);\n"
            "}\n\n"
            "u32 RunA(Dyn<ProtoA, @G> p, in Alpha a, u32 x) {\n"
            "    return p.Run(x);\n"
            "}\n\n"
            "u32 RunB(Dyn<ProtoB, @G> p, in Alpha a, u32 x) {\n"
            "    return p.Run(x);\n"
            "}\n\n"
            "i32 Main() {\n"
            "    using var a = Alpha.Init();\n"
            "    using var b = Beta.Init();\n"
            "    using var q = Queue.Init();\n"
            "    var aid = a.Spawn();\n"
            "    if (a.TryGet(aid, out var ra)) {\n"
            "        ra.Weight = 12;\n"
            "    }\n"
            "    var bid = b.Spawn();\n"
            "    if (b.TryGet(bid, out var rb)) {\n"
            "        rb.Power = 7;\n"
            "    }\n"
            "    Dyn<Sink, @G> sa = Dyn<Sink, @G>.Pack(a, aid);\n"
            "    Dyn<Sink, @G> sb = Dyn<Sink, @G>.Pack(b, bid);\n"
            "    DoBump(sa, a, b, 3);\n"
            "    DoBump(sb, a, b, 4);\n"
            "    Dyn<Worker, @G>? optHit = MaybeWorker(true, a, aid);\n"
            "    Dyn<Worker, @G>? optMiss = MaybeWorker(false, a, aid);\n"
            "    u32 optScore = 0;\n"
            "    if (optHit is some var x) {\n"
            "        optScore = x.Score(5);\n"
            "    }\n"
            "    u32 missHit = 0;\n"
            "    if (optMiss is some var y) {\n"
            "        missHit = y.Score(1);\n"
            "    }\n"
            "    var qid = q.Spawn();\n"
            "    Dyn<Worker, @G> hA = Dyn<Worker, @G>.Pack(a, aid);\n"
            "    Dyn<Worker, @G> hB = Dyn<Worker, @G>.Pack(b, bid);\n"
            "    if (q.TryGet(qid, out var qr)) {\n"
            "        qr.Task = hA;\n"
            "    }\n"
            "    u32 qScore = 0;\n"
            "    if (q.TryGet(qid, out var qr2)) {\n"
            "        Dyn<Worker, @G> pulled = qr2.Task;\n"
            "        qScore = RunWorker(pulled, a, b, 2);\n"
            "    }\n"
            "    Box bx = Box { Item = hB, Extra = 10 };\n"
            "    u32 bScore = RunWorker(bx.Item, a, b, bx.Extra);\n"
            "    Dyn<ProtoA, @G> pa = Dyn<ProtoA, @G>.Pack(a, aid);\n"
            "    Dyn<ProtoB, @G> pb = Dyn<ProtoB, @G>.Pack(a, aid);\n"
            "    u32 raVal = RunA(pa, a, 3);\n"
            "    u32 rbVal = RunB(pb, a, 3);\n"
            "    PrintU64(\"opt\", optScore);\n"
            "    PrintU64(\"miss\", missHit);\n"
            "    PrintU64(\"q\", qScore);\n"
            "    PrintU64(\"box\", bScore);\n"
            "    PrintU64(\"pa\", raVal);\n"
            "    PrintU64(\"pb\", rbVal);\n"
            "    return 0;\n"
            "}\n",
        )
        adv_c = tmp / "dyn_advanced.c"
        r_adv = run_cmd(d1, "build", adv_dk, adv_c)
        assert r_adv.returncode == 0, f"build dyn_advanced.dk failed:\n{r_adv.stdout}\n{r_adv.stderr}"
        adv_c_txt = adv_c.read_text(encoding="utf-8")
        assert "malloc(" not in adv_c_txt, "Zero malloc law violated in dyn_advanced.c!"
        out_adv = compile_and_run_c11(cc, adv_c, tmp / f"dyn_advanced{exe_ext}")
        for tok in ("opt: 20", "miss: 0", "q: 17", "box: 40", "pa: 18", "pb: 153"):
            assert tok in out_adv, f"Missing {tok!r} in dyn_advanced.dk output:\n{out_adv}"
        r_adv_ins = run_cmd(d1, "inspect", adv_dk, "--json")
        assert r_adv_ins.returncode == 0
        j_adv = json.loads(r_adv_ins.stdout.strip())
        assert j_adv["bcast"]["ok"] is True and j_adv["lir"]["verify"]["ok"] is True
        assert len(j_adv["bcast"]["dyn_tables"]) == 4, f"Expected 4 Dyn tables in dyn_advanced: {j_adv}"
        print(
            "[PASS] 3. Classic .dk Dyn<Worker, @G>, multi-brand (@A+@B), optional Dyn?, "
            "region/struct storage, void method, dual-interface Run & .Pack verified natively"
        )

        # ------------------------------------------------------------------
        # 4. End-to-End Bounded Slab-Backed Dyn[Proto @G] (Clean .bck)
        #    + Multi-Brand (@A + @B) + Runtime Stale-Link Trap
        # ------------------------------------------------------------------
        dyn_bck = tmp / "dyn_clean.bck"
        write_lf(
            dyn_bck,
            "@profile(systems)\n"
            "module test.dyn_clean\n\n"
            "effect Scorer {\n"
            "    fn Score(bonus : u32) -> u32\n"
            "}\n\n"
            "schema Fast {\n"
            "    Base : u32\n"
            "}\n\n"
            "schema Heavy {\n"
            "    Scale : u32\n"
            "}\n\n"
            "implement Scorer for Fast {\n"
            "    fn Score(bonus : u32) -> u32 {\n"
            "        return self.Base + bonus\n"
            "    }\n"
            "}\n\n"
            "implement Scorer for Heavy {\n"
            "    fn Score(bonus : u32) -> u32 {\n"
            "        return self.Scale * 3 + bonus\n"
            "    }\n"
            "}\n\n"
            "fn EvalDyn(h : Dyn[Scorer @G], fPool : topology[Fast, 8] @G, hPool : topology[Heavy, 8] @G, bonus : u32) -> u32 {\n"
            "    return h.Score(bonus)\n"
            "}\n\n"
            "fn main() -> i32 {\n"
            "    var fPool : topology[Fast, 8] @G := topology_new[Fast, 8]()\n"
            "    var hPool : topology[Heavy, 8] @G := topology_new[Heavy, 8]()\n"
            "    let fl := fPool.mint(Fast(@Base 20))\n"
            "    let hl := hPool.mint(Heavy(@Scale 10))\n"
            "    let d1 : Dyn[Scorer @G] := DynPack[Scorer @G](fPool, fl)\n"
            "    let d2 : Dyn[Scorer @G] := Dyn[Scorer @G].Pack(hPool, hl)\n"
            "    let r1 : u32 := EvalDyn(d1, fPool, hPool, 4)\n"
            "    let r2 : u32 := EvalDyn(d2, fPool, hPool, 6)\n"
            "    when r1 == 24 and r2 == 36 and d1 == d1 and d1 != d2 => {\n"
            "        return 0\n"
            "    }\n"
            "    return 1\n"
            "}\n",
        )

        dyn_bck_c = tmp / "dyn_clean.c"
        r_bck_b = run_cmd(d1, "build", dyn_bck, dyn_bck_c)
        assert r_bck_b.returncode == 0, f"build dyn_clean.bck failed:\n{r_bck_b.stdout}\n{r_bck_b.stderr}"
        bck_c_txt = dyn_bck_c.read_text(encoding="utf-8")
        assert "_Static_assert(sizeof(DkDynLink) == 16u" in bck_c_txt, "Missing 16B DkDynLink _Static_assert"
        assert "malloc(" not in bck_c_txt, "Zero malloc law violated in .bck Dyn C23 output!"
        compile_and_run_c11(cc, dyn_bck_c, tmp / f"dyn_clean{exe_ext}")

        r_bck_ins = run_cmd(d1, "inspect", dyn_bck, "--json")
        assert r_bck_ins.returncode == 0, f"inspect dyn_clean.bck failed:\n{r_bck_ins.stdout}\n{r_bck_ins.stderr}"
        j_bck = json.loads(r_bck_ins.stdout.strip())
        assert j_bck["bcast"]["ok"] is True and j_bck["lir"]["verify"]["ok"] is True
        assert len(j_bck["bcast"]["dyn_tables"]) == 1
        assert j_bck["bcast"]["dyn_tables"][0]["impl_count"] == 2

        # 4b. Multi-brand (@A + @B) dispatch in a single Clean .bck module & function
        mb_bck = tmp / "dyn_multibrand.bck"
        write_lf(
            mb_bck,
            "@profile(systems)\n"
            "module test.dyn_multibrand_bck\n\n"
            "effect Scorer {\n"
            "    fn Score(bonus : u32) -> u32\n"
            "}\n\n"
            "schema Fast {\n"
            "    Base : u32\n"
            "}\n\n"
            "schema Heavy {\n"
            "    Scale : u32\n"
            "}\n\n"
            "implement Scorer for Fast {\n"
            "    fn Score(bonus : u32) -> u32 {\n"
            "        return self.Base + bonus\n"
            "    }\n"
            "}\n\n"
            "implement Scorer for Heavy {\n"
            "    fn Score(bonus : u32) -> u32 {\n"
            "        return self.Scale * 3 + bonus\n"
            "    }\n"
            "}\n\n"
            "fn EvalBoth(\n"
            "    ha : Dyn[Scorer @A],\n"
            "    hb : Dyn[Scorer @B],\n"
            "    fPoolA : topology[Fast, 8] @A,\n"
            "    hPoolA : topology[Heavy, 8] @A,\n"
            "    fPoolB : topology[Fast, 8] @B,\n"
            "    hPoolB : topology[Heavy, 8] @B,\n"
            ") -> u32 {\n"
            "    return ha.Score(1) + hb.Score(2)\n"
            "}\n\n"
            "fn main() -> i32 {\n"
            "    var fPoolA : topology[Fast, 8] @A := topology_new[Fast, 8]()\n"
            "    var hPoolA : topology[Heavy, 8] @A := topology_new[Heavy, 8]()\n"
            "    var fPoolB : topology[Fast, 8] @B := topology_new[Fast, 8]()\n"
            "    var hPoolB : topology[Heavy, 8] @B := topology_new[Heavy, 8]()\n"
            "    let fla := fPoolA.mint(Fast(@Base 10))\n"
            "    let hla := hPoolA.mint(Heavy(@Scale 5))\n"
            "    let flb := fPoolB.mint(Fast(@Base 100))\n"
            "    let hlb := hPoolB.mint(Heavy(@Scale 20))\n"
            "    let da1 : Dyn[Scorer @A] := DynPack[Scorer @A](fPoolA, fla)\n"
            "    let da2 : Dyn[Scorer @A] := DynPack[Scorer @A](hPoolA, hla)\n"
            "    let db1 : Dyn[Scorer @B] := DynPack[Scorer @B](fPoolB, flb)\n"
            "    let db2 : Dyn[Scorer @B] := DynPack[Scorer @B](hPoolB, hlb)\n"
            "    let r1 : u32 := EvalBoth(da1, db1, fPoolA, hPoolA, fPoolB, hPoolB)\n"
            "    let r2 : u32 := EvalBoth(da2, db2, fPoolA, hPoolA, fPoolB, hPoolB)\n"
            "    when r1 == 113 and r2 == 78 and da1 != da2 and db1 != db2 => {\n"
            "        return 0\n"
            "    }\n"
            "    return 1\n"
            "}\n",
        )
        mb_bck_c = tmp / "dyn_multibrand_bck.c"
        r_mb_bck = run_cmd(d1, "build", mb_bck, mb_bck_c)
        assert r_mb_bck.returncode == 0, f"build dyn_multibrand.bck failed:\n{r_mb_bck.stdout}\n{r_mb_bck.stderr}"
        compile_and_run_c11(cc, mb_bck_c, tmp / f"dyn_multibrand_bck{exe_ext}")
        r_mb_bck_ins = run_cmd(d1, "inspect", mb_bck, "--json")
        assert r_mb_bck_ins.returncode == 0
        j_mb_bck = json.loads(r_mb_bck_ins.stdout.strip())
        assert j_mb_bck["bcast"]["ok"] is True and j_mb_bck["lir"]["verify"]["ok"] is True
        assert len(j_mb_bck["bcast"]["dyn_tables"]) == 2, f"Expected 2 brand tables in .bck: {j_mb_bck}"

        # 4c. Runtime stale-link trap on Clean .bck Dyn[Scorer @G] (`fPool.destroy(fl)` -> `d1.Score(1)` traps!)
        stale_bck = tmp / "dyn_stale_trap.bck"
        write_lf(
            stale_bck,
            "@profile(systems)\n"
            "module test.dyn_stale_trap\n\n"
            "effect Scorer {\n"
            "    fn Score(bonus : u32) -> u32\n"
            "}\n\n"
            "schema Fast {\n"
            "    Base : u32\n"
            "}\n\n"
            "implement Scorer for Fast {\n"
            "    fn Score(bonus : u32) -> u32 {\n"
            "        return self.Base + bonus\n"
            "    }\n"
            "}\n\n"
            "fn EvalDyn(h : Dyn[Scorer @G], fPool : topology[Fast, 8] @G, bonus : u32) -> u32 {\n"
            "    return h.Score(bonus)\n"
            "}\n\n"
            "fn main() -> i32 {\n"
            "    var fPool : topology[Fast, 8] @G := topology_new[Fast, 8]()\n"
            "    let fl := fPool.mint(Fast(@Base 20))\n"
            "    let d1 : Dyn[Scorer @G] := DynPack[Scorer @G](fPool, fl)\n"
            "    fPool.destroy(fl)\n"
            "    let r1 : u32 := EvalDyn(d1, fPool, 1)\n"
            "    when r1 == 21 => {\n"
            "        return 0\n"
            "    }\n"
            "    return 0\n"
            "}\n",
        )
        stale_bck_c = tmp / "dyn_stale_trap.c"
        r_stale_b = run_cmd(d1, "build", stale_bck, stale_bck_c)
        assert r_stale_b.returncode == 0, f"build dyn_stale_trap.bck failed:\n{r_stale_b.stdout}\n{r_stale_b.stderr}"
        compile_and_run_c11_expect_trap(
            cc,
            stale_bck_c,
            tmp / f"dyn_stale_trap{exe_ext}",
            expect_substr="E_STALE_LINK",
        )
        print(
            "[PASS] 4. Clean .bck Dyn[Scorer @G], multi-brand (@A+@B) & runtime stale-link trap "
            "(fPool.destroy -> E_STALE_LINK) verified natively"
        )

        # ------------------------------------------------------------------
        # 5. Negative Fail-Closed Dyn & CLI Corpus (.dk + .bck)
        # ------------------------------------------------------------------
        dk_worker_hdr = (
            "namespace Neg;\n"
            "interface Worker { u32 Score(u32 bonus); }\n"
            "[Static]\n"
            "region Alpha[8] { u32 Weight; }\n"
            "implement Worker for Alpha {\n"
            "    u32 Score(Id<Alpha> id, u32 bonus) {\n"
            "        if (self.TryGet(id, out var e)) { return e.Weight +% bonus; }\n"
            "        return 0;\n"
            "    }\n"
            "}\n"
        )
        bck_scorer_hdr = (
            "@profile(systems)\n"
            "module neg\n"
            "effect Scorer { fn Score(bonus : u32) -> u32 }\n"
            "schema Fast { Base : u32 }\n"
            "schema Heavy { Scale : u32 }\n"
            "implement Scorer for Fast { fn Score(bonus : u32) -> u32 { return self.Base + bonus } }\n"
            "implement Scorer for Heavy { fn Score(bonus : u32) -> u32 { return self.Scale + bonus } }\n"
        )

        neg_cases = [
            # Baseline Wave 1 cases
            (
                "neg_lower_dyn.dk",
                "namespace Neg;\nvoid F() { dyn x = 1; }\n",
                "DK-T007",
            ),
            (
                "neg_unknown_proto.dk",
                "namespace Neg;\nvoid F(Dyn<NoSuchProto, @G> h) { }\n",
                "DK-E220",
            ),
            (
                "neg_missing_brand.dk",
                "namespace Neg;\ninterface P { u32 Run(); }\n[Static]\nregion R[4] { u32 X; }\nimplement P for R { u32 Run() { return self.X; } }\nvoid F(Dyn<P> h) { }\n",
                "DK-E330",
            ),
            (
                "neg_brand_mismatch.dk",
                "namespace Neg;\ninterface P { u32 Run(); }\n[Static]\nregion R[4] { u32 X; }\nimplement P for R { u32 Run() { return self.X; } }\nvoid TakeB(Dyn<P, @B> h) { }\nvoid F(Dyn<P, @A> h) { TakeB(h); }\n",
                "DK-E330",
            ),
            (
                "neg_zero_impls.dk",
                "namespace Neg;\ninterface EmptyP { u32 Run(); }\nvoid F(Dyn<EmptyP, @G> h) { }\n",
                "DK-E307",
            ),
            (
                "neg_unimpl_pack.dk",
                "namespace Neg;\ninterface P { u32 Run(); }\n[Static]\nregion Good[4] { u32 X; }\n[Static]\nregion Bad[4] { u32 Y; }\nimplement P for Good { u32 Run() { return self.X; } }\nvoid F(Bad b, Id<Bad> id) { Dyn<P, @G> h = DynPack<P, @G>(b, id); }\n",
                "DK-E307",
            ),
            (
                "neg_bad_method.dk",
                "namespace Neg;\ninterface P { u32 Run(); }\n[Static]\nregion Good[4] { u32 X; }\nimplement P for Good { u32 Run() { return self.X; } }\nvoid F(Dyn<P, @G> h) { h.NoSuch(); }\n",
                "DK-E307",
            ),
            (
                "neg_forge_int.dk",
                "namespace Neg;\ninterface P { u32 Run(); }\n[Static]\nregion Good[4] { u32 X; }\nimplement P for Good { u32 Run() { return self.X; } }\nvoid F() { Dyn<P, @G> h = 1; }\n",
                "DK-E328",
            ),
            (
                "neg_arith.dk",
                "namespace Neg;\ninterface P { u32 Run(); }\n[Static]\nregion Good[4] { u32 X; }\nimplement P for Good { u32 Run() { return self.X; } }\nvoid F(Dyn<P, @G> h) { var y = h + 1; }\n",
                "DK-E328",
            ),
            (
                "neg_lower_dyn.bck",
                "module neg\nfn F(x : dyn) -> u32 {\n    return 0\n}\n",
                "DK-T007",
            ),
            (
                "neg_unknown_proto.bck",
                "module neg\nfn F(h : Dyn[Missing @G]) -> u32 {\n    return 0\n}\n",
                "DK-E220",
            ),
            (
                "neg_brand_mismatch.bck",
                "module neg\neffect P { fn Run() -> u32 }\nschema S { X : u32 }\nimplement P for S { fn Run() -> u32 { return self.X } }\nfn TakeB(h : Dyn[P @B]) -> u32 { return 0 }\nfn F(h : Dyn[P @A]) -> u32 { return TakeB(h) }\n",
                "DK-E330",
            ),
            (
                "neg_forge.bck",
                "module neg\neffect P { fn Run() -> u32 }\nschema S { X : u32 }\nimplement P for S { fn Run() -> u32 { return self.X } }\nfn F() -> u32 {\n    let h : Dyn[P @G] := 42\n    return 0\n}\n",
                "DK-E328",
            ),
            # Wave 2: Cross-brand == / != rejected with DK-E330 in BOTH .dk and .bck
            (
                "neg_dk_xbrand_eq.dk",
                dk_worker_hdr + "void F(Dyn<Worker, @A> ha, Dyn<Worker, @B> hb) { bool b = (ha == hb); }\n",
                "DK-E330",
            ),
            (
                "neg_dk_xbrand_ne.dk",
                dk_worker_hdr + "void F(Dyn<Worker, @A> ha, Dyn<Worker, @B> hb) { bool b = (ha != hb); }\n",
                "DK-E330",
            ),
            (
                "neg_bck_xbrand_eq.bck",
                bck_scorer_hdr + "fn F(ha : Dyn[Scorer @A], hb : Dyn[Scorer @B]) -> bool {\n    let b : bool := ha == hb\n    return b\n}\n",
                "DK-E330",
            ),
            (
                "neg_bck_xbrand_ne.bck",
                bck_scorer_hdr + "fn F(ha : Dyn[Scorer @A], hb : Dyn[Scorer @B]) -> bool {\n    let b : bool := ha != hb\n    return b\n}\n",
                "DK-E330",
            ),
            # Wave 2: DK-E328 unforgeability — field read & write on Dyn (.dk + .bck)
            (
                "neg_dk_field_read_slot.dk",
                dk_worker_hdr + "void F(Dyn<Worker, @G> h) { var x = h.slot_id; }\n",
                "DK-E328",
            ),
            (
                "neg_dk_field_write_tag.dk",
                dk_worker_hdr + "void F(in Alpha a, Id<Alpha> aid) { Dyn<Worker, @G> h = DynPack<Worker, @G>(a, aid); h.tag = 2; }\n",
                "DK-E328",
            ),
            (
                "neg_dk_field_write_brand.dk",
                dk_worker_hdr + "void F(in Alpha a, Id<Alpha> aid) { Dyn<Worker, @G> h = DynPack<Worker, @G>(a, aid); h.brand_id = 0; }\n",
                "DK-E328",
            ),
            (
                "neg_bck_field_read_slot.bck",
                bck_scorer_hdr + "fn F(d : Dyn[Scorer @G]) -> u32 {\n    let x := d.slot\n    return 0\n}\n",
                "DK-E328",
            ),
            (
                "neg_bck_field_write_tag.bck",
                bck_scorer_hdr + "fn F(fPool : topology[Fast, 8] @G, fl : Link[Fast @G]) -> u32 {\n    var d : Dyn[Scorer @G] := DynPack[Scorer @G](fPool, fl)\n    d.tag <- 2\n    return 0\n}\n",
                "DK-E328",
            ),
            (
                "neg_bck_tilde_arrow.bck",
                bck_scorer_hdr + "fn F(d : Dyn[Scorer @G]) -> u32 {\n    let x := d ~> slot\n    return 0\n}\n",
                "DK-E328",
            ),
            # Wave 2: DK-E328 unforgeability — numeric casts (.dk + .bck)
            (
                "neg_dk_provento_u32.dk",
                dk_worker_hdr + "void F(Dyn<Worker, @G> h) { u32 x = h.ProvenTo<u32>(); }\n",
                "DK-E328",
            ),
            (
                "neg_dk_provento_dyn.dk",
                dk_worker_hdr + "void F() { Dyn<Worker, @G> h = 1.ProvenTo<Dyn<Worker, @G>>(); }\n",
                "DK-E328",
            ),
            (
                "neg_bck_cast_u32.bck",
                bck_scorer_hdr + "fn F(d : Dyn[Scorer @G]) -> u32 {\n    let x : u32 := u32(d)\n    return x\n}\n",
                "DK-E328",
            ),
            # Wave 2: DK-E328 unforgeability — compound assign, logical ops, bool coerce, struct/ctor forge
            (
                "neg_dk_compound_int.dk",
                dk_worker_hdr + "void F(in Alpha a, Id<Alpha> aid) { Dyn<Worker, @G> h = DynPack<Worker, @G>(a, aid); h += 1; }\n",
                "DK-E328",
            ),
            (
                "neg_dk_compound_dyn.dk",
                dk_worker_hdr + "void F(in Alpha a, Id<Alpha> aid) { Dyn<Worker, @G> h1 = DynPack<Worker, @G>(a, aid); Dyn<Worker, @G> h2 = DynPack<Worker, @G>(a, aid); h1 += h2; }\n",
                "DK-E328",
            ),
            (
                "neg_bck_compound_int.bck",
                bck_scorer_hdr + "fn F(fPool : topology[Fast, 8] @G, fl : Link[Fast @G]) -> u32 {\n    var d1 : Dyn[Scorer @G] := DynPack[Scorer @G](fPool, fl)\n    d1 += 1\n    return 0\n}\n",
                "DK-E328",
            ),
            (
                "neg_dk_logic_and.dk",
                dk_worker_hdr + "void F(Dyn<Worker, @G> h1) { bool b = (h1 && true); }\n",
                "DK-E328",
            ),
            (
                "neg_dk_logic_or.dk",
                dk_worker_hdr + "void F(Dyn<Worker, @G> h1) { bool b = (h1 || false); }\n",
                "DK-E328",
            ),
            (
                "neg_bck_logic_and.bck",
                bck_scorer_hdr + "fn F(d1 : Dyn[Scorer @G]) -> bool {\n    let b : bool := d1 and true\n    return b\n}\n",
                "DK-E328",
            ),
            (
                "neg_bck_logic_or.bck",
                bck_scorer_hdr + "fn F(d1 : Dyn[Scorer @G]) -> bool {\n    let b : bool := d1 or false\n    return b\n}\n",
                "DK-E328",
            ),
            (
                "neg_bck_bool_let.bck",
                bck_scorer_hdr + "fn F(d1 : Dyn[Scorer @G]) -> bool {\n    let b : bool := d1\n    return b\n}\n",
                "DK-E328",
            ),
            (
                "neg_dk_struct_lit_forge.dk",
                dk_worker_hdr + "void F() { Dyn<Worker, @G> h = Dyn { slot_id = 0, tag = 1 }; }\n",
                "DK-E328",
            ),
            (
                "neg_dk_anon_struct_forge.dk",
                dk_worker_hdr + "void F() { Dyn<Worker, @G> h = { slot_id = 0, tag = 1 }; }\n",
                ("DK-E328", "DK-E303"),
            ),
            (
                "neg_bck_ctor_forge.bck",
                bck_scorer_hdr + "fn F() -> u32 {\n    let h : Dyn[Scorer @G] := Dyn(@slot 0, @tag 1)\n    return 0\n}\n",
                "DK-E328",
            ),
            # Wave 2: Bare `Dyn` without `<Proto, @G>` / `[Proto @G]` -> DK-E330
            (
                "neg_bare_dyn.dk",
                "namespace Neg;\nvoid F(Dyn h) { }\n",
                "DK-E330",
            ),
            (
                "neg_bare_dyn.bck",
                "module neg\nfn F(h : Dyn) -> u32 {\n    return 0\n}\n",
                "DK-E330",
            ),
            # Wave 2: DK-E306 & DK-E307 & DK-E330 pack/dispatch/mutability guards
            (
                "neg_dk_mut_in_region.dk",
                "namespace Neg;\n"
                "interface Mutator { void Bump(u32 delta); }\n"
                "[Static]\n"
                "region Counter[8] { u32 Val; }\n"
                "implement Mutator for Counter {\n"
                "    void Bump(Id<Counter> id, u32 delta) {\n"
                "        if (self.TryGet(id, out var e)) { e.Val = e.Val +% delta; }\n"
                "    }\n"
                "}\n"
                "void BadMut(Dyn<Mutator, @G> h, in Counter c) { h.Bump(1); }\n",
                "DK-E306",
            ),
            (
                "neg_bck_pack_schema_mismatch.bck",
                bck_scorer_hdr
                + "fn F(fPool : topology[Fast, 8] @G, hl : Link[Heavy @G]) -> u32 {\n"
                "    let bad : Dyn[Scorer @G] := DynPack[Scorer @G](fPool, hl)\n"
                "    return 0\n"
                "}\n",
                "DK-E307",
            ),
            (
                "neg_bck_pack_brand_mismatch.bck",
                bck_scorer_hdr
                + "fn F(fPool : topology[Fast, 8] @A, fl : Link[Fast @A]) -> u32 {\n"
                "    let bad : Dyn[Scorer @B] := DynPack[Scorer @B](fPool, fl)\n"
                "    return 0\n"
                "}\n",
                "DK-E330",
            ),
            (
                "neg_dk_resizable_pack.dk",
                "namespace Neg;\n"
                "interface P { u32 Run(); }\n"
                "[Resizable]\n"
                "region Growable[8] { u32 X; }\n"
                "implement P for Growable {\n"
                "    u32 Run(Id<Growable> id) {\n"
                "        if (self.TryGet(id, out var e)) { return e.X; }\n"
                "        return 0;\n"
                "    }\n"
                "}\n"
                "void F(Growable g, Id<Growable> id) { Dyn<P, @G> h = DynPack<P, @G>(g, id); }\n",
                "DK-E307",
            ),
            (
                "neg_dk_wrong_argc.dk",
                dk_worker_hdr + "void F(Dyn<Worker, @G> h, in Alpha a) { var r = h.Score(1, 2); }\n",
                "DK-E307",
            ),
            (
                "neg_dk_wrong_argt.dk",
                dk_worker_hdr + "void F(Dyn<Worker, @G> h, in Alpha a) { var r = h.Score(\"bad\"); }\n",
                "DK-E307",
            ),
            (
                "neg_bck_wrong_argc.bck",
                bck_scorer_hdr
                + "fn F(h : Dyn[Scorer @G], fPool : topology[Fast, 8] @G) -> u32 {\n"
                "    return h.Score(1, 2)\n"
                "}\n",
                "DK-E307",
            ),
            (
                "neg_bck_wrong_argt.bck",
                bck_scorer_hdr
                + "fn F(h : Dyn[Scorer @G], fPool : topology[Fast, 8] @G) -> u32 {\n"
                "    return h.Score(\"bad\")\n"
                "}\n",
                "DK-E307",
            ),
            (
                "neg_bck_missing_brand.bck",
                bck_scorer_hdr + "fn F(h : Dyn[Scorer]) -> u32 {\n    return 0\n}\n",
                "DK-E330",
            ),
            (
                "neg_bck_zero_impls.bck",
                "@profile(systems)\nmodule neg\neffect EmptyP { fn Run() -> u32 }\nfn F(h : Dyn[EmptyP @G]) -> u32 {\n    return 0\n}\n",
                "DK-E307",
            ),
            (
                "neg_bck_undecl_method.bck",
                bck_scorer_hdr + "fn F(h : Dyn[Scorer @G]) -> u32 {\n    return h.NoSuch()\n}\n",
                "DK-E307",
            ),
        ]

        for fname, src, expect_code in neg_cases:
            nf = tmp / fname
            write_lf(nf, src)
            rn = run_cmd(d1, "check", nf)
            combined = rn.stdout + "\n" + rn.stderr
            assert rn.returncode != 0, f"Negative case {fname} unexpectedly passed!\n{combined}"
            if isinstance(expect_code, tuple):
                assert any(c in combined for c in expect_code), (
                    f"Negative case {fname} missing any expected code {expect_code}:\n{combined}"
                )
            else:
                assert expect_code in combined, (
                    f"Negative case {fname} missing expected code {expect_code}:\n{combined}"
                )

        # CLI negative guards
        assert run_cmd(d1, "inspect").returncode == 2
        assert run_cmd(d1, "inspect", "--bogus-flag", rich_dk).returncode == 2
        assert run_cmd(d1, "inspect", rich_dk, dyn_dk).returncode == 2
        print(f"[PASS] 5. All {len(neg_cases)} fail-closed Dyn negative tests + CLI guards rejected with exact codes")

        # ------------------------------------------------------------------
        # 6. Full 36-Module dekker1/dekker.toml Self-Lowering
        #    (BCAST128 + SSA LIR + LirVerify + _Static_assert(sizeof(BcastNode16) == 16u))
        # ------------------------------------------------------------------
        self_bin = tmp / "dekker1_self.bcastbin"
        r_sb = run_cmd(d1, "build", "dekker1/dekker.toml", "--emit=bcast-bin", "-o", self_bin, timeout=240)
        assert r_sb.returncode == 0, f"dekker1 self BCAST128 failed:\n{r_sb.stdout}\n{r_sb.stderr}"
        self_nodes = verify_bcast_binary(self_bin)
        assert self_nodes > 500_000, f"Expected >500k BCAST nodes for 36-module dekker1, got {self_nodes}"

        self_c = tmp / "dekker1_self.c"
        r_sc = run_cmd(d1, "build", "dekker1/dekker.toml", self_c, timeout=240)
        assert r_sc.returncode == 0, f"dekker1 self C23 build failed:\n{r_sc.stdout}\n{r_sc.stderr}"
        assert "_Static_assert(sizeof(BcastNode16) == 16u" in self_c.read_text(encoding="utf-8"), (
            "Missing _Static_assert(sizeof(BcastNode16) == 16u in emitted dekker1 C23!"
        )

        r_si = run_cmd(d1, "inspect", "dekker1/dekker.toml", "--json", timeout=240)
        assert r_si.returncode == 0, f"dekker1 self inspect failed:\n{r_si.stdout}\n{r_si.stderr}"
        j_self = json.loads(r_si.stdout.strip())
        assert j_self["bcast"]["ok"] is True and j_self["bcast"]["nodes"] == self_nodes
        assert j_self["lir"]["ok"] is True and j_self["lir"]["verify"]["ok"] is True
        assert j_self["lir"]["verify"]["errors"] == 0
        print(
            f"[PASS] 6. Full 36-module dekker1 self-lowered & verified "
            f"(BCAST={self_nodes} x 16B nodes, _Static_assert(sizeof(BcastNode16)==16u), "
            f"LIR={j_self['lir']['fns']} fns / {j_self['lir']['blocks']} blocks / "
            f"{j_self['lir']['insts']} insts, verify.ok=true)"
        )

    print("\nALL PHASE 5 PR A (P5.1) BCAST / LIR / DYN CHECKS PASSED!")
    return 0


if __name__ == "__main__":
    sys.exit(main())
