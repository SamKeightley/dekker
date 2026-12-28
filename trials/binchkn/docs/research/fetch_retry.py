"""Retry failed TIOBE fetches with alternate official URLs. Stdlib only."""
from __future__ import annotations

import json
import ssl
import time
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "data" / "evidence"
UA = "BinchknResearchCensus/0.1 (stdlib; educational language census)"
TIMEOUT = 25

URLS = {
    "delphi-wiki": "https://en.wikipedia.org/wiki/Delphi_(software)",
    "object-pascal-wiki": "https://en.wikipedia.org/wiki/Object_Pascal",
    "julia-syntax": "https://docs.julialang.org/en/v1/base/base/",
    "julia-manual-home": "https://docs.julialang.org/en/v1/manual/getting-started/",
    "cobol-wiki": "https://en.wikipedia.org/wiki/COBOL",
    "gnucobol": "https://gnucobol.sourceforge.io/",
    "blitzmax-wiki": "https://en.wikipedia.org/wiki/BlitzMax",
    "csh-wiki": "https://en.wikipedia.org/wiki/C_shell",
    "clips-docs": "https://www.clipsrules.net/Documentation.html",
    "io-home": "https://iolanguage.org/",
    "jscript-net-wiki": "https://en.wikipedia.org/wiki/JScript_.NET",
    "openedge-wiki": "https://en.wikipedia.org/wiki/OpenEdge_Advanced_Business_Language",
    "thinbasic-home": "https://www.thinbasic.com/",
    "vhdl-wiki": "https://en.wikipedia.org/wiki/VHDL",
    "sv-wiki": "https://en.wikipedia.org/wiki/SystemVerilog",
    "foxpro-wiki": "https://en.wikipedia.org/wiki/Visual_FoxPro",
    "classic-vb-wiki": "https://en.wikipedia.org/wiki/Visual_Basic_(classic)",
    "sas-wiki": "https://en.wikipedia.org/wiki/SAS_(software)",
    "abap-wiki": "https://en.wikipedia.org/wiki/ABAP",
    "gml-wiki": "https://en.wikipedia.org/wiki/GameMaker",
    "tcl-wiki": "https://en.wikipedia.org/wiki/Tcl",
    "wasm-mdn": "https://developer.mozilla.org/en-US/docs/WebAssembly",
    "scratch-wiki": "https://en.wikipedia.org/wiki/Scratch_(programming_language)",
    "cl-wiki": "https://en.wikipedia.org/wiki/Common_Lisp",
    "lisp-wiki": "https://en.wikipedia.org/wiki/Lisp_(programming_language)",
    "fortran-wiki": "https://en.wikipedia.org/wiki/Fortran",
    "matlab-wiki": "https://en.wikipedia.org/wiki/MATLAB",
    "r-wiki": "https://en.wikipedia.org/wiki/R_(programming_language)",
    "perl-wiki": "https://en.wikipedia.org/wiki/Perl",
    "sql-w3": "https://www.w3schools.com/sql/",
    "solidity-intro": "https://docs.soliditylang.org/en/latest/introduction-to-smart-contracts.html",
    "d-overview": "https://dlang.org/overview.html",
    "scala-docs": "https://docs.scala-lang.org/scala3/book/introduction.html",
    "ocaml-intro": "https://ocaml.org/docs/basic-data-types",
    "fsharp-tour": "https://learn.microsoft.com/en-us/dotnet/fsharp/tour",
    "groovy-syntax": "https://groovy-lang.org/syntax.html",
    "hack-intro": "https://docs.hhvm.com/hack/introduction/introduction",
    "powershell-about": "https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_language_keywords",
    "bash-intro": "https://www.gnu.org/software/bash/manual/html_node/What-is-Bash_003f.html",
    "ada-learn": "https://learn.adacore.com/courses/intro-to-ada/index.html",
    "prolog-wiki": "https://en.wikipedia.org/wiki/Prolog",
    "logo-wiki": "https://en.wikipedia.org/wiki/Logo_(programming_language)",
    "modula2-wiki": "https://en.wikipedia.org/wiki/Modula-2",
    "pli-wiki": "https://en.wikipedia.org/wiki/PL/I",
    "rpg-wiki": "https://en.wikipedia.org/wiki/IBM_RPG",
    "s-wiki": "https://en.wikipedia.org/wiki/S_(programming_language)",
    "q-wiki": "https://en.wikipedia.org/wiki/Q_(programming_language_from_Kx_Systems)",
    "mql5-wiki": "https://en.wikipedia.org/wiki/MQL5",
    "inform-wiki": "https://en.wikipedia.org/wiki/Inform",
    "io-wiki": "https://en.wikipedia.org/wiki/Io_(programming_language)",
    "actionscript-wiki": "https://en.wikipedia.org/wiki/ActionScript",
    "apex-wiki": "https://en.wikipedia.org/wiki/Apex_(programming_language)",
    "applescript-wiki": "https://en.wikipedia.org/wiki/AppleScript",
    "bbc-wiki": "https://en.wikipedia.org/wiki/BBC_BASIC",
    "freebasic-wiki": "https://en.wikipedia.org/wiki/FreeBASIC",
    "xojo-wiki": "https://en.wikipedia.org/wiki/Xojo",
    "xslt-wiki": "https://en.wikipedia.org/wiki/XSLT",
    "xquery-wiki": "https://en.wikipedia.org/wiki/XQuery",
    "batch-wiki": "https://en.wikipedia.org/wiki/Batch_file",
    "tsql-wiki": "https://en.wikipedia.org/wiki/Transact-SQL",
    "plsql-wiki": "https://en.wikipedia.org/wiki/PL/SQL",
    "vbscript-wiki": "https://en.wikipedia.org/wiki/VBScript",
    "objc-wiki": "https://en.wikipedia.org/wiki/Objective-C",
    "vbnet-wiki": "https://en.wikipedia.org/wiki/Visual_Basic_(.NET)",
    "solidity-wiki": "https://en.wikipedia.org/wiki/Solidity",
    "opencl-wiki": "https://en.wikipedia.org/wiki/OpenCL",
    "wasm-wiki": "https://en.wikipedia.org/wiki/WebAssembly",
    "zsh-wiki": "https://en.wikipedia.org/wiki/Z_shell",
    "bash-wiki": "https://en.wikipedia.org/wiki/Bash_(Unix_shell)",
    "bourne-wiki": "https://en.wikipedia.org/wiki/Bourne_shell",
    "cppcli-wiki": "https://en.wikipedia.org/wiki/C%2B%2B/CLI",
    "caml-wiki": "https://en.wikipedia.org/wiki/Caml",
    "clips-wiki": "https://en.wikipedia.org/wiki/CLIPS",
    "groovy-wiki": "https://en.wikipedia.org/wiki/Apache_Groovy",
    "hack-wiki": "https://en.wikipedia.org/wiki/Hack_(programming_language)",
    "jscript-wiki": "https://en.wikipedia.org/wiki/JScript",
    "labview-wiki": "https://en.wikipedia.org/wiki/LabVIEW",
    "simulink-wiki": "https://en.wikipedia.org/wiki/Simulink",
    "st-wiki": "https://en.wikipedia.org/wiki/Structured_text",
    "vhdl-learn": "https://vhdlguide.readthedocs.io/en/latest/",
    "systemverilog-chipverify": "https://www.chipverify.com/systemverilog/systemverilog-tutorial",
    "ladder-wiki2": "https://en.wikipedia.org/wiki/Ladder_logic",
    "pwct-home": "https://doublesvsoop.sourceforge.net/",
    "ct-wiki": "https://en.wikipedia.org/wiki/C_to_Verilog",
    "ch-wiki": "https://en.wikipedia.org/wiki/Ch_(computer_programming)",
    "xpp-wiki": "https://en.wikipedia.org/wiki/X%2B%2B",
    "xbase-wiki": "https://en.wikipedia.org/wiki/XBase",
    "javafx-script-wiki": "https://en.wikipedia.org/wiki/JavaFX_Script",
    "wolfram-wiki": "https://en.wikipedia.org/wiki/Wolfram_Language",
    "sas-docs-home": "https://documentation.sas.com/",
    "delphi-learn": "https://www.tutorialspoint.com/pascal/pascal_basic_syntax.htm",
    "objectpascal-wiki": "https://en.wikipedia.org/wiki/Object_Pascal",
    "classic-vb-ms": "https://learn.microsoft.com/en-us/previous-versions/visualstudio/visual-basic-6/visual-basic-6.0-documentation",
    "foxpro-prev": "https://learn.microsoft.com/en-us/previous-versions/visualstudio/foxpro/",
    "cobol-ibm": "https://www.ibm.com/docs/en/cobol-zos",
    "openedge-docs": "https://docs.progress.com/category/openedge-abl",
    "thinbasic-wiki": "https://en.wikipedia.org/wiki/ThinBasic",
    "blitzmax-home": "https://blitzmax.org/",
    "tcsh": "https://www.tcsh.org/",
    "clips-home": "http://www.clipsrules.net/",
    "io-guide2": "https://iolanguage.org/scm/io/docs/IoGuide.html",
    "gml-manual": "https://manual.gamemaker.io/lts/en/GameMaker_Language/GML_Overview/Language_Features.htm",
    "tcl-tutorial": "https://www.tcl-lang.org/man/tcl/tutorial/tcltutorial.html",
    "julia-syntax2": "https://docs.julialang.org/en/v1/manual/variables-and-scoping/",
    "swift-basics2": "https://docs.swift.org/swift-book/documentation/the-swift-programming-language/thebasics/",
    "cangjie-more": "https://docs.cangjie-lang.cn/en/docs/0.53.13/user_manual/source_en/first_understanding/basic_concepts.html",
}


def fetch(url: str) -> tuple[int, str]:
    req = urllib.request.Request(url, headers={"User-Agent": UA, "Accept": "text/html,*/*"})
    ctx = ssl.create_default_context()
    try:
        with urllib.request.urlopen(req, timeout=TIMEOUT, context=ctx) as resp:
            return resp.status, resp.read().decode("utf-8", errors="replace")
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
    (OUT / "fetch-retry-log.json").write_text(json.dumps(log, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main()
