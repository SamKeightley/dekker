"""Print fill fetch status and compact TIOBE official previews."""
from __future__ import annotations

import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
LOG = HERE / "data" / "evidence" / "fill" / "fetch-log.json"
TEXT = HERE / "data" / "evidence" / "text" / "fill"
OUT = HERE / "data" / "evidence" / "fill-tiobe.txt"

TIOBE_KEYS = [
    "actionscript-lang", "apex-what", "apex-classes", "applescript-lexical",
    "applescript-fund", "batch-syntax", "bbc-manual", "blitzmax-learn",
    "csh-wikibook", "cppcli-syntax", "classicvb-lang", "clips-wiki",
    "foxpro-help", "freebasic-hello", "freebasic-comments", "gml-hello",
    "gml-scripts", "hack-types", "inform-docs", "io-home", "jscript-intro",
    "jscriptnet", "logo-primer", "modula2-tutorial", "mql5-syntax", "mql5-types",
    "delphi-fund", "freepascal-syntax", "openedge-intro", "pli-wiki",
    "plsql-fund", "plsql-blocks", "q-intro", "q-syntax", "rpg-ile",
    "sas-stmt", "sas-comments", "st-wiki", "tcl-tutorial", "tcl-syntax",
    "thinbasic-docs", "tsql-elements", "tsql-comments", "vbscript-lang",
    "vbscript-comments", "xpp-syntax", "xpp-vars", "xbase-wiki", "xojo-lang2",
    "zsh-guide", "zsh-intro", "sas-wiki", "rpg-wiki", "classicvb-wiki",
    "foxpro-wiki", "hack-wiki", "inform-wiki", "io-wiki", "jscript-wiki",
    "logo-wiki", "modula2-wiki", "openedge-wiki", "plsql-wiki", "q-wiki",
    "tcl-wiki", "tsql-wiki", "vbscript-wiki", "xpp-wiki", "xojo-wiki",
    "zsh-wiki", "ch-wiki", "bbc-wiki", "blitz-wiki", "freebasic-wiki",
    "javafx-wiki", "cppcli-wiki",
]


def main() -> None:
    log = json.loads(LOG.read_text(encoding="utf-8"))
    fails = [r for r in log if r["status"] != 200]
    print("fails", len(fails), "ok", sum(1 for r in log if r["status"] == 200))
    for r in fails:
        print(f"  {r['status']:3d} {r['key']} {r['url']}")
    lines = []
    for key in TIOBE_KEYS:
        path = TEXT / f"{key}.txt"
        if not path.exists():
            lines.append(f"MISSING {key}")
            continue
        raw = path.read_text(encoding="utf-8", errors="replace")
        header, _, body = raw.partition("\n\n")
        status = ""
        url = ""
        for line in header.splitlines():
            if line.startswith("STATUS:"):
                status = line[7:].strip()
            if line.startswith("URL:"):
                url = line[4:].strip()
        preview = " ".join(body.split())[:1400]
        lines.append("=" * 60)
        lines.append(f"{key} status={status} bytes={path.stat().st_size}")
        lines.append(url)
        lines.append(preview)
        lines.append("")
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print("wrote", OUT)


if __name__ == "__main__":
    main()
