"""Export catalog maps from Wikipedia infoboxes and comparison tables. Stdlib only."""
from __future__ import annotations

import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
EV = HERE / "data" / "evidence"
INFO = json.loads((EV / "wiki-infoboxes.json").read_text(encoding="utf-8"))
COMP = json.loads((EV / "wiki-compare.json").read_text(encoding="utf-8"))
OUT = EV / "catalog-maps.json"

MEM_OK = re.compile(
    r"garbage|manual|automatic|reference.?count|ARC|ownership|region|arena|linear|managed|unmanaged|optional",
    re.I,
)


def typing_norm(s: str) -> str:
    t = s.lower()
    if not t:
        return ""
    if "gradual" in t:
        return "static-gradual" if "static" in t else "gradual"
    if "static" in t and "dynamic" in t:
        return "static+dynamic"
    if "static" in t:
        if "weak" in t:
            return "static-weak"
        return "static"
    if "dynamic" in t:
        if "weak" in t:
            return "dynamic-weak"
        return "dynamic"
    if "untyped" in t or t.strip() == "none":
        return "untyped"
    if "inferred" in t:
        return "static"
    if "strong" in t:
        return "strong-unspecified-static-or-dynamic"
    return s[:80]


def mem_norm(s: str) -> str:
    t = s.lower()
    if not MEM_OK.search(s):
        return ""
    if "garbage" in t and "manual" in t:
        return "gc-or-manual"
    if "optional" in t and ("manual" in t or "automatic" in t):
        return "optional-manual"
    if "garbage" in t:
        return "gc"
    if "reference" in t or "arc" in t:
        return "refcount"
    if "manual" in t:
        return "manual"
    if "automatic" in t:
        return "automatic"
    return s[:80]


def main() -> None:
    infobox_rows = []
    for r in INFO:
        box = r.get("infobox") or {}
        typing = box.get("Typing discipline", "")
        mem = box.get("Memory management", "")
        para = box.get("Paradigm", "")
        if not (typing or mem or para):
            continue
        infobox_rows.append(
            {
                "file": r["file"],
                "url": r["url"],
                "title": r["title"],
                "typing_raw": typing,
                "typing": typing_norm(typing),
                "memory_raw": mem,
                "memory": mem_norm(mem),
                "paradigm": para[:160],
            }
        )

    types = COMP["tables"]["wiki-compare-types.txt"]
    type_table = []
    if len(types) > 1:
        header = types[1][0]
        for row in types[1][1:]:
            type_table.append({"header": header, "row": row})

    syntax = COMP["tables"]["wiki-compare-syntax.txt"]
    delim = []
    comments = []
    if len(syntax) > 1:
        for row in syntax[1][1:]:
            delim.append(row)
    if len(syntax) > 3:
        for row in syntax[3][1:]:
            comments.append(row)

    payload = {
        "infoboxes": infobox_rows,
        "type_table_n": len(type_table),
        "type_table": type_table,
        "delim": delim,
        "comments": comments,
    }
    OUT.write_text(json.dumps(payload, indent=2), encoding="utf-8")
    print("infobox usable", len(infobox_rows))
    print("type table", len(type_table))
    print("delim", len(delim))
    print("comments", len(comments))
    print("--- infoboxes ---")
    for r in infobox_rows:
        print(f"{r['file']:42s} {r['typing']:22s} {r['memory']:16s} {r['typing_raw'][:40]}")
    print("--- delim ---")
    for row in delim:
        print(" | ".join(row)[:160])
    print("--- comments ---")
    for row in comments:
        print(" | ".join(row)[:200])
    print("--- types sample ---")
    for item in type_table[:20]:
        print(" | ".join(item["row"])[:180])


if __name__ == "__main__":
    main()
