"""List census rows with unknown coverage or few known features."""
from __future__ import annotations

import csv
from pathlib import Path

HERE = Path(__file__).resolve().parent
CENSUS = HERE / "data" / "census.csv"
FEATURES = [
    "block_style", "semicolons", "assignment", "equality", "generics_brackets",
    "line_comment", "significant_whitespace", "typing", "inference", "adts",
    "null_policy", "units", "memory", "bounds_checks", "overflow",
    "undefined_behavior", "errors", "effects_io", "concurrency",
    "metaprogramming", "modules", "ffi_c_abi", "closures", "pattern_matching",
    "package_manager", "repl_script", "freestanding_no_os",
]


def known(v: str) -> bool:
    if not v or v == "unknown":
        return False
    if v.startswith("unknown"):
        return False
    return True


def main() -> None:
    with CENSUS.open(encoding="utf-8", newline="") as f:
        rows = list(csv.DictReader(f))
    print("UNKNOWN COVERAGE")
    for r in rows:
        if r["coverage"] == "unknown":
            print(" ", r["name"], r["key"], "tiobe", r["in_tiobe"], "newest", r["in_newest"])
    print("THIN <3 known features")
    for r in rows:
        n = sum(1 for f in FEATURES if known(r.get(f, "")))
        if n < 3:
            print(f"  {n} {r['name']} coverage={r['coverage']} typing={r['typing']} memory={r['memory']}")
    print("PSEUDO-UNKNOWN VALUES")
    for r in rows:
        for f in FEATURES:
            v = r.get(f, "")
            if v.startswith("unknown") and v != "unknown":
                print(f"  {r['name']} {f}={v}")


if __name__ == "__main__":
    main()
