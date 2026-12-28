"""Tally the evidence-labelled census. Stdlib only.

Unknown values are excluded from percentages. Denominators are the
languages with a known value for that feature, not the full unique set.
"""

from __future__ import annotations

import csv
import json
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
DATA = HERE / "data"
CENSUS = DATA / "census.csv"

FEATURES = [
    "block_style",
    "semicolons",
    "assignment",
    "equality",
    "generics_brackets",
    "line_comment",
    "significant_whitespace",
    "typing",
    "inference",
    "adts",
    "null_policy",
    "units",
    "memory",
    "bounds_checks",
    "overflow",
    "undefined_behavior",
    "errors",
    "effects_io",
    "concurrency",
    "metaprogramming",
    "modules",
    "ffi_c_abi",
    "closures",
    "pattern_matching",
    "package_manager",
    "repl_script",
    "freestanding_no_os",
]


def known(value: str) -> bool:
    if not value or value == "unknown":
        return False
    if str(value).startswith("unknown"):
        return False
    return True


def tally(rows: list[dict[str, str]], pred) -> dict:
    subset = [r for r in rows if pred(r)]
    out = {"n": len(subset), "features": {}}
    for feat in FEATURES:
        vals = [r[feat] for r in subset if known(r.get(feat, ""))]
        counts = Counter(vals)
        known_n = len(vals)
        dist = []
        for name, count in counts.most_common():
            pct = round(100.0 * count / known_n, 1) if known_n else 0.0
            dist.append({"value": name, "count": count, "pct_of_known": pct})
        out["features"][feat] = {
            "known_n": known_n,
            "unknown_n": len(subset) - known_n,
            "distribution": dist,
        }
    cov = Counter(r.get("coverage", "unknown") for r in subset)
    out["coverage"] = dict(cov)
    return out


def main() -> None:
    with CENSUS.open(encoding="utf-8", newline="") as f:
        rows = list(csv.DictReader(f))
    report = {
        "unique": tally(rows, lambda r: True),
        "tiobe": tally(rows, lambda r: r["in_tiobe"] == "True"),
        "newest": tally(rows, lambda r: r["in_newest"] == "True"),
        "docs_or_source": tally(
            rows, lambda r: "docs" in r.get("coverage", "") or "source" in r.get("coverage", "")
        ),
    }
    (DATA / "census-tally.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    print("unique_n", report["unique"]["n"])
    print("coverage", report["unique"]["coverage"])
    for feat in (
        "typing",
        "memory",
        "semicolons",
        "line_comment",
        "assignment",
        "errors",
        "null_policy",
        "closures",
        "pattern_matching",
        "package_manager",
        "repl_script",
        "freestanding_no_os",
        "effects_io",
        "block_style",
    ):
        block = report["unique"]["features"][feat]
        print(f"\n{feat} known={block['known_n']} unknown={block['unknown_n']}")
        for item in block["distribution"][:8]:
            print(f"  {item['value']}: {item['count']} ({item['pct_of_known']}% of known)")


if __name__ == "__main__":
    main()
