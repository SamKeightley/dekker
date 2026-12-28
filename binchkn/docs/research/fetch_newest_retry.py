"""Retry failed newest-language fetches. Stdlib only."""
from __future__ import annotations

import json
import ssl
import time
import urllib.error
import urllib.request
from pathlib import Path

OUT = Path(__file__).resolve().parent / "data" / "evidence" / "newest"
UA = "BinchknResearchCensus/0.1 (stdlib; educational language census)"
TIMEOUT = 30

URLS = {
    "uiua2": "https://www.uiua.org/tutorial/introduction",
    "uiua-site": "https://www.uiua.org/",
    "wa2": "https://wa-lang.org/",
    "wing2": "https://www.winglang.io/",
    "rescript2": "https://rescript-lang.org/docs/manual/latest/introduction",
    "arkscript2": "https://github.com/ArkScript-lang/Ark/blob/dev/documentation/content/_index.md",
    "mun2": "https://mun-lang.org/",
    "catala2": "https://catala-lang.org/",
    "lfortran2": "https://lfortran.org/",
    "observable2": "https://observablehq.com/@observablehq/observables-not-javascript",
    "walt2": "https://github.com/ballercat/walt",
    "oil2": "https://www.oilshell.org/",
    "rholang2": "https://rholang.github.io/",
    "srl2": "https://github.com/SimpleRegex/SRL-PHP",
    "pact2": "https://github.com/kadena-io/pact",
    "luna2": "https://github.com/luna/luna",
    "nax-docs": "https://naxlang.org/getting-started.html",
    "bend-docs": "https://github.com/HigherOrderCO/Bend",
    "rune-docs": "https://github.com/google/rune/blob/master/README.md",
    "circle2": "https://github.com/seanbaxter/circle",
    "mint2": "https://www.mint-lang.com/",
    "gravity2": "https://github.com/marcobambini/gravity",
    "skip2": "https://github.com/skiplang/skip",
    "spatial2": "https://github.com/stanford-ppl/spatial",
    "graphit2": "https://github.com/GraphIt-DSL/graphit",
    "hamler2": "https://github.com/hamler-lang/hamler",
    "eve2": "https://github.com/witheve/Eve",
    "emojicode2": "https://github.com/emojicode/emojicode",
    "yopta2": "https://github.com/samgozman/YoptaScript",
    "hazel2": "https://github.com/hazelgrove/hazel",
    "erg2": "https://github.com/erg-lang/erg",
    "jule2": "https://github.com/julelang/jule",
    "melody2": "https://github.com/yoav-lavi/melody",
    "wenyan2": "https://github.com/wenyan-lang/wenyan",
    "gleam-tour": "https://tour.gleam.run/",
    "moonbit-tour": "https://docs.moonbitlang.com/en/latest/tutorial/index.html",
    "carbon-tour": "https://docs.carbon-lang.dev/docs/project/roadmap.html",
    "ballerina-learn": "https://ballerina.io/learn/by-example/",
    "lean-manual": "https://lean-lang.org/theorem_proving_in_lean4/",
    "qsharp-docs": "https://learn.microsoft.com/en-us/azure/quantum/qsharp-overview",
    "vyper-docs": "https://docs.vyperlang.org/en/stable/",
    "fennel-tutorial": "https://fennel-lang.org/tutorial",
    "janet-docs": "https://janet-lang.org/docs/syntax.html",
    "nushell-lang": "https://www.nushell.sh/book/thinking_in_nu.html",
    "starlark-spec": "https://github.com/bazelbuild/starlark/blob/master/spec.md",
    "assemblyscript-book": "https://www.assemblyscript.org/basics.html",
    "rhai-book": "https://rhai.rs/book/language/index.html",
    "toit-lang": "https://docs.toit.io/language/language",
    "c3-docs": "https://c3-lang.org/getting-started/preface/",
    "beef-guide": "https://www.beeflang.org/docs/getting-started/",
    "prql-book": "https://prql-lang.org/book/",
    "kcl-tour": "https://www.kcl-lang.io/docs/user_docs/getting-started/intro",
    "cairo-book": "https://www.cairo-lang.org/docs/hello_cairo/index.html",
    "wing-docs": "https://www.winglang.io/docs/",
    "amber-book": "https://docs.amber-lang.com/getting_started/install",
    "civet-ref": "https://civet.dev/",
    "phel-docs": "https://phel-lang.org/documentation/getting-started/",
    "dasel-docs": "https://daseldocs.tomwright.me/getting-started",
    "codeql-docs": "https://codeql.github.com/docs/codeql-language-guides/",
    "ligo-docs": "https://docs.ligo.org/ligo/ligo/intro/what-and-why",
    "clarity-book": "https://book.clarity-lang.org/",
    "idyll-docs": "https://idyll-lang.org/docs/markup",
    "reason-syntax": "https://reasonml.github.io/docs/en/syntax-cheatsheet",
    "roc-tutorial": "https://www.roc-lang.org/tutorial",
    "vale-guide": "https://vale.dev/guide",
    "carbon-docs": "https://github.com/carbon-language/carbon-lang/blob/trunk/docs/README.md",
    "uiua-docs2": "https://www.uiua.org/docs",
    "rescript-overview": "https://rescript-lang.org/docs/manual/latest/overview",
    "moonbit-lang": "https://docs.moonbitlang.com/",
    "pkl-ref": "https://pkl-lang.org/main/current/language-reference/index.html",
    "rhombus-guide": "https://docs.racket-lang.org/rhombus/index.html",
    "borgo-readme": "https://github.com/borgo-lang/borgo",
    "triton-tutorials": "https://triton-lang.org/main/getting-started/tutorials/index.html",
    "slope-docs": "https://slope.colorfield.space/slope/slope.html",
    "buzz-docs": "https://buzz-lang.dev/0.0.1/getting-started/introduction/",
    "logica-docs": "https://logica.dev/tutorial/",
    "bqn-docs": "https://mlochbaum.github.io/BQN/doc/index.html",
    "wax-docs": "https://waxc.netlify.app/",
    "hyperscript-docs": "https://hyperscript.org/docs/",
    "arturo-docs": "https://arturo-lang.io/documentation/",
    "wasp-docs": "https://wasp-lang.dev/docs",
    "veryl-book": "https://doc.veryl-lang.org/book/02_language_reference/01_module.html",
    "lil-docs": "https://beyondloom.com/decker/lil.html",
    "cyber-docs": "https://cyberscript.dev/docs",
    "speedie-docs": "https://github.com/gamblevore/speedie",
    "alpaca-docs": "https://github.com/alpaca-lang/alpaca",
    "ferret-docs": "http://ferret-lang.org",
    "hackett-docs": "https://lexi-lambda.github.io/hackett/",
    "neut-docs": "https://vekatze.github.io/neut/",
    "taichi-docs": "https://docs.taichi-lang.org/docs/",
    "svelte-docs": "https://svelte.dev/docs",
    "taichi-home": "https://www.taichi-lang.org/",
    "morloc-docs": "https://morloc.io",
    "ring-docs": "http://ring-lang.sourceforge.net/doc1.21/getting_started_first_style.html",
    "ballerina-spec": "https://ballerina.io/spec/lang/master/",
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
