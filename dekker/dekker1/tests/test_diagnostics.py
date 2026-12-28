#!/usr/bin/env python3
"""Focused diagnostics checks for a compiled dekker1 executable."""

import pathlib
import subprocess
import sys


compiler = pathlib.Path(sys.argv[1]).resolve()


def run(*args):
    return subprocess.run(
        [str(compiler), *map(str, args)],
        capture_output=True,
        text=True,
    )


supported = (
    "DK-E001",
    "DK-E010",
    "DK-E012",
    "DK-E302",
    "DK-E303",
    "DK-E306",
    "DK-E307",
    "DK-E308",
    "DK-E309",
    "DK-E501",
    "DK-E706",
    "DK-T001",
    "DK-T010",
    "DK-P001",
)

for code in supported:
    result = run("--explain", code)
    assert result.returncode == 0, (code, result.stdout, result.stderr)
    assert code in result.stdout, (code, result.stdout)

additional = {
    "DK-E002": "string literal",
    "DK-E003": "unexpected character",
    "DK-E104": "top-level",
    "DK-E105": "variant",
    "DK-E110": "capacity",
    "DK-E112": "case",
    "DK-E120": "description",
    "DK-E121": "verify",
    "DK-E130": "parallel",
    "DK-E132": "switch",
    "DK-E141": "query",
    "DK-E142": "pattern",
}
for code, expected in additional.items():
    result = run("--explain", code)
    assert result.returncode == 0, (code, result.stdout, result.stderr)
    assert code in result.stdout and expected in result.stdout.lower(), result.stdout

unknown = run("--explain", "DK-NOT-A-CODE")
assert unknown.returncode != 0
assert "Unknown diagnostic code" in unknown.stdout

fixture = pathlib.Path(__file__).resolve().parent / "diagnostic_parameters.dk"
source = fixture.read_text()
result = run("check", fixture)
assert result.returncode != 0, (result.stdout, result.stderr)
assert result.stdout.count("error[DK-E012]") == 3, result.stdout
assert result.stdout.count("   = help: rename the parameter to use camelCase") == 3
assert result.stdout.count("   = repair: rename the parameter and its references to camelCase") == 3
assert result.stdout.rfind("error[DK-E012]") < result.stdout.index("DIR errors:")
for name in ("BadName", "Also_bad", "BadNext"):
    offset = source.index(name)
    line = source.count("\n", 0, offset) + 1
    column = offset - source.rfind("\n", 0, offset)
    assert f"{fixture}:{line}:{column}" in result.stdout, result.stdout

print("diagnostic explanation and parameter naming checks passed")
