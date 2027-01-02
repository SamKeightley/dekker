#!/usr/bin/env python3
"""Focused Phase 4 PR A (P4.1 + Dual .dk/.bck Frontend) checks for dekker1."""

import json
import pathlib
import subprocess
import sys


compiler = pathlib.Path(sys.argv[1]).resolve()
repo_root = pathlib.Path(__file__).resolve().parent.parent.parent


def run(*args):
    return subprocess.run(
        [str(compiler), *map(str, args)],
        capture_output=True,
        text=True,
    )


# 1. Verify `--explain` and `explain` subcommand on both DK-* and Binchkn E_* aliases.
alias_pairs = [
    ("E_BARE_EQ", "DK-E150"),
    ("E_SEMICOLON", "DK-E151"),
    ("E_ANGLE_GENERIC", "DK-E152"),
    ("E_CHAINED_CMP", "DK-E153"),
    ("E_PREFIX_TYPE", "DK-E154"),
    ("E_MUST_ELSE", "DK-E155"),
    ("E_UNKNOWN_ATTR", "DK-E156"),
    ("E_SECRET_LEAK", "DK-E922"),
    ("E_MUT_ALIAS", "DK-E502"),
    ("E_REF_ESCAPE", "DK-E311"),
]
for alias, dk_code in alias_pairs:
    r_flag = run("--explain", alias)
    assert r_flag.returncode == 0, (alias, r_flag.stdout, r_flag.stderr)
    assert dk_code in r_flag.stdout and alias in r_flag.stdout, (alias, dk_code, r_flag.stdout)
    r_sub = run("explain", dk_code)
    assert r_sub.returncode == 0, (dk_code, r_sub.stdout, r_sub.stderr)
    assert dk_code in r_sub.stdout, (dk_code, r_sub.stdout)

# 2. Verify `check --json` and `check --agent-diag` on failing and passing `.dk` fixtures.
diag_fixture = repo_root / "dekker1" / "tests" / "diagnostic_parameters.dk"
r_json = run("check", diag_fixture, "--json")
assert r_json.returncode != 0, r_json.stdout
parsed_json = json.loads(r_json.stdout)
assert parsed_json["compiler_version"] == "0.4.0", parsed_json
assert parsed_json["status"] == "FAILED", parsed_json
assert len(parsed_json["diagnostics"]) == 3, parsed_json
assert all(d["code"] == "DK-E012" for d in parsed_json["diagnostics"]), parsed_json

r_jsonl = run("check", diag_fixture, "--agent-diag")
assert r_jsonl.returncode != 0, r_jsonl.stdout
lines = [ln for ln in r_jsonl.stdout.splitlines() if ln.strip()]
assert len(lines) == 3, lines
for ln in lines:
    rec = json.loads(ln)
    assert rec["code"] == "DK-E012" and rec["sev"] == "error", rec
    assert "bck_code" not in rec, rec
    for key in ("file", "line", "col", "msg"):
        assert key in rec, (key, rec)

pass_dk = repo_root / "tests" / "conformance" / "pass" / "arithmetic.dk"
r_pass_json = run("check", pass_dk, "--json")
assert r_pass_json.returncode == 0, r_pass_json.stdout
pj = json.loads(r_pass_json.stdout)
assert pj["status"] == "OK" and pj["diagnostics"] == [], pj

# 3. Verify all 33 Binchkn `.bck` fixtures natively in Stage 1 (`dekker1 check <file.bck>`).
bck_root = repo_root / "tests" / "conformance" / "binchkn"
bck_neg_expected = {
    "e_mixed_bool.bck": ("DK-E145", "E_MIXED_BOOL"),
    "e_bare_eq.bck": ("DK-E150", "E_BARE_EQ"),
    "e_semicolon.bck": ("DK-E151", "E_SEMICOLON"),
    "e_angle_generic.bck": ("DK-E152", "E_ANGLE_GENERIC"),
    "e_chained_cmp.bck": ("DK-E153", "E_CHAINED_CMP"),
    "e_prefix_type.bck": ("DK-E154", "E_PREFIX_TYPE"),
    "e_must_else.bck": ("DK-E155", "E_MUST_ELSE"),
    "e_ambient_io.bck": ("DK-E715", "E_AMBIENT_IO"),
    "e_cycle_schema.bck": ("DK-E329", "E_CYCLE_SCHEMA"),
    "e_export_missing.bck": ("DK-E332", "E_EXPORT_MISSING"),
    "e_isr_alloc.bck": ("DK-E339", "E_ISR_ALLOC"),
    "e_link_forge.bck": ("DK-E328", "E_LINK_FORGE"),
    "e_missing_cap.bck": ("DK-E708", "E_MISSING_CAP"),
    "e_mut_alias.bck": ("DK-E502", "E_MUT_ALIAS"),
    "e_nonexhaustive.bck": ("DK-E320", "E_NONEXHAUSTIVE"),
    "e_ref_escape.bck": ("DK-E311", "E_REF_ESCAPE"),
    "e_secret_branch.bck": ("DK-E920", "E_SECRET_BRANCH"),
    "e_secret_index.bck": ("DK-E921", "E_SECRET_INDEX"),
    "e_typestate.bck": ("DK-E317", "E_TYPESTATE"),
    "e_unit_mismatch.bck": ("DK-E312", "E_UNIT_MISMATCH"),
    "e_unused_result.bck": ("DK-E335", "E_UNUSED_RESULT"),
    "e_use_after_move.bck": ("DK-E315", "E_USE_AFTER_MOVE"),
}

bck_files = sorted(bck_root.rglob("*.bck"))
assert len(bck_files) == 33, f"expected 33 .bck fixtures, found {len(bck_files)}"

for bck in bck_files:
    name = bck.name
    res = run("check", bck, "--json")
    data = json.loads(res.stdout)
    if name in bck_neg_expected:
        exp_dk, exp_bck = bck_neg_expected[name]
        assert res.returncode != 0, (name, res.stdout)
        assert data["status"] == "FAILED", (name, data)
        assert len(data["diagnostics"]) >= 1, (name, data)
        codes = [(d["code"], d.get("bck_code")) for d in data["diagnostics"]]
        assert (exp_dk, exp_bck) in codes, (name, exp_dk, exp_bck, codes)
        r_agent = run("check", bck, "--agent-diag")
        assert r_agent.returncode != 0, (name, r_agent.stdout)
        rows = [json.loads(ln) for ln in r_agent.stdout.splitlines() if ln.strip()]
        assert any(
            r["code"] == exp_dk
            and r.get("bck_code") == exp_bck
            and r.get("sev") == "error"
            and "msg" in r
            for r in rows
        ), (name, exp_dk, exp_bck, rows)
    else:
        assert res.returncode == 0, (name, res.stdout, res.stderr)
        assert data["status"] == "OK" and data["diagnostics"] == [], (name, data)

# 4. Verify `.bck` build, fmt, and doc fail closed cleanly until P4.2/P4.3/P4.5 land.
rosetta_bck = bck_root / "rosetta" / "r1_packet_parser.bck"
r_bck_build = run("build", rosetta_bck, str(repo_root / "build" / "tmp" / "never_written.c"))
assert r_bck_build.returncode != 0, r_bck_build.stdout
r_bck_fmt = run("fmt", "--check", rosetta_bck)
assert r_bck_fmt.returncode != 0, r_bck_fmt.stdout
r_bck_doc = run("doc", rosetta_bck, "-o", str(repo_root / "build" / "tmp" / "never_written.md"))
assert r_bck_doc.returncode != 0, r_bck_doc.stdout

# 5. Wave 2 Adversarial Regressions (bounded diagnostics, recursion guard, token limit, strict .bck ops).
import tempfile

with tempfile.TemporaryDirectory() as tmp:
    td = pathlib.Path(tmp)

    # High #1: >4096 diagnostics must cap cleanly without aborting, overwriting slot 0, or breaking JSON.
    many_semi = td / "many_semi.bck"
    many_semi.write_text(";" * 4200 + "\n", encoding="utf-8")
    r_many = run("check", many_semi, "--json")
    assert r_many.returncode != 0, r_many.stdout
    j_many = json.loads(r_many.stdout)
    assert j_many["status"] == "FAILED" and 1 <= len(j_many["diagnostics"]) <= 256, len(j_many["diagnostics"])
    assert j_many["diagnostics"][0]["span"]["col"] == 1, j_many["diagnostics"][0]

    # High #2: deep braceless defer recursion in `.dk` must fail closed with zero stack overflow.
    deep_defer = td / "deep_defer.dk"
    deep_defer.write_text("namespace N;\nvoid F() {\n" + ("defer " * 500) + "x = 1;\n}\n", encoding="utf-8")
    r_defer = run("check", deep_defer, "--json")
    assert r_defer.returncode != 0, r_defer.stdout
    j_defer = json.loads(r_defer.stdout)
    assert j_defer["status"] == "FAILED" and len(j_defer["diagnostics"]) >= 1, j_defer

    # High #3: >262,144 tokens in `.dk` and `.bck` must fail closed without aborting or corrupting token 0.
    huge_dk = td / "huge_tokens.dk"
    huge_dk.write_text("(" * 263000 + "\n", encoding="utf-8")
    r_huge_dk = run("check", huge_dk, "--json")
    assert r_huge_dk.returncode != 0, r_huge_dk.stdout
    assert json.loads(r_huge_dk.stdout)["status"] == "FAILED"
    r_huge_dk_human = run("check", huge_dk)
    assert r_huge_dk_human.returncode != 0 and "DK-E003" in r_huge_dk_human.stdout and r_huge_dk_human.stderr == "", (
        r_huge_dk_human.returncode,
        r_huge_dk_human.stderr,
    )

    huge_bck = td / "huge_tokens.bck"
    huge_bck.write_text("(" * 263000 + "\n", encoding="utf-8")
    r_huge_bck = run("check", huge_bck, "--json")
    assert r_huge_bck.returncode != 0, r_huge_bck.stdout
    assert json.loads(r_huge_bck.stdout)["status"] == "FAILED"

    # Medium #5: C-style `&&` / `!` forbidden in Clean `.bck` (matching Stage 0).
    c_ops_bck = td / "c_ops.bck"
    c_ops_bck.write_text("fn f(a : bool, b : bool) -> bool {\n    return a && !b\n}\n", encoding="utf-8")
    r_cops = run("check", c_ops_bck, "--json")
    assert r_cops.returncode != 0, r_cops.stdout
    j_cops = json.loads(r_cops.stdout)
    assert j_cops["status"] == "FAILED" and j_cops["diagnostics"][0]["code"] == "DK-E100", j_cops

print(f"Phase 4 PR A Stage 1 frontend checks passed ({len(bck_files)}/33 .bck fixtures + JSON/JSONL/aliases + Wave 2 adversarial regressions)")
