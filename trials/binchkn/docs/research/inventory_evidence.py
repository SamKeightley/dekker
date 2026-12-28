"""Inventory evidence digests: filename, bytes, URL header, preview. Stdlib only."""
from __future__ import annotations

import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
TEXT = HERE / "data" / "evidence" / "text"
OUT = HERE / "data" / "evidence" / "inventory.json"


def rec(path: Path, root: Path) -> dict:
    raw = path.read_text(encoding="utf-8", errors="replace")
    header, _, body = raw.partition("\n\n")
    first = header.splitlines()[0] if header else ""
    preview = " ".join(body.split())[:400]
    return {
        "file": str(path.relative_to(root)).replace("\\", "/"),
        "bytes": path.stat().st_size,
        "header": first[:240],
        "preview": preview,
        "thin": path.stat().st_size < 400 or len(preview) < 80,
    }


def main() -> None:
    rows = []
    for path in sorted(p for p in TEXT.glob("*.txt") if p.is_file()):
        rows.append(rec(path, TEXT))
    newest = TEXT / "newest"
    if newest.exists():
        for path in sorted(newest.glob("*.txt")):
            rows.append(rec(path, TEXT))
    OUT.write_text(json.dumps(rows, indent=2), encoding="utf-8")
    thin = [r for r in rows if r["thin"]]
    print("files", len(rows), "thin", len(thin))
    print("--- TIOBE files ---")
    for r in rows:
        if not r["file"].startswith("newest/"):
            flag = " THIN" if r["thin"] else ""
            print(f"{r['bytes']:6d} {r['file']:40s}{flag} {r['header'][:80]}")
    print("--- NEWEST files ---")
    for r in rows:
        if r["file"].startswith("newest/"):
            flag = " THIN" if r["thin"] else ""
            print(f"{r['bytes']:6d} {r['file']:40s}{flag} {r['header'][:80]}")


if __name__ == "__main__":
    main()
