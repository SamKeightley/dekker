"""Parse Wikipedia comparison tables into catalog rows. Stdlib only."""
from __future__ import annotations

import html
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
GAPS = HERE / "data" / "evidence" / "gaps"
OUT = HERE / "data" / "evidence" / "wiki-compare.json"

TAG = re.compile(r"<[^>]+>")
WS = re.compile(r"\s+")


def textify(s: str) -> str:
    s = TAG.sub(" ", s)
    s = html.unescape(s)
    return WS.sub(" ", s).strip()


def tables(html_text: str) -> list[list[list[str]]]:
    out = []
    for tm in re.finditer(r"<table[^>]*>(.*?)</table>", html_text, re.I | re.S):
        rows = []
        for rm in re.finditer(r"<tr[^>]*>(.*?)</tr>", tm.group(1), re.I | re.S):
            cells = [textify(c) for c in re.findall(r"<t[hd][^>]*>(.*?)</t[hd]>", rm.group(1), re.I | re.S)]
            if cells:
                rows.append(cells)
        if rows:
            out.append(rows)
    return out


def main() -> None:
    report = {}
    for name in ("wiki-compare-syntax.txt", "wiki-compare-types.txt", "wiki-compare.txt"):
        path = GAPS / name
        raw = path.read_text(encoding="utf-8", errors="replace")
        _, _, body = raw.partition("\n\n")
        ts = tables(body)
        report[name] = {
            "n_tables": len(ts),
            "tables": [
                {
                    "n_rows": len(t),
                    "header": t[0][:12] if t else [],
                    "sample": t[1:6],
                }
                for t in ts[:12]
            ],
        }
        print("==", name, "tables", len(ts))
        for i, t in enumerate(ts[:8]):
            print(" table", i, "rows", len(t), "header", t[0][:10] if t else [])
    # Full dump of type-system and syntax tables for encoding
    full = {}
    for name in ("wiki-compare-syntax.txt", "wiki-compare-types.txt", "wiki-compare.txt"):
        path = GAPS / name
        raw = path.read_text(encoding="utf-8", errors="replace")
        _, _, body = raw.partition("\n\n")
        full[name] = tables(body)
    OUT.write_text(json.dumps({"summary": report, "tables": full}, indent=2), encoding="utf-8")
    print("wrote", OUT)


if __name__ == "__main__":
    main()
