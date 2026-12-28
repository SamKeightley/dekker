"""Print compact previews of evidence digests. Stdlib only."""
from __future__ import annotations

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent / "data" / "evidence" / "text"


def preview(path: Path, n: int = 1800) -> None:
    text = path.read_text(encoding="utf-8", errors="replace")
    print("=" * 72)
    print(path.relative_to(ROOT))
    print(text[:n].replace("\n", " ")[:n])
    print()


def main() -> None:
    which = sys.argv[1] if len(sys.argv) > 1 else "tiobe"
    n = int(sys.argv[2]) if len(sys.argv) > 2 else 1800
    start = int(sys.argv[3]) if len(sys.argv) > 3 else 0
    limit = int(sys.argv[4]) if len(sys.argv) > 4 else 12
    if which == "newest":
        files = sorted((ROOT / "newest").glob("*.txt"))
    else:
        files = sorted(p for p in ROOT.glob("*.txt") if p.is_file())
    for path in files[start : start + limit]:
        preview(path, n)


if __name__ == "__main__":
    main()
