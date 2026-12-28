"""Fetch remaining official docs for catalog-thin census rows. Stdlib only."""
from __future__ import annotations

import json
import re
import ssl
import time
import urllib.error
import urllib.request
from html.parser import HTMLParser
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "data" / "evidence" / "fill"
TEXT = HERE / "data" / "evidence" / "text" / "fill"
OUT.mkdir(parents=True, exist_ok=True)
TEXT.mkdir(parents=True, exist_ok=True)

UA = "BinchknResearchCensus/0.1 (stdlib; educational language census)"
TIMEOUT = 30

URLS = {
    "tcl-syntax": "https://www.tcl-lang.org/scripting/syntax.tml",
    "tcl-dodeca": "https://www.tcl-lang.org/man/tcl/TclCmd/Tcl.html",
    "tcl-manual": "https://www.tcl-lang.org/manual/Tcl/Tcl.html",
    "rescript-intro": "https://rescript-lang.org/docs/manual/introduction/",
    "rescript-overview": "https://rescript-lang.org/docs/manual/overview/",
    "rescript-llm": "https://rescript-lang.org/llms/manual/language-overview/llm.txt",
    "xojo-lang": "https://documentation.xojo.com/api/language/index.html",
    "xojo-using": "https://documentation.xojo.com/getting_started/using_the_xojo_language/index.html",
    "xojo-comment": "https://documentation.xojo.com/api/language/commenting.html",
    "xojo-var": "https://documentation.xojo.com/api/language/var.html",
    "xojo-nil": "https://documentation.xojo.com/api/language/nil.html",
    "delphi-fund": "https://docwiki.embarcadero.com/RADStudio/Athens/en/Fundamental_Syntactic_Elements_(Delphi)",
    "delphi-assign": "https://docwiki.embarcadero.com/RADStudio/Athens/en/Expressions_(Delphi)",
    "freepascal-ref": "https://www.freepascal.org/docs-html/ref/ref.html",
    "hyperspec": "https://www.lispworks.com/documentation/HyperSpec/Front/index.htm",
    "clhs-eval": "https://www.lispworks.com/documentation/HyperSpec/Body/03_a.htm",
    "clips-home": "https://www.clipsrules.net/",
    "clips-docs": "https://www.clipsrules.net/documentation.html",
    "classicvb-lang": "https://learn.microsoft.com/en-us/previous-versions/visualstudio/visual-basic-6/visual-basic-6.0-language-reference",
    "foxpro-lang": "https://learn.microsoft.com/en-us/previous-versions/visualstudio/foxpro/y5a4ezk9(v=vs.80)",
    "jscriptnet": "https://learn.microsoft.com/en-us/previous-versions/dotnet/netframework-4.0/72bd8152(v=vs.100)",
    "plsql-fund": "https://docs.oracle.com/en/database/oracle/oracle-database/23/lnpls/plsql-language-fundamentals.html",
    "plsql-assign": "https://docs.oracle.com/en/database/oracle/oracle-database/23/lnpls/assignment-statement.html",
    "openedge-intro": "https://docs.progress.com/bundle/openedge-abl-essentials/page/Introduction-to-ABL.html",
    "openedge-syntax": "https://docs.progress.com/bundle/abl-reference/page/ABL-syntax.html",
    "rpg-ibm": "https://www.ibm.com/docs/en/i/7.5?topic=languages-rpg",
    "rpg-ile": "https://www.ibm.com/docs/en/i/7.5?topic=specifications-ile-rpg-language",
    "sas-stmt": "https://documentation.sas.com/doc/en/pgmsascdc/v_047/lestmtsref/titlepage.htm",
    "sas-help": "https://support.sas.com/documentation/onlinedoc/base/index.html",
    "abap-help": "https://help.sap.com/docs/ABAP_PLATFORM_NEW/fc4c71aa50014fd1b43721701471913d/7cbe9bae5e2e4d0d8d0d0d0d0d0d0d0d.html",
    "abap-keyword": "https://help.sap.com/doc/abapdocu_752_index_htm/7.52/en-US/index.htm",
    "abap-home": "https://help.sap.com/docs/SAP_NETWEAVER_750/7c4e0bc2c0d84c7c8e0c0c0c0c0c0c0c",
    "systemverilog-ieee": "https://en.wikipedia.org/wiki/SystemVerilog",
    "sv-chip": "https://www.chipverify.com/systemverilog/systemverilog-tutorial",
    "vhdl-guide": "https://vhdlguide.readthedocs.io/en/latest/",
    "st-codesys": "https://help.codesys.com/api-content/2/codesys/3.5.16.0/en/_cds_struct_text/",
    "st-plcopen": "https://plcopen.org/iec-61131-3",
    "nasm-manual": "https://www.nasm.us/doc/",
    "gnu-as": "https://sourceware.org/binutils/docs/as/",
    "modula2-iso": "https://www.modula2.org/tutor/index.php",
    "pli-ibm": "https://www.ibm.com/docs/en/epfz/6.1?topic=programming-guide",
    "caml-light": "https://caml.inria.fr/pub/docs/manual-caml-light/",
    "ch-docs": "http://www.softintegration.com/docs/",
    "blitzmax-docs": "https://blitzmax.org/docs/en/",
    "blitzmax-learn": "https://blitzmax.org/docs/en/learn/",
    "csh-freebsd": "https://man.freebsd.org/cgi/man.cgi?query=csh",
    "actionscript-help": "https://helpx.adobe.com/actionscript/3/programming-actionscript-3.html",
    "actionscript-ref": "https://airsdk.dev/docs/actionscript/3.0/language-reference/",
    "labview-env": "https://www.ni.com/docs/en-US/bundle/labview/page/labview-environment.html",
    "simulink-help": "https://www.mathworks.com/help/simulink/",
    "xojo-assign": "https://documentation.xojo.com/api/language/assigns.html",
    "gql-iso": "https://www.gqlstandards.org/",
    "hopscotch-wiki": "https://en.wikipedia.org/wiki/Hopscotch_(programming_language)",
    "hazel-home": "http://hazel.org/",
    "hazel-github": "https://github.com/hazelgrove/hazel",
    "mun-home": "https://mun-lang.org/",
    "mun-book": "https://mun-lang.org/blog/2019/12/01/mun-0.1/",
    "luna-site": "https://www.luna-lang.org/",
    "thinbasic-home": "https://www.thinbasic.com/",
    "thinbasic-help": "https://www.thinbasic.com/public/products/thinBasic/help/html/index.html",
    "ct-search": "https://en.wikipedia.org/wiki/CT_(programming_language)",
    "xbase-wiki": "https://en.wikipedia.org/wiki/XBase",
    "harbour-docs": "https://harbour.github.io/doc/clc53.html",
    "javascript-grammar": "https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Lexical_grammar",
    "javascript-asi": "https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Lexical_grammar#automatic_semicolon_insertion",
    "mdn-js-guide-grammar": "https://developer.mozilla.org/en-US/docs/Web/JavaScript/Guide/Grammar_and_types",
    "commonlisp-hyperspec-chap2": "https://www.lispworks.com/documentation/HyperSpec/Body/02_.htm",
    "lisp-wiki": "https://en.wikipedia.org/wiki/Lisp_(programming_language)",
    "s-wiki": "https://en.wikipedia.org/wiki/S_(programming_language)",
    "ladder-wiki": "https://en.wikipedia.org/wiki/Ladder_logic",
    "javafx-script": "https://en.wikipedia.org/wiki/JavaFX_Script",
    "pli-docs-ibm": "https://www.ibm.com/docs/en/pli-aix/6.1",
    "rpg-redbook": "https://www.ibm.com/docs/en/ssw_ibm_i_75/rzasd/rzasd.pdf",
    "sas-stmt-ref": "https://go.documentation.sas.com/doc/en/pgmsascdc/9.4_3.5/lestmtsref/titlepage.htm",
    "abap-syntax": "https://help.sap.com/doc/abapdocu_750_index_htm/7.50/en-US/abenabap_syntax.htm",
    "st-wiki": "https://en.wikipedia.org/wiki/Structured_text",
    "vhdl-wiki": "https://en.wikipedia.org/wiki/VHDL",
    "assembly-nasm": "https://nasm.us/doc/nasmdoc0.html",
    "clips-ug-html": "https://www.clipsrules.net/documentation/v640/ug.html",
    "common-lisp-pcl": "https://gigamonkeys.com/book/",
    "delphi-lang": "https://docwiki.embarcadero.com/RADStudio/Athens/en/Delphi_Language_Guide_Index",
    "objectpascal-fp": "https://www.freepascal.org/docs-html/ref/refsu4.html",
    "xojo-if": "https://documentation.xojo.com/api/language/if...then...else.html",
    "sas-data-step": "https://documentation.sas.com/doc/en/pgmsascdc/9.4_3.5/basess/n0p0k0q0q0q0q0q.htm",
    "rpg-free": "https://www.ibm.com/docs/en/i/7.4?topic=specifications-free-form-rpg",
    "abap-hello": "https://help.sap.com/doc/abapdocu_752_index_htm/7.52/en-US/abenabap_overview.htm",
    "systemverilog-chips": "https://www.chipverify.com/systemverilog/systemverilog-modules",
    "vhdl-entity": "https://vhdlguide.readthedocs.io/en/latest/vhdl/entities.html",
    "st-example": "https://help.codesys.com/webapp/_cds_f_programming_language_st;product=codesys;version=3.5.16.0",
    "actionscript-syntax2": "https://airsdk.dev/docs/actionscript/3.0/introduction/",
    "classicvb-vars": "https://learn.microsoft.com/en-us/previous-versions/visualstudio/visual-basic-6/aa240859(v=vs.60)",
    "foxpro-commands": "https://learn.microsoft.com/en-us/previous-versions/visualstudio/foxpro/y5a4ezk9(v=vs.80)",
    "openedge-abl": "https://docs.progress.com/bundle/abl-reference/page/abl-reference.html",
    "modula2-hello": "https://www.modula2.org/tutor/hello.php",
    "ch-hello": "https://www.softintegration.com/docs/ch/hello/",
    "blitzmax-lang": "https://blitzmax.org/docs/en/api/language/",
    "csh-wikibook": "https://en.wikibooks.org/wiki/C_Shell_Scripting",
    "caml-manual": "https://caml.inria.fr/pub/docs/manual-caml-light/node3.html",
    "pli-wiki2": "https://en.wikipedia.org/wiki/PL/I",
    "labview-g": "https://www.ni.com/docs/en-US/bundle/labview/page/graphical-programming.html",
    "simulink-what": "https://www.mathworks.com/help/simulink/gs/product-description.html",
    "gql-wiki": "https://en.wikipedia.org/wiki/Graph_Query_Language",
    "mun-syntax": "https://mun-lang.org/docs/syntax",
    "hazel-paper": "https://hazel.org/",
    "luna-github": "https://github.com/luna/luna",
    "upic-wiki": "https://en.wikipedia.org/wiki/UPIC",
    "ct-wiki": "https://en.wikipedia.org/wiki/CT",
    "thinbasic-wiki": "https://en.wikipedia.org/wiki/ThinBasic",
}


class TextExtractor(HTMLParser):
    def __init__(self) -> None:
        super().__init__()
        self.parts: list[str] = []
        self.skip = 0

    def handle_starttag(self, tag, attrs):
        if tag in {"script", "style", "noscript"}:
            self.skip += 1

    def handle_endtag(self, tag):
        if tag in {"script", "style", "noscript"} and self.skip:
            self.skip -= 1
        if tag in {"p", "div", "br", "li", "h1", "h2", "h3", "tr", "pre"}:
            self.parts.append("\n")

    def handle_data(self, data):
        if not self.skip:
            self.parts.append(data)


def html_to_text(raw: bytes, ctype: str) -> str:
    if "pdf" in ctype.lower():
        return f"[pdf bytes={len(raw)}]"
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        text = raw.decode("latin-1", errors="replace")
    if "<html" in text.lower() or "<!doctype" in text.lower() or "<HTML" in text:
        parser = TextExtractor()
        try:
            parser.feed(text)
            text = "".join(parser.parts)
        except Exception:
            text = re.sub(r"<[^>]+>", " ", text)
    text = re.sub(r"[ \t]+", " ", text)
    text = re.sub(r"\n{3,}", "\n\n", text)
    return text.strip()


def fetch(url: str) -> tuple[int, str, bytes]:
    req = urllib.request.Request(url, headers={"User-Agent": UA, "Accept": "*/*"})
    ctx = ssl.create_default_context()
    try:
        with urllib.request.urlopen(req, timeout=TIMEOUT, context=ctx) as resp:
            return resp.status, resp.headers.get("Content-Type", ""), resp.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Content-Type", "") if e.headers else "", e.read() if e.fp else b""
    except Exception as e:
        return 0, "", str(e).encode("utf-8", errors="replace")


def main() -> None:
    log = []
    for key, url in URLS.items():
        status, ctype, raw = fetch(url)
        (OUT / f"{key}.bin").write_bytes(raw)
        text = html_to_text(raw, ctype)
        preview = text[:12000]
        (TEXT / f"{key}.txt").write_text(
            f"URL: {url}\nSTATUS: {status}\nCTYPE: {ctype}\nLEN: {len(raw)}\n\n{preview}",
            encoding="utf-8",
        )
        log.append({"key": key, "url": url, "status": status, "bytes": len(raw), "text_bytes": len(text)})
        print(f"{status:3} {len(raw):7} {key} {url}")
        time.sleep(0.15)
    (OUT / "remaining-fetch-log.json").write_text(json.dumps(log, indent=2), encoding="utf-8")
    ok = sum(1 for x in log if x["status"] == 200 and x["bytes"] > 500)
    print(f"done {ok}/{len(log)} usable 200s")


if __name__ == "__main__":
    main()
