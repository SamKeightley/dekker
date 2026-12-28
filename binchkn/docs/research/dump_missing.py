"""Dump evidence available for languages still missing overlays. Stdlib only."""
from __future__ import annotations

import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from build_census import DOCS, load_lists, unique_languages
from overlays import OVERLAYS, merge_into

TEXT = HERE / "data" / "evidence" / "text"
INFO = HERE / "data" / "evidence" / "wiki-infoboxes.json"
CAT = HERE / "data" / "evidence" / "catalog-maps.json"
HITS = HERE / "data" / "evidence" / "keyword-hits.json"
OUT = HERE / "data" / "evidence" / "missing-dump.txt"

ALIASES = {
    "actionscript": ["actionscript"],
    "apex": ["apex"],
    "applescript": ["applescript"],
    "batch file": ["batch", "msdos", "cmd"],
    "bbc basic": ["bbc"],
    "blitzmax": ["blitz"],
    "c shell": ["csh", "tcsh", "cshell"],
    "c++/cli": ["cppcli", "c++cli", "cli"],
    "caml": ["caml", "ocaml"],
    "ch": ["ch-"],
    "classic visual basic": ["classic-vb", "vb6", "classic"],
    "clips": ["clips"],
    "ct": ["ct-"],
    "foxpro": ["foxpro", "fox"],
    "freebasic": ["freebasic"],
    "game maker language": ["gml", "gamemaker"],
    "hack": ["hack"],
    "inform": ["inform"],
    "io": ["io-wiki", "iolanguage"],
    "javafx script": ["javafx"],
    "jscript": ["jscript"],
    "jscript.net": ["jscript-net", "jscript.net"],
    "logo": ["logo"],
    "modula-2": ["modula"],
    "mql5": ["mql5"],
    "object pascal": ["object-pascal", "objectpascal", "delphi"],
    "openedge abl": ["openedge", "abl"],
    "pl/i": ["pli", "pl/i"],
    "pl/sql": ["plsql", "pl/sql"],
    "programming without coding technology": ["pwct"],
    "q": ["q-wiki", "q-kdb"],
    "rpg": ["rpg"],
    "s": ["s-wiki", "s-lang"],
    "sas": ["sas"],
    "structured text": ["structured", "st-wiki", "st-iec"],
    "tcl": ["tcl"],
    "thinbasic": ["thinbasic"],
    "transact-sql": ["tsql", "transact"],
    "vbscript": ["vbscript"],
    "x++": ["xpp", "x++"],
    "xbase": ["xbase"],
    "xojo": ["xojo"],
    "zsh": ["zsh"],
    "alpaca": ["alpaca"],
    "arkscript": ["arkscript", "ark"],
    "arturo": ["arturo"],
    "beef": ["beef"],
    "bqn": ["bqn"],
    "buzz": ["buzz"],
    "catala": ["catala"],
    "circle-lang": ["circle"],
    "clarity": ["clarity"],
    "codeql": ["codeql"],
    "cyber": ["cyber"],
    "dasel": ["dasel"],
    "emojicode": ["emoji"],
    "erg": ["erg"],
    "eve": ["eve"],
    "ferret": ["ferret"],
    "graphit": ["graphit"],
    "gravity": ["gravity"],
    "hackett": ["hackett"],
    "hamler": ["hamler"],
    "hazel": ["hazel"],
    "hopscotch": ["hopscotch"],
    "hyperscript": ["hyperscript", "hyper"],
    "idyll": ["idyll"],
    "jule": ["jule"],
    "lfortran": ["lfortran"],
    "ligo": ["ligo"],
    "lil": ["lil"],
    "logica": ["logica"],
    "luna": ["luna"],
    "melody": ["melody"],
    "mint": ["mint"],
    "morloc": ["morloc"],
    "mun-lang": ["mun"],
    "neut": ["neut"],
    "not quite c": ["nqc", "not-quite"],
    "observable": ["observable"],
    "oil": ["oil"],
    "phel": ["phel"],
    "prql": ["prql"],
    "rholang": ["rholang"],
    "ring": ["ring"],
    "rune": ["rune"],
    "skip": ["skip"],
    "slope": ["slope"],
    "spatial": ["spatial"],
    "speedie": ["speedie"],
    "srl": ["srl"],
    "svelte": ["svelte"],
    "taichi": ["taichi"],
    "triton": ["triton"],
    "uiua": ["uiua"],
    "upic": ["upic"],
    "vale": ["vale"],
    "veryl": ["veryl"],
    "walt": ["walt"],
    "wasp": ["wasp"],
    "wax": ["wax"],
    "yoptascript": ["yopta"],
    "文言文編程語言": ["wenyan"],
}


def file_matches(path: Path, needles: list[str]) -> bool:
    name = path.name.lower()
    return any(n.lower() in name for n in needles)


def preview(path: Path, n: int = 700) -> str:
    raw = path.read_text(encoding="utf-8", errors="replace")
    header, _, body = raw.partition("\n\n")
    return header.splitlines()[0][:160] + " | " + " ".join(body.split())[:n]


def main() -> None:
    tiobe, newest, _ = load_lists()
    uniq = unique_languages(tiobe, newest)
    docs = merge_into(DOCS)
    missing = []
    for k, v in sorted(uniq.items()):
        nfeat = 0
        if k in docs:
            nfeat = sum(
                1
                for f, val in docs[k].items()
                if f not in ("coverage", "sources") and val not in (None, "", "unknown")
            )
        if k not in docs or nfeat < 3:
            missing.append((k, v, nfeat))

    infoboxes = json.loads(INFO.read_text(encoding="utf-8"))
    hits = json.loads(HITS.read_text(encoding="utf-8"))
    hit_by_file = {h["file"]: h for h in hits}
    files = sorted(TEXT.rglob("*.txt"))

    lines = []
    lines.append(f"missing_or_thin {len(missing)}")
    for key, meta, nfeat in missing:
        needles = ALIASES.get(key, [key.replace(" ", "-"), key.replace("/", "")])
        matched = [p for p in files if file_matches(p, needles)]
        lines.append("")
        lines.append("=" * 72)
        lines.append(
            f"KEY {key} name={meta['name']} tiobe={meta['in_tiobe']} newest={meta['in_newest']} nfeat={nfeat}"
        )
        lines.append(f"needles {needles} files {len(matched)}")
        for p in matched:
            rel = str(p.relative_to(TEXT)).replace("\\", "/")
            lines.append(f"-- {rel} bytes={p.stat().st_size}")
            lines.append(preview(p, 900))
            h = hit_by_file.get(rel) or hit_by_file.get(p.name)
            if h and h.get("hits"):
                lines.append("HITS " + ", ".join(sorted(h["hits"])))
        for box in infoboxes:
            stem = Path(box.get("file", "")).name.lower()
            if any(n.lower() in stem for n in needles):
                ib = box.get("infobox") or {}
                keep = {
                    k: ib[k]
                    for k in ib
                    if any(
                        s in k.lower()
                        for s in (
                            "typing",
                            "memory",
                            "paradigm",
                            "os",
                            "influenced",
                            "file",
                            "license",
                            "website",
                        )
                    )
                }
                lines.append(f"INFOBOX {box.get('file')} {keep}")
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print("wrote", OUT, "chars", OUT.stat().st_size)


if __name__ == "__main__":
    main()
