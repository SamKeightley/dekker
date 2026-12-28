"""Fetch additional official docs for remaining census gaps. Stdlib only."""
from __future__ import annotations

import json
import ssl
import time
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "data" / "evidence" / "fill"
TEXT = HERE / "data" / "evidence" / "text" / "fill"
OUT.mkdir(parents=True, exist_ok=True)
TEXT.mkdir(parents=True, exist_ok=True)

UA = "BinchknResearchCensus/0.1 (stdlib; educational language census)"
TIMEOUT = 25

URLS = {
    # TIOBE remaining
    "actionscript-lang": "https://help.adobe.com/en_US/ActionScript/3.0_ProgrammingAS3/WS5b3ccc516d4fbf351e63e3d118a9b90204-7ff0.html",
    "actionscript-syntax": "https://en.wikipedia.org/wiki/ActionScript",
    "apex-what": "https://developer.salesforce.com/docs/atlas.en-us.apexcode.meta/apexcode/apex_intro_what_is_apex.htm",
    "apex-classes": "https://developer.salesforce.com/docs/atlas.en-us.apexcode.meta/apexcode/apex_classes_defining.htm",
    "applescript-lexical": "https://developer.apple.com/library/archive/documentation/AppleScript/Conceptual/AppleScriptLangGuide/conceptual/ASLR_lexical_conventions.html",
    "applescript-fund": "https://developer.apple.com/library/archive/documentation/AppleScript/Conceptual/AppleScriptLangGuide/reference/ASLR_fundamentals.html",
    "batch-syntax": "https://en.wikibooks.org/wiki/Windows_Batch_Scripting",
    "bbc-manual": "https://www.bbcbasic.co.uk/bbcwin/manual/bbcwing.html",
    "blitzmax-learn": "https://blitzmax.org/docs/en/learn/",
    "csh-wikibook": "https://en.wikibooks.org/wiki/C_Shell_Scripting",
    "cppcli-syntax": "https://learn.microsoft.com/en-us/cpp/extensions/cpp-cli-overview",
    "classicvb-lang": "https://learn.microsoft.com/en-us/previous-versions/visualstudio/visual-basic-6/visual-basic-6.0-language-reference",
    "clips-ug": "https://www.clipsrules.net/documentation/v640/bpg.pdf",
    "clips-wiki": "https://en.wikipedia.org/wiki/CLIPS",
    "foxpro-lang": "https://learn.microsoft.com/en-us/previous-versions/visualstudio/foxpro/y5a4ezk9(v=vs.80)",
    "foxpro-help": "https://learn.microsoft.com/en-us/previous-versions/visualstudio/foxpro/k2e7fb8k(v=vs.80)",
    "freebasic-hello": "https://www.freebasic.net/wiki/TutIntro",
    "freebasic-comments": "https://www.freebasic.net/wiki/KeyPgRem",
    "gml-hello": "https://manual.gamemaker.io/monthly/en/GameMaker_Language/GML_Overview/Language_Features.htm",
    "gml-scripts": "https://manual.gamemaker.io/monthly/en/GameMaker_Language/GML_Overview/Script_Functions.htm",
    "hack-types": "https://docs.hhvm.com/hack/types/introduction",
    "hack-overview": "https://docs.hhvm.com/hack/overview/introduction",
    "inform-docs": "https://ganelson.github.io/inform-website/book/WI_1_1.html",
    "io-guide": "https://iolanguage.org/guide/guide.html",
    "io-home": "https://iolanguage.org/",
    "jscript-intro": "https://learn.microsoft.com/en-us/previous-versions/windows/internet-explorer/ie-developer/scripting-articles/yek4tbz0(v=vs.84)",
    "jscriptnet": "https://learn.microsoft.com/en-us/previous-versions/dotnet/netframework-4.0/72bd8152(v=vs.100)",
    "logo-primer": "https://el.media.mit.edu/logo-foundation/what_is_logo/logo_primer.html",
    "modula2-tutorial": "https://www.modula2.org/tutor/index.php",
    "mql5-syntax": "https://www.mql5.com/en/docs/basis/syntax",
    "mql5-types": "https://www.mql5.com/en/docs/basis/types",
    "delphi-fund": "https://docwiki.embarcadero.com/RADStudio/Alexandria/en/Fundamental_Syntactic_Elements_(Delphi)",
    "freepascal-syntax": "https://www.freepascal.org/docs-html/ref/ref.html",
    "openedge-intro": "https://docs.progress.com/bundle/openedge-abl-essentials/page/Introduction-to-ABL.html",
    "pli-wiki": "https://en.wikipedia.org/wiki/PL/I",
    "plsql-fund": "https://docs.oracle.com/en/database/oracle/oracle-database/23/lnpls/plsql-language-fundamentals.html",
    "plsql-blocks": "https://docs.oracle.com/en/database/oracle/oracle-database/23/lnpls/plsql-blocks.html",
    "q-intro": "https://code.kx.com/q/learn/tour/",
    "q-syntax": "https://code.kx.com/q/basics/syntax/",
    "rpg-ile": "https://www.ibm.com/docs/en/i/7.5?topic=languages-ile-rpg",
    "sas-stmt": "https://documentation.sas.com/doc/en/pgmsascdc/9.4_3.5/lrcon/n0v0z0y0xq0n0n1n0y0z0y0xq.htm",
    "sas-comments": "https://documentation.sas.com/doc/en/pgmsascdc/9.4_3.5/lrcon/p0wphcpsfgx6v3n1s0z0y0xq0n0n.htm",
    "st-wiki": "https://en.wikipedia.org/wiki/Structured_text",
    "tcl-tutorial": "https://www.tcl-lang.org/man/tcl/tutorial/tcltutorial.html",
    "tcl-syntax": "https://www.tcl-lang.org/man/tcl/TclCmd/Tcl.htm",
    "thinbasic-docs": "https://www.thinbasic.com/public/products/thinBasic/help/html/index.html",
    "tsql-elements": "https://learn.microsoft.com/en-us/sql/t-sql/language-elements/language-elements-transact-sql",
    "tsql-comments": "https://learn.microsoft.com/en-us/sql/t-sql/language-elements/slash-star-comment-transact-sql",
    "vbscript-lang": "https://learn.microsoft.com/en-us/previous-versions/t0aew7h6(v=vs.85)",
    "vbscript-comments": "https://learn.microsoft.com/en-us/previous-versions/windows/internet-explorer/ie-developer/scripting-articles/f3hfc9y0(v=vs.84)",
    "xpp-syntax": "https://learn.microsoft.com/en-us/dynamics365/fin-ops-core/dev-itpro/dev-ref/xpp-syntax",
    "xpp-vars": "https://learn.microsoft.com/en-us/dynamics365/fin-ops-core/dev-itpro/dev-ref/xpp-variables-data-types",
    "xbase-wiki": "https://en.wikipedia.org/wiki/XBase",
    "xojo-lang2": "https://documentation.xojo.com/topics/code_management/the_xojo_language.html",
    "zsh-guide": "https://zsh.sourceforge.io/Guide/zshguide.html",
    "zsh-intro": "https://zsh.sourceforge.io/Doc/Release/zsh_toc.html",
    "sas-wiki": "https://en.wikipedia.org/wiki/SAS_(software)",
    "rpg-wiki": "https://en.wikipedia.org/wiki/IBM_RPG",
    "classicvb-wiki": "https://en.wikipedia.org/wiki/Visual_Basic_(classic)",
    "foxpro-wiki": "https://en.wikipedia.org/wiki/FoxPro",
    "gml-wiki": "https://en.wikipedia.org/wiki/GameMaker",
    "hack-wiki": "https://en.wikipedia.org/wiki/Hack_(programming_language)",
    "inform-wiki": "https://en.wikipedia.org/wiki/Inform",
    "io-wiki": "https://en.wikipedia.org/wiki/Io_(programming_language)",
    "jscript-wiki": "https://en.wikipedia.org/wiki/JScript",
    "jscriptnet-wiki": "https://en.wikipedia.org/wiki/JScript_.NET",
    "logo-wiki": "https://en.wikipedia.org/wiki/Logo_(programming_language)",
    "modula2-wiki": "https://en.wikipedia.org/wiki/Modula-2",
    "mql5-wiki": "https://en.wikipedia.org/wiki/MQL5",
    "openedge-wiki": "https://en.wikipedia.org/wiki/OpenEdge_Advanced_Business_Language",
    "plsql-wiki": "https://en.wikipedia.org/wiki/PL/SQL",
    "q-wiki": "https://en.wikipedia.org/wiki/Q_(programming_language_from_Kx_Systems)",
    "s-wiki": "https://en.wikipedia.org/wiki/S_(programming_language)",
    "tcl-wiki": "https://en.wikipedia.org/wiki/Tcl",
    "thinbasic-wiki": "https://en.wikipedia.org/wiki/ThinBasic",
    "tsql-wiki": "https://en.wikipedia.org/wiki/Transact-SQL",
    "vbscript-wiki": "https://en.wikipedia.org/wiki/VBScript",
    "xpp-wiki": "https://en.wikipedia.org/wiki/X++",
    "xojo-wiki": "https://en.wikipedia.org/wiki/Xojo_(programming_language)",
    "zsh-wiki": "https://en.wikipedia.org/wiki/Z_shell",
    "ch-wiki": "https://en.wikipedia.org/wiki/Ch_(computer_programming)",
    "ct-wiki": "https://en.wikipedia.org/wiki/C_to_Verilog",
    "pwct-wiki": "https://en.wikipedia.org/wiki/Programming_Without_Coding_Technology",
    "bbc-wiki": "https://en.wikipedia.org/wiki/BBC_BASIC",
    "blitz-wiki": "https://en.wikipedia.org/wiki/BlitzMax",
    "freebasic-wiki": "https://en.wikipedia.org/wiki/FreeBASIC",
    "javafx-wiki": "https://en.wikipedia.org/wiki/JavaFX_Script",
    "caml-wiki": "https://en.wikipedia.org/wiki/Caml",
    "cppcli-wiki": "https://en.wikipedia.org/wiki/C%2B%2B/CLI",
    "apex-wiki": "https://en.wikipedia.org/wiki/Salesforce",
    # Newest remaining official
    "alpaca-readme": "https://raw.githubusercontent.com/alpaca-lang/alpaca/master/README.md",
    "arkscript-docs": "https://github.com/ArkScript-lang/Ark",
    "arturo-lang": "https://arturo-lang.io/documentation/language/",
    "arturo-nutshell": "https://arturo-lang.io/documentation/nutshell/",
    "beef-basics": "https://www.beeflang.org/docs/language-guide/basics/",
    "beef-memory": "https://www.beeflang.org/docs/language-guide/memory-management/",
    "bqn-syntax": "https://mlochbaum.github.io/BQN/doc/syntax.html",
    "bqn-types": "https://mlochbaum.github.io/BQN/doc/types.html",
    "buzz-guide": "https://buzz-lang.dev/guide/introduction/",
    "catala-syntax": "https://catala-lang.org/en/simple/syntax",
    "circle-home": "http://www.circle-lang.org/",
    "clarity-overview": "https://docs.stacks.co/clarity/overview",
    "codeql-ql": "https://codeql.github.com/docs/ql-language-reference/",
    "cyber-docs": "https://cyberscript.dev/docs/",
    "dasel-docs": "https://daseldocs.tomwright.me/",
    "emoji-docs": "https://www.emojicode.org/docs/guides/getting-started.html",
    "erg-docs": "https://erg-lang.github.io/",
    "eve-readme": "https://raw.githubusercontent.com/witheve/Eve/master/README.md",
    "ferret-readme": "https://raw.githubusercontent.com/nakkaya/ferret/master/README.md",
    "graphit-home": "http://graphit-lang.org/",
    "gravity-readme": "https://raw.githubusercontent.com/marcobambini/gravity/master/README.md",
    "hamler-home": "https://www.hamler-lang.org/",
    "hazel-readme": "https://raw.githubusercontent.com/hazelgrove/hazel/dev/README.md",
    "hyperscript-docs": "https://hyperscript.org/docs/",
    "idyll-docs": "https://idyll-lang.org/docs",
    "jule-manual": "https://jule.dev/pages/manual.html?page=jule-lang",
    "lfortran-docs": "https://docs.lfortran.org/",
    "ligo-intro": "https://ligolang.org/docs/intro/introduction",
    "lil-docs": "https://beyondloom.com/decker/lil.html",
    "logica-docs": "https://logica.dev/",
    "luna-home": "https://www.luna-lang.org/",
    "melody-book": "https://yoav-lavi.github.io/melody/book/",
    "mint-docs": "https://www.mint-lang.com/guide",
    "morloc-home": "https://morloc.io",
    "mun-docs": "https://mun-lang.org/docs/",
    "neut-docs": "https://vekatze.github.io/neut/",
    "nqc-wiki": "https://en.wikipedia.org/wiki/Not_Quite_C",
    "oil-docs": "https://www.oilshell.org/release/latest/doc/osh-quick-ref.html",
    "phel-docs": "https://phel-lang.org/documentation/language/",
    "prql-book": "https://prql-lang.org/book/",
    "rholang-docs": "https://rchain-community.github.io/rchain-docs/",
    "ring-docs": "https://ring-lang.github.io/doc1.21/index.html",
    "rune-readme": "https://raw.githubusercontent.com/google/rune/master/README.md",
    "skip-home": "http://skiplang.com/",
    "slope-docs": "https://slope.colorfield.space",
    "spatial-home": "https://spatial-lang.org/",
    "speedie-docs": "https://github.com/gamblevore/speedie",
    "srl-readme": "https://raw.githubusercontent.com/SimpleRegex/SRL-PHP/master/README.md",
    "svelte-overview": "https://svelte.dev/docs/svelte/overview",
    "taichi-docs": "https://docs.taichi-lang.org/",
    "triton-tutorials": "https://triton-lang.org/main/getting-started/tutorials/index.html",
    "uiua-docs": "https://www.uiua.org/docs",
    "uiua-tutorial": "https://www.uiua.org/tutorial/introduction",
    "vale-guide": "https://vale.dev/guide",
    "veryl-book": "https://doc.veryl-lang.org/book/",
    "walt-readme": "https://raw.githubusercontent.com/ballercat/walt/master/README.md",
    "wasp-docs": "https://wasp-lang.dev/docs",
    "wax-home": "https://waxc.netlify.app/",
    "wenyan-wiki": "https://wy-lang.org/",
    "yopta-readme": "https://raw.githubusercontent.com/samgozman/YoptaScript/master/README.md",
    "hopscotch-wiki": "https://en.wikipedia.org/wiki/Hopscotch_(programming_language)",
    "upic-wiki": "https://en.wikipedia.org/wiki/UPIC",
    "observable-js": "https://observablehq.com/documentation/",
    "ring-wiki": "https://en.wikipedia.org/wiki/Ring_(programming_language)",
    "rescript-manual": "https://rescript-lang.org/docs/manual/latest/overview",
    "moonbit-tour": "https://docs.moonbitlang.com/en/latest/language/fundamentals.html",
    "cairo-book": "https://www.cairo-lang.org/docs/hello_cairo/index.html",
    "qsharp-docs": "https://learn.microsoft.com/en-us/azure/quantum/user-guide/",
    "toit-lang": "https://docs.toit.io/language/syntax",
    "nax-docs": "https://naxlang.org/docs",
    "wa-man": "https://wa-lang.org/man/",
    "prql-home": "https://prql-lang.org/",
    "lil-home": "http://beyondloom.com/tools/trylil.html",
    "cyber-home": "https://cyberscript.dev/",
    "melody-home": "https://yoav-lavi.github.io/melody/",
    "erg-github": "https://github.com/erg-lang/erg",
    "rune-github": "https://github.com/google/rune",
    "jule-home": "https://jule.dev",
    "slope-github": "https://git.rawtext.club/slope-lang/slope",
    "buzz-github": "https://raw.githubusercontent.com/buzz-language/buzz/master/README.md",
    "logica-github": "https://github.com/evgskv/logica",
    "bqn-quick": "https://mlochbaum.github.io/BQN/doc/quick.html",
    "wax-github": "https://raw.githubusercontent.com/LingDong-/wax/master/README.md",
    "hyper-home": "https://hyperscript.org/",
    "vale-github": "https://raw.githubusercontent.com/ValeLang/Vale/master/README.md",
    "dasel-github": "https://raw.githubusercontent.com/TomWright/dasel/master/README.md",
    "phel-github": "https://raw.githubusercontent.com/phel-lang/phel-lang/main/README.md",
    "beef-github": "https://raw.githubusercontent.com/beefytech/Beef/master/README.md",
    "wenyan-github": "https://raw.githubusercontent.com/wenyan-lang/wenyan/master/README.md",
    "ark-github": "https://raw.githubusercontent.com/ArkScript-lang/Ark/dev/README.md",
    "arturo-github": "https://raw.githubusercontent.com/arturo-lang/arturo/master/README.md",
    "mun-github": "https://raw.githubusercontent.com/mun-lang/mun/master/README.md",
    "wasp-github": "https://raw.githubusercontent.com/wasp-lang/wasp/main/README.md",
    "hamler-github": "https://raw.githubusercontent.com/hamler-lang/hamler/master/README.md",
    "circle-github": "https://raw.githubusercontent.com/seanbaxter/circle/master/README.md",
    "clarity-github": "https://raw.githubusercontent.com/clarity-lang/overview/master/README.md",
    "skip-github": "https://raw.githubusercontent.com/skiplang/skip/master/README.md",
    "lfortran-github": "https://raw.githubusercontent.com/lfortran/lfortran/main/README.md",
    "neut-github": "https://raw.githubusercontent.com/u2zv1wx/neut/master/README.md",
    "spatial-github": "https://raw.githubusercontent.com/stanford-ppl/spatial/master/README.md",
    "gravity-github": "https://raw.githubusercontent.com/marcobambini/gravity/master/README.md",
    "idyll-github": "https://raw.githubusercontent.com/idyll-lang/idyll/master/README.md",
    "walt-github": "https://raw.githubusercontent.com/ballercat/walt/master/README.md",
    "hackett-github": "https://raw.githubusercontent.com/lexi-lambda/hackett/master/README.md",
    "ferret-github": "https://raw.githubusercontent.com/nakkaya/ferret/master/README.md",
    "graphit-github": "https://raw.githubusercontent.com/GraphIt-DSL/graphit/master/README.md",
    "emoji-github": "https://raw.githubusercontent.com/emojicode/emojicode/master/README.md",
    "oil-github": "https://raw.githubusercontent.com/oilshell/oil/master/README.md",
    "eve-github": "https://raw.githubusercontent.com/witheve/Eve/master/README.md",
    "rholang-github": "https://raw.githubusercontent.com/rchain/rchain/dev/README.md",
    "hazel-github": "https://raw.githubusercontent.com/hazelgrove/hazel/dev/README.md",
    "morloc-github": "https://raw.githubusercontent.com/morloc-project/morloc/master/README.md",
    "luna-github": "https://raw.githubusercontent.com/luna/luna/master/README.md",
    "mint-github": "https://raw.githubusercontent.com/mint-lang/mint/master/README.md",
    "alpaca-github": "https://github.com/alpaca-lang/alpaca",
    "lil-github": "https://raw.githubusercontent.com/JohnEarnest/Decker/main/doc/lil.md",
    "veryl-github": "https://raw.githubusercontent.com/veryl-lang/veryl/master/README.md",
    "cyber-github": "https://raw.githubusercontent.com/fubark/cyber/master/README.md",
    "melody-github": "https://raw.githubusercontent.com/yoav-lavi/melody/main/README.md",
    "erg-readme": "https://raw.githubusercontent.com/erg-lang/erg/main/README.md",
    "jule-github": "https://raw.githubusercontent.com/julelang/jule/master/README.md",
    "triton-github": "https://raw.githubusercontent.com/openai/triton/main/README.md",
    "taichi-github": "https://raw.githubusercontent.com/taichi-dev/taichi/master/README.md",
    "svelte-github": "https://raw.githubusercontent.com/sveltejs/svelte/main/README.md",
    "codeql-github": "https://raw.githubusercontent.com/github/codeql/main/README.md",
    "ligo-github": "https://gitlab.com/ligolang/ligo/-/raw/dev/README.md",
    "catala-github": "https://raw.githubusercontent.com/CatalaLang/catala/master/README.md",
    "prql-github": "https://raw.githubusercontent.com/prql/prql/main/README.md",
    "uiua-github": "https://raw.githubusercontent.com/uiua-lang/uiua/main/README.md",
    "speedie-github": "https://raw.githubusercontent.com/gamblevore/speedie/main/README.md",
    "observable-github": "https://raw.githubusercontent.com/observablehq/runtime/main/README.md",
}


def strip_html(raw: bytes, content_type: str) -> str:
    text = raw.decode("utf-8", errors="replace")
    if "html" in content_type.lower() or text.lstrip().startswith("<"):
        text = re_sub_scripts(text)
    return text


def re_sub_scripts(text: str) -> str:
    import re

    text = re.sub(r"(?is)<script[^>]*>.*?</script>", " ", text)
    text = re.sub(r"(?is)<style[^>]*>.*?</style>", " ", text)
    text = re.sub(r"(?is)<[^>]+>", " ", text)
    text = re.sub(r"&nbsp;", " ", text)
    text = re.sub(r"&amp;", "&", text)
    text = re.sub(r"&lt;", "<", text)
    text = re.sub(r"&gt;", ">", text)
    text = re.sub(r"&#\d+;", " ", text)
    text = re.sub(r"\s+", " ", text)
    return text.strip()


def fetch(url: str) -> tuple[int, str, bytes]:
    req = urllib.request.Request(url, headers={"User-Agent": UA, "Accept": "*/*"})
    ctx = ssl.create_default_context()
    try:
        with urllib.request.urlopen(req, timeout=TIMEOUT, context=ctx) as resp:
            return resp.status, resp.headers.get("Content-Type", ""), resp.read()
    except urllib.error.HTTPError as e:
        body = e.read() if e.fp else b""
        return e.code, e.headers.get("Content-Type", "") if e.headers else "", body
    except Exception as e:
        return 0, "", str(e).encode("utf-8", errors="replace")


def main() -> None:
    log = []
    for i, (key, url) in enumerate(URLS.items(), 1):
        status, ctype, raw = fetch(url)
        (OUT / f"{key}.bin").write_bytes(raw[: 2_000_000])
        text = strip_html(raw, ctype) if raw else ""
        header = f"URL: {url}\nSTATUS: {status}\nCONTENT-TYPE: {ctype}\n"
        (TEXT / f"{key}.txt").write_text(header + "\n" + text[:200000], encoding="utf-8")
        log.append({"key": key, "url": url, "status": status, "bytes": len(raw), "text_bytes": len(text)})
        print(f"{i:03d}/{len(URLS)} {status:3d} {len(raw):7d} {key}")
        time.sleep(0.15)
    (OUT / "fetch-log.json").write_text(json.dumps(log, indent=2), encoding="utf-8")
    ok = sum(1 for r in log if r["status"] == 200)
    print("done", ok, "/", len(log), "status 200")


if __name__ == "__main__":
    main()
