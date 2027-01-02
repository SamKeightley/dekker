# Dekker

> **Deterministic, faster-than-C systems programming language built on guard-paged Struct-of-Arrays Memory Regions, column-effect concurrency, zero-trust capabilities, embedded SMT proofs, and a self-hosting native compiler with direct x86-64 code generation.**

**Dekker** is a statically compiled systems language operating between Assembly and C. Named in honor of Dutch mathematician **Theodorus Dekker**—creator of *Dekker's algorithm* (the first provably correct mutual exclusion algorithm) and *Dekker's arithmetic* (exact error-free floating-point splitting)—Dekker stands in the industrial lineage of **Pascal**, **Ada**, and **Haskell**.

Stage 0 (`dekker0`) is the **frozen reference oracle** (Phases 0–3 complete), and Stage 1 (`dekker1`) has completed Phase 4 full Core/tooling parity (`165/165` conformance PASS, `0` XFAILs) plus Phase `P5.1`–`P5.3` across a **45-module** native `.dk` DAG (`BCAST` RVSDG, SSA `LIR`, LIR optimizer, and linear-scan register allocator + `[RegCall]`). **Tier 2 C23 remains the active backend** for full Core programs; M4 (`v1.0.0` native self-compile) stays blocked on `P5.4`–`P5.8` (zero-C native runtime, full x86-64/ARM64/WASM emitters, and native 3-stage fixpoint).

| Status | Milestone | Highlights |
|---|---|---|
| **Frozen Reference Oracle** | **M1 — Stage 0 Bootstrap (`dekker0`)** | Phases 0–3 complete: zero-dependency `#![forbid(unsafe_code)]` Rust reference oracle with dual `.dk`/`.bck` frontends, `DIR` (`M1`–`M24` memory/effect engine), builtin CDCL(T) `QF_BV`/`QF_LIA` prover, `fmt`/`view`/`doc`, Tier 2 C23 + `--emit=c-lib`, and static work-stealing runtime. |
| **Phase 4 Complete** | **M2 — Self-Hosting (`dekker1`)** | `165/165` Stage 1 conformance PASS (`0` XFAILs): 45 native `.dk` modules (zero `malloc`), dual `.dk`/`.bck` + `Dyn` frontends, native CDCL(T) prover, AST `fmt`/`view`, DIR-backed `doc`, and bit-exact 3-stage C23 fixpoint (`sha256(dekker2.c) == sha256(dekker3.c)`). |
| **Partial (`P5.1`–`P5.3` live)** | **M3 — Tier 1 Direct x86-64 (`v0.4.x`)** | `BCAST` RVSDG (`bcast*.dk`), flat SoA SSA `LIR` (`lir*.dk`), LIR optimizer (`opt*.dk`), and deterministic linear-scan register allocator + `[RegCall]` (`regalloc*.dk`) are live; `x64.dk` emits PE32+/ELF64 for the scalar integer subset while Tier 2 C23 remains the active backend. |
| **Blocked (`P5.4`–`P5.8`)** | **M4 — `v1.0.0` Native Tooling** | Archive `dekker0` and Tier 1 self-compile `dekker1` once zero-C native runtime (`P5.4`), full x86-64/ARM64/WASM emitters (`P5.5`–`P5.6`), self-verification/budgets (`P5.7`), and native 3-stage fixpoint (`P5.8`) land. |

---

## Documentation

Browse the complete documentation portal in [`docs/README.md`](docs/README.md):

- **Learn Dekker ([The Guide](docs/guide/01-getting-started.md)):** [Getting Started](docs/guide/01-getting-started.md) · [Regions & Handles](docs/guide/02-regions-and-handles.md) · [Errors & Contracts](docs/guide/03-errors-and-contracts.md) · [Concurrency & Pipelines](docs/guide/04-concurrency-and-pipelines.md) · [Formal Verification](docs/guide/05-formal-verification.md)
- **Language Reference ([Normative](docs/reference/lexical-and-grammar.md)):** [Lexical, Grammar & `fmt`](docs/reference/lexical-and-grammar.md) · [Types & Memory Model](docs/reference/types-and-memory.md) · [Effects & Concurrency](docs/reference/effects-and-concurrency.md) · [Verification & Policy](docs/reference/verification-and-policy.md) · [Diagnostics Index](docs/reference/diagnostics.md)
- **Toolchain ([Manual](docs/toolchain/cli-reference.md)):** [CLI Reference](docs/toolchain/cli-reference.md) · [`dekker.toml` Manifest](docs/toolchain/manifest-format.md) · [Tier 1 & Tier 2 Backends](docs/toolchain/backends.md)
- **Design & Planning:** [Roadmap](docs/ROADMAP.md) · [Architecture Rationale](docs/rationale/README.md) · [AI Agent Primer (`AGENTS.dekker.md`)](AGENTS.dekker.md) · [Full Spec Draft](docs/dekker-v0.1-spec.md)
- **Research & Unification ([Archive](docs/research/README.md)):** [66-Language Study & Syntax Dataset](docs/research/language-study/README.md) · [Binchkn v3.0 Baseline](docs/research/binchkn/README.md) · [Verid Clean-Slate Baseline](docs/research/verid/README.md) · [Tri-Unification Blueprints](docs/research/unification/README.md) · [ADR 0002](docs/decisions/0002-unify-binchkn-into-dekker.md)

---

## Quickstart

```bash
cd compiler

# Run Rust workspace tests & strict Clippy lints
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

# Format check, SMT prove, generate HTML API docs, and execute an example
cargo run --bin dekker0 -- fmt --check examples/ledger.dk ../dekker1/dekker.toml
cargo run --bin dekker0 -- prove examples/ledger.dk
cargo run --bin dekker0 -- doc examples/ledger.dk --format=html -o target/doc/ledger
cargo run --bin dekker0 -- run examples/ledger.dk
```

### Self-Hosting Fixpoint & Tier 1 Integer Demo

```bash
# 1. Stage 0 -> Stage 1 -> Stage 2 == Stage 3 bit-exact C23 fixpoint (native .dk modules)
cargo run --bin dekker0 -- build ../dekker1/dekker.toml -o /tmp/dekker1.c
clang -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -I ../poc /tmp/dekker1.c -o /tmp/dekker1
/tmp/dekker1 build-pkg ../dekker1/dekker.toml /tmp/dekker2.c
clang -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -I ../poc /tmp/dekker2.c -o /tmp/dekker2
/tmp/dekker2 build-pkg ../dekker1/dekker.toml /tmp/dekker3.c
cmp /tmp/dekker2.c /tmp/dekker3.c

# 2. Tier 1 Direct x86-64 compilation of the integer demo (zero external C compiler)
/tmp/dekker2 build-elf examples/native_x64.dk /tmp/native_x64   # or `build-pe ... .exe` on Windows
chmod +x /tmp/native_x64 && /tmp/native_x64
```

C23 (`dekker0 run` / `dekker1 build`) is the backend for Core language programs. Tier 1 currently covers the integer demo subset.

---

## Repository Layout

| Path | Description |
|---|---|
| [`compiler/`](compiler/) | Stage 0 Rust frozen reference oracle workspace (`dekker-front`, `dekker-dir`, `dekker-smt`, `dekker-c23`, `dekker-cli`) + runnable examples |
| [`dekker1/`](dekker1/) | Stage 1 self-hosting compiler written 100% in native `.dk` (45 SoA modules, zero `malloc`, `BCAST`/`LIR`/`opt`/`regalloc` + Tier 2 C23 + Tier 1 x86-64 subset) |
| [`poc/`](poc/) | Guard-paged SoA Region & `[Tmr]` C23 runtime (`dekker_region.h`), 10 companion headers, 11 `test_*.c` harnesses, and AoS vs. SoA benchmark |
| [`std/`](std/) | Pure native Dekker standard library modules (`core`, `formats`, `math`, etc.) |
| [`showcase/`](showcase/) | End-to-end native `.dk` reference applications (`multicore_ecs`, `zero_cve_parser`, etc.) |
| [`tests/`](tests/) | Declarative differential conformance suite (`tests/conformance/`, `365/365` PASS, `0` Stage 1 XFAILs) and Binchkn `.bck` corpus |
| [`tools/`](tools/) | Zero-dependency Python tooling (`test_runner/dekker_test.py`, `packet/`, etc.) |
| [`ulsc/`](ulsc/README.md) | Universal Language Syntax Corpus (`ulsc/`) and comparative grammar benchmarks |
| [`library/`](library/README.md) | Deep-dive comparative programming-language research volumes (`00`–`06`) |
| [`docs/`](docs/) | Guide, Language Reference, Toolchain Manual, Diagnostic Index, Rationale, Assurance Ledger, and Roadmap |
| [`backend/`](backend/README.md) | Standalone `#![forbid(unsafe_code)]` Rust primary-backend prototype (`primary-ir`, Stage-A `primary-c11`, Stage-B 16-byte `primary-bcast` RVSDG, `tri-bridge`) incubating planned Phases `U1`–`U6` |
| [`trials/`](trials/README.md) | Isolated clean-slate language design trials (`binchkn/` v3.0 `Freeze 0.1`/`0.2` and `verid/` zero-C-bias `LL(1)`) informing planned unification |
| [`docs/research/`](docs/research/README.md) | Empirical 66-language study (`1,980`-cell syntax dataset), Binchkn & Verid reference baselines, and tri-unification blueprints |

## License

Licensed under the **MIT License**. See [`LICENSE`](LICENSE) for details.
