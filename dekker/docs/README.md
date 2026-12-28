# Dekker Documentation

Welcome to the official **Dekker** documentation (Edition `2027`, Compiler `v0.4.1`). Stage 0/1 C23 bootstrap and a Tier 1 integer demo exist. `dekker0` now type-checks, traps overflow, fails closed in `prove`, and lowers working `T?`. Dekker Core remains incomplete: a full SMT solver, a parallel runtime, and `dekker1` `fmt`/`doc`/`DIR`/`T?` parity are still open. The documentation is organized into four distinct tracks following the structure of the Rust and C++ reference ecosystems:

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
- [Implementation Roadmap](ROADMAP.md) — Core vs. Profiles; M1–M3 partial, M4 blocked on finishing Core, M5 planned
- [Language Specification](dekker-v0.1-spec.md) — Normative Core grammar and semantics; Domain Extension Profiles remain architectural sketches
- [Architecture Rationale Essays](rationale/README.md) — Deep dives into SoA memory, safety without GC/borrow-checking, and systems language design lessons
- [Agent Bootstrap Primer (`AGENTS.dekker.md`)](../AGENTS.dekker.md) — Compact (`< 2,500` tokens) operational cheat sheet for AI coding agents
