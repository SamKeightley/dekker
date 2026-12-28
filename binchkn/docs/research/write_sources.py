"""Write a sidecar sources table from census.csv. Stdlib only."""
from __future__ import annotations

import csv
from pathlib import Path

HERE = Path(__file__).resolve().parent
DATA = HERE / "data"


def main() -> None:
    with (DATA / "census.csv").open(encoding="utf-8", newline="") as f:
        rows = list(csv.DictReader(f))
    out = DATA / "census-sources.csv"
    fields = [
        "name", "key", "in_tiobe", "in_newest", "coverage",
        "docs_sources", "catalog_sources",
    ]
    with out.open("w", encoding="utf-8", newline="") as f:
        w = csv.DictWriter(f, fieldnames=fields, extrasaction="ignore")
        w.writeheader()
        w.writerows(rows)
    print("wrote", out, "rows", len(rows))


if __name__ == "__main__":
    main()
