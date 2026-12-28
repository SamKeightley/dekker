# Architecture Overview — Dekker

> Concise, high-signal map of Dekker's compiler pipeline, runtime substrate, boundaries, and invariants. Update this document whenever subsystem boundaries, backend contracts, or milestone status change.

## System Summary

Dekker is a deterministic systems programming language built around guard-paged Structure-of-Arrays (SoA) `region` memory, interprocedural column-effect concurrency, zero-trust `[ModulePolicy]`/`[Capability]` governance, and fail-closed SMT verification.

### Bootstrap & Compilation Pipeline

```text
.dk / dekker.toml
   │
   ▼
Stage 0: dekker0 (safe, zero-dep Rust 2021)
   ├── dekker-front  (lexer, SoA AST parser, diagnostics)
   ├── dekker-dir    (type checker, column effects, comptime, fmt, doc, policy/capability ceilings)
   ├── dekker-smt    (bounded fail-closed proof checker -> dekker.proofs.json)
   └── dekker-c23    (Tier 2 C11/C23 lowering + #line + --emit=c-lib .h ABI)
         │
         ▼  host C11/C23 compiler (Clang / GCC / MSVC) + poc/dekker_region.h
Stage 1: dekker1 (native .dk self-hosting compiler)
   ├── Tier 2 C23 fixpoint: dekker0 -> dekker1.c -> dekker1 -> dekker2.c -> dekker2 -> dekker3.c
   │                        (bit-exact gate: sha256(dekker2.c) == sha256(dekker3.c))
   └── Tier 1 x86-64 (experimental): dekker1/src/x64.dk -> PE32+ / ELF64 (integer demo subset only)
```

### Milestone Reality

- **M1 (`dekker0` Stage 0 Core) — Partial:** Type checking, `T?`, overflow traps, fail-closed `prove`, `variant region`, exhaustive `switch`, `dekker.toml` packages, and `--emit=c-lib` are live; a full `QF_BV`/`QF_LIA` SMT solver and multi-threaded `parallel`/`pipeline` runtime remain open.
- **M2 (`dekker1` Stage 1 Self-Hosting) — Partial:** Bit-exact 3-stage C23 fixpoint (`dekker2.c == dekker3.c`) passes in CI, while 31 differential parity gaps remain tracked in [`tests/conformance/xfail_dekker1.txt`](../tests/conformance/xfail_dekker1.txt).
- **M3 (Tier 1 Direct x86-64 Backend) — Partial:** [`dekker1/src/x64.dk`](../dekker1/src/x64.dk) emits standalone Windows PE32+ and Linux ELF64 executables for a small integer demo subset and fails closed outside it. **Tier 2 C23 is the real backend.**
- **M4 (`v1.0.0` Native Self-Compile) — Blocked:** Waiting on full SMT solver, parallel runtime, `dekker1` parity, and Tier 1 self-compile of `dekker1`. See [`docs/ROADMAP.md`](./ROADMAP.md).
- **Binchkn Unification (`U0`–`U6`, [ADR 0002](./decisions/0002-unify-binchkn-into-dekker.md)) — Foundation (`U0`) Only:** Phase `U0` establishes the unification ADR, unified roadmap, reference archive ([`docs/research/binchkn/README.md`](./research/binchkn/README.md)), and `DK-E328` (`E_LINK_FORGE`) unforgeable handle closure. Phases `U1`–`U6` (dual `.bck` `LL(1)` frontend, 16-byte `BCAST` RVSDG tier, Size-Class Polymorphism, 3-layer `secret`, 5-Ring `Std`, etc.) remain **planned/unimplemented**.

## Components & Boundaries

| Component | Location | Responsibility |
| :--- | :--- | :--- |
| **Stage 0 Compiler (`dekker0`)** | [`compiler/`](../compiler/Cargo.toml) | Rust 2021 workspace (`#![forbid(unsafe_code)]`, zero third-party deps) with 6 workspace crates: [`dekker-front`](../compiler/crates/dekker-front/) (lex/parse/SoA AST/diagnostics), [`dekker-dir`](../compiler/crates/dekker-dir/) (DIR IR, type/effect/comptime/policy verification, canonical `fmt`, `doc`, SHA-256), [`dekker-smt`](../compiler/crates/dekker-smt/) (bounded fail-closed prover), [`dekker-c23`](../compiler/crates/dekker-c23/) (Tier 2 C23 emitter & C-lib ABI), [`dekker-cli`](../compiler/crates/dekker-cli/) (CLI driver, `spec --agent`, `fix`), and [`fuzz-smoke`](../compiler/fuzz-smoke/) (deterministic fuzz smoke tests), plus standalone libFuzzer harness [`compiler/fuzz/`](../compiler/fuzz/). |
| **Stage 1 Native Compiler (`dekker1`)** | [`dekker1/`](../dekker1/) | Self-hosting native `.dk` compiler composed of 12 modules under [`dekker1/src/`](../dekker1/src/): `token.dk`, `lexer.dk`, `ast.dk`, `parser.dk`, `dir.dk`, `smt.dk`, `c23.dk`, `x64.dk`, `fmt.dk`, `doc.dk`, `diag.dk`, and `main.dk`. Uses `region` + `SliceRange<R>` with zero `malloc`. |
| **Guard-Paged C11/C23 Runtime** | [`poc/`](../poc/README.md) | Zero-`malloc` Tier 2 runtime substrate: [`dekker_region.h`](../poc/dekker_region.h) (virtual-memory guard-paged SoA allocator, 32-bit `DkId`, `[Tmr]` voting) plus 7 companion headers (`dekker_region_par.h`, `dekker_tasks.h`, `dekker_hardening.h`, `dekker_interned.h`, `dekker_compress.h`, `dekker_replay.h`, `dekker_sandbox.h`) and standalone C verification/benchmark tests. |
| **Standard Library (`std/`)** | [`std/`](../std/) | 6 capability-free native `.dk` packages (`core`, `collections`, `math_dekker`, `formats`, `autodiff`, `crdt`), each split into `src/` implementation and `verify/` proof/test suites. |
| **Showcase Applications** | [`showcase/`](../showcase/) | 3 multi-module reference apps exercising regions, effects, wire parsing, and verification: [`multicore_ecs`](../showcase/multicore_ecs/), [`order_matching`](../showcase/order_matching/), and [`zero_cve_parser`](../showcase/zero_cve_parser/). |
| **Conformance & Differential Harness** | [`tests/conformance/`](../tests/conformance/) · [`scripts/conformance.py`](../scripts/conformance.py) | Differential `.dk` corpus (`pass/`, `compile_fail/`, `prove_pass/`, `prove_fail/`, `run_output/`, `budgets/`) executed across `dekker0` and `dekker1` (with explicit Stage 1 gaps tracked in [`xfail_dekker1.txt`](../tests/conformance/xfail_dekker1.txt); `XPASS` fails CI), plus reference conformance corpora in [`tests/conformance/binchkn/`](../tests/conformance/binchkn/INDEX.md) and [`tests/conformance/verid/`](../tests/conformance/verid/INDEX.md) feeding planned Phases `U1`–`U6`. |
| **Shared Primary Backend Prototype (`backend/`)** | [`backend/`](../backend/README.md) | Standalone `#![forbid(unsafe_code)]`, zero-dep Rust incubation workspace prototyping the shared 3-language middle-end/backend for planned Phases `U1`–`U6` (isolated from `dekker0`/`dekker1`): `primary-ir` (12-law constitutional gate), Stage-A `primary-c11` (freestanding C11/C23 emitter), Stage-B `primary-bcast` (16-byte flat RVSDG lowering & interpreter), and `tri-bridge` (`.dk`/`.bck`/`.vd` differential parity harness). |
| **Language Trials & Research Library (`trials/`, `docs/research/`, `library/`)** | [`trials/`](../trials/README.md) · [`docs/research/`](./research/README.md) · [`library/`](../library/README.md) | Reference and incubation workspaces feeding planned Phases `U1`–`U6` without coupling to production `compiler/` or `dekker1/`: Binchkn v3.0 (`Freeze 0.1`/`0.2`) and clean-slate `Verid` `LL(1)` trials, the 66-language empirical/statistical study (`1,980`-cell syntax dataset), and tri-unification engineering blueprints. |
| **Tooling & Benchmarks** | [`tools/`](../tools/) · [`benchmarks/eval50/`](../benchmarks/eval50/) | Zero-dep Python 3 tooling (`test_runner/`, `lsp/`, `mcp/`, `bindgen/`, `import_c/`, `debug/`, `packet/`, `playground/`, `supply_chain/`, `bench/`, `templates/`) and the `eval50/` benchmark suite. |

## Key Invariants & Contracts

1. **Clean-Room Deterministic Stage 0:** `compiler/` enforces `#![forbid(unsafe_code)]` (except standalone `compiler/fuzz/`), zero external Rust crates, and `BTreeMap`/`BTreeSet` ordered structures so diagnostics, IR, and emitted C are deterministic across platforms.
2. **Zero-`malloc` Guard-Paged SoA Runtime:** `dekker1/` and `poc/` never call `malloc`/`free`. Regions reserve virtual address space (`VirtualAlloc` / `mmap`) with permanent `>= 64 KiB` unmapped guard gaps isolating metadata, each SoA column, and each `[Tmr]` replica bank; handles pack a 22-bit slot index and 10-bit generation epoch (`0` = `DK_ID_NONE`); `[Tmr]` reads apply branchless majority voting `(a & b) | (b & c) | (a & c)`.
3. **Fail-Closed Verification:** `dekker0 prove` (`--mode=release`, default) fails closed on unproved or unknown obligations and emits `dekker.proofs.json`; `--mode=dev` permits checked runtime traps. Arithmetic lowers with Law 8 overflow traps unless proved safe or explicitly wrapping/saturating.
4. **Zero-Trust Capability Governance:** Ambient authority is forbidden. Modules declare `[ModulePolicy(...)]` and `[Capability(...)]` attributes, and `dekker.toml` enforces dependency capability ceilings (`DK-E702`..`DK-E705`).
5. **Bit-Exact 3-Stage C23 Fixpoint & Strict C Hygiene:** Emitted C must compile warning-free (`-std=c11 -Wall -Wextra -Wpedantic -Werror` on Clang/GCC; `/std:c11` on MSVC) and satisfy byte-identical self-compilation (`dekker2.c == dekker3.c`).
6. **Generated Agent Primer CI Gate:** [`AGENTS.dekker.md`](../AGENTS.dekker.md) is compiler-generated from live lexer, builtin, diagnostic, and policy tables; CI enforces byte-for-byte parity and `< 2,500` tokens via `dekker0 spec --agent --check`.
7. **Repository Encoding & Hash Format:** The repository uses standard 40-character Git SHA-1 object hashes (see [ADR 0001](./decisions/0001-sha1-history-rebuild-and-interlinked-baseline.md)), and `.gitattributes` enforces strict LF (`\n`) line endings required by `dekker0 fmt --check` and `spec --agent --check`.

## External Integrations & Toolchain Boundaries

Dekker has no runtime databases, network services, or third-party package registries in its compiler core. Its external interfaces are strictly bounded to host toolchains and OS primitives:

- **Host C11/C23 Compiler (Tier 2):** Clang, GCC, or MSVC compiles emitted `.c` files against `poc/` headers (including `--emit=c-lib` static libraries and `.h` ABI headers for C/C++/Rust/C# callers).
- **OS Virtual Memory & Threading:** `VirtualAlloc`/`VirtualFree` on Windows and `mmap`/`munmap` (+ POSIX threads) on Linux/macOS back guard-paged region reservation and commit.
- **Bootstrap & Test Toolchains:** Stable Rust 2021 (`cargo`, `clippy`) builds `dekker0`; Python 3 stdlib runs `scripts/conformance.py` and `tools/test_runner/dekker_test.py`; optional external `z3` may be invoked for extended SMT checks where configured.

## Deep Subsystem Specs

- [Memory Inventions (M1–M24)](./architecture/01-memory-inventions-m1-m24.md) — guard-paged SoA layout, epoch handles, compaction, and `[Tmr]` architecture.
- [Tier 1 SSA / LIR Spec](./architecture/02-tier1-ssa-lir-spec.md) — direct x86-64 lowering design and executable emission target.
- [Operational Semantics & Soundness](./architecture/03-operational-semantics-and-soundness.md) — formal typing, effect, and fail-closed verification semantics.
- [Dekker v0.1 Language Specification](./dekker-v0.1-spec.md) — full Core and post-v1.0 Domain Extension Profile grammar and rules.
- [Implementation Roadmap](./ROADMAP.md) — Core self-hosting bar vs. Domain Extension Profiles and milestone exit gates.
- [Research & Unification Archive](./research/README.md) — master index of the [66-Language Study](./research/language-study/README.md), [Tri-Unification Blueprints](./research/unification/README.md), and incubation baselines feeding planned Phases `U1`–`U6`.
- [Binchkn Research Archive](./research/binchkn/README.md) — archived `Freeze 0.1` + `v3.0 Freeze 0.2` `LL(1)` specification, 24 monographs, and 200-language census folded into Dekker via [ADR 0002](./decisions/0002-unify-binchkn-into-dekker.md) (`U0` foundation landed; `U1`–`U6` planned).
- [Verid Clean-Slate Baseline](./research/verid/README.md) — zero-C-bias `k = 1` `LL(1)` first-principles specification, Rosetta suite, and [Verid Unification Delta](./research/verid/monographs/01-VERID-UNIFICATION-DELTA.md) (`U1`–`U6` planned).
- [Assurance Ledger](./assurance-ledger.md) — threat model, attack-surface coverage matrix, accepted risks, and audit sign-off log.

## Decision History

Significant architectural, language-semantic, ABI, and tooling choices are recorded as ADRs under [`docs/decisions/`](./decisions/0000-template.md):

- [ADR 0001 — SHA-1 Repository Rebuild & Interlinked Baseline](./decisions/0001-sha1-history-rebuild-and-interlinked-baseline.md)
- [ADR 0002 — Unify Binchkn into Dekker](./decisions/0002-unify-binchkn-into-dekker.md)
