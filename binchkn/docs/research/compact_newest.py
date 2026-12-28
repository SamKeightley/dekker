"""Compact previews of newest-language official evidence. Stdlib only."""
from __future__ import annotations

from pathlib import Path

HERE = Path(__file__).resolve().parent
TEXT = HERE / "data" / "evidence" / "text"
OUT = HERE / "data" / "evidence" / "newest-compact.txt"

KEYS = [
    "alpaca", "arkscript", "arturo", "beef", "bqn", "buzz", "catala", "circle",
    "clarity", "codeql", "cyber", "dasel", "emoji", "erg", "eve", "ferret",
    "graphit", "gravity", "hackett", "hamler", "hazel", "hopscotch", "hyper",
    "idyll", "jule", "lfortran", "ligo", "lil", "logica", "luna", "melody",
    "mint", "morloc", "mun", "neut", "nqc", "observable", "oil", "phel",
    "prql", "rholang", "ring", "rune", "skip", "slope", "spatial", "speedie",
    "srl", "svelte", "taichi", "triton", "uiua", "upic", "vale", "veryl",
    "walt", "wasp", "wax", "wenyan", "yopta",
]


def main() -> None:
    files = sorted(TEXT.rglob("*.txt"))
    lines = []
    for key in KEYS:
        lines.append("=" * 60)
        lines.append(key)
        matched = [p for p in files if key in p.name.lower() and "wiki" not in p.name.lower()]
        if not matched:
            lines.append("NO FILE")
            continue
        for p in matched:
            raw = p.read_text(encoding="utf-8", errors="replace")
            header, _, body = raw.partition("\n\n")
            url = ""
            status = ""
            for line in header.splitlines():
                if line.startswith("URL:"):
                    url = line[4:].strip()
                if line.startswith("STATUS:"):
                    status = line[7:].strip()
            preview = " ".join(body.split())[:1200]
            rel = str(p.relative_to(TEXT)).replace("\\", "/")
            lines.append(f"{rel} status={status} bytes={p.stat().st_size} {url}")
            lines.append(preview)
            lines.append("")
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print("wrote", OUT, OUT.stat().st_size)


if __name__ == "__main__":
    main()
