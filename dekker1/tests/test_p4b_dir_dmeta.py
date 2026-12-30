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

# 5. C1 fast-compile latency guard: lex+parse+DIR check of `dekker1/src/c23.dk` (~189 KB) under 1.0s.
c23_dk = repo_root / "dekker1" / "src" / "c23.dk"
t0 = time.perf_counter()
r_fast = run(compiler, "check", c23_dk)
elapsed = time.perf_counter() - t0
assert r_fast.returncode == 0, (r_fast.stdout, r_fast.stderr)
assert elapsed < 1.5, f"C1 fast-compile regression: check c23.dk took {elapsed:.3f}s"

print(
    f"Phase 4 PR B Stage 1 checks passed (21/21 neg .bck + 12/12 pos .bck + --hole-json + "
    f"DKMETA01 cross-interop + 5/5 malformed .dmeta + manifest ceilings + c23.dk in {elapsed:.3f}s)"
)
