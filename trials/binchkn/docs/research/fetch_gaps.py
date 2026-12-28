"""Fetch extra official docs, GitHub READMEs, and Wikipedia pages. Stdlib only."""
from __future__ import annotations

import json
import ssl
import time
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "data" / "evidence" / "gaps"
OUT.mkdir(parents=True, exist_ok=True)

UA = "BinchknResearchCensus/0.1 (stdlib; educational language census)"
TIMEOUT = 25

URLS = {
    # Wikipedia comparison tables used as catalog evidence
    "wiki-compare-syntax": "https://en.wikipedia.org/wiki/Comparison_of_programming_languages_(syntax)",
    "wiki-compare-types": "https://en.wikipedia.org/wiki/Comparison_of_programming_languages_by_type_system",
    "wiki-compare": "https://en.wikipedia.org/wiki/Comparison_of_programming_languages",
    # TIOBE official or better pages
    "cpp-statements": "https://en.cppreference.com/w/cpp/language/statements",
    "cpp-comments": "https://en.cppreference.com/w/cpp/comment",
    "cpp-memory": "https://en.cppreference.com/w/cpp/memory",
    "r-intro": "https://cran.r-project.org/doc/manuals/r-release/R-intro.html",
    "sql-iso-wiki": "https://en.wikipedia.org/wiki/SQL",
    "vbnet-syntax": "https://learn.microsoft.com/en-us/dotnet/visual-basic/programming-guide/program-structure/comments-in-code",
    "matlab-comments": "https://www.mathworks.com/help/matlab/matlab_prog/comments.html",
    "perl-intro": "https://perldoc.perl.org/perlintro",
    "fortran-syntax": "https://fortran-lang.org/learn/quickstart/",
    "ada-hello": "https://learn.adacore.com/courses/intro-to-ada/chapters/imperative_language.html",
    "julia-syntax": "https://docs.julialang.org/en/v1/manual/variables/",
    "scala-tour2": "https://docs.scala-lang.org/tour/basics.html",
    "d-hello": "https://dlang.org/spec/lex.html",
    "ocaml-tour": "https://ocaml.org/docs/values-and-functions",
    "haskell-intro": "https://www.haskell.org/tutorial/",
    "solidity-layout": "https://docs.soliditylang.org/en/latest/structure-of-a-contract.html",
    "groovy-hello": "https://groovy-lang.org/syntax.html",
    "fsharp-syntax": "https://learn.microsoft.com/en-us/dotnet/fsharp/language-reference/symbol-and-operator-reference/",
    "clojure-syntax": "https://clojure.org/guides/learn_syntax",
    "erlang-getting": "https://www.erlang.org/doc/system/getting_started.html",
    "elixir-getting": "https://hexdocs.pm/elixir/introduction.html",
    "powershell-comments": "https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_comments",
    "tcl-syntax": "https://www.tcl-lang.org/man/tcl/TclCmd/Tcl.htm",
    "common-lisp-hs": "https://www.lispworks.com/documentation/HyperSpec/Body/02_.htm",
    "prolog-iso": "https://www.swi-prolog.org/pldoc/man?section=syntax",
    "cobol-gnu": "https://gnucobol.sourceforge.io/HTML/gnucobpg.html",
    "objc-guide": "https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/ProgrammingWithObjectiveC/Introduction/Introduction.html",
    "sas-wiki": "https://en.wikipedia.org/wiki/SAS_(software)",
    "abap-wiki": "https://en.wikipedia.org/wiki/ABAP",
    "scratch-wiki": "https://en.scratch-wiki.info/wiki/Blocks",
    "labview-wiki": "https://en.wikipedia.org/wiki/LabVIEW",
    "ladder-wiki": "https://en.wikipedia.org/wiki/Ladder_logic",
    "simulink-wiki": "https://en.wikipedia.org/wiki/Simulink",
    "systemverilog-wiki": "https://en.wikipedia.org/wiki/SystemVerilog",
    "vhdl-wiki": "https://en.wikipedia.org/wiki/VHDL",
    "wasm-spec-intro": "https://webassembly.github.io/spec/core/intro/introduction.html",
    "opencl-wiki": "https://en.wikipedia.org/wiki/OpenCL",
    "xslt-intro": "https://www.w3.org/TR/xslt-30/#overview",
    "xquery-intro": "https://www.w3.org/TR/xquery-31/#id-introduction",
    "rpg-wiki": "https://en.wikipedia.org/wiki/IBM_RPG",
    "pli-wiki": "https://en.wikipedia.org/wiki/PL/I",
    "modula2-wiki": "https://en.wikipedia.org/wiki/Modula-2",
    "logo-wiki": "https://en.wikipedia.org/wiki/Logo_(programming_language)",
    "clips-wiki": "https://en.wikipedia.org/wiki/CLIPS",
    "io-wiki": "https://en.wikipedia.org/wiki/Io_(programming_language)",
    "inform-wiki": "https://en.wikipedia.org/wiki/Inform",
    "q-wiki": "https://en.wikipedia.org/wiki/Q_(programming_language_from_Kx_Systems)",
    "s-wiki": "https://en.wikipedia.org/wiki/S_(programming_language)",
    "gml-wiki": "https://en.wikipedia.org/wiki/GameMaker",
    "hack-wiki": "https://en.wikipedia.org/wiki/Hack_(programming_language)",
    "apex-dev": "https://developer.salesforce.com/docs/atlas.en-us.apexcode.meta/apexcode/apex_intro_get_started.htm",
    "xojo-lang": "https://documentation.xojo.com/topics/code_management/the_xojo_language.html",
    "mql5-docs": "https://www.mql5.com/en/docs/basis",
    "openedge-wiki": "https://en.wikipedia.org/wiki/OpenEdge_Advanced_Business_Language",
    "xpp-ref": "https://learn.microsoft.com/en-us/dynamics365/fin-ops-core/dev-itpro/dev-ref/xpp-language-reference",
    "jscript-wiki": "https://en.wikipedia.org/wiki/JScript",
    "actionscript-wiki": "https://en.wikipedia.org/wiki/ActionScript",
    "applescript-wiki": "https://en.wikipedia.org/wiki/AppleScript",
    "bbc-wiki": "https://en.wikipedia.org/wiki/BBC_BASIC",
    "freebasic-wiki": "https://en.wikipedia.org/wiki/FreeBASIC",
    "blitz-wiki": "https://en.wikipedia.org/wiki/BlitzMax",
    "foxpro-wiki": "https://en.wikipedia.org/wiki/Visual_FoxPro",
    "classicvb-wiki": "https://en.wikipedia.org/wiki/Visual_Basic_(classic)",
    "vbscript-wiki": "https://en.wikipedia.org/wiki/VBScript",
    "plsql-wiki": "https://en.wikipedia.org/wiki/PL/SQL",
    "tsql-wiki": "https://en.wikipedia.org/wiki/Transact-SQL",
    "batch-wiki": "https://en.wikipedia.org/wiki/Batch_file",
    "zsh-wiki": "https://en.wikipedia.org/wiki/Z_shell",
    "csh-wiki": "https://en.wikipedia.org/wiki/C_shell",
    "bourne-wiki": "https://en.wikipedia.org/wiki/Bourne_shell",
    "ch-wiki": "https://en.wikipedia.org/wiki/Ch_(computer_programming)",
    "caml-wiki": "https://en.wikipedia.org/wiki/Caml",
    "cppcli-wiki": "https://en.wikipedia.org/wiki/C%2B%2B/CLI",
    "javafx-wiki": "https://en.wikipedia.org/wiki/JavaFX_Script",
    "jscriptnet-wiki": "https://en.wikipedia.org/wiki/JScript_.NET",
    "thinbasic-wiki": "https://en.wikipedia.org/wiki/ThinBasic",
    "xbase-wiki": "https://en.wikipedia.org/wiki/XBase",
    "pwct-home": "https://doublesvsoop.sourceforge.net/",
    "ct-wiki": "https://en.wikipedia.org/wiki/LabWindows/CVI",
    # Newest: GitHub READMEs and better docs
    "blood-readme": "https://raw.githubusercontent.com/anomalyco/blood/dev/README.md",
    "blood-lang": "https://raw.githubusercontent.com/anomalyco/blood/dev/docs/guide/language.md",
    "plum-ref": "https://plum.elixpo.com/docs/reference/",
    "plum-lang": "https://plum.elixpo.com/docs/language/",
    "uiua-pad": "https://www.uiua.org/pad",
    "uiua-github": "https://raw.githubusercontent.com/uiua-lang/uiua/main/README.md",
    "nax-github": "https://raw.githubusercontent.com/naxlang/nax/main/README.md",
    "borgo-readme": "https://raw.githubusercontent.com/borgo-lang/borgo/main/README.md",
    "bend-readme": "https://raw.githubusercontent.com/HigherOrderCO/Bend/main/README.md",
    "mojo-manual": "https://docs.modular.com/mojo/manual/",
    "prql-book": "https://prql-lang.org/book/",
    "wa-github": "https://raw.githubusercontent.com/wa-lang/wa/master/README.md",
    "moonbit-lang": "https://docs.moonbitlang.com/en/latest/language/index.html",
    "veryl-book": "https://doc.veryl-lang.org/book/",
    "cyber-github": "https://raw.githubusercontent.com/fubark/cyber/master/docs/docs.md",
    "civet-ref": "https://civet.dev/reference",
    "wing-docs": "https://www.winglang.io/docs/",
    "amber-docs": "https://docs.amber-lang.com/",
    "melody-github": "https://raw.githubusercontent.com/yoav-lavi/melody/main/README.md",
    "erg-github": "https://raw.githubusercontent.com/erg-lang/erg/main/README.md",
    "kcl-intro": "https://www.kcl-lang.io/docs/user_docs/getting-started/intro",
    "cairo-book": "https://www.cairo-lang.org/docs/hello_cairo/index.html",
    "speedie-docs": "https://raw.githubusercontent.com/gamblevore/speedie/main/Documentation",
    "toit-docs": "https://docs.toit.io/language",
    "jule-github": "https://raw.githubusercontent.com/julelang/jule/master/README.md",
    "triton-intro": "https://triton-lang.org/main/getting-started/tutorials/01-vector-add.html",
    "slope-github": "https://slope.colorfield.space",
    "buzz-github": "https://raw.githubusercontent.com/buzz-language/buzz/master/README.md",
    "rescript-manual": "https://rescript-lang.org/docs/manual/latest/overview",
    "carbon-docs": "https://docs.carbon-lang.dev/docs/design/",
    "logica-github": "https://raw.githubusercontent.com/evgskv/logica/main/README.md",
    "bqn-docs": "https://mlochbaum.github.io/BQN/doc/index.html",
    "wax-github": "https://raw.githubusercontent.com/LingDong-/wax/master/README.md",
    "hyperscript-docs": "https://hyperscript.org/docs/",
    "vale-github": "https://raw.githubusercontent.com/ValeLang/Vale/master/README.md",
    "dasel-docs": "https://daseldocs.tomwright.me",
    "phel-docs": "https://phel-lang.org/documentation/",
    "c3-docs": "https://c3-lang.org/language-overview/overview/",
    "svelte-overview": "https://svelte.dev/docs/svelte/overview",
    "taichi-docs": "https://docs.taichi-lang.org/docs/",
    "beef-docs": "https://www.beeflang.org/docs/",
    "wenyan-github": "https://raw.githubusercontent.com/wenyan-lang/wenyan/master/README.md",
    "arkscript-github": "https://raw.githubusercontent.com/ArkScript-lang/Ark/dev/documentation/content/_index.md",
    "arturo-docs": "https://arturo-lang.io/documentation/library/",
    "mun-github": "https://raw.githubusercontent.com/mun-lang/mun/master/README.md",
    "wasp-docs": "https://wasp-lang.dev/docs",
    "hamler-github": "https://raw.githubusercontent.com/hamler-lang/hamler/master/README.md",
    "catala-github": "https://raw.githubusercontent.com/CatalaLang/catala/master/README.md",
    "circle-github": "https://raw.githubusercontent.com/seanbaxter/circle/master/README.md",
    "nushell-book": "https://www.nushell.sh/book/thinking_in_nu.html",
    "ligo-docs": "https://docs.ligo.org/ligo/ligo/intro/what-and-why",
    "clarity-book": "https://book.clarity-lang.org/",
    "janet-syntax": "https://janet-lang.org/docs/syntax.html",
    "codeql-docs": "https://codeql.github.com/docs/",
    "skip-github": "https://raw.githubusercontent.com/skiplang/skip/master/README.md",
    "lfortran-github": "https://raw.githubusercontent.com/lfortran/lfortran/main/README.md",
    "neut-docs": "https://vekatze.github.io/neut/",
    "spatial-github": "https://raw.githubusercontent.com/stanford-ppl/spatial/master/README.md",
    "mint-github": "https://raw.githubusercontent.com/mint-lang/mint/master/README.md",
    "gravity-github": "https://raw.githubusercontent.com/marcobambini/gravity/master/README.md",
    "observable-runtime": "https://github.com/observablehq/runtime",
    "idyll-docs": "https://idyll-lang.org/docs",
    "assemblyscript-basics": "https://www.assemblyscript.org/basics.html",
    "walt-github": "https://raw.githubusercontent.com/ballercat/walt/master/README.md",
    "hackett-docs": "https://lexi-lambda.github.io/hackett/",
    "ferret-docs": "http://ferret-lang.org",
    "graphit-github": "https://raw.githubusercontent.com/GraphIt-DSL/graphit/master/README.md",
    "qsharp-overview": "https://learn.microsoft.com/en-us/azure/quantum/qsharp-overview",
    "reason-syntax": "https://reasonml.github.io/docs/en/syntax-cheatsheet",
    "fennel-ref": "https://fennel-lang.org/reference",
    "eve-github": "https://raw.githubusercontent.com/witheve/Eve/master/README.md",
    "vyper-docs": "https://docs.vyperlang.org/en/stable/",
    "emojicode-github": "https://raw.githubusercontent.com/emojicode/emojicode/master/README.md",
    "ring-docs": "https://ring-lang.github.io/doc1.21/getting_started_first_style.html",
    "oil-github": "https://raw.githubusercontent.com/oilshell/oil/master/README.md",
    "yopta-github": "https://raw.githubusercontent.com/samgozman/YoptaScript/master/README.md",
    "alpaca-github": "https://raw.githubusercontent.com/alpaca-lang/alpaca/master/README.md",
    "rholang-docs": "https://rholang.github.io/",
    "hazel-github": "https://raw.githubusercontent.com/hazelgrove/hazel/dev/README.md",
    "rhai-github": "https://raw.githubusercontent.com/rhaiscript/rhai/main/README.md",
    "srl-github": "https://raw.githubusercontent.com/SimpleRegex/SRL-PHP/master/README.md",
    "pact-github": "https://raw.githubusercontent.com/kadena-io/pact/master/README.md",
    "morloc-docs": "https://morloc-project.github.io/docs",
    "lean-docs": "https://lean-lang.org/lean4/doc/",
    "ballerina-spec": "https://ballerina.io/spec/lang/master/",
    "luna-github": "https://raw.githubusercontent.com/luna/luna/master/README.md",
    "gql-wiki": "https://en.wikipedia.org/wiki/Graph_Query_Language",
    "pkl-null": "https://pkl-lang.org/main/current/language-reference/index.html#null-values",
    "rhombus-guide": "https://docs.racket-lang.org/rhombus/index.html",
    "roc-tutorial": "https://www.roc-lang.org/tutorial",
    "gleam-tour": "https://tour.gleam.run/",
    "odin-overview": "https://odin-lang.org/docs/overview/",
    "v-docs": "https://docs.vlang.io/",
    "zig-langref": "https://ziglang.org/documentation/master/",
    "starlark-spec": "https://github.com/bazelbuild/starlark/blob/master/spec.md",
    "structured-text-wiki": "https://en.wikipedia.org/wiki/Structured_text",
    "upic-wiki": "https://en.wikipedia.org/wiki/UPIC",
    "hopscotch-wiki": "https://en.wikipedia.org/wiki/Hopscotch_(programming_language)",
    "nqc-wiki": "https://en.wikipedia.org/wiki/Not_Quite_C",
    "ring-wiki": "https://en.wikipedia.org/wiki/Ring_(programming_language)",
    "ballerina-wiki": "https://en.wikipedia.org/wiki/Ballerina_(programming_language)",
    "carbon-wiki": "https://en.wikipedia.org/wiki/Carbon_(programming_language)",
    "rescript-wiki": "https://en.wikipedia.org/wiki/ReScript",
    "reason-wiki": "https://en.wikipedia.org/wiki/Reason_(programming_language)",
    "gleam-wiki": "https://en.wikipedia.org/wiki/Gleam_(programming_language)",
    "odin-wiki": "https://en.wikipedia.org/wiki/Odin_(programming_language)",
    "fennel-wiki": "https://en.wikipedia.org/wiki/Fennel_(programming_language)",
    "vyper-wiki": "https://en.wikipedia.org/wiki/Vyper_(programming_language)",
    "zig-wiki": "https://en.wikipedia.org/wiki/Zig_(programming_language)",
    "lean-wiki": "https://en.wikipedia.org/wiki/Lean_(proof_assistant)",
    "janet-wiki": "https://en.wikipedia.org/wiki/Janet_(programming_language)",
    "nushell-wiki": "https://en.wikipedia.org/wiki/Nushell",
    "starlark-wiki": "https://en.wikipedia.org/wiki/Starlark_(programming_language)",
    "assemblyscript-wiki": "https://en.wikipedia.org/wiki/AssemblyScript",
    "qsharp-wiki": "https://en.wikipedia.org/wiki/Q_Sharp",
    "mojo-wiki": "https://en.wikipedia.org/wiki/Mojo_(programming_language)",
    "v-wiki": "https://en.wikipedia.org/wiki/V_(programming_language)",
    "c3-wiki": "https://en.wikipedia.org/wiki/C3_(programming_language)",
    "roc-wiki": "https://en.wikipedia.org/wiki/Roc_(programming_language)",
    "carbon-lang-wiki": "https://en.wikipedia.org/wiki/Carbon_(programming_language)",
}


def fetch(url: str) -> tuple[int, str]:
    req = urllib.request.Request(url, headers={"User-Agent": UA, "Accept": "text/html,text/plain,*/*"})
    ctx = ssl.create_default_context()
    try:
        with urllib.request.urlopen(req, timeout=TIMEOUT, context=ctx) as resp:
            raw = resp.read()
            return resp.status, raw.decode("utf-8", errors="replace")
    except urllib.error.HTTPError as e:
        body = e.read().decode("utf-8", errors="replace") if e.fp else ""
        return e.code, body
    except Exception as e:
        return 0, f"ERROR: {type(e).__name__}: {e}"


def main() -> None:
    log = []
    for key, url in URLS.items():
        status, text = fetch(url)
        path = OUT / f"{key}.txt"
        path.write_text(f"URL: {url}\nSTATUS: {status}\nLEN: {len(text)}\n\n" + text[:180000], encoding="utf-8")
        log.append({"key": key, "url": url, "status": status, "bytes": len(text)})
        print(f"{status:3} {len(text):7} {key}")
        time.sleep(0.12)
    (OUT / "fetch-log.json").write_text(json.dumps(log, indent=2), encoding="utf-8")
    ok = sum(1 for x in log if x["status"] == 200)
    print("ok", ok, "of", len(log))


if __name__ == "__main__":
    main()
