"""Fetch public docs pages for the census. Stdlib only.

Saves response text under data/evidence/. Failed fetches are recorded.
This script does not invent feature values.
"""
from __future__ import annotations

import json
import ssl
import time
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "data" / "evidence"
OUT.mkdir(parents=True, exist_ok=True)

UA = "BinchknResearchCensus/0.1 (stdlib; educational language census)"
TIMEOUT = 25

# Official or primary pages. Prefer language reference / tour / hello.
URLS = {
    # TIOBE currently thin
    "cpp-lang": "https://en.cppreference.com/w/cpp/language",
    "r-lang": "https://cran.r-project.org/doc/manuals/r-release/R-lang.html",
    "sql-postgres": "https://www.postgresql.org/docs/current/sql-syntax-lexical.html",
    "php-langref": "https://www.php.net/manual/en/langref.php",
    "vbnet": "https://learn.microsoft.com/en-us/dotnet/visual-basic/reference/language-specification/",
    "scratch-blocks": "https://en.scratch-wiki.info/wiki/Blocks",
    "matlab-syntax": "https://www.mathworks.com/help/matlab/matlab_prog/matlab-operators-and-special-characters.html",
    "perl-syn": "https://perldoc.perl.org/perlsyn",
    "swift-book": "https://docs.swift.org/swift-book/documentation/the-swift-programming-language/",
    "fortran-learn": "https://fortran-lang.org/learn/",
    "delphi-syntax": "https://docwiki.embarcadero.com/RADStudio/en/Fundamental_Syntactic_Elements_(Delphi)",
    "sas-lang": "https://documentation.sas.com/doc/en/pgmsascdc/9.4_3.5/lrcon/titlepage.htm",
    "ada-rm": "http://www.ada-auth.org/standards/22rm/html/RM-2-1.html",
    "abap-keyword": "https://help.sap.com/doc/abapdocu_latest_index_htm/latest/en-US/index.htm",
    "julia-manual": "https://docs.julialang.org/en/v1/manual/syntax/",
    "vbscript": "https://learn.microsoft.com/en-us/previous-versions/t0aew7h6(v=vs.85)",
    "plsql": "https://docs.oracle.com/en/database/oracle/oracle-database/23/lnpls/plsql-language-fundamentals.html",
    "objc": "https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/ProgrammingWithObjectiveC/Introduction/Introduction.html",
    "cobol-gnucobol": "https://gnucobol.sourceforge.io/guides/GnuCOBOL%20FAQ.html",
    "prolog-swi": "https://www.swi-prolog.org/pldoc/man?section=syntax",
    "ruby-docs": "https://docs.ruby-lang.org/en/master/syntax_rdoc.html",
    "clhs": "https://www.lispworks.com/documentation/HyperSpec/Front/index.htm",
    "kotlin-docs": "https://kotlinlang.org/docs/basic-syntax.html",
    "sml": "https://smlfamily.github.io/sml97-defn.pdf",
    "scala-tour": "https://docs.scala-lang.org/tour/tour-of-scala.html",
    "wolfram-lang": "https://reference.wolfram.com/language/guide/LanguageOverview.html",
    "d-spec": "https://dlang.org/spec/spec.html",
    "ocaml-manual": "https://ocaml.org/manual/lex.html",
    "haskell-report": "https://www.haskell.org/onlinereport/haskell2010/",
    "ts-handbook": "https://www.typescriptlang.org/docs/handbook/intro.html",
    "labview": "https://www.ni.com/docs/en-US/bundle/labview/page/labview-environment.html",
    "xojo": "https://documentation.xojo.com/getting_started/using_the_xojo_language.html",
    "xslt": "https://www.w3.org/TR/xslt-30/",
    "batch": "https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/rem",
    "foxpro": "https://learn.microsoft.com/en-us/previous-versions/visualstudio/foxpro/y5a4ezk9(v=vs.80)",
    "tsql": "https://learn.microsoft.com/en-us/sql/t-sql/language-elements/language-elements-transact-sql",
    "solidity": "https://docs.soliditylang.org/en/latest/",
    "systemverilog": "https://www.accellera.org/downloads/standards/systemverilog",
    "actionscript": "https://help.adobe.com/en_US/FlashPlatform/reference/actionscript/3/package-detail.html",
    "apex": "https://developer.salesforce.com/docs/atlas.en-us.apexcode.meta/apexcode/apex_intro.htm",
    "applescript": "https://developer.apple.com/library/archive/documentation/AppleScript/Conceptual/AppleScriptLangGuide/introduction/ASLR_intro.html",
    "bash-manual": "https://www.gnu.org/software/bash/manual/bash.html",
    "bbc-basic": "https://www.bbcbasic.co.uk/bbcbasic.html",
    "blitzmax": "https://blitzmax.org/docs/",
    "bourne": "https://pubs.opengroup.org/onlinepubs/9699919799/utilities/V3_chap02.html",
    "csh": "https://www.tcsh.org/tcsh.html/top.html",
    "cppcli": "https://learn.microsoft.com/en-us/cpp/dotnet/dotnet-programming-with-cpp-cli-visual-cpp",
    "caml-ocaml": "https://ocaml.org/docs",
    "ch": "https://www.softintegration.com/docs/",
    "clips": "https://www.clipsrules.net/documentation/v640/ug.pdf",
    "clojure-guide": "https://clojure.org/guides/learn_syntax",
    "clips-html": "https://www.clipsrules.net/",
    "ct-language": "https://www.ni.com/docs/en-US/bundle/labwindows-cvi/page/cvi/usermanual/cviprogramming.htm",
    "elixir-intro": "https://hexdocs.pm/elixir/introduction.html",
    "erlang-ref": "https://www.erlang.org/doc/reference_manual/introduction.html",
    "fsharp": "https://learn.microsoft.com/en-us/dotnet/fsharp/language-reference/",
    "freebasic": "https://www.freebasic.net/wiki/DocToc",
    "gml": "https://manual.gamemaker.io/monthly/en/GameMaker_Language/GameMaker_Language_Index.htm",
    "groovy": "https://groovy-lang.org/syntax.html",
    "hack": "https://docs.hhvm.com/hack/getting-started/starting-a-real-project",
    "inform": "https://ganelson.github.io/inform-website/",
    "io-lang": "https://iolanguage.org/guide/guide.html",
    "javafx-script": "https://en.wikipedia.org/wiki/JavaFX_Script",
    "jscript": "https://learn.microsoft.com/en-us/previous-versions/hbxc2t98(v=vs.85)",
    "jscript-net": "https://learn.microsoft.com/en-us/previous-versions/72bd8152(v=vs.85)",
    "logo": "https://el.media.mit.edu/logo-foundation/what_is_logo/logo_programming.html",
    "modula2": "https://www.modula2.org/",
    "mql5": "https://www.mql5.com/en/docs",
    "opencl": "https://registry.khronos.org/OpenCL/specs/3.0-unified/html/OpenCL_C.html",
    "openedge": "https://docs.progress.com/bundle/openedge-abl-reference/page/ABL-Reference.html",
    "pli": "https://www.ibm.com/docs/en/epfz/6.1?topic=programming-guide",
    "powershell": "https://learn.microsoft.com/en-us/powershell/scripting/lang-spec/chapter-02",
    "pwct": "https://doublesvsoop.sourceforge.net/",
    "q-kdb": "https://code.kx.com/q/",
    "rpg": "https://www.ibm.com/docs/en/i/7.5?topic=languages-ile-rpg",
    "s-lang-splus": "https://www.rdocumentation.org/",
    "simulink": "https://www.mathworks.com/help/simulink/",
    "st-iec": "https://en.wikipedia.org/wiki/Structured_text",
    "tcl": "https://www.tcl-lang.org/man/tcl/TclCmd/contents.html",
    "thinbasic": "https://www.thinbasic.com/public/products/thinBasic/help/html/index.html",
    "vhdl": "https://www.accellera.org/downloads/standards/vhdl",
    "wasm": "https://webassembly.github.io/spec/core/",
    "xpp": "https://learn.microsoft.com/en-us/dynamics365/fin-ops-core/dev-itpro/dev-ref/xpp-language-reference",
    "xbase": "https://en.wikipedia.org/wiki/XBase",
    "xquery": "https://www.w3.org/TR/xquery-31/",
    "zsh": "https://zsh.sourceforge.io/Doc/Release/zsh_toc.html",
    "ladder": "https://en.wikipedia.org/wiki/Ladder_logic",
    "scratch-mit": "https://scratch.mit.edu/projects/editor/",
    "ecma262": "https://tc39.es/ecma262/",
    "javascript-mdn": "https://developer.mozilla.org/en-US/docs/Web/JavaScript/Guide",
    "sql-wiki": "https://en.wikipedia.org/wiki/SQL",
    "assembly-wiki": "https://en.wikipedia.org/wiki/Assembly_language",
    "ladder-wiki": "https://en.wikipedia.org/wiki/Ladder_logic",
    "pwct-wiki": "https://en.wikipedia.org/wiki/Programming_Without_Coding_Technology",
    "pattern-matching-wiki": "https://en.wikipedia.org/wiki/Pattern_matching",
    "null-wiki": "https://en.wikipedia.org/wiki/Null_pointer",
}


def fetch(url: str) -> tuple[int, str, str]:
    req = urllib.request.Request(url, headers={"User-Agent": UA, "Accept": "text/html,application/pdf,*/*"})
    ctx = ssl.create_default_context()
    try:
        with urllib.request.urlopen(req, timeout=TIMEOUT, context=ctx) as resp:
            raw = resp.read()
            ctype = resp.headers.get("Content-Type", "")
            charset = "utf-8"
            if "charset=" in ctype:
                charset = ctype.split("charset=")[-1].split(";")[0].strip() or "utf-8"
            try:
                text = raw.decode(charset, errors="replace")
            except LookupError:
                text = raw.decode("utf-8", errors="replace")
            return resp.status, ctype, text
    except urllib.error.HTTPError as e:
        body = e.read().decode("utf-8", errors="replace") if e.fp else ""
        return e.code, "", body
    except Exception as e:
        return 0, "", f"ERROR: {type(e).__name__}: {e}"


def main() -> None:
    log = []
    for key, url in URLS.items():
        status, ctype, text = fetch(url)
        path = OUT / f"{key}.txt"
        header = f"URL: {url}\nSTATUS: {status}\nCTYPE: {ctype}\nLEN: {len(text)}\n\n"
        # Keep a bounded extract so the repo stays readable.
        path.write_text(header + text[:200000], encoding="utf-8")
        log.append({"key": key, "url": url, "status": status, "bytes": len(text), "file": str(path.name)})
        print(f"{status:3} {len(text):7} {key} {url}")
        time.sleep(0.15)
    (OUT / "fetch-log.json").write_text(json.dumps(log, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main()
