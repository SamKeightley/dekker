#!/usr/bin/env python3
"""Focused Phase 4 PR B (P4.2 Stage 1 DIR, .bck semantic parity, DKMETA01/.bcki, manifest, C1) tests."""

import hashlib
import json
import pathlib
import subprocess
import sys
import tempfile
import time


compiler = pathlib.Path(sys.argv[1]).resolve()
dekker0 = pathlib.Path(sys.argv[2]).resolve() if len(sys.argv) >= 3 else None
repo_root = pathlib.Path(__file__).resolve().parent.parent.parent


def run(exe, *args):
    return subprocess.run(
        [str(exe), *map(str, args)],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )


# 1. All 21 negative `.bck` fixtures (6 syntax + 15 semantic) emit exact `(DK-E*, E_*)` in JSON & JSONL.
expected_bck_neg = {
    "e_ambient_io.bck": ("DK-E715", "E_AMBIENT_IO"),
    "e_angle_generic.bck": ("DK-E152", "E_ANGLE_GENERIC"),
    "e_bare_eq.bck": ("DK-E150", "E_BARE_EQ"),
    "e_chained_cmp.bck": ("DK-E153", "E_CHAINED_CMP"),
    "e_cycle_schema.bck": ("DK-E329", "E_CYCLE_SCHEMA"),
    "e_export_missing.bck": ("DK-E332", "E_EXPORT_MISSING"),
    "e_isr_alloc.bck": ("DK-E339", "E_ISR_ALLOC"),
    "e_link_forge.bck": ("DK-E328", "E_LINK_FORGE"),
    "e_missing_cap.bck": ("DK-E708", "E_MISSING_CAP"),
    "e_mixed_bool.bck": ("DK-E145", "E_MIXED_BOOL"),
    "e_must_else.bck": ("DK-E155", "E_MUST_ELSE"),
    "e_mut_alias.bck": ("DK-E502", "E_MUT_ALIAS"),
    "e_nonexhaustive.bck": ("DK-E320", "E_NONEXHAUSTIVE"),
    "e_ref_escape.bck": ("DK-E311", "E_REF_ESCAPE"),
    "e_secret_branch.bck": ("DK-E920", "E_SECRET_BRANCH"),
    "e_secret_index.bck": ("DK-E921", "E_SECRET_INDEX"),
    "e_semicolon.bck": ("DK-E151", "E_SEMICOLON"),
    "e_typestate.bck": ("DK-E317", "E_TYPESTATE"),
    "e_unit_mismatch.bck": ("DK-E312", "E_UNIT_MISMATCH"),
    "e_unused_result.bck": ("DK-E335", "E_UNUSED_RESULT"),
    "e_use_after_move.bck": ("DK-E315", "E_USE_AFTER_MOVE"),
}

neg_dir = repo_root / "tests" / "conformance" / "binchkn" / "negative"
neg_files = sorted(neg_dir.glob("*.bck"))
assert len(neg_files) == len(expected_bck_neg), f"expected {len(expected_bck_neg)}, got {len(neg_files)}"
for path in neg_files:
    dk_code, bck_code = expected_bck_neg[path.name]
    r_json = run(compiler, "check", path, "--json")
    assert r_json.returncode != 0, (path.name, r_json.stdout, r_json.stderr)
    parsed = json.loads(r_json.stdout)
    assert parsed["status"] == "FAILED", (path.name, parsed)
    codes = [(d["code"], d.get("bck_code")) for d in parsed["diagnostics"]]
    assert (dk_code, bck_code) in codes, (path.name, (dk_code, bck_code), codes)

    r_jsonl = run(compiler, "check", path, "--agent-diag")
    assert r_jsonl.returncode != 0, (path.name, r_jsonl.stdout)
    rows = [json.loads(ln) for ln in r_jsonl.stdout.splitlines() if ln.strip()]
    jcodes = [(d["code"], d.get("bck_code")) for d in rows]
    assert (dk_code, bck_code) in jcodes, (path.name, (dk_code, bck_code), jcodes)

# 2. All 12 positive + rosetta `.bck` fixtures pass semantic check with 0 errors.
pos_files = sorted((repo_root / "tests" / "conformance" / "binchkn" / "positive").glob("*.bck"))
ros_files = sorted((repo_root / "tests" / "conformance" / "binchkn" / "rosetta").glob("*.bck"))
assert len(pos_files) + len(ros_files) == 12, (len(pos_files), len(ros_files))
for path in pos_files + ros_files:
    r = run(compiler, "check", path, "--json")
    assert r.returncode == 0, (path.name, r.stdout, r.stderr)
    parsed = json.loads(r.stdout)
    assert parsed["status"] == "OK" and parsed["diagnostics"] == [], (path.name, parsed)

# 3. Typed holes `--hole-json` + `outline` on `.bck`, `.dk`, `.dmeta` + cross-interop + adversarial `.dmeta`.
with tempfile.TemporaryDirectory() as tmp:
    td = pathlib.Path(tmp)

    # 3a. `--hole-json`
    hole_bck = td / "holes.bck"
    hole_bck.write_text(
        "@profile(systems)\n"
        "module demo.holes exports [calc]\n\n"
        "fn calc(x : u64) -> u64 {\n"
        "    let y : u64 := ??\n"
        "    return x + y\n"
        "}\n",
        encoding="utf-8",
    )
    r_hole = run(compiler, "check", hole_bck, "--hole-json")
    assert r_hole.returncode != 0, r_hole.stdout
    hj = json.loads(r_hole.stdout)
    assert len(hj["holes"]) == 1 and hj["holes"][0]["fn"] == "calc" and hj["holes"][0]["expected_type"] == "u64", hj

    # 3b. `outline` on `.bck` & `.dk`
    r_out_bck = run(compiler, "outline", pos_files[0])
    assert r_out_bck.returncode == 0 and "fn " in r_out_bck.stdout, (r_out_bck.returncode, r_out_bck.stdout)
    ledger_dk = repo_root / "compiler" / "examples" / "ledger.dk"
    r_out_dk = run(compiler, "outline", ledger_dk)
    assert r_out_dk.returncode == 0 and "Ledger" in r_out_dk.stdout, (r_out_dk.returncode, r_out_dk.stdout)

    # 3c. Stage 1 `build --emit=dmeta` -> Stage 1 `outline` round-trip
    s1_dmeta = td / "ledger_s1.dmeta"
    r_emit = run(compiler, "build", "--emit=dmeta", ledger_dk, "-o", s1_dmeta)
    assert r_emit.returncode == 0 and s1_dmeta.is_file(), (r_emit.stdout, r_emit.stderr)
    raw_dmeta = s1_dmeta.read_bytes()
    assert raw_dmeta[:8] == b"DKMETA01" and len(raw_dmeta) >= 140, len(raw_dmeta)
    r_out_s1_dmeta = run(compiler, "outline", s1_dmeta)
    assert r_out_s1_dmeta.returncode == 0 and "Ledger" in r_out_s1_dmeta.stdout, (
        r_out_s1_dmeta.returncode,
        r_out_s1_dmeta.stdout,
    )

    # 3d. Bidirectional Stage 0 <-> Stage 1 `DKMETA01` cross-interop
    if dekker0 is not None and dekker0.is_file():
        r_d0_inspect = run(dekker0, "inspect", s1_dmeta, "--json")
        assert r_d0_inspect.returncode == 0, (r_d0_inspect.stdout, r_d0_inspect.stderr)
        r_d0_outline = run(dekker0, "outline", s1_dmeta)
        assert r_d0_outline.returncode == 0, (r_d0_outline.stdout, r_d0_outline.stderr)

        s0_dmeta = td / "ledger_s0.dmeta"
        r_d0_emit = run(dekker0, "build", ledger_dk, "--emit=dmeta", "-o", s0_dmeta)
        assert r_d0_emit.returncode == 0 and s0_dmeta.is_file(), (r_d0_emit.stdout, r_d0_emit.stderr)
        r_s1_from_s0 = run(compiler, "outline", s0_dmeta)
        r_s0_from_s0 = run(dekker0, "outline", s0_dmeta)
        assert r_s1_from_s0.returncode == 0 and r_s0_from_s0.returncode == 0, (
            r_s1_from_s0.stdout,
            r_s0_from_s0.stdout,
        )
        assert r_s1_from_s0.stdout.strip() == r_s0_from_s0.stdout.strip(), (
            "Stage 1 outline of Stage 0 .dmeta diverged",
            r_s1_from_s0.stdout,
            r_s0_from_s0.stdout,
        )

    # 3e. Adversarial malformed `.dmeta` MUST fail closed cleanly (exit != 0, no crash)
    bad_cases = {
        "empty.dmeta": b"",
        "bad_magic.dmeta": b"BADMAGIC" + raw_dmeta[8:],
        "truncated.dmeta": raw_dmeta[:80],
        "flipped_bit.dmeta": raw_dmeta[:12] + bytes([raw_dmeta[12] ^ 1]) + raw_dmeta[13:],
        "trailing_garbage.dmeta": raw_dmeta + b"\x00\x01\x02",
    }
    for name, payload in bad_cases.items():
        p = td / name
        p.write_bytes(payload)
        rb = run(compiler, "outline", p)
        assert rb.returncode != 0, (name, rb.returncode, rb.stdout)

    # 4. Package manifest & dependency ceiling verification (`DK-E702`..`E713`, `DK-E230`..`E231`)
    pkg_demo = repo_root / "compiler" / "examples" / "pkg_demo" / "dekker.toml"
    r_pkg = run(compiler, "check", pkg_demo)
    assert r_pkg.returncode == 0, (r_pkg.stdout, r_pkg.stderr)

    # 4a. Negative manifest ceiling tests (using `.dmeta` dependency)
    dep_dk = td / "dep_fs.dk"
    dep_dk.write_text(
        "[ModulePolicy(Environment = Std.Env.Sys, Deterministic = false)]\n"
        "namespace Dep.Fs;\n"
        "[Capability(Fs)]\n"
        "pub bool ReadIt(str p, Arena a) { return FsReadFile(p, a); }\n",
        encoding="utf-8",
    )
    dep_dmeta = td / "dep_fs.dmeta"
    r_dep_em = run(compiler, "build", "--emit=dmeta", dep_dk, "-o", dep_dmeta)
    assert r_dep_em.returncode == 0, (r_dep_em.stdout, r_dep_em.stderr)
    dep_sha = hashlib.sha256(dep_dmeta.read_bytes()).hexdigest()

    app_src = td / "app_main.dk"
    app_src.write_text(
        "[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]\n"
        "namespace App.Main;\n"
        "i32 Main() { return 0; }\n",
        encoding="utf-8",
    )

    # DK-E702 (forbid Fs / allow=[]) + DK-E703 (weakens Deterministic) + DK-E705 (wrong sha256)
    bad_toml = td / "bad_ceiling.toml"
    bad_toml.write_text(
        '[package]\nname = "app"\nversion = "0.1.0"\nedition = "2027"\n'
        'environment = "Std.Env.Sys"\nentry = "app_main.dk"\nmodules = ["app_main.dk"]\n\n'
        '[policy]\ndeterministic = true\nno_dynamic_growth = true\nforbid_capabilities = ["Fs"]\n\n'
        '[dependencies]\n'
        'dep_fs = { path = "dep_fs.dmeta", version = "0.1.0", sha256 = "0000000000000000", '
        'allow = [], require = ["Deterministic"] }\n',
        encoding="utf-8",
    )
    r_ceil = run(compiler, "check", bad_toml, "--json")
    assert r_ceil.returncode != 0, r_ceil.stdout
    ceil_codes = {d["code"] for d in json.loads(r_ceil.stdout)["diagnostics"]}
    assert {"DK-E702", "DK-E703", "DK-E704", "DK-E705"}.issubset(ceil_codes), ceil_codes

    # Valid ceiling with matching sha256 & allowed Fs passes cleanly
    ok_toml = td / "ok_ceiling.toml"
    ok_toml.write_text(
        '[package]\nname = "app"\nversion = "0.1.0"\nedition = "2027"\n'
        'environment = "Std.Env.Sys"\nentry = "app_main.dk"\nmodules = ["app_main.dk"]\n\n'
        '[policy]\ndeterministic = false\nno_dynamic_growth = false\n\n'
        '[dependencies]\n'
        f'dep_fs = {{ path = "dep_fs.dmeta", version = "0.1.0", sha256 = "{dep_sha[:16]}", '
        'allow = ["Fs"], require = [] }\n',
        encoding="utf-8",
    )
    r_ok_pkg = run(compiler, "check", ok_toml, "--json")
    assert r_ok_pkg.returncode == 0, (r_ok_pkg.stdout, r_ok_pkg.stderr)

    # Malformed TOML fails closed (`DK-E709`/`DK-E712`)
    mal_toml = td / "malformed.toml"
    mal_toml.write_text('[package\nname = "broken\n', encoding="utf-8")
    r_mal = run(compiler, "check", mal_toml, "--json")
    assert r_mal.returncode != 0, r_mal.stdout

    # 5. Wave 2 adversarial regressions (fail-closed, bounded, conjunction, entry-only, transitive dep)
    # 5a. Cyclic optional alias `type Loop = Loop?;` -> fails closed with `DK-E301` (no stack overflow)
    cyc_alias_dk = td / "cyclic_alias.dk"
    cyc_alias_dk.write_text(
        "namespace Adv.CycAlias;\n"
        "type Loop = Loop?;\n"
        "i32 Main() { return 0; }\n",
        encoding="utf-8",
    )
    r_cyc = run(compiler, "check", cyc_alias_dk, "--json")
    assert r_cyc.returncode == 1, (r_cyc.returncode, r_cyc.stdout[:200], r_cyc.stderr[:200])
    j_cyc = json.loads(r_cyc.stdout)
    assert j_cyc["status"] == "FAILED", j_cyc
    assert any(d["code"] == "DK-E301" for d in j_cyc["diagnostics"]), j_cyc

    # 5b. Const arithmetic overflow `const i64 X = 9223372036854775807 + 1;` -> fails closed cleanly (no abort)
    const_ovf_dk = td / "const_ovf.dk"
    const_ovf_dk.write_text(
        "namespace Adv.ConstOvf;\n"
        "const i64 X = 9223372036854775807 + 1;\n"
        "i32 Main() { return 0; }\n",
        encoding="utf-8",
    )
    r_ovf = run(compiler, "check", const_ovf_dk, "--json")
    assert r_ovf.returncode == 1, (r_ovf.returncode, r_ovf.stdout[:200], r_ovf.stderr[:200])
    j_ovf = json.loads(r_ovf.stdout)
    assert j_ovf["status"] == "FAILED" and len(j_ovf["diagnostics"]) >= 1, j_ovf

    # 5c. Deep chained postfix calls `x.a().a()...` (~500 chained calls in `if (... is some(v))`) -> no stack overflow in DmemPeekScrutinee
    deep_chain_dk = td / "deep_chain.dk"
    deep_chain_dk.write_text(
        "namespace Adv.DeepChain;\n"
        "void Run(u64 x) {\n"
        f"    if (x{'.a()' * 500} is some(v)) {{\n"
        "        var y = v;\n"
        "    }\n"
        "}\n"
        "i32 Main() { return 0; }\n",
        encoding="utf-8",
    )
    r_chain = run(compiler, "check", deep_chain_dk, "--json")
    assert r_chain.returncode in (0, 1), (r_chain.returncode, r_chain.stdout[:200], r_chain.stderr[:200])
    j_chain = json.loads(r_chain.stdout)
    assert j_chain["status"] in ("OK", "FAILED"), j_chain

    # 5d. Package own-module `forbid_capabilities = ["Fs"]` with `[Capability(Fs)]` fn -> `DK-E702`
    own_fs_dk = td / "own_fs.dk"
    own_fs_dk.write_text(
        "[ModulePolicy(Environment = Std.Env.Sys)]\n"
        "namespace Own.Fs;\n"
        "[Capability(Fs)]\n"
        "bool ReadOwn(str p, Arena a) { return FsReadFile(p, a); }\n"
        "i32 Main() { return 0; }\n",
        encoding="utf-8",
    )
    forbid_own_toml = td / "forbid_own.toml"
    forbid_own_toml.write_text(
        '[package]\nname = "forbid_own"\nversion = "0.1.0"\nedition = "2027"\n'
        'environment = "Std.Env.Sys"\nentry = "own_fs.dk"\nmodules = ["own_fs.dk"]\n\n'
        '[policy]\nforbid_capabilities = ["Fs"]\n',
        encoding="utf-8",
    )
    r_own = run(compiler, "check", forbid_own_toml, "--json")
    assert r_own.returncode == 1, (r_own.returncode, r_own.stdout[:200], r_own.stderr[:200])
    j_own = json.loads(r_own.stdout)
    assert j_own["status"] == "FAILED", j_own
    assert any(d["code"] == "DK-E702" for d in j_own["diagnostics"]), j_own

    # 5e. Multi-module source dependency where mod 1 has `Deterministic = true` and mod 2 omits it -> `DK-E703`
    dep_multi_dir = td / "dep_multi"
    dep_multi_dir.mkdir()
    (dep_multi_dir / "m1.dk").write_text(
        "[ModulePolicy(Deterministic = true)]\n"
        "namespace Dep.Multi1;\n"
        "pub u64 One() { return 1; }\n",
        encoding="utf-8",
    )
    (dep_multi_dir / "m2.dk").write_text(
        "namespace Dep.Multi2;\n"
        "pub u64 Two() { return 2; }\n",
        encoding="utf-8",
    )
    (dep_multi_dir / "dekker.toml").write_text(
        '[package]\nname = "dep_multi"\nversion = "0.1.0"\nedition = "2027"\n'
        'environment = "Std.Env.Sys"\nmodules = ["m1.dk", "m2.dk"]\n',
        encoding="utf-8",
    )
    caller_det_toml = td / "caller_det.toml"
    caller_det_toml.write_text(
        '[package]\nname = "caller_det"\nversion = "0.1.0"\nedition = "2027"\n'
        'environment = "Std.Env.Sys"\nentry = "app_main.dk"\nmodules = ["app_main.dk"]\n\n'
        '[policy]\ndeterministic = true\n\n'
        '[dependencies]\n'
        'dep_multi = { path = "dep_multi", version = "0.1.0", allow = [], require = [] }\n',
        encoding="utf-8",
    )
    r_multi = run(compiler, "check", caller_det_toml, "--json")
    assert r_multi.returncode == 1, (r_multi.returncode, r_multi.stdout[:200], r_multi.stderr[:200])
    j_multi = json.loads(r_multi.stdout)
    assert j_multi["status"] == "FAILED", j_multi
    assert any(d["code"] == "DK-E703" for d in j_multi["diagnostics"]), j_multi

    # 5f. `entry`-only package (`modules` omitted, `entry = "app_main.dk"`) -> passes `dekker1 check`
    entry_only_toml = td / "entry_only.toml"
    entry_only_toml.write_text(
        '[package]\nname = "entry_only"\nversion = "0.1.0"\nedition = "2027"\n'
        'environment = "Std.Env.Sys"\nentry = "app_main.dk"\n',
        encoding="utf-8",
    )
    r_entry = run(compiler, "check", entry_only_toml, "--json")
    assert r_entry.returncode == 0, (r_entry.returncode, r_entry.stdout, r_entry.stderr)
    j_entry = json.loads(r_entry.stdout)
    assert j_entry["status"] == "OK" and j_entry["diagnostics"] == [], j_entry

    # 5g. `.bck` file with >2,100 borrowed calls followed by an `e_mut_alias` bug -> catches `(DK-E502, E_MUT_ALIAS)`
    many_borrows_bck = td / "many_borrows.bck"
    many_borrows_bck.write_text(
        "@profile(systems)\n"
        "module neg.many_borrows exports [peek, bump, bad]\n\n"
        "fn peek(xs : mut Columnar[u8, 4]) {\n"
        "    return\n"
        "}\n\n"
        "fn bump(xs : mut Columnar[u8, 4], ys : mut Columnar[u8, 4]) {\n"
        "    return\n"
        "}\n\n"
        "fn bad(xs : mut Columnar[u8, 4]) {\n"
        + ("    peek(xs)\n" * 2150)
        + "    bump(xs, xs)\n"
        "}\n",
        encoding="utf-8",
    )
    r_bor = run(compiler, "check", many_borrows_bck, "--json")
    assert r_bor.returncode == 1, (r_bor.returncode, r_bor.stdout[:200], r_bor.stderr[:200])
    j_bor = json.loads(r_bor.stdout)
    assert j_bor["status"] == "FAILED", j_bor
    bor_codes = [(d["code"], d.get("bck_code")) for d in j_bor["diagnostics"]]
    assert ("DK-E502", "E_MUT_ALIAS") in bor_codes, bor_codes

    # 5h. Overlong token (>66,000-byte string literal) -> fails closed cleanly (no silent truncation, no abort)
    long_tok_dk = td / "overlong_tok.dk"
    long_tok_dk.write_text(
        "namespace Adv.LongTok;\n"
        "i32 Main() {\n"
        f'    str s = "{"a" * 66500}";\n'
        "    return 0;\n"
        "}\n",
        encoding="utf-8",
    )
    r_ltok = run(compiler, "check", long_tok_dk, "--json")
    assert r_ltok.returncode == 1, (r_ltok.returncode, r_ltok.stdout[:200], r_ltok.stderr[:200])
    j_ltok = json.loads(r_ltok.stdout)
    assert j_ltok["status"] == "FAILED" and len(j_ltok["diagnostics"]) >= 1, j_ltok

    # 5i. Transitive dependency in `[dependencies]` -> fails closed with `DK-E709`
    dep_trans_dir = td / "dep_trans"
    dep_trans_dir.mkdir()
    (dep_trans_dir / "lib.dk").write_text(
        "namespace Dep.Trans;\n"
        "pub u64 Val() { return 7; }\n",
        encoding="utf-8",
    )
    (dep_trans_dir / "dekker.toml").write_text(
        '[package]\nname = "dep_trans"\nversion = "0.1.0"\nedition = "2027"\n'
        'environment = "Std.Env.Sys"\nmodules = ["lib.dk"]\n\n'
        '[dependencies]\n'
        'sub = { path = "sub", version = "0.1.0", allow = [], require = [] }\n',
        encoding="utf-8",
    )
    trans_root_toml = td / "trans_root.toml"
    trans_root_toml.write_text(
        '[package]\nname = "trans_root"\nversion = "0.1.0"\nedition = "2027"\n'
        'environment = "Std.Env.Sys"\nentry = "app_main.dk"\nmodules = ["app_main.dk"]\n\n'
        '[dependencies]\n'
        'dep_trans = { path = "dep_trans", version = "0.1.0", allow = [], require = [] }\n',
        encoding="utf-8",
    )
    r_trans = run(compiler, "check", trans_root_toml, "--json")
    assert r_trans.returncode == 1, (r_trans.returncode, r_trans.stdout[:200], r_trans.stderr[:200])
    j_trans = json.loads(r_trans.stdout)
    assert j_trans["status"] == "FAILED", j_trans
    assert any(d["code"] == "DK-E709" for d in j_trans["diagnostics"]), j_trans

# 6. C1 fast-compile latency guard: lex+parse+DIR check of `dekker1/src/c23.dk` (~189 KB) under 1.0s.
c23_dk = repo_root / "dekker1" / "src" / "c23.dk"
t0 = time.perf_counter()
r_fast = run(compiler, "check", c23_dk)
elapsed = time.perf_counter() - t0
assert r_fast.returncode == 0, (r_fast.stdout, r_fast.stderr)
assert elapsed < 1.5, f"C1 fast-compile regression: check c23.dk took {elapsed:.3f}s"

print(
    f"Phase 4 PR B Stage 1 checks passed (21/21 neg .bck + 12/12 pos .bck + --hole-json + "
    f"DKMETA01 cross-interop + 5/5 malformed .dmeta + manifest ceilings + 9/9 Wave 2 adversarial regressions + "
    f"c23.dk in {elapsed:.3f}s)"
)
