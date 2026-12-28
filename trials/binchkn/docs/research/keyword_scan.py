"""Scan evidence text for feature keywords. Does not invent values. Stdlib only."""
from __future__ import annotations

import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
TEXT = HERE / "data" / "evidence" / "text"
OUT = HERE / "data" / "evidence" / "keyword-hits.json"

PATTERNS = {
    "line_comment_slash": re.compile(r"//"),
    "line_comment_hash": re.compile(r"(?:comment[s]? .{0,40}#|# .{0,20}comment)", re.I),
    "line_comment_dash": re.compile(r"-- .{0,20}comment|comment.{0,20}--", re.I),
    "semicolon": re.compile(r"semicolon", re.I),
    "braces": re.compile(r"\b(curly braces|braces|\{ \}|block.*\{)\b", re.I),
    "indent": re.compile(r"indent", re.I),
    "assign_eq": re.compile(r"assignment.{0,40}=|=\s*assign", re.I),
    "assign_coloneq": re.compile(r":="),
    "eq_eq": re.compile(r"=="),
    "static_typed": re.compile(r"static(ally)?[- ]typed|statically typed", re.I),
    "dynamic_typed": re.compile(r"dynamic(ally)?[- ]typed|dynamically typed", re.I),
    "gc": re.compile(r"garbage[- ]collect", re.I),
    "manual_mem": re.compile(r"manual memory|malloc|free\(|allocator", re.I),
    "ownership": re.compile(r"ownership|borrow check|borrow-check", re.I),
    "null": re.compile(r"\b(null|nil|none|nullptr)\b", re.I),
    "optional": re.compile(r"\b(optional|option type|maybe)\b", re.I),
    "exceptions": re.compile(r"exception", re.I),
    "result": re.compile(r"\bResult\b|error union", re.I),
    "pattern": re.compile(r"pattern match", re.I),
    "closures": re.compile(r"closure|lambda|first-class function|anonymous function", re.I),
    "package": re.compile(r"package manager|cargo|npm|pip|hex|opam|nuget|maven|crates", re.I),
    "repl": re.compile(r"\bREPL\b|read-eval-print", re.I),
    "ffi": re.compile(r"\bFFI\b|C ABI|extern \"C\"|foreign function", re.I),
    "async": re.compile(r"\basync\b|goroutine|actor", re.I),
    "macros": re.compile(r"\bmacro", re.I),
    "generics": re.compile(r"generic", re.I),
    "modules": re.compile(r"\bmodule", re.I),
    "bounds": re.compile(r"bounds check", re.I),
    "overflow": re.compile(r"overflow", re.I),
    "ub": re.compile(r"undefined behavio", re.I),
    "capability": re.compile(r"capabilit", re.I),
    "freestanding": re.compile(r"freestanding|bare[- ]metal|no[- ]os|without an operating", re.I),
}


def scan_file(path: Path) -> dict:
    raw = path.read_text(encoding="utf-8", errors="replace")
    header, _, body = raw.partition("\n\n")
    url = ""
    status = ""
    for line in header.splitlines():
        if line.startswith("URL:"):
            url = line[4:].strip()
        if line.startswith("STATUS:"):
            status = line[7:].strip()
    hits = {}
    for name, pat in PATTERNS.items():
        m = pat.search(body)
        if m:
            start = max(0, m.start() - 60)
            end = min(len(body), m.end() + 80)
            hits[name] = body[start:end].replace("\n", " ")
    return {
        "file": str(path.relative_to(TEXT)).replace("\\", "/"),
        "url": url,
        "status": status,
        "bytes": path.stat().st_size,
        "hits": hits,
        "preview": " ".join(body.split())[:350],
    }


def main() -> None:
    rows = []
    for path in sorted(TEXT.rglob("*.txt")):
        rows.append(scan_file(path))
    OUT.write_text(json.dumps(rows, indent=2), encoding="utf-8")
    print("scanned", len(rows))


if __name__ == "__main__":
    main()
