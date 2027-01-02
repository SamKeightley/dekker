# Dekker Master Research Portal

← [Dekker Documentation](../README.md) · [Architecture](../architecture.md) · [Implementation Plan](../IMPLEMENTATION_PLAN.md) · [Assurance Ledger](../assurance-ledger.md) · [ADR 0002 — Unify Binchkn into Dekker](../decisions/0002-unify-binchkn-into-dekker.md) · [Generated Core Primer (`AGENTS.dekker.md`)](../../AGENTS.dekker.md)

This portal indexes the four permanent research, specification, and unification tracks under `docs/research/` that govern Dekker's language design, cognitive ergonomics, formal verification laws, and shared multi-dialect compiler architecture.

> [!IMPORTANT]
> **Epistemic & Milestone Boundary:** Dekker ([`compiler/`](../../compiler/README.md), [`dekker1/`](../../dekker1/README.md), [`poc/`](../../poc/README.md)) remains the single authoritative target toolchain (`M1` `dekker0`, `M2` `dekker1`, and `M3` Tier 1 x86-64 integer demo are **Partial**; `M4` native self-compile is **Blocked** until full SMT, parallel runtime, and `dekker1` parity land; Tier 2 C23 is the primary active backend). Artifacts under `docs/research/` preserve empirical datasets, formal `LL(1)` specifications, semantic parity oracles, and staged unification blueprints rather than claiming all target capabilities are already live in `dekker0`/`dekker1`.

---

## 1. Permanent Research Tracks (`docs/research/`)

| Track | Scope & Primary Artifacts | Companion Code, Trials & Corpora |
| :--- | :--- | :--- |
| **[`language-study/`](./language-study/README.md)**<br/>*66-Language Comparative & Empirical Research Suite* | 10-volume monograph archive (`00`–`07`): Top 50 General (`01a`–`01c`), Top 20 C-Like & Frontier Systems (`02`), `1,980`-cell 30-Dimension Statistical Syntax Analysis (`03`), `100+` Empirical/fMRI/Eye-Tracking/PLT Studies (`04`), *Clean Code* Deconstruction & Next-Horizon Paradigms (`05`), Clean-Slate First-Principles Synthesis (`06`), and Unified Binchkn–Dekker–Verid Engineering Style (`07`). | [`data/syntax_corpus_66.json`](./language-study/data/syntax_corpus_66.json) · [`data/syntax_corpus_66.csv`](./language-study/data/syntax_corpus_66.csv) · [`scripts/run_syntax_statistics.py`](./language-study/scripts/run_syntax_statistics.py) |
| **[`binchkn/`](./binchkn/README.md)**<br/>*Binchkn (`Freeze 0.1` + `v3.0 Freeze 0.2`) Unification Baseline* | Governed by [`ADR 0002`](../decisions/0002-unify-binchkn-into-dekker.md): [`INDEX.md`](./binchkn/INDEX.md), normative [`SPEC.md`](./binchkn/SPEC.md) & `spec/01..11`, [`DEFERRED.md`](./binchkn/DEFERRED.md), $k=1$ `LL(1)` [`grammar/binchkn.ebnf`](./binchkn/grammar/binchkn.ebnf), all 24 reconciled v3.0 chapters (`monographs/00..23`), [`binchkn_v3_0_analytical_report.pdf`](./binchkn/binchkn_v3_0_analytical_report.pdf), reconciled 200-language census ([`data/exploratory_200_census_weights.csv`](./binchkn/data/exploratory_200_census_weights.csv)), `research-notes/01..08`, [`typechecks/FREEZE-02-CHECKER-SPEC.md`](./binchkn/typechecks/FREEZE-02-CHECKER-SPEC.md), and `rosetta-v3/01..07.bck`. | [`tests/conformance/binchkn/`](../../tests/conformance/binchkn/INDEX.md) · [`trials/binchkn/`](../../trials/binchkn/) |
| **[`verid/`](./verid/README.md)**<br/>*Verid Clean-Slate First-Principles Baseline* | Zero-C-bias clean-slate synthesis optimizing Cowan $\le 3$ working-memory chunking and $O(N)$ decidability: Phases 1–4 [`SPEC.md`](./verid/SPEC.md), mechanically verified `0`-conflict `LL(1)` (`k = 1`) [`grammar/verid.ebnf`](./verid/grammar/verid.ebnf) (`114` terminals, `186` non-terminals, `401` productions), and [`monographs/01-VERID-UNIFICATION-DELTA.md`](./verid/monographs/01-VERID-UNIFICATION-DELTA.md). | [`trials/verid/compiler/`](../../trials/verid/compiler/Cargo.toml) (`verid0`) · [`verid_ll1.py`](../../trials/verid/prototype/verid_ll1.py) · [`tests/conformance/verid/`](../../tests/conformance/verid/INDEX.md) |
| **[`unification/`](./unification/README.md)**<br/>*Tri-Unification & Shared Primary Backend Execution Blueprints* | Actionable post-`U0` engineering plans folding Binchkn `v3.0 Freeze 0.2` and Verid into Dekker without breaking the 3-stage `dekker2.c == dekker3.c` fixpoint: [`01`](./unification/01-BINCHKN-V3-SUPERIOR-SEMANTICS-INTO-DEKKER.md) Binchkn v3.0 superior semantics, [`02`](./unification/02-VERID-INTO-DEKKER-UNIFICATION-PLAN.md) Verid tri-unification plan, and [`03`](./unification/03-PRIMARY-BACKEND-INTEGRATION-PLAN.md) shared primary backend integration plan. | [`backend/`](../../backend/README.md) (`primary-ir`, `primary-c11`, `primary-bcast`, `tri-bridge`) · [`compiler/`](../../compiler/Cargo.toml) |

---

## 2. Research-to-Compiler Convergence Flow

```mermaid
flowchart LR
    LS["language-study/<br/>(66-Lang Syntax Matrix,<br/>100+ Cognitive/PLT Studies,<br/>8-Gate Change Rubric)"]
    BCK["binchkn/<br/>(Freeze 0.1 + v3.0 Freeze 0.2,<br/>@G Branded Links, in/inout Paths,<br/>5-Ring Std, 200-Lang Census)"]
    VD["verid/<br/>(0-Conflict k=1 LL(1),<br/>law forall, simulate, untrusted,<br/>Type.{...} Literals)"]
    UNI["unification/<br/>(01 Binchkn v3.0 Upgrades,<br/>02 Verid Tri-Unification,<br/>03 Primary Backend Merge)"]
    DK["Unified Dekker Toolchain<br/>(compiler/ + dekker1/ + poc/ + backend/<br/>dekker2.c == dekker3.c Fixpoint)"]

    LS --> BCK
    LS --> VD
    BCK --> UNI
    VD --> UNI
    LS --> UNI
    UNI --> DK
```

---

## 3. Deep-Link Directory by Track

### 3.1 Comparative & Empirical Research Suite ([`language-study/`](./language-study/README.md))

- [`00-master-research-atlas-and-dekker-roadmap.md`](./language-study/00-master-research-atlas-and-dekker-roadmap.md) — Executive synthesis across 66 languages, Tier A/B Dekker roadmap, and 8-Gate Change Rubric
- [`01a-top50-languages-01-to-17.md`](./language-study/01a-top50-languages-01-to-17.md) · [`01b-top50-languages-18-to-34.md`](./language-study/01b-top50-languages-18-to-34.md) · [`01c-top50-languages-35-to-50.md`](./language-study/01c-top50-languages-35-to-50.md) — Unabridged 7-section architectural profiles for Top 50 general languages
- [`02-top20-clike-and-frontier-systems.md`](./language-study/02-top20-clike-and-frontier-systems.md) — C-family genealogy, 21-language comparative matrices (`#C1..#C20` + Dekker), and modern C-replacement / verified systems profiles
- [`03-statistical-syntax-analysis-66-languages.md`](./language-study/03-statistical-syntax-analysis-66-languages.md) — `66 × 30` (`1,980`-cell) syntax statistics, Shannon consensus $C$, Cramér's $V$ couplings, and Jaccard distances ([`JSON`](./language-study/data/syntax_corpus_66.json) · [`CSV`](./language-study/data/syntax_corpus_66.csv))
- [`04-empirical-studies-cognition-and-theories.md`](./language-study/04-empirical-studies-cognition-and-theories.md) — Controlled RCTs, Atoms of Confusion, MIT fMRI Multiple-Demand studies, eye-tracking, and Cognitive Dimensions
- [`05-clean-code-deconstructed-and-dekker-audit.md`](./language-study/05-clean-code-deconstructed-and-dekker-audit.md) — Empirical audit of *Clean Code*, Four-Sympathy quality framework, 2027+ paradigms, and 7 Dekker design tensions
- [`06-first-principles-clean-slate-language-verid.md`](./language-study/06-first-principles-clean-slate-language-verid.md) — Zero-C-bias clean-slate derivation (`Verid`), impossibility ceilings, 36-row Evidence Matrix, and 6-language benchmark
- [`07-unified-binchkn-dekker-verid-style-and-backend.md`](./language-study/07-unified-binchkn-dekker-verid-style-and-backend.md) — Four-Tier Epistemic Candor Ledger, Twelve Constitutional Laws, clean-room `#![forbid(unsafe_code)]` Rust Stage-0 architecture, and shared primary backend governance

### 3.2 Binchkn Unification Baseline ([`binchkn/`](./binchkn/README.md))

- [`README.md`](./binchkn/README.md) & [`INDEX.md`](./binchkn/INDEX.md) — Consolidated `Freeze 0.1` + `v3.0 Freeze 0.2` baseline overview and full file manifest (governed by [`ADR 0002`](../decisions/0002-unify-binchkn-into-dekker.md))
- [`SPEC.md`](./binchkn/SPEC.md), `spec/01..11`, & [`DEFERRED.md`](./binchkn/DEFERRED.md) — Normative surface/core language specification chapters and explicit deferred-feature ledger
- [`grammar/binchkn.ebnf`](./binchkn/grammar/binchkn.ebnf) — Strict $k = 1$ `LL(1)` Clean C-Brace grammar
- `monographs/00..23` & [`binchkn_v3_0_analytical_report.pdf`](./binchkn/binchkn_v3_0_analytical_report.pdf) — Complete 24-chapter reconciled `v3.0` analytical monograph and compiled PDF report
- [`typechecks/FREEZE-02-CHECKER-SPEC.md`](./binchkn/typechecks/FREEZE-02-CHECKER-SPEC.md) — Executable 3-pass `Freeze 0.2` semantic checker judgments (`@G` brand confinement, saturating tombstones, second-class `in`/`inout` disjoint access paths, 3-layer `secret`)
- [`data/exploratory_200_census_weights.csv`](./binchkn/data/exploratory_200_census_weights.csv) & `research-notes/01..08` — Reconciled 200-language capability census and primary research notes
- `rosetta-v3/01..07.bck` & [`tests/conformance/binchkn/INDEX.md`](../../tests/conformance/binchkn/INDEX.md) — Canonical 7-program `.bck` Rosetta suite and positive/negative conformance corpus

### 3.3 Verid First-Principles Baseline ([`verid/`](./verid/README.md))

- [`SPEC.md`](./verid/SPEC.md) — Complete Phases 1–4 first-principles specification, 36-row Evidence Matrix, 8-Axis Bridge, Rosetta analysis, and Tombstone critique
- [`grammar/verid.ebnf`](./verid/grammar/verid.ebnf) — Mechanically verified `0`-conflict `LL(1)` (`k = 1`) EBNF grammar
- [`monographs/01-VERID-UNIFICATION-DELTA.md`](./verid/monographs/01-VERID-UNIFICATION-DELTA.md) — Shared `Freeze 0.2` invariants vs. Verid's 5 net-new contributions (`law { forall ... }`, `simulate`, `untrusted`, `Type.{ ... }` literals, unified `with [...]`)
- [`trials/verid/compiler/Cargo.toml`](../../trials/verid/compiler/Cargo.toml) & [`tests/conformance/verid/INDEX.md`](../../tests/conformance/verid/INDEX.md) — Zero-dependency `#![forbid(unsafe_code)]` Stage-0 Rust reference compiler (`verid0`) and `.vd` conformance/trap corpus

### 3.4 Tri-Unification & Shared Primary Backend ([`unification/`](./unification/README.md))

- [`README.md`](./unification/README.md) — Audited 4-codebase ground-truth matrix, phased rollout (`U0.5` $\to$ `U5`), and non-negotiable clean-room fixpoint invariants
- [`01-BINCHKN-V3-SUPERIOR-SEMANTICS-INTO-DEKKER.md`](./unification/01-BINCHKN-V3-SUPERIOR-SEMANTICS-INTO-DEKKER.md) — Reconciling `ADR 0002` (`v2.9`) with `v3.0 Freeze 0.2` across `dekker-dir`, `dekker-c23`, `poc/`, `std/`, and `dekker1/`
- [`02-VERID-INTO-DEKKER-UNIFICATION-PLAN.md`](./unification/02-VERID-INTO-DEKKER-UNIFICATION-PLAN.md) — Promoting `verid-front` to `dekker-verid-front` and landing Verid's 5 net-new capabilities across unified `DIR`
- [`03-PRIMARY-BACKEND-INTEGRATION-PLAN.md`](./unification/03-PRIMARY-BACKEND-INTEGRATION-PLAN.md) — Merging [`backend/`](../../backend/README.md) (`primary-ir`, `primary-c11`, `primary-bcast`, `tri-bridge`) into [`compiler/Cargo.toml`](../../compiler/Cargo.toml) while preserving `dekker2.c == dekker3.c`
