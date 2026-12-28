"""Build an evidence-labelled feature census for the unique language set.

Stdlib only. Catalog fields come from saved Wikipedia comparison extracts
when a language name matches. Docs fields come from official pages fetched
on 2026-12-27. Unknown stays unknown. This script does not invent rows.
"""

from __future__ import annotations

import csv
import json
import re
from pathlib import Path

from overlays import merge_into

HERE = Path(__file__).resolve().parent
DATA = HERE / "data"
AGENT_TOOLS = Path(r"C:\Users\samke\.grok\agent-host-daemon\projects\D-dev-Binchkn\agent-tools")

WIKI_TYPE = AGENT_TOOLS / "wiki-type-system.md"
# The type-system fetch was returned inline; we store a local copy if present.
# Fallback: parse from a checked-in extract written by this script's companion.

FEATURE_FIELDS = [
    "block_style",
    "semicolons",
    "assignment",
    "equality",
    "generics_brackets",
    "line_comment",
    "significant_whitespace",
    "typing",
    "inference",
    "adts",
    "null_policy",
    "units",
    "memory",
    "bounds_checks",
    "overflow",
    "undefined_behavior",
    "errors",
    "effects_io",
    "concurrency",
    "metaprogramming",
    "modules",
    "ffi_c_abi",
    "closures",
    "pattern_matching",
    "package_manager",
    "repl_script",
    "freestanding_no_os",
]


def norm(name: str) -> str:
    s = name.strip().lower()
    s = s.replace("–", "-").replace("—", "-")
    s = re.sub(r"\s+", " ", s)
    aliases = {
        "assembly language": "assembly",
        "assembly": "assembly",
        "delphi/object pascal": "object pascal",
        "delphi, object pascal": "object pascal",
        "object pascal": "object pascal",
        "classic visual basic": "classic visual basic",
        "visual basic (.net)": "visual basic",
        "visual basic": "visual basic",
        "wolfram": "wolfram language",
        "mathematica": "wolfram language",
        "wolfram language": "wolfram language",
        "matlab": "matlab",
        "matlab m-code": "matlab",
        "common lisp": "common lisp",
        "lisp": "lisp",
        "standard ml": "ml",
        "sml": "ml",
        "ml": "ml",
        "Bourne shell".lower(): "bourne shell",
        "bash": "bash",
        "z shell": "zsh",
        "zsh": "zsh",
        "c shell": "c shell",
        "ms-dos batch": "batch file",
        "(visual) foxpro": "foxpro",
        "visual foxpro": "foxpro",
        "gml": "game maker language",
        "game maker language": "game maker language",
        "rescript": "rescript",
        "beef-lang": "beef",
        "beef": "beef",
        "c++ (iso/iec 14882)": "c++",
        "c (c99)": "c",
        "go[5]": "go",
        "haskell (ghc)": "haskell",
        "windows powershell": "powershell",
        "powershell": "powershell",
        "objective-c (cocoa)": "objective-c",
        "ecmascript": "javascript",
        "javascript": "javascript",
        "structured text": "structured text",
        "gql (graph query language)": "gql",
        "graph query language": "gql",
        "cangjie": "cangjie",
        "jai": "jai",
        "f#": "f#",
        "c#": "c#",
        "f*": "f*",
        "q#": "q#",
        "pl/sql": "pl/sql",
        "transact-sql": "transact-sql",
        "opencl": "opencl",
        "systemverilog": "systemverilog",
        "vhdl": "vhdl",
        "webassembly": "webassembly",
        "solidity": "solidity",
        "hack": "hack",
        "julia": "julia",
        "kotlin": "kotlin",
        "swift": "swift",
        "dart": "dart",
        "zig": "zig",
        "elixir": "elixir",
        "typescript": "typescript",
    }
    return aliases.get(s, s)


def load_lists() -> tuple[list[dict], list[dict], dict]:
    tiobe = json.loads((DATA / "tiobe-2026-12.json").read_text(encoding="utf-8"))
    newest = json.loads((DATA / "newest-100.json").read_text(encoding="utf-8"))
    meta = json.loads((DATA / "list-meta.json").read_text(encoding="utf-8"))
    return tiobe, newest, meta


# Official-docs overlay. Only languages whose official docs or specs were
# fetched or whose official pages were read on 2026-12-27.
DOCS = {
    "python": {
        "coverage": "docs+source",
        "sources": "https://docs.python.org/3/reference/lexical_analysis.html ; https://docs.python.org/3/reference/compound_stmts.html ; cpython Lib/__hello__.py",
        "block_style": "indent",
        "semicolons": "optional-separator",
        "assignment": "=",
        "equality": "==",
        "generics_brackets": "[]",
        "line_comment": "#",
        "significant_whitespace": "yes",
        "typing": "dynamic",
        "inference": "n/a-dynamic",
        "adts": "no-builtin-sum",
        "null_policy": "None",
        "units": "no",
        "memory": "gc",
        "bounds_checks": "yes",
        "overflow": "bigint-int",
        "undefined_behavior": "no-in-safe-python",
        "errors": "exceptions",
        "effects_io": "ambient",
        "concurrency": "threads+async",
        "metaprogramming": "decorators+runtime",
        "modules": "yes",
        "ffi_c_abi": "ctypes/C-API",
    },
    "c": {
        "coverage": "docs",
        "sources": "ISO C23 draft n3220.pdf from open-std.org",
        "block_style": "braces",
        "semicolons": "required",
        "assignment": "=",
        "equality": "==",
        "generics_brackets": "none",
        "line_comment": "//",
        "significant_whitespace": "no",
        "typing": "static-weak",
        "inference": "limited",
        "adts": "tagged-union-manual",
        "null_policy": "null-pointer",
        "units": "no",
        "memory": "manual",
        "bounds_checks": "no-by-default",
        "overflow": "unsigned-wrap; signed-UB",
        "undefined_behavior": "yes",
        "errors": "errno/return-codes",
        "effects_io": "ambient",
        "concurrency": "threads-library",
        "metaprogramming": "preprocessor",
        "modules": "headers",
        "ffi_c_abi": "native",
    },
    "java": {
        "coverage": "docs",
        "sources": "https://docs.oracle.com/javase/specs/jls/se21/html/jls-3.html",
        "block_style": "braces",
        "semicolons": "required",
        "assignment": "=",
        "equality": "==",
        "generics_brackets": "<>",
        "line_comment": "//",
        "significant_whitespace": "no",
        "typing": "static",
        "inference": "limited-var",
        "adts": "sealed-classes",
        "null_policy": "null",
        "units": "no",
        "memory": "gc",
        "bounds_checks": "yes",
        "overflow": "wrap",
        "undefined_behavior": "no-in-safe-java",
        "errors": "exceptions",
        "effects_io": "ambient",
        "concurrency": "threads",
        "metaprogramming": "annotations+reflection",
        "modules": "yes",
        "ffi_c_abi": "JNI/FFM",
    },
    "c#": {
        "coverage": "docs",
        "sources": "https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/lexical-structure",
        "block_style": "braces",
        "semicolons": "required",
        "assignment": "=",
        "equality": "==",
        "generics_brackets": "<>",
        "line_comment": "//",
        "significant_whitespace": "no",
        "typing": "static",
        "inference": "var",
        "adts": "records+unions-limited",
        "null_policy": "nullable-refs",
        "units": "no",
        "memory": "gc",
        "bounds_checks": "yes",
        "overflow": "checked-optional",
        "undefined_behavior": "unsafe-only",
        "errors": "exceptions",
        "effects_io": "ambient",
        "concurrency": "threads+async",
        "metaprogramming": "attributes+source-generators",
        "modules": "yes",
        "ffi_c_abi": "P/Invoke",
    },
    "rust": {
        "coverage": "docs+source",
        "sources": "https://doc.rust-lang.org/reference/tokens.html ; expressions.html ; rust-lang/rust library/std/src/lib.rs",
        "block_style": "braces",
        "semicolons": "required-statements",
        "assignment": "=",
        "equality": "==",
        "generics_brackets": "<>",
        "line_comment": "//",
        "significant_whitespace": "no",
        "typing": "static",
        "inference": "yes",
        "adts": "enum",
        "null_policy": "Option",
        "units": "no",
        "memory": "ownership-borrow",
        "bounds_checks": "yes",
        "overflow": "debug-trap; release-wrap-default",
        "undefined_behavior": "unsafe-only",
        "errors": "Result",
        "effects_io": "ambient",
        "concurrency": "threads+async",
        "metaprogramming": "macros",
        "modules": "yes",
        "ffi_c_abi": "extern-C",
    },
    "go": {
        "coverage": "docs+source",
        "sources": "https://go.dev/ref/spec ; golang.org/x/example/hello",
        "block_style": "braces",
        "semicolons": "inserted",
        "assignment": "= and :=",
        "equality": "==",
        "generics_brackets": "[]",
        "line_comment": "//",
        "significant_whitespace": "no",
        "typing": "static",
        "inference": "yes",
        "adts": "no-sum",
        "null_policy": "nil",
        "units": "no",
        "memory": "gc",
        "bounds_checks": "yes",
        "overflow": "wrap",
        "undefined_behavior": "no-in-safe-go",
        "errors": "multiple-return",
        "effects_io": "ambient",
        "concurrency": "goroutines",
        "metaprogramming": "limited",
        "modules": "yes",
        "ffi_c_abi": "cgo",
    },
    "javascript": {
        "coverage": "docs",
        "sources": "https://developer.mozilla.org/en-US/docs/Web/JavaScript/Guide ; https://tc39.es/ecma262/",
        "typing": "dynamic-weak",
        "null_policy": "null+undefined",
        "memory": "gc",
        "errors": "exceptions",
        "effects_io": "ambient",
        "modules": "yes",
    },
    "zig": {
        "coverage": "docs+source",
        "sources": "https://ziglang.org/documentation/master/ ; ziglang/zig doc/langref/hello.zig",
        "block_style": "braces",
        "semicolons": "required",
        "assignment": "=",
        "equality": "==",
        "generics_brackets": "comptime-fn",
        "line_comment": "//",
        "significant_whitespace": "no",
        "typing": "static",
        "inference": "yes",
        "adts": "union-enum",
        "null_policy": "optional-?",
        "units": "no",
        "memory": "manual+allocators",
        "bounds_checks": "yes-safe-modes",
        "overflow": "illegal-behavior-unless-wrapping-ops",
        "undefined_behavior": "illegal-behavior-defined-as-safety",
        "errors": "error-unions",
        "effects_io": "ambient",
        "concurrency": "threads+async-evolving",
        "metaprogramming": "comptime",
        "modules": "yes",
        "ffi_c_abi": "native-C",
    },
    "lua": {
        "coverage": "docs",
        "sources": "https://www.lua.org/manual/5.4/manual.html",
        "block_style": "keywords-end",
        "semicolons": "optional",
        "assignment": "=",
        "equality": "==",
        "generics_brackets": "none",
        "line_comment": "--",
        "significant_whitespace": "no",
        "typing": "dynamic",
        "inference": "n/a-dynamic",
        "adts": "no",
        "null_policy": "nil",
        "units": "no",
        "memory": "gc",
        "bounds_checks": "tables-not-raw-arrays",
        "overflow": "float-default",
        "undefined_behavior": "no-in-lua-vm",
        "errors": "errors+pcall",
        "effects_io": "ambient",
        "concurrency": "coroutines",
        "metaprogramming": "metatables",
        "modules": "yes",
        "ffi_c_abi": "C-API",
    },
    "julia": {
        "coverage": "docs",
        "sources": "https://docs.julialang.org/en/v1/manual/variables/",
        "assignment": "=",
        "typing": "dynamic-optional-annotations",
        "memory": "gc",
        "modules": "yes",
        "line_comment": "#",
    },
    "elixir": {
        "coverage": "docs",
        "sources": "https://hexdocs.pm/elixir/syntax-reference.html",
        "block_style": "do-end",
        "semicolons": "optional",
        "assignment": "=",
        "equality": "==",
        "generics_brackets": "none",
        "line_comment": "#",
        "significant_whitespace": "no",
        "typing": "dynamic",
        "adts": "no-static-sum",
        "null_policy": "nil",
        "memory": "gc-per-process",
        "errors": "let-it-crash+tagged-tuples",
        "concurrency": "actors",
        "metaprogramming": "macros",
        "modules": "yes",
        "effects_io": "ambient",
    },
    "swift": {
        "coverage": "docs",
        "sources": "https://docs.swift.org/swift-book/documentation/the-swift-programming-language/thebasics/",
        "block_style": "braces",
        "assignment": "=",
        "typing": "static",
        "inference": "yes",
        "null_policy": "optional",
        "line_comment": "//",
        "modules": "yes",
    },
    "kotlin": {
        "coverage": "docs",
        "sources": "https://kotlinlang.org/spec/syntax-and-grammar.html",
        "block_style": "braces",
        "semicolons": "optional-inserted",
        "assignment": "=",
        "equality": "==",
        "generics_brackets": "<>",
        "line_comment": "//",
        "typing": "static",
        "null_policy": "nullable-types",
        "modules": "yes",
    },
    "typescript": {
        "coverage": "docs",
        "sources": "https://www.typescriptlang.org/docs/handbook/2/basic-types.html",
        "typing": "static-gradual",
        "null_policy": "strictNullChecks-optional",
        "inference": "yes",
        "generics_brackets": "<>",
        "memory": "gc-via-js",
        "errors": "exceptions",
        "modules": "yes",
    },
    "gleam": {
        "coverage": "docs",
        "sources": "https://gleam.run/cheatsheets/gleam-for-rust-users/ ; https://tour.gleam.run/",
        "block_style": "braces",
        "semicolons": "none",
        "assignment": "=",
        "equality": "==",
        "generics_brackets": "()",
        "line_comment": "//",
        "significant_whitespace": "no",
        "typing": "static",
        "inference": "yes",
        "adts": "custom-types",
        "null_policy": "no-null",
        "memory": "gc-BEAM",
        "errors": "Result",
        "concurrency": "actors-BEAM",
        "modules": "yes",
        "effects_io": "ambient",
    },
    "odin": {
        "coverage": "docs",
        "sources": "https://odin-lang.org/docs/overview/",
        "block_style": "braces",
        "semicolons": "optional-in-for",
        "line_comment": "//",
        "memory": "manual+allocators",
        "bounds_checks": "yes-default",
        "typing": "static",
        "assignment": "=",
        "modules": "yes",
        "ffi_c_abi": "yes",
    },
    "mojo": {
        "coverage": "docs",
        "sources": "https://mojolang.org/docs/reference/ ; ownership manual pages",
        "block_style": "indent",
        "significant_whitespace": "yes",
        "typing": "static",
        "memory": "ownership",
        "errors": "exceptions",
        "metaprogramming": "comptime",
        "assignment": "=",
        "modules": "yes",
    },
    "cangjie": {
        "coverage": "docs",
        "sources": "https://docs.cangjie-lang.cn/en/docs/0.53.13/spec/source_en/Chapter_01_Lexical_Structure.html",
        "block_style": "braces",
        "semicolons": "optional-newline",
        "assignment": "=",
        "equality": "==",
        "generics_brackets": "<>",
        "line_comment": "//",
        "typing": "static",
        "errors": "exceptions",
        "concurrency": "spawn",
        "metaprogramming": "macros",
        "modules": "packages",
        "ffi_c_abi": "foreign",
    },
    "dart": {
        "coverage": "docs",
        "sources": "https://dart.dev/language",
        "block_style": "braces",
        "semicolons": "required",
        "assignment": "=",
        "generics_brackets": "<>",
        "line_comment": "//",
        "typing": "static",
        "inference": "var",
        "null_policy": "sound-null-safety",
        "memory": "gc",
        "errors": "exceptions",
        "concurrency": "async+isolates",
        "modules": "yes",
    },
    "php": {
        "coverage": "docs",
        "sources": "https://www.php.net/manual/en/language.basic-syntax.comments.php",
        "line_comment": "// or #",
        "block_style": "braces",
        "semicolons": "required",
        "assignment": "=",
        "typing": "dynamic-optional-static",
        "memory": "refcount+gc",
        "errors": "exceptions",
        "effects_io": "ambient",
    },
    "ruby": {
        "coverage": "docs",
        "sources": "https://www.ruby-lang.org/en/documentation/quickstart/",
        "assignment": "=",
        "block_style": "keywords-end",
        "typing": "dynamic",
        "memory": "gc",
        "null_policy": "nil",
        "modules": "yes",
    },
    "haskell": {
        "coverage": "docs",
        "sources": "https://www.haskell.org/onlinereport/haskell2010/haskellch2.html",
        "block_style": "layout-or-braces",
        "semicolons": "layout-inserted",
        "assignment": "=",
        "equality": "==",
        "line_comment": "--",
        "significant_whitespace": "layout-optional",
        "typing": "static",
        "inference": "yes",
        "adts": "data",
        "memory": "gc",
        "modules": "yes",
        "effects_io": "IO-type",
    },
    "elm": {
        "coverage": "docs",
        "sources": "https://elm-lang.org/docs/syntax",
        "block_style": "indent",
        "assignment": "=",
        "equality": "==",
        "line_comment": "--",
        "significant_whitespace": "yes",
        "typing": "static",
        "inference": "yes",
        "adts": "custom-types",
        "null_policy": "Maybe",
        "memory": "gc",
        "modules": "yes",
        "effects_io": "ports",
        "ffi_c_abi": "js-ports",
    },
    "crystal": {
        "coverage": "docs",
        "sources": "https://crystal-lang.org/reference/1.15/syntax_and_semantics/",
        "line_comment": "#",
        "typing": "static",
        "inference": "yes",
        "memory": "gc",
        "modules": "yes",
    },
    "nim": {
        "coverage": "docs",
        "sources": "https://nim-lang.org/docs/manual.html",
        "block_style": "indent",
        "significant_whitespace": "yes",
        "line_comment": "#",
        "typing": "static",
        "inference": "yes",
        "memory": "gc-or-arc",
        "metaprogramming": "macros",
        "modules": "yes",
        "ffi_c_abi": "yes",
    },
    "erlang": {
        "coverage": "docs",
        "sources": "https://www.erlang.org/doc/reference_manual/introduction.html",
        "typing": "dynamic",
        "concurrency": "actors",
        "memory": "gc-per-process",
        "modules": "yes",
        "errors": "let-it-crash",
    },
    "clojure": {
        "coverage": "docs",
        "sources": "https://clojure.org/reference/reader",
        "block_style": "parens",
        "line_comment": ";",
        "assignment": "def",
        "typing": "dynamic",
        "memory": "gc",
        "null_policy": "nil",
        "metaprogramming": "macros",
        "modules": "namespaces",
        "concurrency": "stm+agents",
    },
    "raku": {
        "coverage": "docs",
        "sources": "https://docs.raku.org/language/syntax",
        "typing": "gradual",
        "modules": "yes",
    },
    "pkl": {
        "coverage": "docs",
        "sources": "https://pkl-lang.org/main/current/language-reference/index.html",
        "typing": "static",
        "modules": "yes",
        "null_policy": "nullable-?",
    },
    "roc": {
        "coverage": "docs",
        "sources": "https://www.roc-lang.org/tutorial",
        "typing": "static",
        "inference": "yes",
        "memory": "refcount-or-arena-platform",
        "adts": "tags",
        "modules": "yes",
    },
    "hare": {
        "coverage": "docs+source-sample",
        "sources": "https://harelang.org/documentation/ ; sample on that page; spec listed as draft",
        "block_style": "braces",
        "semicolons": "required",
        "assignment": "=",
        "line_comment": "docs-sample-uses-semicolons",
        "memory": "manual",
        "ffi_c_abi": "yes",
        "modules": "yes",
        "typing": "static",
    },
    "austral": {
        "coverage": "docs",
        "sources": "https://austral-lang.org/spec/spec.html ; capability tutorial",
        "block_style": "keywords",
        "semicolons": "required",
        "line_comment": "--",
        "assignment": ":=",
        "typing": "static",
        "memory": "linear-manual",
        "effects_io": "capabilities",
        "modules": "yes",
        "adts": "unions",
    },
    "hylo": {
        "coverage": "docs",
        "sources": "https://hylo-lang.org/introduction/ ; language tour bindings",
        "block_style": "braces",
        "assignment": "= and &=",
        "line_comment": "//",
        "typing": "static",
        "memory": "mutable-value-semantics",
        "modules": "yes",
        "null_policy": "no-null-claimed",
    },
    "v": {
        "coverage": "docs",
        "sources": "https://docs.vlang.io/variables.html ; memory-management.html ; hello-world.html",
        "block_style": "braces",
        "assignment": ":= declare; = mutate",
        "equality": "==",
        "line_comment": "catalog",
        "typing": "static",
        "inference": "yes",
        "memory": "gc-default; optional-manual",
        "modules": "yes",
        "ffi_c_abi": "yes",
        "null_policy": "option",
        "errors": "option-or-result",
    },
}


WIKI_TYPES = {
    # From Wikipedia "Comparison of programming languages by type system", fetched 2026-12-27.
    "ada": ("static", "strong"),
    "abap": ("static", "strong"),
    "assembly": ("unknown", "unknown"),
    "bash": ("unknown", "unknown"),
    "c": ("static", "weak"),
    "c++": ("static", "strong"),
    "c#": ("static", "strong"),
    "clojure": ("dynamic", "strong"),
    "cobol": ("static", "strong"),
    "common lisp": ("dynamic", "strong"),
    "lisp": ("dynamic", "strong"),
    "crystal": ("static", "unknown"),
    "d": ("static", "weak"),
    "dart": ("static", "strong"),
    "elixir": ("dynamic", "strong"),
    "erlang": ("dynamic", "strong"),
    "f#": ("static", "strong"),
    "fortran": ("static", "strong"),
    "go": ("static", "strong"),
    "groovy": ("dynamic", "strong"),
    "hack": ("unknown", "unknown"),
    "haskell": ("static", "strong"),
    "java": ("static", "strong"),
    "javascript": ("dynamic", "weak"),
    "julia": ("dynamic", "strong"),
    "kotlin": ("static", "strong"),
    "lua": ("dynamic", "strong"),
    "matlab": ("dynamic", "strong"),
    "nim": ("static", "strong"),
    "objective-c": ("dynamic", "weak"),
    "ocaml": ("static", "strong"),
    "object pascal": ("static", "strong"),
    "perl": ("dynamic", "unknown"),
    "php": ("dynamic", "weak"),
    "prolog": ("dynamic", "unknown"),
    "python": ("dynamic", "strong"),
    "r": ("dynamic", "unknown"),
    "raku": ("dynamic", "unknown"),
    "ruby": ("dynamic", "strong"),
    "rust": ("static", "strong"),
    "scala": ("static", "strong"),
    "swift": ("static", "strong"),
    "typescript": ("static", "strong"),
    "visual basic": ("static", "strong"),
    "powershell": ("dynamic", "strong"),
    "wolfram language": ("dynamic", "strong"),
    "gleam": ("static", "strong"),
    "solidity": ("static", "unknown"),
    "zig": ("static", "unknown"),
}


WIKI_MEMORY_GC = {
    "python", "java", "c#", "javascript", "go", "kotlin", "dart", "ruby", "php",
    "lua", "haskell", "ocaml", "lisp", "common lisp", "clojure", "julia", "erlang", "elixir",
    "gleam", "scala", "groovy", "perl", "powershell", "smalltalk", "crystal",
    "d", "r", "wolfram language", "f#",
}
WIKI_MEMORY_MANUAL = {
    "c", "c++", "fortran", "assembly", "zig", "pascal", "modula-2",
}
WIKI_MEMORY_OPTIONAL_MANUAL = {
    "ada", "rust", "nim", "objective-c", "d", "v",
}


WIKI_DELIM = {
    # Wikipedia Comparison of programming languages (syntax), statement delimitation.
    "ada": "semicolon-terminated",
    "c": "semicolon-terminated",
    "c++": "semicolon-terminated",
    "c#": "semicolon-terminated",
    "go": "semicolon-inserted",
    "java": "semicolon-terminated",
    "javascript": "semicolon-inserted-often",
    "kotlin": "semicolon-optional",
    "lua": "whitespace-separated",
    "python": "newline-terminated",
    "ruby": "newline-terminated",
    "rust": "semicolon-terminated",
    "swift": "semicolon-inserted",
    "zig": "semicolon-terminated",
    "haskell": "layout-or-semicolon",
    "fortran": "newline-terminated",
    "matlab": "newline-terminated",
    "php": "semicolon-terminated",
    "perl": "semicolon-separated",
    "r": "newline-terminated",
    "scala": "newline-terminated",
    "ocaml": "semicolon-separated",
    "erlang": "period-terminated",
    "cobol": "period-separated",
    "bash": "newline-terminated",
}


WIKI_COMMENTS = {
    "python": "#",
    "ruby": "#",
    "perl": "#",
    "bash": "#",
    "r": "#",
    "julia": "#",
    "elixir": "#",
    "nim": "#",
    "crystal": "#",
    "php": "// or #",
    "c": "//",
    "c++": "//",
    "c#": "//",
    "java": "//",
    "javascript": "//",
    "go": "//",
    "rust": "//",
    "swift": "//",
    "kotlin": "//",
    "scala": "//",
    "zig": "//",
    "d": "//",
    "haskell": "--",
    "ada": "--",
    "lua": "--",
    "sql": "--",
    "elm": "--",
    "lisp": ";",
    "common lisp": ";",
    "clojure": ";",
    "assembly": ";",
    "fortran": "!",
    "matlab": "%",
    "erlang": "%",
    "prolog": "%",
    "visual basic": "'",
    "classic visual basic": "'",
}


def unique_languages(tiobe, newest):
    rows = {}
    for item in tiobe:
        key = norm(item["name"])
        rows.setdefault(key, {"name": item["name"], "in_tiobe": True, "in_newest": False, "tiobe_rank": item.get("rank"), "tiobe_band": item.get("band"), "appeared": "", "newest_rank": ""})
    for item in newest:
        key = norm(item["name"])
        if key in rows:
            rows[key]["in_newest"] = True
            rows[key]["appeared"] = item.get("appeared")
            rows[key]["newest_rank"] = item.get("newest_rank")
        else:
            rows[key] = {
                "name": item["name"],
                "in_tiobe": False,
                "in_newest": True,
                "tiobe_rank": "",
                "tiobe_band": "",
                "appeared": item.get("appeared"),
                "newest_rank": item.get("newest_rank"),
            }
    return rows


def _norm_catalog_name(name: str) -> str:
    s = name.strip().lower()
    s = re.sub(r"\[.*?\]", "", s)
    s = re.sub(r"\s+", " ", s).strip()
    aliases = {
        "c++ ( iso/iec 14882 )": "c++",
        "c++": "c++",
        "c (c99)": "c",
        "visual basic (.net)": "visual basic",
        "object pascal": "object pascal",
        "object pascal ( delphi )": "object pascal",
        "object pascal (delphi)": "object pascal",
        "mathematica a.k.a. wolfram": "wolfram language",
        "standard ml": "ml",
        "assembly": "assembly",
        "most assembly languages": "assembly",
        "matlab m-code": "matlab",
        "perl 5": "perl",
        "go": "go",
        "v (vlang)": "v",
        "actionscript 3.0": "actionscript",
        "bourne shell and other unix shells": "bourne shell",
        "batch files": "batch file",
        "xpath / xquery": "xquery",
        "windows powershell": "powershell",
        "visual foxpro": "foxpro",
        "delphi": "object pascal",
        "free pascal": "object pascal",
        "caml light": "caml",
        "pl/i": "pl/i",
        "pli": "pl/i",
        "t-sql": "transact-sql",
        "q (kdb+)": "q",
        "ile rpg": "rpg",
        "tcl/tk": "tcl",
        "jscript .net": "jscript.net",
        "hack (hhvm)": "hack",
        "gml": "game maker language",
        "realbasic": "xojo",
        "z shell": "zsh",
        "tcsh": "c shell",
        "csh": "c shell",
        "inform 7": "inform",
        "progress 4gl": "openedge abl",
        "classic visual basic": "classic visual basic",
        "visual basic 6": "classic visual basic",
    }
    return aliases.get(s, s)


def load_wiki_catalog() -> dict:
    path = DATA / "evidence" / "catalog-maps.json"
    if not path.exists():
        return {"types": {}, "delim": {}, "comments": {}, "infobox": {}}
    payload = json.loads(path.read_text(encoding="utf-8"))
    types = {}
    for item in payload.get("type_table", []):
        row = item.get("row") or []
        if len(row) < 5:
            continue
        key = _norm_catalog_name(row[0])
        checking = row[4].lower()
        typing = "unknown"
        if "static" in checking and "dynamic" in checking:
            typing = "static+dynamic"
        elif checking.startswith("static") or " static" in checking:
            typing = "static"
        elif "dynamic" in checking:
            typing = "dynamic"
        types[key] = {"typing": typing, "safety": row[1], "raw": row}
    delim = {}
    for row in payload.get("delim", []):
        if len(row) >= 2:
            delim[_norm_catalog_name(row[0])] = row[1]
    comments = {}
    for row in payload.get("comments", []):
        if len(row) >= 2:
            token = row[0]
            blob = row[1].lower()
            for lang in re.split(r",|;", row[1]):
                key = _norm_catalog_name(lang)
                if key:
                    comments.setdefault(key, token)
            # Loose contains matches for catalog comment lists.
            for needle, key in (
                ("bourne shell", "bourne shell"),
                ("unix shells", "bash"),
                ("batch files", "batch file"),
                ("assembly", "assembly"),
                ("visual basic", "visual basic"),
                ("object pascal", "object pascal"),
                ("c (c99)", "c"),
            ):
                if needle in blob:
                    comments.setdefault(key, token)
    infobox = {}
    for item in payload.get("infoboxes", []):
        title = item.get("title", "")
        # Map by file stem is more reliable than title.
        stem = Path(item.get("file", "")).name
        infobox[stem] = item
    return {"types": types, "delim": delim, "comments": comments, "infobox": infobox}


WIKI_CATALOG = None


def apply_catalog(row: dict, key: str) -> None:
    sources = []
    if key in WIKI_TYPES:
        typing, safety = WIKI_TYPES[key]
        if row.get("typing") in (None, "", "unknown"):
            row["typing"] = typing
        sources.append("wikipedia-type-system")
        row["type_safety_catalog"] = safety
    if key in WIKI_MEMORY_GC and row.get("memory") in (None, "", "unknown"):
        row["memory"] = "gc"
        sources.append("wikipedia-memory-gc")
    elif key in WIKI_MEMORY_MANUAL and row.get("memory") in (None, "", "unknown"):
        row["memory"] = "manual"
        sources.append("wikipedia-memory-manual")
    elif key in WIKI_MEMORY_OPTIONAL_MANUAL and row.get("memory") in (None, "", "unknown"):
        row["memory"] = "optional-manual"
        sources.append("wikipedia-memory-optional-manual")
    if key in WIKI_DELIM and row.get("semicolons") in (None, "", "unknown"):
        row["semicolons"] = WIKI_DELIM[key]
        sources.append("wikipedia-syntax-delim")
    if key in WIKI_COMMENTS and row.get("line_comment") in (None, "", "unknown"):
        row["line_comment"] = WIKI_COMMENTS[key]
        sources.append("wikipedia-syntax-comments")
    global WIKI_CATALOG
    if WIKI_CATALOG is None:
        WIKI_CATALOG = load_wiki_catalog()
    cat = WIKI_CATALOG
    type_row = cat["types"].get(key)
    if type_row:
        if row.get("typing") in (None, "", "unknown") and type_row["typing"] != "unknown":
            row["typing"] = type_row["typing"]
        if row.get("type_safety_catalog") in (None, "", "unknown") and type_row.get("safety"):
            row["type_safety_catalog"] = type_row["safety"]
        sources.append("wikipedia-compare-type-system")
    if key in cat["delim"] and row.get("semicolons") in (None, "", "unknown"):
        row["semicolons"] = cat["delim"][key]
        sources.append("wikipedia-compare-syntax-delim")
    if key in cat["comments"] and row.get("line_comment") in (None, "", "unknown"):
        row["line_comment"] = cat["comments"][key]
        sources.append("wikipedia-compare-syntax-comments")
    if sources:
        prev = row.get("catalog_sources") or ""
        row["catalog_sources"] = ";".join(sorted(set(([prev] if prev else []) + sources)))
        if row.get("coverage") in (None, "", "unknown"):
            row["coverage"] = "catalog"


INFOBOX_FILE_TO_KEY = {
    "abap-wiki.txt": "abap",
    "actionscript-wiki.txt": "actionscript",
    "applescript-wiki.txt": "applescript",
    "assembly-wiki.txt": "assembly",
    "blitzmax-wiki.txt": "blitzmax",
    "caml-wiki.txt": "caml",
    "cl-wiki.txt": "common lisp",
    "classic-vb-wiki.txt": "classic visual basic",
    "clips-wiki.txt": "clips",
    "cobol-wiki.txt": "cobol",
    "fortran-wiki.txt": "fortran",
    "freebasic-wiki.txt": "freebasic",
    "groovy-wiki.txt": "groovy",
    "hack-wiki.txt": "hack",
    "io-wiki.txt": "io",
    "jscript-wiki.txt": "jscript",
    "jscript-net-wiki.txt": "jscript.net",
    "lisp-wiki.txt": "lisp",
    "logo-wiki.txt": "logo",
    "matlab-wiki.txt": "matlab",
    "modula2-wiki.txt": "modula-2",
    "objc-wiki.txt": "objective-c",
    "object-pascal-wiki.txt": "object pascal",
    "objectpascal-wiki.txt": "object pascal",
    "perl-wiki.txt": "perl",
    "prolog-wiki.txt": "prolog",
    "q-wiki.txt": "q",
    "r-wiki.txt": "r",
    "rpg-wiki.txt": "rpg",
    "s-wiki.txt": "s",
    "solidity-wiki.txt": "solidity",
    "sql-wiki.txt": "sql",
    "sv-wiki.txt": "systemverilog",
    "vbnet-wiki.txt": "visual basic",
    "vhdl-wiki.txt": "vhdl",
    "wolfram-wiki.txt": "wolfram language",
    "xquery-wiki.txt": "xquery",
    "assemblyscript-wiki.txt": "assemblyscript",
    "ballerina-wiki.txt": "ballerina",
    "carbon-wiki.txt": "carbon",
    "gleam-wiki.txt": "gleam",
    "lean-wiki.txt": "lean",
    "mojo-wiki.txt": "mojo",
    "qsharp-wiki.txt": "q#",
    "v-wiki.txt": "v",
    "zig-wiki.txt": "zig",
    "classicvb-wiki.txt": "classic visual basic",
    "classic-vb-wiki.txt": "classic visual basic",
    "foxpro-wiki.txt": "foxpro",
    "freebasic-wiki.txt": "freebasic",
    "gml-wiki.txt": "game maker language",
    "hack-wiki.txt": "hack",
    "inform-wiki.txt": "inform",
    "io-wiki.txt": "io",
    "javafx-wiki.txt": "javafx script",
    "javafx-script-wiki.txt": "javafx script",
    "jscript-wiki.txt": "jscript",
    "jscript-net-wiki.txt": "jscript.net",
    "jscriptnet-wiki.txt": "jscript.net",
    "logo-wiki.txt": "logo",
    "modula2-wiki.txt": "modula-2",
    "mql5-wiki.txt": "mql5",
    "openedge-wiki.txt": "openedge abl",
    "pli-wiki.txt": "pl/i",
    "plsql-wiki.txt": "pl/sql",
    "q-wiki.txt": "q",
    "rpg-wiki.txt": "rpg",
    "s-wiki.txt": "s",
    "sas-wiki.txt": "sas",
    "st-wiki.txt": "structured text",
    "structured-text-wiki.txt": "structured text",
    "tcl-wiki.txt": "tcl",
    "tsql-wiki.txt": "transact-sql",
    "vbscript-wiki.txt": "vbscript",
    "xbase-wiki.txt": "xbase",
    "xojo-wiki.txt": "xojo",
    "xpp-wiki.txt": "x++",
    "zsh-wiki.txt": "zsh",
    "bbc-wiki.txt": "bbc basic",
    "blitz-wiki.txt": "blitzmax",
    "blitzmax-wiki.txt": "blitzmax",
    "batch-wiki.txt": "batch file",
    "ch-wiki.txt": "ch",
    "cppcli-wiki.txt": "c++/cli",
    "csh-wiki.txt": "c shell",
    "caml-wiki.txt": "caml",
    "clips-wiki.txt": "clips",
    "applescript-wiki.txt": "applescript",
    "actionscript-wiki.txt": "actionscript",
    "delphi-wiki.txt": "object pascal",
    "gaps/classicvb-wiki.txt": "classic visual basic",
}


def apply_infobox(row: dict, key: str) -> None:
    global WIKI_CATALOG
    if WIKI_CATALOG is None:
        WIKI_CATALOG = load_wiki_catalog()
    hits = []
    for stem, mapped in INFOBOX_FILE_TO_KEY.items():
        if mapped != key:
            continue
        item = WIKI_CATALOG["infobox"].get(stem)
        if not item:
            # also try gaps/ prefix stored as file path
            for stored, payload in WIKI_CATALOG["infobox"].items():
                if stored.endswith(stem) or stored.endswith("/" + stem):
                    item = payload
                    break
        if item:
            hits.append(item)
    if not hits:
        return
    item = hits[0]
    sources = []
    typing = item.get("typing") or ""
    memory = item.get("memory") or ""
    if typing and row.get("typing") in (None, "", "unknown"):
        row["typing"] = typing
        sources.append("wikipedia-infobox-typing")
    if memory and row.get("memory") in (None, "", "unknown"):
        row["memory"] = memory
        sources.append("wikipedia-infobox-memory")
    if sources:
        prev = row.get("catalog_sources") or ""
        row["catalog_sources"] = ";".join(sorted(set(([prev] if prev else []) + sources)))
        if row.get("coverage") in (None, "", "unknown"):
            row["coverage"] = "catalog"


def main() -> None:
    tiobe, newest, meta = load_lists()
    uniq = unique_languages(tiobe, newest)
    docs = merge_into(DOCS)
    out_rows = []
    for key, base in sorted(uniq.items(), key=lambda kv: kv[1]["name"].lower()):
        row = {field: "unknown" for field in FEATURE_FIELDS}
        row.update(base)
        row["key"] = key
        row["coverage"] = "unknown"
        row["docs_sources"] = ""
        row["catalog_sources"] = ""
        row["type_safety_catalog"] = "unknown"
        if key in docs:
            overlay = docs[key]
            row["coverage"] = overlay.get("coverage", "docs")
            row["docs_sources"] = overlay.get("sources", "")
            for field in FEATURE_FIELDS:
                if field in overlay:
                    row[field] = overlay[field]
        apply_catalog(row, key)
        apply_infobox(row, key)
        # Coverage upgrade: docs wins over catalog; catalog+docs recorded.
        if key in docs and row.get("catalog_sources"):
            if "catalog" not in row["coverage"]:
                row["coverage"] = row["coverage"] + "+catalog"
        out_rows.append(row)

    fieldnames = [
        "name", "key", "in_tiobe", "in_newest", "tiobe_rank", "tiobe_band",
        "newest_rank", "appeared", "coverage", "docs_sources", "catalog_sources",
        "type_safety_catalog",
    ] + FEATURE_FIELDS
    out_csv = DATA / "census.csv"
    with out_csv.open("w", encoding="utf-8", newline="") as f:
        w = csv.DictWriter(f, fieldnames=fieldnames, extrasaction="ignore")
        w.writeheader()
        w.writerows(out_rows)

    coverage_counts = {}
    for row in out_rows:
        coverage_counts[row["coverage"]] = coverage_counts.get(row["coverage"], 0) + 1

    summary = {
        "unique_n": len(out_rows),
        "tiobe_n": sum(1 for r in out_rows if r["in_tiobe"]),
        "newest_n": sum(1 for r in out_rows if r["in_newest"]),
        "overlap_n": sum(1 for r in out_rows if r["in_tiobe"] and r["in_newest"]),
        "coverage_counts": coverage_counts,
        "docs_keys": sorted(docs),
        "docs_n": len(docs),
        "list_meta": meta,
    }
    (DATA / "census-build-summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
