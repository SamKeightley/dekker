"""Build the census language lists from TIOBE (Dec 2026) and PLDB.

Stdlib only. TIOBE ranks 1-100 are transcribed from the live index page
fetched on 2026-12-27. Newest languages are selected from a local PLDB CSV
snapshot using the inclusion rules documented in 05-LANGUAGE-FEATURE-CENSUS.md.
"""

from __future__ import annotations

import csv
import hashlib
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
DATA = HERE / "data"
PLDB = DATA / "pldb.csv"

# Transcribed from https://www.tiobe.com/tiobe-index/ on 2026-12-27.
# Ranks 1-50 are ordered. Ranks 51-100 are published alphabetically, unranked.
TIOBE_TOP_50 = [
    (1, "Python"),
    (2, "C"),
    (3, "Java"),
    (4, "C++"),
    (5, "C#"),
    (6, "JavaScript"),
    (7, "R"),
    (8, "SQL"),
    (9, "Rust"),
    (10, "PHP"),
    (11, "Visual Basic"),
    (12, "Scratch"),
    (13, "Go"),
    (14, "MATLAB"),
    (15, "Perl"),
    (16, "Swift"),
    (17, "Fortran"),
    (18, "Dart"),
    (19, "Assembly language"),
    (20, "Delphi/Object Pascal"),
    (21, "SAS"),
    (22, "Classic Visual Basic"),
    (23, "Lua"),
    (24, "Ada"),
    (25, "ABAP"),
    (26, "Julia"),
    (27, "VBScript"),
    (28, "PL/SQL"),
    (29, "Objective-C"),
    (30, "COBOL"),
    (31, "Prolog"),
    (32, "Ladder Logic"),
    (33, "Ruby"),
    (34, "Lisp"),
    (35, "Kotlin"),
    (36, "ML"),
    (37, "Scala"),
    (38, "Wolfram"),
    (39, "D"),
    (40, "OCaml"),
    (41, "Haskell"),
    (42, "TypeScript"),
    (43, "LabVIEW"),
    (44, "Xojo"),
    (45, "XSLT"),
    (46, "MS-DOS batch"),
    (47, "(Visual) FoxPro"),
    (48, "Transact-SQL"),
    (49, "Solidity"),
    (50, "SystemVerilog"),
]

TIOBE_51_100 = [
    "ActionScript",
    "Apex",
    "Applescript",
    "Bash",
    "BBC BASIC",
    "BlitzMax",
    "Bourne shell",
    "C shell",
    "C++/CLI",
    "Caml",
    "Cangjie",
    "Ch",
    "CLIPS",
    "Clojure",
    "Common Lisp",
    "cT",
    "Elixir",
    "Erlang",
    "F#",
    "FreeBASIC",
    "GML",
    "Groovy",
    "Hack",
    "Inform",
    "Io",
    "JavaFX Script",
    "JScript",
    "JScript.NET",
    "Logo",
    "Modula-2",
    "MQL5",
    "OpenCL",
    "OpenEdge ABL",
    "PL/I",
    "PowerShell",
    "Programming Without Coding Technology",
    "Q",
    "RPG",
    "S",
    "Simulink",
    "Structured Text",
    "Tcl",
    "thinBasic",
    "VHDL",
    "WebAssembly",
    "X++",
    "xBase",
    "XQuery",
    "Z shell",
    "Zig",
]

ALLOWED_TAGS = {"pl", "queryLanguage", "assembly", "contractLanguage"}
NEWEST_MIN_YEAR = 2015
NEWEST_SCORE_MIN = 24000
DENY_NAMES = {
    "dockerfile",
    "procfile",
    "dogescript",
    "jison lex",
    "amazon redshift",
    "lookml",
    "filterscript",
    "literate coffeescript",
    "css doodle",
    "please build",
    "usd",
    "larceny scheme implementation",
}
EXCLUDE_NAME_SUBSTRINGS = (
    " implementation",
)


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 16), b""):
            h.update(chunk)
    return h.hexdigest()


def load_pldb() -> list[dict[str, str]]:
    with PLDB.open(encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f))


def is_newest_candidate(row: dict[str, str]) -> bool:
    if (row.get("isLanguage") or "").lower() != "true":
        return False
    tag = row.get("primaryTag") or ""
    tags = (row.get("tags") or "").split()
    if tag == "esolang" or "esolang" in tags:
        return False
    if tag not in ALLOWED_TAGS:
        return False
    year = row.get("appeared") or ""
    if not year.isdigit() or int(year) < NEWEST_MIN_YEAR:
        return False
    name = (row.get("name") or "").strip()
    if name.lower() in DENY_NAMES:
        return False
    if any(s.lower() in name.lower() for s in EXCLUDE_NAME_SUBSTRINGS):
        return False
    wiki = bool(row.get("wikipedia"))
    linguist = (row.get("githubLanguage_type") or "") == "programming"
    score = float(row.get("pldbScore") or 0)
    site_repo = bool(row.get("website")) and bool(row.get("mainRepo"))
    return wiki or linguist or (site_repo and score >= NEWEST_SCORE_MIN)


def select_newest(rows: list[dict[str, str]], n: int = 100) -> list[dict[str, str]]:
    pool = [row for row in rows if is_newest_candidate(row)]
    pool.sort(
        key=lambda r: (
            -int(r["appeared"]),
            -float(r.get("pldbScore") or 0),
            r.get("name") or "",
        )
    )
    return pool[:n]


def normalize_name(name: str) -> str:
    aliases = {
        "assembly language": "assembly",
        "delphi/object pascal": "object pascal",
        "classic visual basic": "visual basic classic",
        "visual basic": "visual basic .net",
        "wolfram": "wolfram language",
        "bourne shell": "bourne shell",
        "z shell": "zsh",
        "ms-dos batch": "batch file",
        "(visual) foxpro": "foxpro",
        "gml": "game maker language",
        "rescript": "rescript",
        "beef-lang": "beef",
        "jai": "jai",
    }
    key = name.strip().lower()
    return aliases.get(key, key)


def main() -> None:
    DATA.mkdir(parents=True, exist_ok=True)
    rows = load_pldb()
    newest = select_newest(rows, 100)
    pool_n = sum(1 for row in rows if is_newest_candidate(row))

    tiobe = []
    for rank, name in TIOBE_TOP_50:
        tiobe.append({"rank": rank, "name": name, "band": "1-50"})
    for name in TIOBE_51_100:
        tiobe.append({"rank": None, "name": name, "band": "51-100"})

    newest_out = []
    for i, row in enumerate(newest, 1):
        newest_out.append(
            {
                "newest_rank": i,
                "name": row.get("name"),
                "pldb_id": row.get("id"),
                "appeared": int(row["appeared"]),
                "primaryTag": row.get("primaryTag"),
                "wikipedia": row.get("wikipedia") or "",
                "website": row.get("website") or "",
                "mainRepo": row.get("mainRepo") or "",
                "githubLanguage_type": row.get("githubLanguage_type") or "",
                "pldbScore": row.get("pldbScore") or "",
            }
        )

    tiobe_names = {normalize_name(x["name"]) for x in tiobe}
    newest_names = {normalize_name(x["name"] or "") for x in newest_out}
    overlap = sorted(tiobe_names & newest_names)
    unique_n = len(tiobe_names | newest_names)

    meta = {
        "generated": "2026-12-27",
        "tiobe_source": "https://www.tiobe.com/tiobe-index/",
        "tiobe_month": "December 2026",
        "pldb_source": "https://pldb.io/pldb.csv",
        "pldb_sha256": sha256_file(PLDB),
        "pldb_rows": len(rows),
        "newest_min_year": NEWEST_MIN_YEAR,
        "newest_score_min_if_no_wiki_or_linguist": NEWEST_SCORE_MIN,
        "newest_pool_after_filters": pool_n,
        "newest_count": len(newest_out),
        "tiobe_count": len(tiobe),
        "overlap_normalized_names": overlap,
        "unique_n": unique_n,
    }

    (DATA / "tiobe-2026-12.json").write_text(json.dumps(tiobe, indent=2), encoding="utf-8")
    (DATA / "newest-100.json").write_text(json.dumps(newest_out, indent=2), encoding="utf-8")
    (DATA / "list-meta.json").write_text(json.dumps(meta, indent=2), encoding="utf-8")

    with (DATA / "tiobe-2026-12.csv").open("w", encoding="utf-8", newline="") as f:
        w = csv.DictWriter(f, fieldnames=["rank", "name", "band"])
        w.writeheader()
        w.writerows(tiobe)
    with (DATA / "newest-100.csv").open("w", encoding="utf-8", newline="") as f:
        w = csv.DictWriter(
            f,
            fieldnames=[
                "newest_rank",
                "name",
                "pldb_id",
                "appeared",
                "primaryTag",
                "wikipedia",
                "website",
                "mainRepo",
                "githubLanguage_type",
                "pldbScore",
            ],
        )
        w.writeheader()
        w.writerows(newest_out)

    print(json.dumps(meta, indent=2))
    print("newest names:")
    for item in newest_out:
        print(f"{item['newest_rank']:3} {item['appeared']} {item['name']}")


if __name__ == "__main__":
    main()
