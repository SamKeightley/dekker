# 09 — Language Census Reconciliation (Evidenced Core vs. 200-Language Survey) & Omni-200 Limits

← [08 — C-Family Syntax Cost & Single-Parser Decision](./08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md) · `Index` (`./INDEX.md`) · Next: `10 — Dekker Lab Status, Binchkn & Missing Horizons →` (`./10-DEKKER-BINCHKN-OMNI-AND-THE-MISSING-HORIZON.md`)

---

## 1. Reconciling Two Different Studies: Repository Evidenced Census vs. Exploratory 200-Language Survey

Review of `v2.8` identified a major methodological gap: Chapter `09` published complete `/100` counts across 200 languages with zero `unknown` cells and counted `51 / 200` languages under *"OCap / No Ambient I/O Authority"*, whereas the **Repository Evidenced Census** keeps unverified cells `unknown` and records **only `4` capability-like effect languages**.

Both datasets are now reconciled transparently:
1. **Authoritative Ground Truth — The Repository Evidenced Census:** Audits primary language specifications directly, leaves unverified cells `unknown`, and identifies the genuine **empty cell** in the programming landscape: **freestanding bare-metal execution + ergonomic value error unions (`T ! E`) + capability-safe non-ambient I/O (`using [...]`) + a package-ready module boundary**. In the strict general-purpose sense, capability-safe / effect-capability authority appears in only **4–6 languages** across the entire 200-language pool (`E`, `Pony`, `Wyvern`, `Effekt`, `Austral`, `Unison`).
2. **Exploratory Macro-Trend Survey (`docs/data/exploratory_200_census_weights.csv`):** The 200-language table (100 Pre-2012 Established vs. 100 Post-2012 Modern) is retained strictly as an **exploratory macro-trend survey**, now published with its full 200-row CSV in `docs/data/exploratory_200_census_weights.csv` under three methodological corrections:
   - **`unknown_unverified` Preserved:** `75` core/modern languages with audited primary docs are coded `evidenced_spec` or `survey_coded`; the remaining `125` long-tail historical/niche languages carry `unknown_unverified` cells rather than forced binary guesses.
   - **Capability Security Split from Domain-Sandboxed DSLs:** `v2.8`'s `51 / 200` row conflated *general-purpose OCap/capability-effect languages* (`6` languages) with *domain-restricted shaders, pure config languages, and ledger VMs* (`GLSL`, `WGSL`, `Jsonnet`, `CUE`, `Dhall`, `Rego`, `Move`, `Cairo`—which lack OS `open()`/`socket()` only because they cannot compile general OS programs). Those two categories are now separated.

---

## 2. Reconciled Feature Occurrence Across the Audited Subset (`n = 81` Coded, `119` Long-Tail `unknown`)

| Architectural / Syntactic Feature | Coded Pre-2012 (`n=56`) | Coded Post-2012 (`n=26`) | Audited Direction & Alignment with Repository Census |
| :--- | :---: | :---: | :--- |
| **Curly-Brace Blocks `{ ... }`** | `28 / 56` (`50%`) | `16 / 26` (`62%`) | Dominant block delimiter in both established and post-2012 systems/Wasm languages. |
| **Postfix Type Annotations (`x : T`)** | `20 / 56` (`36%`) | `21 / 26` (`81%`) | Clear post-2012 shift away from C prefix declarations (`T x`). |
| **Mandatory Semicolons `;`** | `30 / 56` (`54%`) | `7 / 26` (`27%`) | Sharp retreat in post-2012 designs toward newline termination. |
| **Compile-Time Null Safety (`Option`/`?`)** | `16 / 56` (`29%`) | `21 / 26` (`81%`) | Explicit optionality replaces implicit `null`/`nil` in modern static designs. |
| **Value Errors (`Result` / `!` Union)** | `6 / 56` (`11%`) | `14 / 26` (`54%`) | Displaces stack-unwinding `try`/`catch` exceptions across modern compiled languages. |
| **General-Purpose OCap / Capability Effects** | `1 / 56` (`E`) | `5 / 26` (`Pony, Austral, Unison, Effekt, Wyvern`) | **Rare (`~4–6` languages total):** Confirms the repository census finding that capability-safe general-purpose languages remain an almost empty frontier. |
| **Domain-Sandboxed DSLs (Shaders/Configs/VMs)** | `9 / 56` | `11 / 26` | Lack OS syscalls by domain restriction, *not* transferable general-purpose capability design. |
| **Freestanding + Value Errors + OCap Effects** | **`0`** | **`~1` (`Austral`, verbose linear)** | **The Target Empty Cell:** Binchkn (`Freeze 0.1/0.2`) occupies this niche directly with Clean C-Brace ergonomics. |

---

## 3. Why "Omni-200" Collapses: Combination Is a Theory Choice, Not a Feature Union

Pooling every admired feature across 200 languages into one maximalist design (**"Omni-200"**) fails because language design is governed by **pairwise feature interactions**, not additive checklists:

1. **Rice's Theorem & Girard's Paradox (Verification vs. Termination):** Combining unrestricted recursion/loops with arbitrary dependent types or quantified SMT verification makes typechecking undecidable.
2. **Wells's System F Theorem (Global Inference vs. Subtyping/Overloading):** Global Hindley-Milner inference becomes undecidable when combined with OOP subtyping, higher-rank polymorphism, and ad-hoc overloading.
3. **The Frame Problem (Unrestricted Shared Mutation vs. Modular Contracts):** Arbitrary shared mutable object graphs invalidate local `require`/`ensure` invariants across function calls.
4. **Multi-Shot Continuations vs. Linear Resources / C FFI:** Resuming an algebraic continuation twice or zero times across linear `iso` handles, DMA pins, or `extern "C"` frames causes double-destroy or resource leaks (hence Binchkn's `@tail` default stratification).
5. **Context-Sensitive Grammars vs. Stateless $O(N)$ Parsing:** Prefix pointer declarations (`A * b;`) and `<T>` expression generics destroy single-token lookahead.
6. **Working-Memory Overload ($4 \pm 1$ Chunks):** Merging 10+ paradigms (as in PL/I, Algol 68, and C++) fractures codebases into incompatible sub-dialects.
7. **Hardware Memory & Cache Physics:** Mixing tracing-GC write barriers, atomic RC traffic, and boxed heap nodes prevents predictable freestanding execution and cache-line vectorization.
