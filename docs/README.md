# Dekker Documentation

Welcome to the official **Dekker** documentation (Edition `2027`, Compiler `v0.4.1`). Stage 0 (`dekker0`) is the **frozen reference oracle** (M1, Phases 0–3 complete), and Stage 1 (`dekker1`, 45 native `.dk` modules) has completed Phase 4 Core/tooling parity (M2: `165/165` Stage 1 conformance PASS, `0` XFAILs, native CDCL(T) SMT prover, `fmt`/`view`/`doc`) plus Phase `P5.1`–`P5.3` (`BCAST` RVSDG, SSA `LIR`, LIR optimizer, linear-scan register allocator + `[RegCall]`). Tier 2 C23 remains the active backend; M4 (`v1.0.0` native self-compile) is blocked on `P5.4`–`P5.8`. The documentation is organized into five distinct tracks following the structure of the Rust and C++ reference ecosystems:

## 1. The Dekker Guide (Tutorials)
Progressive, example-driven chapters for learning Dekker from first principles:
- [01 — Getting Started](guide/01-getting-started.md) — Toolchains (`dekker0` & `dekker1`), canonical file anatomy, and running your first program
- [02 — Regions, Handles & Zero-Heap Memory](guide/02-regions-and-handles.md) — SoA `region`s, 32-bit epoch `Id<R>`, `variant region`, `SliceRange<R>`, `Text`, and `Arena.Scratch`
- [03 — Error Handling & Design-by-Contract](guide/03-errors-and-contracts.md) — Register-packed `T ! E`, `?` propagation, `is ok`/`is err`, `requires`, and `ensures`
- [04 — Column-Effect Concurrency & Pipelines](guide/04-concurrency-and-pipelines.md) — `columns`/`include`, static `interface`/`implement`, race-free `parallel`, Kahn `pipeline` DAGs, and fused `query |>`
- [05 — Formal Verification & Policy Gates](guide/05-formal-verification.md) — `[ModulePolicy]`, Law 7 capabilities, two-speed verification (`dev` vs. `release`), and `dekker.proofs.json`

## 2. The Dekker Language Reference (Normative)
Concise, normative technical specifications for implementers and systems engineers:
- [Lexical Structure, Grammar & Formatting](reference/lexical-and-grammar.md) — Tokens, `//!`/`///` doc comments, formal EBNF, BODMAS + partial-precedence rules, and the 100-character `dekker fmt` style specification
- [Type System & Memory Model](reference/types-and-memory.md) — Primitive widths, ABI layout guarantees, guard-paged SoA regions, epoch handles, and `[Tmr]` voting
- [Effects & Concurrency](reference/effects-and-concurrency.md) — Interprocedural `R`/`W`/`S` column effects, conflict rules (`DK-E501`), Kahn wave scheduling, and zero-`S(R)` static epoch elision
- [Verification, Security & Policy](reference/verification-and-policy.md) — `[ModulePolicy]`, capability enforcement (`DK-E701`–`DK-E706`), SMT obligations, and anti-abuse rules (`DK-E910`–`DK-E911`)
- [Diagnostic Code Index (`DK-T*` & `DK-E*`)](reference/diagnostics.md) — Complete error index with failing snippets, compiler diagnostics, and canonical fixes

## 3. The Dekker Toolchain Manual
Command-line reference, package manifests, compiler guides, and code generation backends:
- [CLI Reference](toolchain/cli-reference.md) — `check`, `fmt`, `doc`, `prove`, `context`, `build`, `run`, `build-pkg`, `build-pe`, `build-elf`
- [Package Manifest Format (`dekker.toml`)](toolchain/manifest-format.md) — Multi-module resolution, dependency capability ceilings, and zero build-script guarantees
- [Codegen Backends](toolchain/backends.md) — Tier 1 Direct x86-64 (PE32+ / ELF64) vs. Tier 2 Strict C23 and `--emit=c-lib` C ABI interop
- [Stage 1 Native Compiler (`dekker1`)](../dekker1/README.md) · [Stage 0 Bootstrap Compiler (`dekker0`)](../compiler/README.md) · [Guard-Paged Region Runtime PoC](../poc/README.md)

## 4. Architecture, Rationale & Roadmap
- [Implementation Roadmap](ROADMAP.md) — Core vs. Profiles; M1 Frozen Reference Oracle, M2 Phase 4 Complete (`165/165` PASS), M3 `P5.1`–`P5.3` live, M4 blocked on `P5.4`–`P5.8`, M5 planned
- [Language Specification](dekker-v0.1-spec.md) — Normative Core grammar and semantics; Domain Extension Profiles remain architectural sketches
- [Architecture Rationale Essays](rationale/README.md) — Deep dives into SoA memory, safety without GC/borrow-checking, and systems language design lessons
- [Agent Bootstrap Primer (`AGENTS.dekker.md`)](../AGENTS.dekker.md) — Compact (`< 2,500` tokens) operational cheat sheet for AI coding agents

## 5. Research Library & Language Unification Baselines
Empirical language studies, archived clean-slate baselines, and unification blueprints feeding planned Phases `U1`–`U6` (Phase `U0` foundation landed; `U1`–`U6` remain planned):
- [Research Archive Overview](research/README.md) — Master index of Dekker's empirical language studies and unification baselines
- [66-Language Empirical & Statistical Study](research/language-study/README.md) — Top 50 general + Top 20 C-like + frontier systems profiles, 1,980-cell syntax dataset, cognitive/fMRI/Clean-Code synthesis, and 8-Gate Change Rubric
- [Binchkn Unification Baseline (`Freeze 0.1` + `v3.0 Freeze 0.2`)](research/binchkn/README.md) — Reconciled `LL(1)` grammar, 24 architectural monographs (`00`–`23`), v3.0 report PDF, and 200-language census ([ADR 0002](decisions/0002-unify-binchkn-into-dekker.md))
- [Verid Clean-Slate First-Principles Baseline](research/verid/README.md) — Zero-C-bias `LL(1)` (`k = 1`) grammar, Rosetta specs, and [Verid Unification Delta](research/verid/monographs/01-VERID-UNIFICATION-DELTA.md)
- [Tri-Unification & Primary Backend Blueprints](research/unification/README.md) — File-and-line engineering maps for folding Binchkn v3.0, Verid, and [`backend/`](../backend/README.md) into Dekker
