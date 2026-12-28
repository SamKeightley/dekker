"""Summarize newly fetched fill evidence. Stdlib only."""
from __future__ import annotations

from pathlib import Path

HERE = Path(__file__).resolve().parent
TEXT = HERE / "data" / "evidence" / "text" / "fill"
OUT = HERE / "data" / "evidence" / "fill-summary.txt"


def main() -> None:
    lines = []
    files = sorted(TEXT.glob("*.txt"))
    lines.append(f"files {len(files)}")
    for path in files:
        raw = path.read_text(encoding="utf-8", errors="replace")
        header, _, body = raw.partition("\n\n")
        url = status = ""
        for line in header.splitlines():
            if line.startswith("URL:"):
                url = line[4:].strip()
            if line.startswith("STATUS:"):
                status = line[7:].strip()
        preview = " ".join(body.split())[:900]
        thin = path.stat().st_size < 500 or status not in {"200", "203"}
        lines.append("=" * 60)
        lines.append(f"{path.name} status={status} bytes={path.stat().st_size} thin={thin}")
        lines.append(url)
        lines.append(preview)
        lines.append("")
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print("wrote", OUT, "files", len(files))


if __name__ == "__main__":
    main()
