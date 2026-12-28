"""Extract Wikipedia infobox fields from raw fetched HTML. Stdlib only."""
from __future__ import annotations

import html
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
EVIDENCE = HERE / "data" / "evidence"
OUT = EVIDENCE / "wiki-infoboxes.json"

TAG = re.compile(r"<[^>]+>")
WS = re.compile(r"\s+")
KEYS = (
    "Typing discipline",
    "Paradigm",
    "Memory management",
    "Designed by",
    "First appeared",
    "Filename extensions",
    "Influenced by",
    "License",
    "Website",
    "OS",
    "Platform",
    "Implementation language",
)


def textify(s: str) -> str:
    s = TAG.sub(" ", s)
    s = html.unescape(s)
    return WS.sub(" ", s).strip()


def infobox(html_text: str) -> dict[str, str]:
    out = {}
    for key in KEYS:
        pat = re.compile(
            rf"<th[^>]*>.*?{re.escape(key)}.*?</th>\s*<td[^>]*>(.*?)</td>",
            re.I | re.S,
        )
        m = pat.search(html_text)
        if m:
            out[key] = textify(m.group(1))[:300]
    return out


def wiki_files() -> list[Path]:
    files = []
    for folder in (EVIDENCE, EVIDENCE / "newest", EVIDENCE / "gaps"):
        if not folder.exists():
            continue
        for path in sorted(folder.glob("*.txt")):
            raw = path.read_text(encoding="utf-8", errors="replace")[:240]
            if "wikipedia.org" in raw.lower():
                files.append(path)
    return files


def main() -> None:
    rows = []
    for path in wiki_files():
        raw = path.read_text(encoding="utf-8", errors="replace")
        header, _, body = raw.partition("\n\n")
        url = ""
        for line in header.splitlines():
            if line.startswith("URL:"):
                url = line[4:].strip()
        info = infobox(body)
        title_m = re.search(r"<title>(.*?)</title>", body, re.I | re.S)
        title = textify(title_m.group(1)) if title_m else path.stem
        rows.append(
            {
                "file": str(path.relative_to(EVIDENCE)).replace("\\", "/"),
                "url": url,
                "title": title,
                "infobox": info,
                "has_infobox": bool(info),
            }
        )
    OUT.write_text(json.dumps(rows, indent=2), encoding="utf-8")
    print("wiki files", len(rows), "with infobox", sum(1 for r in rows if r["has_infobox"]))
    for r in rows:
        box = r["infobox"]
        typing = box.get("Typing discipline", "")
        mem = box.get("Memory management", "")
        para = box.get("Paradigm", "")
        print(f"{r['file']:40s} typing={typing[:50]!s:50s} mem={mem[:40]!s:40s} para={para[:50]}")


if __name__ == "__main__":
    main()
