"""Match census language names to Wikipedia catalog rows. Stdlib only."""
from __future__ import annotations

import csv
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
DATA = HERE / "data"
CAT = json.loads((DATA / "evidence" / "catalog-maps.json").read_text(encoding="utf-8"))


def norm(s: str) -> str:
    s = s.lower()
    s = s.replace("–", "-").replace("—", "-")
    s = re.sub(r"\[.*?\]", "", s)
    s = re.sub(r"[^a-z0-9+#./ -]", "", s)
    s = re.sub(r"\s+", " ", s).strip()
    aliases = {
        "c++": "c++",
        "c#": "c#",
        "f#": "f#",
        "visual basic .net": "visual basic",
        "visual basic (.net)": "visual basic",
        "object pascal ( delphi )": "object pascal",
        "object pascal (delphi)": "object pascal",
        "delphi/object pascal": "object pascal",
        "mathematica a.k.a. wolfram": "wolfram language",
        "wolfram": "wolfram language",
        "standard ml": "ml",
        "assembly language": "assembly",
        "ms-dos batch": "batch file",
        "(visual) foxpro": "foxpro",
        "gql (graph query language)": "gql",
        "beef-lang": "beef",
        "v (vlang)": "v",
        "actionscript 3.0": "actionscript",
        "common lisp": "common lisp",
        "lisp": "lisp",
    }
    return aliases.get(s, s)


def main() -> None:
    with (DATA / "census.csv").open(encoding="utf-8", newline="") as f:
        census = list(csv.DictReader(f))
    names = {norm(r["name"]): r["name"] for r in census}
    # extra keys
    for r in census:
        names[r["key"]] = r["name"]

    print("=== TYPE TABLE MATCHES ===")
    type_hits = {}
    for item in CAT["type_table"]:
        row = item["row"]
        if not row:
            continue
        key = norm(row[0])
        if key in names or any(key == k or key.startswith(k + " ") for k in names):
            type_hits[key] = row
            print(names.get(key, key), "=>", " | ".join(row)[:180])

    print("\n=== DELIM MATCHES ===")
    for row in CAT["delim"]:
        key = norm(row[0])
        hit = key in names or any(k in key or key in k for k in names)
        if hit:
            print(" | ".join(row)[:180])

    print("\n=== UNMATCHED CENSUS ===")
    matched_type = set()
    for item in CAT["type_table"]:
        matched_type.add(norm(item["row"][0]))
    for r in census:
        k = r["key"]
        n = norm(r["name"])
        if n not in matched_type and k not in matched_type:
            print(r["name"], r["key"], "tiobe" if r["in_tiobe"] == "True" else "", "newest" if r["in_newest"] == "True" else "")


if __name__ == "__main__":
    main()
