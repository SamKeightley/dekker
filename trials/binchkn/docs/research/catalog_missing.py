"""Print catalog matches for unique-set languages. Stdlib only."""
from __future__ import annotations

import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from build_census import load_lists, unique_languages, _norm_catalog_name, load_wiki_catalog

OUT = HERE / "data" / "evidence" / "catalog-unique.txt"


def main() -> None:
    tiobe, newest, _ = load_lists()
    uniq = unique_languages(tiobe, newest)
    cat = load_wiki_catalog()
    lines = []
    hit = 0
    for key, meta in sorted(uniq.items()):
        bits = []
        if key in cat["types"]:
            bits.append("type=" + cat["types"][key]["typing"] + "/" + str(cat["types"][key].get("safety")))
        if key in cat["delim"]:
            bits.append("delim=" + cat["delim"][key])
        if key in cat["comments"]:
            bits.append("comment=" + cat["comments"][key])
        if bits:
            hit += 1
            lines.append(f"{key}: " + " | ".join(bits))
        else:
            lines.append(f"{key}: NO-CATALOG-MAP")
    lines.insert(0, f"catalog_hits {hit} / {len(uniq)}")
    # also dump unmatched catalog names that look close
    lines.append("\nUNMATCHED TYPE NAMES")
    keys = set(uniq)
    for name in sorted(cat["types"]):
        if name not in keys:
            lines.append("  type " + name)
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print("wrote", OUT)
    print("hits", hit, "unique", len(uniq))


if __name__ == "__main__":
    main()
