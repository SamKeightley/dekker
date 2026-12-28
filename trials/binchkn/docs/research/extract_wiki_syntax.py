"""Extract Wikipedia syntax/features sections for census languages. Stdlib only."""
from __future__ import annotations

import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
TEXT = HERE / "data" / "evidence" / "text"
OUT = HERE / "data" / "evidence" / "wiki-syntax-extract.txt"

MARKERS = (
    "syntax",
    "hello world",
    "example",
    "features",
    "typing",
    "memory",
    "garbage",
    "comment",
    "assignment",
    "null",
    "exception",
    "pattern",
    "closure",
    "lambda",
    "package",
    "module",
)


def wiki_body(raw: str) -> str:
    # Drop the Wikipedia chrome that precedes the article lead.
    for needle in (
        "From Wikipedia, the free encyclopedia",
        "Jump to content",
    ):
        idx = raw.find(needle)
        if idx != -1:
            raw = raw[idx:]
            break
    return raw


def snippets(text: str, window: int = 280) -> list[str]:
    low = text.lower()
    hits = []
    seen = set()
    for marker in MARKERS:
        start = 0
        found = 0
        while found < 2:
            i = low.find(marker, start)
            if i < 0:
                break
            a = max(0, i - 80)
            b = min(len(text), i + window)
            chunk = " ".join(text[a:b].split())
            key = chunk[:80]
            if key not in seen:
                seen.add(key)
                hits.append(f"[{marker}] {chunk}")
            start = i + len(marker)
            found += 1
    return hits[:18]


def main() -> None:
    files = sorted(p for p in TEXT.rglob("*.txt") if "wiki" in p.name.lower())
    lines = []
    for path in files:
        raw = path.read_text(encoding="utf-8", errors="replace")
        header, _, body = raw.partition("\n\n")
        url = ""
        for line in header.splitlines():
            if line.startswith("URL:"):
                url = line[4:].strip()
        article = wiki_body(body)
        rel = str(path.relative_to(TEXT)).replace("\\", "/")
        lines.append("=" * 70)
        lines.append(f"{rel} {url} bytes={path.stat().st_size}")
        # lead
        lead = " ".join(article.split())[:900]
        lines.append("LEAD " + lead)
        for snip in snippets(article):
            lines.append(snip)
        lines.append("")
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print("wrote", OUT, "files", len(files), "chars", OUT.stat().st_size)


if __name__ == "__main__":
    main()
