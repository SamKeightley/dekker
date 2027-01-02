#!/usr/bin/env python3
"""Deterministic verification runner for all reference code snippets in library/snippets/."""

from __future__ import annotations

import os
from pathlib import Path
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent

COMMANDS = [
    ("bcast_dual demo", [sys.executable, "bcast_dual/bcast_dual.py"]),
    ("bcast_dual tests", [sys.executable, "-m", "unittest", "discover", "-s", "bcast_dual", "-p", "test_*.py"]),
    ("blood_dkstore demo", [sys.executable, "blood_dkstore/prototype/dkstore_and_layers_sim.py"]),
    (
        "blood_dkstore tests",
        [sys.executable, "-m", "unittest", "discover", "-s", "blood_dkstore/tests", "-p", "test_*.py"],
    ),
    ("pi0_psoup demo", [sys.executable, "pi0_psoup/prototype/psoup_condense.py"]),
    ("pi0_psoup tests", [sys.executable, "-m", "unittest", "discover", "-s", "pi0_psoup/tests", "-p", "test_*.py"]),
    ("ulsc_primordial_soup demo", [sys.executable, "ulsc_primordial_soup/primordial_soup_engine.py"]),
    (
        "ulsc_primordial_soup tests",
        [sys.executable, "-m", "unittest", "discover", "-s", "ulsc_primordial_soup", "-p", "test_*.py"],
    ),
    (
        "unified_precision_c_brace checker",
        [sys.executable, "unified_precision_c_brace/unified_pack/prototype/bck_ll1.py"],
    ),
    (
        "unified_precision_c_brace tests",
        [
            sys.executable,
            "-m",
            "unittest",
            "discover",
            "-s",
            "unified_precision_c_brace/unified_pack/tests",
            "-p",
            "test_*.py",
        ],
    ),
]


def main() -> int:
    env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1"}
    for label, cmd in COMMANDS:
        print(f"=== Running {label} ===")
        proc = subprocess.run(cmd, cwd=HERE, env=env, capture_output=True, text=True)
        if proc.returncode != 0:
            print(proc.stdout)
            print(proc.stderr, file=sys.stderr)
            return proc.returncode

    cc = shutil.which("clang") or shutil.which("gcc") or shutil.which("cc")
    if cc:
        for hdr in sorted((HERE / "dekker_memory_runtime").glob("*.h")):
            print(f"=== C11 syntax check: {hdr.name} ===")
            proc = subprocess.run(
                [cc, "-std=c11", "-Wall", "-Wextra", "-fsyntax-only", str(hdr)],
                cwd=HERE,
                capture_output=True,
                text=True,
            )
            if proc.returncode != 0:
                print(proc.stderr, file=sys.stderr)
                return proc.returncode

    print(f"ALL {len(COMMANDS)} SNIPPET SUITES (+ C11 RUNTIME HEADERS) PASSED!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
