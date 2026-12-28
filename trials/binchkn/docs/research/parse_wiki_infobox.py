"""Extract Wikipedia infobox fields from fetched HTML. Stdlib only."""
from __future__ import annotations

import html
import re
from pathlib import Path

EVIDENCE = Path(__file__).resolve().parent / "data" / "evidence"
TAG = re.compile(r"<[^>]+>")
WS = re.compile(r"\s+")

INFOBOX_KEYS = (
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
)


def textify(s: str) -> str:
    s = TAG.sub(" ", s)
    s = html.unescape(s)
    return WS.sub(" ", s).strip()


def infobox(html_text: str) -> dict[str, str]:
    # Wikipedia infobox rows: <th ...>Key</th> <td ...>Value</td>
    out = {}
    for key in INFOBOX_KEYS:
        pat = re.compile(
            rf"<th[^>]*>\s*{re.escape(key)}\s*</th>\s*<td[^>]*>(.*?)</td>",
            re.I | re.S,
        )
        m = pat.search(html_text)
        if m:
            out[key] = textify(m.group(1))[:240]
    return out


def main() -> None:
    files = sorted(EVIDENCE.glob("*-wiki.txt")) + sorted((EVIDENCE / "newest").glob("*-wiki.txt"))
    # also any file whose URL is wikipedia
    extra = []
    for path in list(EVIDENCE.glob("*.txt")) + list((EVIDENCE / "newest").glob("*.txt")):
        raw = path.read_text(encoding="utf-8", errors="replace")[:200]
        if "wikipedia.org" in raw.lower() and path not in files:
            extra.append(path)
    for path in files + extra:
        raw = path.read_text(encoding="utf-8", errors="replace")
        header, _, body = raw.partition("\n\n")
        info = infobox(body)
        if not info:
            continue
        print(f"== {path.name} ==")
        for k, v in info.items():
            print(f"  {k}: {v}")
        print()


if __name__ == "__main__":
    main()
