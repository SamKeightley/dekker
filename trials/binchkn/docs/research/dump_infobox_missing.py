"""Dump Wikipedia infoboxes for unique-set languages. Stdlib only."""
from __future__ import annotations

import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
INFO = HERE / "data" / "evidence" / "wiki-infoboxes.json"
OUT = HERE / "data" / "evidence" / "infobox-dump.txt"

KEEP = (
    "typing",
    "memory",
    "paradigm",
    "os",
    "filename",
    "influenced by",
    "designed by",
    "first appeared",
    "license",
    "website",
    "platform",
    "implementation",
)


def main() -> None:
    rows = json.loads(INFO.read_text(encoding="utf-8"))
    lines = []
    seen = set()
    for box in rows:
        stem = Path(box.get("file", "")).name
        if stem in seen:
            continue
        seen.add(stem)
        ib = box.get("infobox") or {}
        keep = {k: v for k, v in ib.items() if any(s in k.lower() for s in KEEP)}
        lines.append(f"{stem} | {box.get('title','')} | {keep}")
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print("wrote", OUT, "n", len(lines))


if __name__ == "__main__":
    main()
