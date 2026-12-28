"""Print official (non-wiki) evidence previews for missing languages."""
from __future__ import annotations

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from dump_missing import ALIASES

TEXT = HERE / "data" / "evidence" / "text"
OUT = HERE / "data" / "evidence" / "official-missing.txt"

MISSING_TIOBE = [
    "actionscript", "apex", "applescript", "batch file", "bbc basic", "blitzmax",
    "c shell", "c++/cli", "caml", "ch", "classic visual basic", "clips", "ct",
    "foxpro", "freebasic", "game maker language", "hack", "inform", "io",
    "javafx script", "jscript", "jscript.net", "logo", "modula-2", "mql5",
    "object pascal", "openedge abl", "pl/i", "pl/sql",
    "programming without coding technology", "q", "rpg", "s", "sas",
    "structured text", "tcl", "thinbasic", "transact-sql", "vbscript",
    "x++", "xbase", "xojo", "zsh",
]
MISSING_NEW = [
    "alpaca", "arkscript", "arturo", "beef", "bqn", "buzz", "catala",
    "circle-lang", "clarity", "codeql", "cyber", "dasel", "emojicode", "erg",
    "eve", "ferret", "graphit", "gravity", "hackett", "hamler", "hazel",
    "hopscotch", "hyperscript", "idyll", "jule", "lfortran", "ligo", "lil",
    "logica", "luna", "melody", "mint", "morloc", "mun-lang", "neut",
    "not quite c", "observable", "oil", "phel", "prql", "rholang", "ring",
    "rune", "skip", "slope", "spatial", "speedie", "srl", "svelte", "taichi",
    "triton", "uiua", "upic", "vale", "veryl", "walt", "wasp", "wax",
    "yoptascript", "文言文編程語言",
]


def is_wiki(path: Path) -> bool:
    name = path.name.lower()
    return "wiki" in name


def body_of(path: Path) -> tuple[str, str]:
    raw = path.read_text(encoding="utf-8", errors="replace")
    header, _, body = raw.partition("\n\n")
    url = ""
    status = ""
    for line in header.splitlines():
        if line.startswith("URL:"):
            url = line[4:].strip()
        if line.startswith("STATUS:"):
            status = line[7:].strip()
    return f"{status} {url}".strip(), " ".join(body.split())


def main() -> None:
    files = sorted(TEXT.rglob("*.txt"))
    lines = []
    for group, keys in (("TIOBE", MISSING_TIOBE), ("NEWEST", MISSING_NEW)):
        lines.append(f"######## {group}")
        for key in keys:
            needles = ALIASES.get(key, [key.replace(" ", "-")])
            matched = []
            for p in files:
                name = p.name.lower()
                if any(n.lower() in name for n in needles) and not is_wiki(p):
                    matched.append(p)
            lines.append("")
            lines.append("=" * 70)
            lines.append(f"{key} official_files={len(matched)}")
            if not matched:
                lines.append("NO OFFICIAL FILE")
                continue
            for p in matched:
                meta, body = body_of(p)
                rel = str(p.relative_to(TEXT)).replace("\\", "/")
                thin = p.stat().st_size < 500 or "404" in body[:80] or "not found" in body[:120].lower()
                lines.append(f"-- {rel} bytes={p.stat().st_size} thin={thin}")
                lines.append(meta)
                lines.append(body[:1800])
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print("wrote", OUT, "chars", OUT.stat().st_size)


if __name__ == "__main__":
    main()
