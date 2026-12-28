"""Strip gap fetches into text digests. Stdlib only."""
from __future__ import annotations

import html
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
SRC = HERE / "data" / "evidence" / "gaps"
OUT = HERE / "data" / "evidence" / "text" / "gaps"
OUT.mkdir(parents=True, exist_ok=True)

TAG = re.compile(r"<script[\s\S]*?</script>|<style[\s\S]*?</style>|<[^>]+>", re.I)
WS = re.compile(r"\s+")


def strip_html(raw: str) -> str:
    text = TAG.sub(" ", raw)
    text = html.unescape(text)
    return WS.sub(" ", text).strip()


def main() -> None:
    n = 0
    for path in sorted(SRC.glob("*.txt")):
        raw = path.read_text(encoding="utf-8", errors="replace")
        header, _, body = raw.partition("\n\n")
        text = strip_html(body) if "<" in body[:200] or "<html" in body[:500].lower() else body
        OUT.joinpath(path.name).write_text(header + "\n\n" + text[:50000], encoding="utf-8")
        n += 1
    print("stripped", n)


if __name__ == "__main__":
    main()
