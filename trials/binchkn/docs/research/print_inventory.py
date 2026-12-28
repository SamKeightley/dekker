"""Print inventory slices. Stdlib only."""
from __future__ import annotations

import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
rows = json.loads((HERE / "data" / "evidence" / "inventory.json").read_text(encoding="utf-8"))


def show(pred) -> None:
    for r in rows:
        if pred(r):
            flag = " THIN" if r["thin"] else ""
            print(f"{r['bytes']:6d} {r['file']:40s}{flag} {r['header'][:100]}")


def main() -> None:
    which = sys.argv[1] if len(sys.argv) > 1 else "tiobe-rest"
    if which == "tiobe-rest":
        show(lambda r: (not r["file"].startswith("newest/")) and r["file"] >= "labview")
    elif which == "newest-a":
        show(lambda r: r["file"].startswith("newest/") and r["file"] < "newest/lil")
    elif which == "thin":
        show(lambda r: r["thin"])
    elif which == "failed":
        for name in (
            HERE / "data" / "evidence" / "fetch-log.json",
            HERE / "data" / "evidence" / "fetch-retry-log.json",
            HERE / "data" / "evidence" / "newest" / "fetch-log.json",
            HERE / "data" / "evidence" / "newest" / "fetch-retry-log.json",
        ):
            if not name.exists():
                continue
            print("==", name.name, "==")
            data = json.loads(name.read_text(encoding="utf-8"))
            for item in data:
                status = item.get("status")
                if status != 200:
                    print(status, item.get("key"), item.get("url"), item.get("error", "")[:80])


if __name__ == "__main__":
    main()
