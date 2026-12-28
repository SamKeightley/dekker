#!/usr/bin/env python3
"""Test runner for Verid trial grammar, LL(1) table-driven parser, and Rosetta `.vd` corpus."""
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PROTO = ROOT / "prototype" / "verid_ll1.py"

if __name__ == "__main__":
    res = subprocess.run([sys.executable, str(PROTO)], check=False)
    sys.exit(res.returncode)
