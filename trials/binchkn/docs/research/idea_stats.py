"""Compute idea-seed statistics from census.csv. Stdlib only. Unknown excluded."""
from __future__ import annotations

import csv
import json
from collections import Counter, defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
DATA = HERE / "data"
OUT = DATA / "idea-stats.json"


def known(v: str) -> bool:
    if not v or v == "unknown":
        return False
    if str(v).startswith("unknown"):
        return False
    return True


def bucket_typing(v: str) -> str:
    if not known(v):
        return "unknown"
    s = v.lower()
    if "static" in s and "dynamic" in s:
        return "mixed-static-dynamic"
    if s.startswith("static") or "static" in s:
        return "static-family"
    if "dynamic" in s:
        return "dynamic-family"
    return "other:" + v


def bucket_memory(v: str) -> str:
    if not known(v):
        return "unknown"
    s = v.lower()
    # Do not use bare "own": it is a substring of "unknown".
    if (
        "ownership" in s
        or "borrow" in s
        or "affine" in s
        or "linear" in s
        or s.startswith("own")
    ):
        return "ownership-linear"
    if "manual" in s or "allocator" in s:
        return "manual-or-allocators"
    if "arc" in s or "refcount" in s:
        return "arc-refcount"
    if "gc" in s:
        return "gc-family"
    if "region" in s or "arena" in s or "soa" in s or "generational" in s:
        return "regions-handles-soa"
    return "other:" + v


def bucket_null(v: str) -> str:
    if not known(v):
        return "unknown"
    s = v.lower()
    if "option" in s or "maybe" in s or "no-null" in s or "nullable-types" in s or "null-safe" in s or "nil-checker" in s or "sound-null" in s:
        return "optional-or-no-null"
    if "null" in s or "nil" in s or "none" in s or "nothing" in s or "undef" in s:
        return "null-or-nil"
    return "other:" + v


def bucket_errors(v: str) -> str:
    if not known(v):
        return "unknown"
    s = v.lower()
    if "result" in s or "error-union" in s or "fallible" in s or "try-ok" in s or "option-or-result" in s:
        return "result-or-error-union"
    if "exception" in s or "throw" in s or "try-catch" in s:
        return "exceptions"
    if "errno" in s or "return-code" in s or "exit-status" in s or "errorlevel" in s:
        return "codes-or-status"
    return "other:" + v


def bucket_assign(v: str) -> str:
    if not known(v):
        return "unknown"
    s = v.lower().strip()
    has_colon_eq = ":=" in s
    without_colon_eq = s.replace(":=", " ")
    has_eq = "=" in without_colon_eq
    if "declare" in s or "mutate" in s or (has_colon_eq and has_eq) or (has_colon_eq and "let" in s):
        return "distinct-bind-mutate"
    if s == ":=" or (has_colon_eq and not has_eq):
        return ":="
    if s == "=":
        return "="
    if "let" in s:
        return "let"
    return "other:" + v


def names(rows, pred):
    return [r["name"] for r in rows if pred(r)]


def main() -> None:
    with (DATA / "census.csv").open(encoding="utf-8", newline="") as f:
        rows = list(csv.DictReader(f))

    def feat(field, bucket_fn=None):
        known_rows = [r for r in rows if known(r.get(field, ""))]
        dist = Counter((bucket_fn(r[field]) if bucket_fn else r[field]) for r in known_rows)
        return {
            "known_n": len(known_rows),
            "unknown_n": len(rows) - len(known_rows),
            "distribution": dist.most_common(),
        }

    newest = [r for r in rows if r["in_newest"] == "True"]
    tiobe = [r for r in rows if r["in_tiobe"] == "True"]

    def known_subset(subset, field):
        return [r for r in subset if known(r.get(field, ""))]

    stats = {
        "n": len(rows),
        "typing": feat("typing", bucket_typing),
        "memory": feat("memory", bucket_memory),
        "null": feat("null_policy", bucket_null),
        "errors": feat("errors", bucket_errors),
        "assignment": feat("assignment", bucket_assign),
        "block_style": feat("block_style"),
        "line_comment": feat("line_comment"),
        "semicolons": feat("semicolons"),
        "closures": feat("closures"),
        "pattern_matching": feat("pattern_matching"),
        "package_manager": feat("package_manager"),
        "repl_script": feat("repl_script"),
        "effects_io": feat("effects_io"),
        "freestanding": feat("freestanding_no_os"),
        "modules": feat("modules"),
        "newest_typing": Counter(bucket_typing(r["typing"]) for r in known_subset(newest, "typing")),
        "tiobe_typing": Counter(bucket_typing(r["typing"]) for r in known_subset(tiobe, "typing")),
        "newest_memory": Counter(bucket_memory(r["memory"]) for r in known_subset(newest, "memory")),
        "tiobe_memory": Counter(bucket_memory(r["memory"]) for r in known_subset(tiobe, "memory")),
        "newest_errors": Counter(bucket_errors(r["errors"]) for r in known_subset(newest, "errors")),
        "tiobe_errors": Counter(bucket_errors(r["errors"]) for r in known_subset(tiobe, "errors")),
        "newest_null": Counter(bucket_null(r["null_policy"]) for r in known_subset(newest, "null_policy")),
        "tiobe_null": Counter(bucket_null(r["null_policy"]) for r in known_subset(tiobe, "null_policy")),
    }

    # co-occurrence on rows where both fields known
    pairs = {}
    checks = [
        ("static_optional", lambda r: bucket_typing(r["typing"]) == "static-family" and bucket_null(r["null_policy"]) == "optional-or-no-null"),
        ("static_null", lambda r: bucket_typing(r["typing"]) == "static-family" and bucket_null(r["null_policy"]) == "null-or-nil"),
        ("gc_exceptions", lambda r: bucket_memory(r["memory"]) == "gc-family" and bucket_errors(r["errors"]) == "exceptions"),
        ("ownership_result", lambda r: bucket_memory(r["memory"]) == "ownership-linear" and bucket_errors(r["errors"]) == "result-or-error-union"),
        ("manual_result", lambda r: bucket_memory(r["memory"]) == "manual-or-allocators" and bucket_errors(r["errors"]) == "result-or-error-union"),
        ("gc_result", lambda r: bucket_memory(r["memory"]) == "gc-family" and bucket_errors(r["errors"]) == "result-or-error-union"),
        ("eq_assign_and_static", lambda r: known(r["assignment"]) and r["assignment"] == "=" and bucket_typing(r["typing"]) == "static-family"),
        ("distinct_bind", lambda r: known(r["assignment"]) and bucket_assign(r["assignment"]) == "distinct-bind-mutate"),
        ("ambient_and_gc", lambda r: known(r["effects_io"]) and "ambient" in r["effects_io"] and bucket_memory(r["memory"]) == "gc-family"),
        ("capabilities", lambda r: known(r["effects_io"]) and ("capab" in r["effects_io"].lower() or r["effects_io"] in {"capabilities", "capabilities-needs", "host-capabilities", "contexts-capabilities-docs-nav"})),
        ("closures_yes", lambda r: known(r["closures"]) and (r["closures"].startswith("yes") or r["closures"] in {"lambdas", "blocks", "anonymous-functions", "script-functions", "functions-are-values", "explicit-capture", "fun", "fn", "lambda", "scriptblocks", "handlers", "procedures-as-words"})),
        ("pattern_yes", lambda r: known(r["pattern_matching"]) and (r["pattern_matching"] in {"yes", "match", "yes-match", "case", "yes-3", "yes-chapter"} or r["pattern_matching"].startswith("yes"))),
        ("pkg_yes", lambda r: known(r["package_manager"]) and r["package_manager"] not in {"no", "no-official", "no-language-pm"}),
        ("repl_yes", lambda r: known(r["repl_script"]) and (r["repl_script"] in {"yes", "playground", "ide", "cli", "editor", "host", "embedded", "notebook"} or r["repl_script"].startswith("yes"))),
        ("freestanding_yes", lambda r: known(r["freestanding_no_os"]) and r["freestanding_no_os"] not in {"no"}),
    ]
    for label, pred in checks:
        # only evaluate when required fields known
        hits = []
        for r in rows:
            try:
                if pred(r):
                    hits.append(r["name"])
            except Exception:
                continue
        pairs[label] = {"n": len(hits), "examples": hits[:15]}
    stats["pairs"] = pairs

    # contradictory pairs
    both_known_assign_eq = [
        r["name"] for r in rows if known(r["assignment"]) and known(r["equality"]) and r["assignment"] == "=" and r["equality"] == "="
    ]
    stats["assign_eq_both_equals"] = both_known_assign_eq

    OUT.write_text(json.dumps(stats, indent=2, default=list), encoding="utf-8")
    print("wrote", OUT)
    print("typing", stats["typing"])
    print("memory", stats["memory"])
    print("null", stats["null"])
    print("errors", stats["errors"])
    print("assignment", stats["assignment"])
    print("newest typing", dict(stats["newest_typing"]))
    print("tiobe typing", dict(stats["tiobe_typing"]))
    print("newest memory", dict(stats["newest_memory"]))
    print("tiobe memory", dict(stats["tiobe_memory"]))
    print("newest errors", dict(stats["newest_errors"]))
    print("tiobe errors", dict(stats["tiobe_errors"]))
    print("pairs:")
    for k, v in pairs.items():
        print(f"  {k}: {v['n']} {v['examples'][:8]}")
    print("assign= and equality= :", both_known_assign_eq)


if __name__ == "__main__":
    main()
