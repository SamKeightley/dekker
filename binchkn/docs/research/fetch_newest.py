"""Fetch newest-100 language docs pages. Stdlib only."""
from __future__ import annotations

import json
import ssl
import time
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "data" / "evidence" / "newest"
OUT.mkdir(parents=True, exist_ok=True)

UA = "BinchknResearchCensus/0.1 (stdlib; educational language census)"
TIMEOUT = 25

URLS = {
    "blood": "https://github.com/anomalyco/blood/tree/dev/docs/guide",
    "blyx": "https://doc.blyx-lang.space/guide/language-reference",
    "plumlang": "https://plum.elixpo.com/docs/",
    "pkl": "https://pkl-lang.org/main/current/language-reference/index.html",
    "gql": "https://www.gqlstandards.org",
    "uiua": "https://www.uiua.org/docs/",
    "nax": "https://naxlang.org/",
    "rhombus": "https://docs.racket-lang.org/rhombus/index.html",
    "borgo": "https://borgo-lang.github.io/",
    "bend": "https://higherorderco.com",
    "mojo": "https://docs.modular.com/mojo/manual/",
    "prql": "https://prql-lang.org/book/",
    "wa": "https://wa-lang.org/man/",
    "moonbit": "https://docs.moonbitlang.com/en/latest/language/index.html",
    "lil": "https://beyondloom.com/decker/lil.html",
    "veryl": "https://doc.veryl-lang.org/book/",
    "cyber": "https://cyberscript.dev/",
    "civet": "https://civet.dev/reference",
    "wing": "https://docs.winglang.io",
    "amber": "https://docs.amber-lang.com/",
    "melody": "https://yoav-lavi.github.io/melody/book/",
    "erg": "http://erg-lang.github.io/",
    "kcl": "https://kcl-lang.io/",
    "rune": "https://github.com/google/rune",
    "cairo": "https://www.cairo-lang.org/docs/",
    "speedie": "https://github.com/gamblevore/speedie/blob/main/Documentation",
    "toit": "https://docs.toit.io/language",
    "jule": "https://jule.dev/pages/manual.html?page=jule-lang",
    "triton": "https://triton-lang.org/main/index.html",
    "slope": "https://slope.colorfield.space",
    "buzz": "https://buzz-lang.dev",
    "rescript": "https://rescript-lang.org/docs/manual/latest/overview",
    "carbon": "https://docs.carbon-lang.dev",
    "logica": "https://logica.dev/",
    "bqn": "https://mlochbaum.github.io/BQN/doc/index.html",
    "wax": "https://waxc.netlify.app/",
    "hyperscript": "https://hyperscript.org/docs/",
    "roc": "https://www.roc-lang.org/tutorial",
    "vale": "https://vale.dev/",
    "dasel": "https://daseldocs.tomwright.me",
    "phel": "https://phel-lang.org/",
    "c3": "https://c3-lang.org/",
    "v": "https://docs.vlang.io/",
    "svelte": "https://svelte.dev/docs/svelte/overview",
    "taichi": "https://docs.taichi-lang.org/",
    "beef": "https://www.beeflang.org/docs/",
    "wenyan": "https://wy-lang.org/",
    "arkscript": "https://arkscript-lang.dev/documentation.html",
    "arturo": "https://arturo-lang.io/documentation/",
    "mun": "https://mun-lang.org/docs/",
    "wasp": "https://wasp-lang.dev/docs",
    "hamler": "https://www.hamler-lang.org/",
    "catala": "https://catala-lang.org/en/simple/syntax",
    "circle": "http://www.circle-lang.org/",
    "nushell": "https://www.nushell.sh/book/",
    "ligo": "https://ligolang.org/docs/intro/introduction",
    "clarity": "https://docs.stacks.co/clarity/overview",
    "starlark": "https://github.com/bazelbuild/starlark/blob/master/spec.md",
    "janet": "https://janet-lang.org/docs/index.html",
    "codeql": "https://codeql.github.com/docs/",
    "skip": "http://skiplang.com/",
    "lfortran": "https://docs.lfortran.org/",
    "austral": "https://austral-lang.org/spec/spec.html",
    "neut": "https://vekatze.github.io/neut/",
    "spatial": "https://spatial-lang.org/",
    "mint": "https://www.mint-lang.com/docs",
    "gravity": "http://gravity-lang.org/",
    "observable": "https://observablehq.com/documentation/",
    "idyll": "https://idyll-lang.org/docs",
    "assemblyscript": "https://www.assemblyscript.org/introduction.html",
    "walt": "https://ballercat.github.io/walt/",
    "hackett": "https://lexi-lambda.github.io/hackett/",
    "ferret": "http://ferret-lang.org",
    "graphit": "http://graphit-lang.org/",
    "nqc": "https://en.wikipedia.org/wiki/Not_Quite_C",
    "qsharp": "https://learn.microsoft.com/en-us/azure/quantum/user-guide/",
    "reason": "https://reasonml.github.io/docs/en/overview",
    "gleam": "https://gleam.run/documentation/",
    "odin": "https://odin-lang.org/docs/overview/",
    "fennel": "https://fennel-lang.org/reference",
    "eve": "http://witheve.com/",
    "vyper": "https://docs.vyperlang.org/en/latest/",
    "emojicode": "http://www.emojicode.org/",
    "ring": "https://ring-lang.github.io/doc1.21/index.html",
    "oil": "https://www.oilshell.org/release/latest/doc/toc.html",
    "yoptascript": "https://yopta.space/",
    "alpaca": "http://alpaca-lang.org",
    "rholang": "https://rchain-community.github.io/docs",
    "hazel": "http://hazel.org/",
    "rhai": "https://rhai.rs/book/",
    "srl": "https://simple-regex.com/",
    "pact": "https://pact-language.readthedocs.io/en/stable/",
    "morloc": "https://morloc-project.github.io/docs",
    "hopscotch": "https://en.wikipedia.org/wiki/Hopscotch_(programming_language)",
    "lean": "https://lean-lang.org/lean4/doc/",
    "ballerina": "https://ballerina.io/learn/",
    "luna": "https://www.luna-lang.org/",
    "zig": "https://ziglang.org/documentation/master/",
    "structured-text-wiki": "https://en.wikipedia.org/wiki/Structured_text",
    "upic-wiki": "https://en.wikipedia.org/wiki/UPIC",
}


def fetch(url: str) -> tuple[int, str]:
    req = urllib.request.Request(url, headers={"User-Agent": UA, "Accept": "text/html,*/*"})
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


if __name__ == "__main__":
    main()
