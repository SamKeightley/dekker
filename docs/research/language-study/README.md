# Dekker Programming Language Research Library

> **Scope:** Empirical, structural, syntactic, and theoretical 66-language research archive informing Dekker ([`../../../compiler/`](../../../compiler/), [`../../../dekker1/`](../../../dekker1/), [`../../../poc/`](../../../poc/), [`../../../std/`](../../../std/), [`../../README.md`](../../README.md)), sibling research archives under [`docs/research/`](../README.md) ([`../binchkn/README.md`](../binchkn/README.md), [`../verid/README.md`](../verid/README.md), [`../unification/README.md`](../unification/README.md)), clean-slate language trials ([`../../../trials/binchkn/`](../../../trials/binchkn/) and [`../../../trials/verid/`](../../../trials/verid/)), and the shared 3-language middle-end & dual C11/`BCAST` backend ([`../../../backend/`](../../../backend/)).

## Monograph Volumes

| Volume | File | Description |
| :--- | :--- | :--- |
| **00 — Master Atlas** | [`00-master-research-atlas-and-dekker-roadmap.md`](./00-master-research-atlas-and-dekker-roadmap.md) | Executive synthesis across all 66 languages, statistical findings, empirical studies, *Clean Code* deconstruction, clean-slate `Verid` counterfactual, and Dekker's Tier A/B roadmap + 8-Gate Change Rubric |
| **01a — Top 50 (#1–17)** | [`01a-top50-languages-01-to-17.md`](./01a-top50-languages-01-to-17.md) | Unabridged 7-section profiles: `Python, JavaScript, TypeScript, Java, C#, C, C++, Go, Rust, SQL, PHP, Swift, Kotlin, Ruby, Dart, R, MATLAB` |
| **01b — Top 50 (#18–34)** | [`01b-top50-languages-18-to-34.md`](./01b-top50-languages-18-to-34.md) | Unabridged 7-section profiles: `Julia, Scala, Bash, PowerShell, Lua, Perl, Objective-C, VB.NET, Delphi, Zig, Ada/SPARK, Fortran, COBOL, Haskell, Elixir, Erlang, Clojure` |
| **01c — Top 50 (#35–50)** | [`01c-top50-languages-35-to-50.md`](./01c-top50-languages-35-to-50.md) | Unabridged 7-section profiles: `F#, OCaml, Groovy, Assembly, Solidity, GDScript, Apex, Prolog, Common Lisp, Scheme/Racket, Smalltalk, APL, SystemVerilog, VHDL, D, Nim` |
| **02 — Top 20 C-Like & Frontier** | [`02-top20-clike-and-frontier-systems.md`](./02-top20-clike-and-frontier-systems.md) | C-family genealogy, 7 full 21-language comparative matrices (`#C1..#C20` + Dekker), and full profiles of `Odin, C3, Hare, Jai, Carbon, V, Mojo, Vale, Austral, Hylo, Cyclone, Cpp2, Koka, Dafny, Verus` |
| **03 — Syntax Statistics** | [`03-statistical-syntax-analysis-66-languages.md`](./03-statistical-syntax-analysis-66-languages.md) | Quantitative statistical study across `66` languages × `30` syntactic/semantic dimensions (`1,980` verified cells): frequency tables, Shannon consensus $C$, 1949–2026 era shifts, Cramér's $V$ couplings, and Jaccard distances |
| **04 — Empirical & Cognitive Science** | [`04-empirical-studies-cognition-and-theories.md`](./04-empirical-studies-cognition-and-theories.md) | 63 primary studies: Stefik & Siebert RCTs, 15 Atoms of Confusion, Glacier/Obsidian/Bronze trials, MIT fMRI Multiple-Demand network, eye-tracking, 14 Cognitive Dimensions, Parnas/Tofte-Talpin/Miller/Acton, Gil & Lalouche metric critique |
| **05 — Clean Code & Next Paradigms** | [`05-clean-code-deconstructed-and-dekker-audit.md`](./05-clean-code-deconstructed-and-dekker-audit.md) | Empirical deconstruction of *Clean Code* (30% validated / 70% refuted), Four-Sympathy Code Quality, Unison/Hazel/Koka/Granule/Choral/Flux, 5 novel 2027+ paradigms, 7 Dekker tensions, and 8-Gate Rubric |
| **06 — Clean-Slate `Verid` Synthesis** | [`06-first-principles-clean-slate-language-verid.md`](./06-first-principles-clean-slate-language-verid.md) | Zero-C-bias first-principles language synthesis (`Verid`), impossibility ceilings, 36-row Evidence Matrix, 8-Axis Bridge, `0`-conflict `LL(1)` EBNF proof, 5 Rosetta Stone programs, 6-language measured benchmark, and Tombstone critique |
| **07 — Unified Style, Backend & Binchkn v3.0 Archive** | [`07-unified-binchkn-dekker-verid-style-and-backend.md`](./07-unified-binchkn-dekker-verid-style-and-backend.md) | Four-Tier Epistemic Candor Ledger, Twelve Constitutional Laws, clean-room `#![forbid(unsafe_code)]` Stage-0 Rust discipline, Binchkn `Freeze 0.2` (`Link[T @G]`, second-class `in`/`inout` borrows, 5-Ring stdlib, `.bcki` outlines) cross-pollination into Dekker, shared 3-language [`../../../backend/`](../../../backend/) (`primary-ir`, `primary-c11`, `primary-bcast`, `tri-bridge`), and complete Binchkn v3.0 pre-archive manifest |

## Structured Data & Reproducible Scripts

- [`data/syntax_corpus_66.json`](./data/syntax_corpus_66.json) — Complete 66-language × 30-dimension validated JSON matrix
- [`data/syntax_corpus_66.csv`](./data/syntax_corpus_66.csv) — Flat tabular CSV export for external statistical analysis
- [`data/wave0_schema_and_roster.json`](./data/wave0_schema_and_roster.json) — Canonical enum schema and cohort assignments
- [`scripts/run_syntax_statistics.py`](./scripts/run_syntax_statistics.py) — Deterministic statistical analysis generator

## Sibling Research Archives ([`docs/research/`](../README.md))

- [`../README.md`](../README.md) — **Dekker Master Research Portal**: Unified index across all four permanent research tracks (`language-study/`, `binchkn/`, `verid/`, `unification/`)
- [`../binchkn/README.md`](../binchkn/README.md) — **Binchkn (`Freeze 0.1` + `v3.0 Freeze 0.2`) Unification Baseline**: Normative specification (`SPEC.md` & `spec/01..11`), `LL(1)` EBNF grammar, deferred-feature ledger, all 24 reconciled v3.0 monograph chapters (`monographs/00..23`) & PDF report, 200-language capability census, `Freeze 0.2` semantic checker specification, and `rosetta-v3/01..07.bck`
- [`../verid/README.md`](../verid/README.md) — **Verid Clean-Slate First-Principles Language Research**: Zero-C-bias `0`-conflict $k=1$ `LL(1)` language design, formal grammar, and Rosetta artifacts
- [`../unification/README.md`](../unification/README.md) — **Dekker–Binchkn–Verid Unification & Shared Backend Design**: Unified memory/effect/verification architecture and shared `primary-ir` / `primary-c11` / `primary-bcast` lowering specifications

## Companion Language Trials & Shared Primary Backend

- [`../../../trials/binchkn/`](../../../trials/binchkn/) — **Binchkn v3.0** (`Freeze 0.1 / 0.2` reconciled) experimental language archive: Clean C-Brace $k=1$ `LL(1)` parser, Python & `#![forbid(unsafe_code)]` Rust `Freeze 0.2` semantic checkers, 24-chapter monograph & PDF, 200-language census CSV, negative-trap `corpus/`, and `rosetta/01..07.bck`
- [`../../../trials/verid/`](../../../trials/verid/) — **Verid** clean-slate first-principles language workspace (`0`-conflict `LL(1)` prototype, `verid0` Stage-0 Rust compiler, grammar, and `.vd` Rosetta suite)
- [`../../../backend/`](../../../backend/) — **Shared 3-Language Primary Backend** (`primary-ir`, `primary-c11`, `primary-bcast`, `tri-bridge`) lowering Dekker (`.dk`), Binchkn (`.bck`), and Verid (`.vd`) through a unified Constitutional Verifier to Stage-A freestanding C11 and Stage-B 16-byte `BCAST` RVSDG
