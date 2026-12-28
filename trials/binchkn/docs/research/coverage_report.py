"""Coverage and idea-seed helper counts. Stdlib only."""
from __future__ import annotations

import csv
import json
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
DATA = HERE / "data"
CENSUS = DATA / "census.csv"
FEATURES = [
    "block_style", "semicolons", "assignment", "equality", "generics_brackets",
    "line_comment", "significant_whitespace", "typing", "inference", "adts",
    "null_policy", "units", "memory", "bounds_checks", "overflow",
    "undefined_behavior", "errors", "effects_io", "concurrency",
    "metaprogramming", "modules", "ffi_c_abi", "closures", "pattern_matching",
    "package_manager", "repl_script", "freestanding_no_os",
]


def known(v: str) -> bool:
    s = (v or "").strip()
    return bool(s) and s != "unknown" and not s.startswith("unknown")


def band(rows, pred):
    subset = [r for r in rows if pred(r)]
    any_feat = [r for r in subset if any(known(r.get(f, "")) for f in FEATURES)]
    docs = [
        r for r in subset
        if r.get("coverage", "").startswith("docs") or "source" in r.get("coverage", "")
    ]
    catalog_only = [r for r in subset if r.get("coverage") == "catalog"]
    partial = [r for r in subset if r.get("coverage") == "catalog+partial-docs"]
    unknown = [r for r in subset if r.get("coverage") == "unknown"]
    feat_counts = {f: sum(1 for r in subset if known(r.get(f, ""))) for f in FEATURES}
    return {
        "n": len(subset),
        "any_feature": len(any_feat),
        "docs_or_source": len(docs),
        "catalog_partial_docs": len(partial),
        "catalog_only": len(catalog_only),
        "unknown_coverage": len(unknown),
        "unknown_names": [r["name"] for r in unknown],
        "thin_any_feature_lt3": [
            r["name"] for r in subset
            if 0 < sum(1 for f in FEATURES if known(r.get(f, ""))) < 3
        ],
        "feature_known": feat_counts,
    }


def pair(rows, a, aval, b, bval):
    both = [
        r["name"] for r in rows
        if known(r.get(a, "")) and known(r.get(b, ""))
        and aval in r[a] and bval in r[b]
    ]
    return both


def main() -> None:
    with CENSUS.open(encoding="utf-8", newline="") as f:
        rows = list(csv.DictReader(f))
    report = {
        "unique": band(rows, lambda r: True),
        "tiobe": band(rows, lambda r: r["in_tiobe"] == "True"),
        "newest": band(rows, lambda r: r["in_newest"] == "True"),
    }
    # co-occurrence samples
    evidenced = [r for r in rows if any(known(r.get(f, "")) for f in FEATURES)]
    combos = {}
    for label, a, av, b, bv in [
        ("gc_and_exceptions", "memory", "gc", "errors", "exception"),
        ("ownership_and_result", "memory", "ownership", "errors", "Result"),
        ("static_and_optional", "typing", "static", "null_policy", "option"),
        ("dynamic_and_null", "typing", "dynamic", "null_policy", "null"),
        ("capabilities", "effects_io", "capab", "typing", "static"),
        ("freestanding_and_manual", "freestanding_no_os", "yes", "memory", "manual"),
        ("closures_and_pattern", "closures", "yes", "pattern_matching", "yes"),
        ("no_null_and_result", "null_policy", "no-null", "errors", "Result"),
        ("gc_and_manual", "memory", "gc", "memory", "manual"),
    ]:
        combos[label] = pair(evidenced, a, av, b, bv)
    report["combos"] = {k: {"n": len(v), "examples": v[:12]} for k, v in combos.items()}
    out = DATA / "coverage-report.json"
    out.write_text(json.dumps(report, indent=2), encoding="utf-8")
    print("unique any_feature", report["unique"]["any_feature"], "/", report["unique"]["n"])
    print("unique docs", report["unique"]["docs_or_source"], "partial", report["unique"]["catalog_partial_docs"])
    print("unique unknown", report["unique"]["unknown_names"])
    print("tiobe any", report["tiobe"]["any_feature"], "/", report["tiobe"]["n"], "docs", report["tiobe"]["docs_or_source"], "unknown", report["tiobe"]["unknown_names"])
    print("newest any", report["newest"]["any_feature"], "/", report["newest"]["n"], "docs", report["newest"]["docs_or_source"], "unknown", report["newest"]["unknown_names"])
    print("thin", report["unique"]["thin_any_feature_lt3"])
    print("feature known unique:")
    for f, n in report["unique"]["feature_known"].items():
        print(f"  {f}: {n}")
    print("combos:")
    for k, v in report["combos"].items():
        print(f"  {k}: {v['n']} {v['examples']}")


if __name__ == "__main__":
    main()
