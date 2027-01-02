# Master Programming Language Research Atlas & Evidence-Backed Dekker Baseline

> **PL Research & Dekker Baseline Suite:** [Index](./README.md) · **00 Master Atlas** · [01a Top 50 (#1–17)](./01a-top50-languages-01-to-17.md) · [01b Top 50 (#18–34)](./01b-top50-languages-18-to-34.md) · [01c Top 50 (#35–50)](./01c-top50-languages-35-to-50.md) · [02 Top 20 C-Like & Systems](./02-top20-clike-and-frontier-systems.md) · [03 Syntax Statistics (66 Langs)](./03-statistical-syntax-analysis-66-languages.md) · [04 Empirical & Cognitive Studies](./04-empirical-studies-cognition-and-theories.md) · [05 Clean Code & Next Paradigms](./05-clean-code-deconstructed-and-dekker-audit.md) · [06 Clean-Slate `Verid` Synthesis](./06-first-principles-clean-slate-language-verid.md) · [07 Unified Style & Primary Backend](./07-unified-binchkn-dekker-verid-style-and-backend.md)
> **Machine-Readable Datasets & Shared Infrastructure:** [syntax_corpus_66.json](./data/syntax_corpus_66.json) · [syntax_corpus_66.csv](./data/syntax_corpus_66.csv) · [Binchkn v3.0 Trial](../../../trials/binchkn/) · [Verid Trial](../../../trials/verid/) · [Shared Primary Backend](../../../backend/)
> **Sibling Research Archives ([`docs/research/`](../README.md)):** [Binchkn Unification Baseline (`Freeze 0.1` + `v3.0 Freeze 0.2`)](../binchkn/README.md) · [Verid Clean-Slate Research](../verid/README.md) · [Unification Architecture](../unification/README.md)

> [!IMPORTANT]
> **Purpose of This Baseline:** Rather than evaluating proposed changes to Dekker by intuition or anecdotal taste, this 10-volume monograph suite (~9,000+ lines, `1,980` verified syntactic data cells across `66` languages, `200`-language reconciled capability census, `100+` primary empirical/fMRI/eye-tracking/PLT citations, clean-slate `LL(1)` reference notations, and a unified 3-language primary backend specification) provides an auditable scientific baseline for every future design decision in Dekker.

---

## 1. Suite Map & Corpus Coverage

| Volume | Scope & Contents | Size | Primary Question Answered |
| :--- | :--- | :---: | :--- |
| **[01a — Top 50 General (#1–17)](./01a-top50-languages-01-to-17.md)** | `Python, JavaScript, TypeScript, Java, C#, C, C++, Go, Rust, SQL, PHP, Swift, Kotlin, Ruby, Dart, R, MATLAB` (7 deep subsections + canonical snippet each) | 1,040 lines | How do mainstream application, web, managed, and core systems giants structure execution, types, ecosystems, and trade-offs? |
| **[01b — Top 50 General (#18–34)](./01b-top50-languages-18-to-34.md)** | `Julia, Scala, Bash, PowerShell, Lua, Perl, Objective-C, VB.NET, Delphi, Zig, Ada/SPARK, Fortran, COBOL, Haskell, Elixir, Erlang, Clojure` | 1,003 lines | What enabled Fortran SIMD `noalias`, Ada/SPARK 100k-LOC SMT proofs, BEAM nine-nines arena isolation, and PowerShell typed pipelines? |
| **[01c — Top 50 General (#35–50)](./01c-top50-languages-35-to-50.md)** | `F#, OCaml, Groovy, Assembly, Solidity, GDScript, Apex, Prolog, Common Lisp, Scheme/Racket, Smalltalk, APL, SystemVerilog, VHDL, D, Nim` | 1,065 lines | What do ML units/functors, APL array masks, VHDL/SystemVerilog deterministic clock waves, Smalltalk images, and D/Nim teach Dekker? |
| **[02 — Top 20 C-Like & Frontier Systems](./02-top20-clike-and-frontier-systems.md)** | 7 full 21-language matrices across `#C1..#C20` (`C, C++, C#, Java, JS, TS, Go, Rust, Zig, Swift, Kotlin, Dart, Obj-C, PHP, D, Odin, C3, Hare, Jai, Carbon`) + full profiles of `Odin..Carbon` & `V, Mojo, Vale, Austral, Hylo, Cyclone, Cpp2, Koka, Dafny, Verus` | 1,379 lines | How did C's 1972 surface fracture into 4 branches, and how does Dekker compare against every modern C-replacement & verified language? |
| **[03 — Statistical Analysis of Syntax](./03-statistical-syntax-analysis-66-languages.md)** | `66` languages × `30` dimensions = `1,980` cells: frequency tables, Shannon consensus $C$, 1949–2026 decade shifts, Cramér's $V$ couplings, Jaccard nearest-neighbor distances to Dekker | 477 lines + CSV/JSON | Quantitatively, where has global language syntax converged, where has it flipped since 2009, and where is Dekker modal vs outlier? |
| **[04 — Empirical PL, Cognition & Theories](./04-empirical-studies-cognition-and-theories.md)** | 63 primary studies: Stefik & Siebert RCTs, 15 Atoms of Confusion, Glacier/Obsidian/Bronze trials, MIT fMRI MD-network, eye-tracking, 14 Cognitive Dimensions, Parnas/Tofte-Talpin/Miller/Acton, Gil & Lalouche metric critique | 678 lines | What do controlled experiments, brain imaging, eye-tracking, and formal computer science theorems prove about code comprehension and bugs? |
| **[05 — Clean Code, Next Paradigms & Audit](./05-clean-code-deconstructed-and-dekker-audit.md)** | Empirical deconstruction of *Clean Code* (30% validated / 70% refuted), Four-Sympathy Quality, Unison/Hazel/Koka/Granule/Choral/Flux, 5 novel 2027+ paradigms, 7 Dekker tensions, 8-Gate Rubric | 510 lines | Where does *Clean Code* help vs harm by 15x–24x, what ways of coding haven't gone mainstream yet, and how should Dekker evaluate changes? |
| **[06 — Clean-Slate First-Principles (`Verid`)](./06-first-principles-clean-slate-language-verid.md)** | Zero-C-bias clean-slate synthesis: Rice/CALM/SMT ceilings, 36-row Evidence Matrix, 8-Axis Methodology Bridge, `Verid` notation with mechanically proven `0`-conflict `LL(1)` CFG, 5 Rosetta programs, 6-language token/chunk benchmark, Tombstones | 2,002 lines | If we escaped C/Rust/Python familiarity completely from first principles, what language emerges—and what should Dekker steal vs reject from it? |
| **[07 — Unified Style, Backend & Binchkn v3.0 Archive](./07-unified-binchkn-dekker-verid-style-and-backend.md)** | Four-Tier Epistemic Candor Ledger, Twelve Constitutional Laws, clean-room `#![forbid(unsafe_code)]` Rust Stage-0 architecture, `Link[T @G]` + second-class `in`/`inout` borrow + 5-Ring stdlib + `.bcki` cross-pollination, shared 3-language [`../../../backend/`](../../../backend/) (`primary-ir`, `primary-c11`, `primary-bcast`, `tri-bridge`), and full Binchkn v3.0 archive manifest | 475 lines | How do Dekker, Binchkn v3.0, and Verid share one epistemic constitution and dual C11/`BCAST` backend while preserving 100% of Binchkn v3.0? |

---

## 2. Evolutionary Architecture of the 65-Language Corpus

```mermaid
flowchart TD
    Root["1950s-1970s Foundations: Assembly, Fortran (noalias arrays), Lisp (AST), Algol/Pascal, C (1972 flat heap)"]
    Root --> BranchC["C-Syntax Lineage (Top 20 C-Like)"]
    Root --> BranchDecl["Declarative, Relational & Array: SQL, Prolog, APL/kdb+"]
    Root --> BranchML["ML, FP & Actor/Fault Domains: Scheme, ML/OCaml, F#, Haskell, Erlang/Elixir"]
    Root --> BranchHiAssure["High-Assurance & RTL Hardware: Ada/SPARK, VHDL, SystemVerilog"]

    BranchC --> CManaged["Managed OOP/VM: Java, C#, Dart, Kotlin, Swift"]
    BranchC --> CWeb["Dynamic/Gradual Web: JS, TypeScript, PHP"]
    BranchC --> CCloud["Minimalist GC Cloud: Go"]
    BranchC --> CModSys["Zero-GC Modern C-Successors: Rust, Zig, Odin, C3, Hare, Jai, Carbon, Mojo"]

    Frontier["Frontier Memory/Effect/Proof Research: Cyclone, Vale, Austral, Hylo, Koka, Unison, Hazel, Dafny, Verus"]

    BranchHiAssure --> Dekker["Dekker (2026-2027): Guard-Paged SoA Regions + Column Effects + Capabilities + Embedded SMT + C#/C23 Familiarity"]
    BranchDecl --> Dekker
    CManaged --> Dekker
    CModSys --> Dekker
    Frontier --> Dekker
```

### Cross-Paradigm Synthesis: Why Existing Languages Leave Dekker's Quadrant Empty

Across all 65 studied languages, four structural trade-off walls recur repeatedly:

1. **The Memory & Aliasing Impasse:**
   - *Boxed AoS Tracing GCs* (`56.0%` of Top 50: Python, JS/TS, Java, C#, Go) buy productivity at the cost of 3x–15x RAM overhead, pointer-chasing cache misses, and non-deterministic tail latency.
   - *Unchecked Manual/Arena Systems Languages* (C, C++, Zig, Odin, C3, Hare, Jai) unlock hardware throughput and custom allocators (`Odin` `#soa`, `Jai` `SOA`), **but disable or omit temporal memory safety and multi-thread race proofs in release builds**.
   - *Pervasive Affine Borrow Checkers* (Rust, Mojo, Verus, Austral) prove compile-time safety over flat heaps, **but fail human ergonomics on cyclic/aliased graphs**—taking **~3x longer (`~12h` vs `~4h`, $p < 0.0001$)** with `<0.5x` completion odds in controlled trials (Coblenz et al. *Bronze*, ICSE 2022, $N=428$; Crichton et al., OOPSLA 2023, $N=342$).
   - **Dekker's Synthesis:** Elevating **guard-paged SoA `region` slabs + 32-bit generational `Id<R>` (`22b slot + 10b retiring epoch`) + per-column `(R, W, S)` effects** unifies **Fortran's physical `noalias` SIMD speed**, **SPARK's alias-free modular SMT proofs**, and **Erlang/PostgreSQL's $O(1)$ arena teardown** with freely copyable graph handles and zero GC.
2. **The Triple Death of Dynamic In-Process Sandboxing:**
   - `84.0%` of Top 50 (`95.0%` of Top 20 C-Like) grant unrestricted ambient OS/FS/Net authority—and Python `import`, npm `postinstall`, Rust `build.rs`/`proc_macro`, Zig `build.zig`, and Jai `#run` execute arbitrary host code *during dependency import or compilation*.
   - Crucially, the three mainstream runtimes that attempted dynamic in-process sandboxing—**Java (`SecurityManager`, removed in JEP 486), .NET (`Code Access Security`, deleted in .NET Core), and Ruby (`$SAFE`, deleted in Ruby 3.0)**—all abandoned it due to reflection confused-deputy gadgets and runtime cost. Dekker's **compile-time, reflection-free `[ModulePolicy]` + `[Capability]` + script-free `dekker.toml` ceilings** solve supply-chain containment at the only layer where it is sound and zero-overhead.
3. **The Metaprogramming & Compiler-Velocity Cliff:**
   - Unrestricted compile-time metaprogramming repeatedly cripples ecosystems: C++ header templates, Scala 2 implicits, Swift's exponential expression type-solver + `SwiftSyntax` build bloat, TypeScript's Turing-complete conditional types (forcing Microsoft's `tsgo` Go rewrite), and **Google's January 2025 cancellation of Dart's 3-year Static Macros effort** because signature-mutating macros destroyed incremental LSP latency. Dekker's **ban on AST/token macros (`DK-T008`), explicit boundary signatures, static `columns`/`interface` bounds, and fuel-bounded pure `comptime`** preserves linear compile times.
4. **The Release-Mode Safety Strip vs. Fail-Closed Proof:**
   - Languages that market debug-only checks (Delphi `{$R-}`, Julia `@inbounds`, Zig `ReleaseFast`, Rust silent release integer wrap, and **C3 lowering unproven `@require` contracts into optimizer UB `assume` hints in `--safe=no`**) silently re-enable exploits in production. Only **Ada/SPARK Silver (`AoRTE`)** and **Dekker (`dekker prove --mode=release`)** enforce the sound rule: *strip runtime checks in release if and only if discharged by static proof; fail closed otherwise.*

---

## 3. Quantitative Statistical Highlights Across All 30 Syntax Forms (`N = 66`)

Full tables across all 30 syntactic dimensions live in [03_statistical_syntax_analysis_66_languages.md](./03-statistical-syntax-analysis-66-languages.md) and [syntax_corpus_66.csv](./data/syntax_corpus_66.csv).

### 3.1 Four-Era Macro-Historical Shift (`1949–2026`, `N = 65` Non-Baseline Corpus)

```mermaid
xychart-beta
    title "Syntactic & Safety Regime Flip Across Language Eras (% of Cohort)"
    x-axis ["1949-1989 (N=18)", "1990-2004 (N=17)", "2005-2014 (N=16)", "2015-2026 (N=14)"]
    y-axis "Cohort Share (%)" 0 --> 100
    line [22.2, 29.4, 68.8, 85.7]
    line [33.3, 70.6, 50.0, 14.3]
    line [0.0, 17.6, 12.5, 71.4]
    line [55.6, 70.6, 56.2, 21.4]
```

*(Lines in order: Postfix Types `22.2% -> 85.7%`; Unchecked `null` `70.6% peak -> 14.3%`; `Result`/Error Unions `0% -> 71.4%`; Exceptions `70.6% peak -> 21.4%`.)*

| Syntactic / Semantic Dimension | 1949–1989 (`N=18`) | 1990–2004 (`N=17`) | 2005–2014 (`N=16`) | 2015–2026 (`N=14`) | Post-2009 Compiled Wave (`N=21`) | Dekker (`#0`) Position |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| **Curly-Brace Blocks `{}`** | `22.2%` | `47.1%` | `56.2%` | **`85.7%`** | **`85.7%`** (`18/21`) | **Matches Consensus** (`braces`) |
| **Same-Line `{` (1TBS, among brace langs)** | `25.0%` | `75.0%` | `88.9%` | **`91.7%`** | **`94.4%`** (`17/18`) | **Matches Consensus** (`same_line_1tbs`) |
| **Mandatory `{}` on `if` (among brace langs)** | `25.0%` | `12.5%` | `33.3%` | **`66.7%`** | **`61.1%`** (`11/18`) | **Matches Modern Wave** (`DK-E131`) |
| **Local Type Inference (`var`/`auto`/`:=`)** | `11.1%` | `23.5%` | `62.5%` | **`92.9%`** | **`90.5%`** (`19/21`) | **Matches Consensus** (`local_var_auto`) |
| **Unchecked `null` by Default** | `33.3%` | `70.6%` | `50.0%` | **`14.3%`** | **`19.0%`** (`4/21`) | **Matches Safe Wave** (`T?` + `none`) |
| **`Result` ADT / Error Union (`T ! E`)** | `0.0%` | `17.6%` | `12.5%` | **`71.4%`** | **`52.4%`** (`11/21`) | **Matches Safe Wave** (`T ! E` + `?`) |
| **Stack-Unwinding `try/catch` Exceptions** | `55.6%` | `70.6%` | `56.2%` | **`21.4%`** | **`28.6%`** (`6/21`) | **Matches Safe Wave** (banned `DK-T005`) |
| **Exhaustive Pattern Matching** | `16.7%` | `23.5%` | `56.2%` | **`71.4%`** | **`71.4%`** (`15/21`) | **Matches Consensus** (`DK-E320`) |
| **Zero-Config Canonical Formatter** | `0.0%` | `0.0%` | `12.5%` | **`28.6%`** | **`28.6%`** (`6/21`) | **Leads Modern Trend** (`dekker fmt`) |
| **Postfix Types (`x: T`) vs Prefix (`T x`)** | `22.2%` vs `22.2%` | `29.4%` vs `41.2%` | `68.8%` vs `18.8%` | **`85.7%` vs `14.3%`** | **`90.5%` vs `9.5%`** | **Primary Surface Outlier** (`prefix_type_name`) |
| **Immutable Default vs Mutable Default** | `22.2%` vs `77.8%` | `17.6%` vs `64.7%` | `31.2%` vs `37.5%` | **`57.1%` vs `28.6%`** | **`47.6%` vs `28.6%`** | **Secondary Outlier** (`mutable_default` locals) |
| **No `()` on `if` vs Mandatory `if (...)`** | `16.7%` vs `33.3%` | `47.1%` vs `52.9%` | `68.8%` vs `25.0%` | **`64.3%` vs `35.7%`** | **`66.7%` vs `33.3%`** | **C/C# Tradition** (`mandatory_parens`) |

### 3.2 Dekker's Syntactic Nearest Neighbors & Strategic Outliers

- **Closest 30-Dimension Relatives:** **Dart 3** (`16/30`, `53.3%`), **C#** (`15/30`, `50.0%`), **Cyclone** (`14/30`, `46.7%`), **Dafny** (`14/30`, `46.7%`), **Java** (`14/30`, `46.7%`), **Hylo** (`13/30`, `43.3%`), **Verus** (`13/30`, `43.3%`), and **C3 / D / Swift / Vale** (`12/30`, `40.0%`).
- **Why Dekker Peaks at 53.3% Overlap With Any Existing Language:** Dekker intentionally fuses a **C#/Dart-familiar surface shell** with **five deep semantic capabilities that <15% of languages possess**: SoA `variant region`s (`0/65`), physical `noalias` column layout (`10/65`), embedded fail-closed SMT proofs (`5/65`), zero-trust capability ceilings (`5/65`), and partial operator precedence (`10/65`).
- **Separating Strategic Moats From Legacy Carryovers:** Of the dimensions where Dekker diverges from the post-2009 modal choice, **14 are deliberate competitive moats** (SoA regions, `noalias`, SMT proofs, capability ceilings, partial precedence, `|>`, zero-config `fmt`, always-checked/proved overflow, postfix `?`). Only **4 are pure C/C# surface carryovers** (`prefix_type_name`, `type_first_no_keyword`, `mutable_default` locals, and `mandatory_parens` on `if`)—evaluated objectively in Section 7 below.

---

## 4. Empirical Science of "What Good Code Looks Like" & Deconstructing *Clean Code*

Detailed citations, sample sizes, and effect sizes live in [04_empirical_studies_cognition_and_theories.md](./04-empirical-studies-cognition-and-theories.md) and [05_clean_code_deconstructed_and_dekker_audit.md](./05-clean-code-deconstructed-and-dekker-audit.md).

### 4.1 Seven Hard Scientific Findings Every Language Designer Must Know

1. **Neuroscience Refutes "English-Prose Syntax" (Ivanova et al., MIT *eLife* 2020, $N=24/19$; Siegmund et al., *ICSE* 2014 / *FSE* 2017):** Functional MRI proves reading code activates the bilateral **Multiple Demand (MD) executive network**—*not* the brain's natural-language cortex. Verbose COBOL/AppleScript prose merely inflates visual tokens inside Cowan's **$4 \pm 1$ working-memory chunk window** (Cowan 2001). What actually lowers cortical BOLD effort is **predictable structural beacons** (Soloway & Ehrlich 1984).
2. **15 Micro-Syntactic "Atoms of Confusion" Multiply Error Odds 2.7x–56x (Gopstein et al., *FSE* 2017, *MSR* 2018; Langhout & Aniche, *ICPC* 2021, $N=132$):** Occurring **1 per 23 SLOC** in wild C, 15 micro-patterns reliably induce human misexecution. **Dekker's grammar already eliminates 13 of 15 at compile time** (banning macros `DK-T008`, omitted braces `DK-E131`, mixed precedence `DK-E145`, implicit conversions `DK-E303`, `++`/`--`, ternary `?:`, assignment-in-expressions, leading-`0` octals, non-bool conditions). Only **2 semantic atoms remain open**: *Dead/Unreachable Code* and *Variable Repurposing*.
3. **Full-Word Identifiers Yield +19% Faster Defect Detection, While `snake_case` Segments ~20% Faster Visually Than `camelCase` (Hofmeister et al., *EMSE* 2019, $N=72$; Sharif & Maletic, *ICPC* 2010):** Abbreviations perform *no better than single letters* (+19% speedup for full words), validating Dekker's full keywords (`region`, `columns`, `interface`, `implement`). Eye-tracking shows `under_score` segments ~20% faster than `camelCase`, meaning Dekker's `PascalCase`/`camelCase` split (`DK-E012`) trades raw foveal word-splitting speed for zero-character capitalization role-beacons.
4. **Surface "Readability" Alone Does Not Predict Understandability (Scalabrino et al., *ASE* 2017 / *IEEE TSE* 2021, $N=63$, 121 metrics):** Across 121 syntactic/visual metrics, surface formatting alone showed near-zero correlation with actual semantic comprehension—proving `dekker fmt` only delivers comprehension because Dekker pairs it with explicit call-site modes (`in`/`ref`/`out`/`move`), visible `?` error edges, and inline contracts.
5. **Transitive Immutability & Scoped Linearity Beat `final` and Pervasive Borrowing (Coblenz et al. *Glacier* ICSE 2017, *Obsidian* TOPLAS 2020, *Bronze* ICSE 2022):** `0/10` Java developers achieved transitive immutability with `final` vs `10/10` with transitive read-only types (validating Dekker `in R` `DK-E306`); scoping linearity strictly to high-value assets (`OwnedId<R>`) achieved `0%` asset-loss bugs while avoiding Rust's 3x graph-aliasing slowdown.
6. **Traditional Complexity Metrics Proxy SLOC ($R^2 = 0.97$); Coupling, Churn & Minor-Contributor Fragmentation Drive Real Bugs (Gil & Lalouche, *EMSE* 2017; Bird et al., *FSE* 2011):** McCabe/Halstead correlate `0.85–0.95` with line count. Real post-release failures cluster where **minor contributors (`<5%` touches—including stateless AI agent sessions!)** violate non-local cross-module invariants.
7. **Extrinsic Interop & High-Pain Beachheads Drive Language Adoption (Meyerovich & Rabkin, *OOPSLA* 2013, >790k repos):** Zero-glue C ABI interop (`dekker0 --emit=c-lib`) and familiar surface tokens beat abstract purity in adoption regressions.

### 4.2 Where *Clean Code* (2008) Fits In: 30% Validated, 70% Refuted

| *Clean Code* Prescription | Empirical & Physical Verdict | Measured Evidence | Replacement Principle (**Four-Sympathy Code Quality**) |
| :--- | :---: | :--- | :--- |
| **Full-word domain identifiers, CQS, no boolean flags, no magic error codes, entropy cleanup** | **VALIDATED (~30%)** | +19% defect detection (Hofmeister 2019); argument-swap bugs (Rice 2017); Lehman Law II | Keep—but upgrade unwinding exceptions (Weimer & Necula 2004; Yuan OSDI 2014) to register-packed `T ! E` + `?`. |
| **"Functions should be 2–4 lines long; `if` bodies should be 1 function call"** | **REFUTED** | Overflows Cowan's $4 \pm 1$ WM chunks; inflates ~35% foraging tax (Ko 2006); U-shaped defect density shows `<10 LOC` routines have *higher* per-KLOC defects (Hatton 1997; Fenton & Ohlsson 2000) | **Ousterhout Deep Modules + Carmack Inlined Sequential Flows:** keep 25–70 line stateful sequences linear in one viewport; extract *deep* pure or explicit-effect operations. |
| **"Replace `switch` with OOP virtual polymorphism & Tell-Don't-Ask"** | **REFUTED** | **15x–24x CPU slowdown** (`~35` cycles/shape virtual AoS -> `~24` tagged `switch` -> `~1.4–2.2` cycles SIMD SoA, Muratori 2023) | **Closed Exhaustive `switch` (`DK-E320`) + `variant region` SoA + Table-Driven Data.** |
| **"Aggressive DRY on any 2 similar blocks; comments are failures"** | **REFUTED** | Breeds flag-parameter control coupling (Metz 2016); strips *why*/invariant specs proven critical in Ousterhout–Martin 2024–2025 debate | **Knowledge-DRY (1 source for invariants/schemas) + Rule of Three for code + Machine-Checked `requires`/`ensures` & *Why*-Comments.** |

---

## 5. Frontier & Novel Ways of Coding ("What We Haven't Fully Adopted Yet")

Synthesized across [Volume 5 (Part II)](./05-clean-code-deconstructed-and-dekker-audit.md) and [Volume 6 (`Verid` Clean-Slate Synthesis)](./06-first-principles-clean-slate-language-verid.md), five next-horizon coding paradigms stand out as technically feasible **today** for a compiler with Dekker's SoA + Effect + SMT substrate:

1. **Dual-Canonical Semantic Lenses (*Text as Ground Truth, Projections as Computed Views*):**
   Pure projectional/AST editors (Intentional, MPS, Lamdu) failed for 40 years because abandoning text broke Git diffs, `ripgrep`, code review, and LLMs. The synthesis: keep `dekker fmt` UTF-8 source as the single ground truth, while `dekker context` / LSP projects lossless read-only **Silicon Lenses** (exact cache-line offsets, guard gaps, SIMD width), **Proof Lenses** (active SMT path assumptions + unproven obligations), **Wave Lenses** (Kahn parallel execution stages), and **Skeleton Lenses** (`<15%` token public contract slice).
2. **Adversarial Law + Typed-Hole Co-Coding (*Replacing Point Unit Tests With Sequent Synthesis*):**
   Inspired by **Hazel** (Omar et al., POPL — live typed holes) and **T.Y. Chen's Metamorphic Testing**: instead of hand-writing dozens of brittle example tests, engineers specify *boundary conservation/round-trip/metamorphic laws* (`forall` / `metamorphic`) and place expression-level typed holes (`?hole`). The compiler emits the exact JSON **Hole Sequent** (local types, dominating SMT path predicates, remaining column-effect & stack budget) and runs a dual **SMT + deterministic PRNG falsifier** returning minimal counterexamples until `0` counterexamples exist.
3. **Physics-Typed Hardware Coeffects (*Bottom-Up Silicon Budgets*):**
   Inspired by **Granule** (Orchard et al. graded coeffects) and **Idris 2 QTT**: extend Dekker's bottom-up `(R, W, S)` column-effect engine to infer four composable hardware grades on every function: **`StackBytes`** (exact non-recursive frame ceiling), **`WorkGrade`** ($O(1)$ vs bounded $O(N)$ for `[Interrupt]`/`schedule` slots), **`StrideProfile`** (sequential SIMD vs random gather), and **`TimingClass`** (strict constant-time `secret<T>` non-interference).
4. **Zero-Heap Relational Systems Memory (*Compiler-Enforced Cross-Region Integrity*):**
   Inspired by Moseley & Marks (*Out of the Tar Pit*) + Dex (`Fin<N>` typed index sets): allow `Id<TargetRegion>` columns to carry declarative `[References(Accounts, OnDestroy = Reject | Clear)]` and `[UniqueIndex(Slots = 8_192)]` backed by static guard-paged open-addressed Robin-Hood arrays—eliminating cross-region dangling references and $O(N)$ linear-scan bugs with zero `malloc`.
5. **Behavioral SemVer via AST Merkle Hashes & Proof Certificates:**
   Stealing **Unison**'s SHA-512 AST identity *without* abandoning `.dk` text files: `.dmeta` exports `(ContractMerkleHash, ImplMerkleHash, CapabilityCeiling, ProofManifest)`. Running `dekker upgrade --verify` uses `dekker-smt` to prove Liskov behavioral subtyping ($\text{Pre}_{\text{old}} \Rightarrow \text{Pre}_{\text{new}} \land \text{Post}_{\text{new}} \Rightarrow \text{Post}_{\text{old}}$) and capability non-escalation mechanically!

---

## 6. Clean-Slate First-Principles Counterfactual (`Verid` vs. `Dekker`)

In [Volume 6](./06-first-principles-clean-slate-language-verid.md), we stripped away all C-family bias to design **`Verid`** from scratch—mechanically proving **`0` `LL(1)` (`k = 1`) conflicts across 186 non-terminals and 401 productions** and parsing all 5 Rosetta Stone programs in $O(N)$ steps (`3.75x–4.83x` token count):

| Benchmark Metric (`settle_packet` Safe Wire + Checked Escrow Transfer) | `Verid` (Clean-Slate) | **`Dekker (.dk)`** | `Rust` | `Koka` | `Zig` | `Python 3.12` |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Measured Lexical Tokens** | `202` (`176` body) | **`166`** | `255` | `236` | `179` | `138` |
| **Non-Whitespace Characters** | `659` | **`521`** | `822` | `654` | `573` | `504` |
| **Peak Working-Memory Chunks (Cowan $4 \pm 1$ target)** | **`3`** | `6` *(reducible to `3`!)* | `4` | `6` | `4` | `3` |
| **Static Safety Guarantees (`/6`: Spatial, Temporal, Race, Overflow, OCap, Conservation)** | **`6 / 6`** | **`6 / 6`** | `4 / 6` | `4 / 6` | `1 / 6` | `0 / 6` |
| **Parse Complexity & Lookahead** | **$O(N)$ `LL(1)` (`k=1`)** | $O(N)$ + prefix-type lookahead | Multi-pass + proc-macro | Layout + HM + row unif. | $O(N)$ RD | PEG + indent |
| **Mainstream Developer & LLM Prior Alignment** | Low *(novel syntax tax)* | **High (C#/C/Rust prior)** | High | Low | Medium-High | Very High |

> [!TIP]
> **Crucial Takeaway From the Clean-Slate Experiment:** Dekker is **already 18% more token-compact than clean-slate `Verid` (`166` vs `202` tokens) and 35% more compact than Rust (`166` vs `255` tokens)** while delivering the same `6/6` static safety guarantees AND retaining massive C#/C/Rust developer & LLM training priors! Furthermore, the *only* reason Dekker hit `6` Working-Memory chunks on `settle_packet` (`if (!accounts.TryGet(src, out var sRef) || !accounts.TryGet(dst, out var dRef))`) is double negated `out var` cursor binding—which drops straight to **`3` chunks** when using `ProvenId<Accounts>` (`accounts[src].Balance`) or postfix unwrap chaining (`var sRef = accounts.Get(src).OkOr(SettleErr.InvalidAccount)?;`)!

---

## 7. Evidence-Backed Improvement Roadmap for Dekker

### 7.1 Twelve Validated Dekker Pillars — **Keep Permanently (Do Not Second-Guess)**

1. **Zero-GC Guard-Paged SoA `region` Slabs + 32-Bit Retiring-Epoch `Id<R>`** *(validated by Tofte-Talpin 1997, Acton 2014, Muratori 2023 15x–24x speedup, Coblenz Bronze 2022 3x graph productivity over Rust borrows)*.
2. **Physical Inter-Column `noalias` + Single `(R, W, S)` Column-Effect Engine** *(validated by Fortran SIMD dominance + SPARK alias-free modular SMT proofs)*.
3. **Transitive `in R` Read-Only Region Views (`DK-E306`) & Scoped Affine `OwnedId<R>`** *(validated by Coblenz Glacier 2017 `10/10` vs `0/10` and Obsidian 2020 `0%` asset loss)*.
4. **Partial Operator Precedence (`DK-E145`) & Mandatory `{}` Control-Flow Blocks (`DK-E131`)** *(validated by Gopstein Atoms of Confusion $\phi=0.41, 0.22$ & post-2009 brace consensus)*.
5. **Same-Line `{` (1TBS) + Zero-Config Canonical `dekker fmt`** *(validated by `94.4%` post-2009 brace consensus & Go/Dart ecosystem studies)*.
6. **Niche-Packed `T?` (`none`) + Register-Packed `T ! E` (`?`) With Zero Exceptions** *(validated by `71.4%` 2015–2026 systems shift, Dart 3 sound optimization, Weimer & Necula 2004 / Yuan OSDI 2014 exception failure post-mortems)*.
7. **Fail-Closed `dekker prove --mode=release` + Explicit `+%` Wrap / `+|` Saturate** *(validated by Ada/SPARK Silver vs C3/Zig/Delphi release-strip vulnerabilities)*.
8. **Zero Preprocessor & Zero AST/Proc Macros (`DK-T008`) + Pure Bounded `comptime`** *(validated by Gopstein $\phi=0.54$, Dart 2025 Static Macro cancellation, Swift/TS compile-time cliffs)*.
9. **Static `[ModulePolicy]` + `[Capability]` + Script-Free `dekker.toml` Ceilings** *(validated by Miller 2006 OCap & the triple death of Java/CLR/Ruby runtime sandboxes)*.
10. **Separation of Data (`columns`/`include`), Static Behavior (`interface`/`implement`), and Tagged SoA (`variant region`)** *(validated by Hickey 2011 unbraiding, Mikhajlov & Sekerinski 1998 Fragile Base Class, Muratori 2023)*.
11. **Full-Word Plain-English Keywords & Zero-Slang Package Taxonomy** *(validated by Hofmeister et al. 2019 +19% comprehension & Stefik & Siebert 2013)*.
12. **Clean-Room Deterministic Stage 0 + Warning-Free Tier 2 C11/C23 `--emit=c-lib` Backend** *(validated by Meyerovich & Rabkin 2013 adoption regressions & MATLAB Embedded Coder DO-178C certification lineage)*.

### 7.2 Tier A Upgrades — High-Confidence, Zero-Grammar-Disruption Wins (Adopt Before `v1.0`)

| # | Concrete Upgrade for Dekker | Empirical / Theoretical Backing | Target Subsystem |
| :-: | :--- | :--- | :--- |
| **A1** | **Hard-Lock `dekker-smt` Against the Quantifier & *Mariposa* Instability Cliff:** Keep Core VCGen strictly quantifier-free (`QF_BV + QF_LIA + QF_UF`), omit untouched SoA columns via `R/W/S` footprints, split bitwise `QF_BV` from arithmetic `QF_LIA` queries (Verus `by(bit_vector)` lesson), enforce deterministic step/conflict budgets (banning ambient `--solver=auto` divergence in `--mode=release`), and add *Mariposa* alpha-rename/shuffle stability fuzzing to CI. | Zhou et al. (*OSDI* 2023 *Mariposa* SMT instability); Dafny/Verus/SPARK post-mortems; Nelson-Oppen decidability. | `dekker-smt`, `ci` |
| **A2** | **Close the Last 2 Gopstein Atoms of Confusion + Connascence Arity Gate:** Add compiler checks for (1) *Unreachable/Dead Code*, (2) *Shadowed/Repurposed Mutated Locals*, and (3) *Adjacent Identically-Typed Primitive Parameters (`>= 3`)* suggesting domain `unit`/newtype or struct args. | Gopstein et al. (*FSE* 2017 — brings Dekker to **15/15** C Atoms eradicated); Rice et al. (*OOPSLA* 2017 Google arg-swap defects); Page-Jones Connascence of Position. | `dekker-dir` |
| **A3** | **Reduce Multi-Handle Working-Memory Chunks From `6 -> 3`:** Add `.OkOr(ErrKind)` on `T?` row cursors (`var s = accounts.Get(src).OkOr(Err.BadId)?;`) and generalize `ProvenId<R>` / `Ix<R>` non-`S(R)` live-index proofs so verified functions use `accounts[src].Balance` directly without nested negated `!TryGet(..., out var ...)` guards. | Cowan (2001) $4 \pm 1$ WM chunk measurement from `Verid` Rosetta benchmark (`Peak WM Chunks: 6 -> 3`); Dex `Fin<N>` index sets. | `Std.Core`, `dekker-dir` |
| **A4** | **Upgrade `claim` With Inline `forall` (Shrinking PBT), `metamorphic` Laws & `simulate(seed)` Capability Handlers:** Allow `claim` blocks to verify properties both deductively (`dekker prove`) and via deterministic seeded PRNG shrinking + evidence-swapped fake `Clock`/`Net`/`Fs` capabilities (`dekker test --seed`). | T.Y. Chen Metamorphic Testing; Claessen & Hughes QuickCheck; FoundationDB/TigerBeetle Seeded DST; Xie-Leijen evidence passing. | `dekker-front`, `dekker-dir`, `dekker-smt` |
| **A5** | **Upgrade `todo;` to Expression-Level Typed Holes (`?hole` / `todo`) With JSON Hole Sequents:** Emit exact expected type, in-scope bindings, dominating SMT path facts, and remaining `(R, W, S)` + stack budgets in `dekker check --json`. | Cyrus Omar et al. (*POPL* Hazel live typed holes); contract-first human/AI synthesis accuracy. | `dekker-front`, `dekker-dir` |
| **A6** | **Harden Tier 2 C23 `secret<T>` Constant-Time Lowering & Bottom-Up Hardware Coeffects:** Emit volatile/inline-asm value barriers on `secret<T>` masks in `dekker-c23` so `clang/gcc -O3` cannot rewrite branchless masks back into branches, and infer `StackBytes` + `TimingClass` bottom-up across the call graph. | Simon, Chisnall & Anderson (*EuroS&P* 2018 — *What You Get is What You C*); Granule graded coeffects. | `dekker-c23`, `dekker-dir` |
| **A7** | **Behavioral SemVer (`dekker prove --semver`) via `.dmeta` Contract Merkle Hashes:** Store de-Bruijn normalized `ContractHash` + `ImplHash` + `CapabilityCeiling` in `.dmeta` so package upgrades mechanically verify Liskov precondition/postcondition compatibility. | Liskov & Wing (1994); Unison content-addressed AST hashes adapted to canonical UTF-8 `.dk` files. | `dekker-dir`, `dekker-cli` |

### 7.3 Tier B Pre-1.0 Architectural Decisions — Require Explicit Author Choice

These five tensions touch Dekker's surface grammar or type composition. Do **not** change them ad-hoc; use the research trade-offs below to decide once before Stage 2 freezes the grammar:

| Decision Axis | Current Dekker (`v0.1`) | Research-Backed Alternative | Why Keep Current | Why Consider Changing | Recommended Protocol |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **B1. Function & Local Type Placement** | Prefix C#-style: `pub u64 ! Err Transfer(u32 x)` & `u32 count = 0;` | Keyword-introduced postfix: `pub fn Transfer(x: u32) -> u64 ! Err` & `var/let count: u32 = 0;` | 18%–35% lower token count (`166` vs `202`/`255`); instant C#/C/Dart familiarity (`50–53%` Jaccard match); avoids `fn`/`let` noise. | `90.5%` (`19/21`) post-2009 wave uses postfix; eliminates `parser.rs` `looks_like_typed_local` unbounded lookahead; aligns function names at a fixed column for F-pattern scanning when return types grow (`OwnedId<R, S.Active> ! Err`); unifies with Dekker's own `fn(P) -> R` closure type. | Run a 1-day empirical gate: measure `dekker-front` + `dekker1/parser.dk` LOC delta and blind LLM `pass@1` across 20 tasks before deciding. |
| **B2. Identifier Casing & Role Beacons (`DK-E012`)** | `PascalCase` for Types, Columns, Variants, **and Functions**; `camelCase` for locals/params | Keep `PascalCase` Types/Variants, distinguish Functions (`camelCase` or `snake_case`) or Columns | Matches C# convention; `Upper` vs `lower` separates persistent/module items from stack locals in 0 extra chars. | All-`PascalCase` merges 4 distinct AST roles (`Type`, `Column`, `Variant`, `Function()`); eye-tracking favors `snake_case` word segmentation by ~20% (Sharif & Maletic 2010). | Keep `DK-E012` unless B1 adopts `fn`; if B1 keeps C# prefix signatures, C# `PascalCase` functions remain internally consistent. |
| **B3. Cross-Module Error Union Composition** | Single nominal error `T ! ErrEnum` (manual wrapper enums across modules) | Anonymous flat structural error sets `T ! (IoErr \| ParseErr)` compiled to sorted tag IDs | Simple 1-enum nominal definition; explicit module error contracts. | Boilerplate wrapper-enum fatigue across 5+ subsystems tempts developers to collapse errors into coarse codes. | **High-value pre-1.0 addition:** unboxed structural error-tag unions preserve register-packed `T ! E` speed while killing wrapper boilerplate. |
| **B4. Local Immutability & Definite Assignment** | Mutable-by-default typed locals (`u32 x = 0;`) + statement-heavy branches | `let`/`const` immutable local default (or checked definite assignment `u32 x;` + `if` value expressions) | Avoids Rust `let mut` ceremony in imperative numeric/DSP kernels. | `57.1%` of 2015–2026 languages default to immutable bindings; dummy `= 0` initializers before `if/else` hide uninitialized-logic bugs and create Gopstein *Repurposed Variable* atoms. | At minimum, support **checked definite assignment** + **bounded `if`/`switch` value expressions**; consider encouraging `const` for non-mutated locals via `dekker fix`. |
| **B5. Cross-Region Foreign Keys & Secondary Indices** | Raw `Id<OtherRegion>` columns validated manually per lookup | Optional `[References(Target, OnDestroy = Reject \| Clear)]` + static `[UniqueIndex]` slabs | Zero hidden cross-region bookkeeping overhead on `Destroy`. | Cross-region stale foreign `Id`s and hand-rolled hash tables in arrays are primary sources of ECS/order-book application bugs. | Design as zero-`malloc` guard-paged `Std` / attribute primitives post-M2 parity. |

---

## 8. The 8-Gate Dekker Language Change Rubric

Whenever you consider proposing a new keyword, syntax change, operator, or semantic feature for Dekker, score it against these **8 falsifiable gates**. If a proposal fails any hard gate (Gates 1, 2, 3, or 5) without an overwhelming empirical proof on Gate 4, **reject it or log it in `TOMBSTONES.md`**:

1. **Gate 1 — Silicon & Zero-Allocation Sympathy:** Does it compile to predictable instructions with zero hidden heap allocation, zero GC/refcount traffic, and preserved `noalias` column vectorization?
2. **Gate 2 — $O(N)$ Context-Free Parse & Modular Compile Velocity:** Can both `dekker0` and `dekker1` parse it in linear time without symbol-table feedback loops (no C++ typedef hack) and type/effect-check it function-locally?
3. **Gate 3 — Decidable Fail-Closed Verification (`QF_BV + QF_LIA + QF_UF`):** Does every safety obligation remain inside quantifier-free decidable SMT fragments with deterministic counterexamples—never introducing UB or `∀∃` trigger instability?
4. **Gate 4 — Cognitive Load & Atom-of-Confusion Test:** Does it keep focal working-memory chunks $\le 4$ (Cowan 2001), preserve F-pattern visual beacons (Soloway & Ehrlich 1984), and introduce **zero** new Gopstein Atoms of Confusion?
5. **Gate 5 — Zero Ambient Authority:** Does it preserve `[ModulePolicy]` and `dekker.toml` capability ceilings at *both* compile time (`comptime`) and runtime?
6. **Gate 6 — One Canonical Form (`dekker fmt` Idempotency & Diff Stability):** Is there exactly one syntactic way to write it (zero style flags, minimal multi-line git-diff churn), or does it introduce a redundant syntactic synonym?
7. **Gate 7 — AI Agent + Human Dual-Sympathy (`<2,500`-Token Primer Budget):** Does it keep `AGENTS.dekker.md` strictly under `2,500` tokens, preserve literal `ripgrep` symbol searchability, and align with (or cleanly intercept via `DK-Txxx`) high-probability LLM priors?
8. **Gate 8 — Architectural Compression (Orthogonality Over Special Cases):** Can this be expressed by composing existing orthogonal primitives (`region` + `[BackingAttr]` + `columns` + `interface` + `claim`) in `Std` rather than adding a new core compiler construct?
