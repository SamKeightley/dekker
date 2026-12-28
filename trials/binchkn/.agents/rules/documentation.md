---
description: Technical documentation standards combining Diataxis lanes, epistemic invariance, anti-AI-slop craft, quantitative diagram grammar, citation grounding, stable anchors, AI reference headers, and same-PR parity.
---

# Documentation, Visual Craft & Parity Standards

- **Same-PR Code-to-Docs Parity (mandatory):** Any change to public APIs, CLI flags, config keys, env vars, schemas, or user-visible behavior is incomplete until matching docs and visuals are updated in the **same PR**. Delete obsolete docs immediately when features are removed so outdated notes never mislead humans or agents.
- **Diátaxis lane separation:** Never mix learning, doing, lookup, and theory on one page. Keep **Tutorials** (guided learning to one guaranteed outcome), **How-To Guides** (task recipes), **Reference** (accurate lookup dictionary), and **Explanation** (architecture/trade-offs) distinct.
- **Voice, constrained stylometric projection & epistemic invariance:** Write peer-to-peer, direct, second-person (*"you"*), active voice, present tense, and imperative steps (*"Run `X`"*); read aloud before committing. Rewrite AI-slop phrasing only when multiple weak markers co-occur, while enforcing **hard epistemic invariance**—never alter cause vs. correlation, plan vs. promise, attempt vs. result, numbers, rankings, ties, or direct quotes.
- **Typography, stable anchors & cognitive ergonomics:** Design for F-pattern scanning: front-load key terms on the left, cap paragraphs at **2–4 lines**, keep unbroken heading hierarchy (`H1 → H2 → H3`) with explicit `{#stable-anchor}` IDs on H2/H3 so links survive renames, use aligned tables, monospace strictly for code/identifiers/flags, sparse non-stacked alerts (`NOTE`/`TIP`/`WARNING`), and Inverted Pyramid ordering (working command or answer first).
- **Concession-first credibility & negative-scope symmetry:** Pair *"What X includes"* with *"What X does NOT guarantee"*, partial-failure states, and OS/platform support matrices. State **Prerequisites**, **Expected Output** (*"Verify: running `Y` prints `Z`"*), verbatim error strings in troubleshooting tables, and **Terminology Tables** (`Use | Meaning | Avoid`) for overloaded terms.
- **AI-facing reference headers, citation grounding & executable truth:** Begin `llms.txt` and single-file AI references with an **Anti-Prompt Boundary** (reference data only, not agent instructions) and **Release Scope** (version, date, or commit). Prefer auto-generated reference docs (OpenAPI, Rustdoc, TypeDoc, `--help`) and compiled/tested examples over hand-copied snippets. Verify cited RFCs, CVEs, DOIs, arXiv IDs, and package versions against lockfiles, local repo evidence, or live sources—otherwise mark them `UNVERIFIED`.
- **Quantitative diagram grammar & publication visuals (Dual Coding + Tufte):** Match diagram type to intent (flow, sequence, state, XY/bar/line), maximize data-ink ratio (no 3D, chartjunk, or truncated axes), label series directly with units, captions, and descriptive `alt` text, and prefer text-backed sources (Mermaid, SVG, chart scripts). Enforce deletion-first complexity ceilings (`<= 9` nodes, `<= 12` edges, `<= 2` focal accents; group `10..24` nodes into `2..4` zones; split `> 24` into overview + detail with a **Fidelity Ledger**), `4px` grid & orthogonal routing (`>= 12px` parallel trunk gap, background-masked labels, zero transit behind non-endpoint boxes), composited `>= 4.5:1` text / `>= 3:1` mark contrast (Okabe-Ito/Viridis; no pure `#000000`), and **"No Evidence, No Arrow"** (codebase arrows cite `file:line` without attributing controller orchestration to direct peer calls).

## Anti-AI-Slop Writing Table (Apply the Read-Aloud Test)

| Pattern to Cut | Replace With |
|---|---|
| Em dashes joining independent clauses | Period, colon, or parentheses |
| Fake profundity (`"at its core"`) & staged run-ups (`"here's the thing"`) | State the concrete technical claim immediately |
| Copula avoidance (`"serves as"`, `"stands as"`, `"boasts"`) | Plain `"is"` or `"has"` |
| Trailing `-ing` participial padding (`"...underscoring strong..."`) | Cut the tail or write an explicit causal sentence |
| Filler intensifiers (`"seamless"`, `"robust"`, `"powerful"`, `"simply"`, `"actually"`) | Concrete behavior (what really happens) |
| `"Not X, but Y"` contrast padding & filler rule-of-three lists | State `Y` directly; list only items that materially matter |
| Dramatic staccato closers, chatbot residue, bold bullet lead-ins, or `"Overview"`/recap filler | Specific topic headings, plain bullets or tables, and stop when content ends |
