"""List PLDB docs URLs for TIOBE and newest languages. Stdlib only."""
from __future__ import annotations

import csv
from pathlib import Path

DATA = Path(__file__).resolve().parents[1]
pldb_rows = list(csv.DictReader((DATA / "pldb.csv").open(encoding="utf-8")))
by_id = {r["id"]: r for r in pldb_rows}
by_name = {(r.get("name") or "").strip().lower(): r for r in pldb_rows}

newest = list(csv.DictReader((DATA / "newest-100.csv").open(encoding="utf-8")))
print("=== NEWEST ===")
for r in newest:
    p = by_id.get(r["pldb_id"], {})
    docs = p.get("docs") or r.get("website") or ""
    spec = p.get("spec") or ""
    print(f"{r['newest_rank']:>3} {r['name'][:32]:32} docs={docs[:80]} spec={spec[:60]}")

aliases = {
    "delphi/object pascal": "object pascal",
    "classic visual basic": "visual basic",
    "wolfram": "wolfram language",
    "ms-dos batch": "batch file",
    "(visual) foxpro": "visual foxpro",
}
print("=== TIOBE ===")
tiobe = list(csv.DictReader((DATA / "tiobe-2026-12.csv").open(encoding="utf-8")))
for item in tiobe:
    name = item["name"]
    key = aliases.get(name.lower(), name.lower())
    r = by_name.get(key) or by_name.get(name.lower())
    if not r:
        hits = [
            x
            for x in pldb_rows
            if name.lower() in (x.get("name") or "").lower()
            or (x.get("name") or "").lower() in name.lower()
        ]
        r = hits[0] if hits else None
    if not r:
        print(f"NOMATCH {name}")
        continue
    print(
        f"{name[:28]:28} id={r['id'][:22]:22} docs={(r.get('docs') or '')[:60]} "
        f"spec={(r.get('spec') or '')[:40]} web={(r.get('website') or '')[:40]}"
    )
