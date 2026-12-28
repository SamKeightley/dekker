"""Strip fetched HTML into readable text digests. Stdlib only."""
from __future__ import annotations

import html
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
EVIDENCE = HERE / "data" / "evidence"
OUT = EVIDENCE / "text"
OUT.mkdir(parents=True, exist_ok=True)

TAG = re.compile(r"<script[\s\S]*?</script>|<style[\s\S]*?</style>|<[^>]+>", re.I)
WS = re.compile(r"\s+")


def strip_html(raw: str) -> str:
    text = TAG.sub(" ", raw)
    text = html.unescape(text)
    return WS.sub(" ", text).strip()


def digest_dir(src: Path, dest: Path) -> int:
    dest.mkdir(parents=True, exist_ok=True)
    n = 0
    for path in sorted(src.glob("*.txt")):
        if path.name.startswith("fetch"):
            continue
        raw = path.read_text(encoding="utf-8", errors="replace")
        header, _, body = raw.partition("\n\n")
        text = strip_html(body)
        dest.joinpath(path.name).write_text(header + "\n\n" + text[:40000], encoding="utf-8")
        n += 1
    return n


def main() -> None:
    n1 = digest_dir(EVIDENCE, OUT)
    n2 = digest_dir(EVIDENCE / "newest", OUT / "newest")
    print("digests", n1, n2)


if __name__ == "__main__":
    main()
