"""Dump compact evidence previews for census encoding. Stdlib only."""
from __future__ import annotations

import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
TEXT = HERE / "data" / "evidence" / "text"
INV = json.loads((HERE / "data" / "evidence" / "inventory.json").read_text(encoding="utf-8"))
OUT = HERE / "data" / "evidence" / "previews.txt"


def main() -> None:
    lines = []
    for r in INV:
        path = TEXT / r["file"]
        raw = path.read_text(encoding="utf-8", errors="replace")
        _, _, body = raw.partition("\n\n")
        preview = " ".join(body.split())[:900]
        lines.append("=" * 72)
        lines.append(f"{r['file']}  bytes={r['bytes']}  thin={r['thin']}")
        lines.append(r["header"])
        lines.append(preview)
        lines.append("")
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print("wrote", OUT, "lines", len(lines))


if __name__ == "__main__":
    main()
