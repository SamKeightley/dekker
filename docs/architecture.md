# Architecture Overview — Dekker

> Concise, high-signal map of Dekker's compiler pipeline, runtime substrate, boundaries, and invariants. Update this document whenever subsystem boundaries, backend contracts, or milestone status change.

## System Summary

Dekker is a deterministic systems programming language built around guard-paged Structure-of-Arrays (SoA) `region` memory, interprocedural column-effect concurrency, zero-trust `[ModulePolicy]`/`[Capability]` governance, and fail-closed SMT verification.

### Bootstrap & Compilation Pipeline

```text
.dk / .bck / dekker.toml
   │
   ▼
Stage 0: dekker0 (safe, zero-dep Rust 2021)
   ├── dekker-front  (dual .dk + k=1 LL(1) .bck lexers/parsers, shared SoA AST, DK-E* <-> E_* diagnostics)
   ├── dekker-dir    (type & Freeze 0.2 checker, column effects, comptime, fmt/view/outline, doc, policy & MaxSolverMs ceilings)
   ├── dekker-smt    (SSA WP VCGen, Tier-0 QF_LIA wire bounds, CDCL(T) QF_BV/Octagon/Simplex solver, summaries, Liquid-Types, [MaxUlp], proof cache -> dekker.proofs.json)
   └── dekker-c23    (Tier 2 C11/C23 lowering + [AutoF64x2] TwoSum/TwoProd f64x2 + secret volatile zeroize + #line + --emit=c-lib .h ABI)
         │
         ▼  host C11/C23 compiler (Clang / GCC / MSVC) + poc/dekker_region.h
Stage 1: dekker1 (45 native .dk modules; dual .dk/.bck parity & 0 XFAILs)
   ├── Tier 2 C23 fixpoint: dekker0 -> dekker1.c -> dekker1 -> dekker2.c -> dekker2 -> dekker3.c
   │                        (bit-exact gate: sha256(dekker2.c) == sha256(dekker3.c))
   └── Tier 1 native pipeline (in progress): DIR -> 16B BCAST RVSDG -> SoA SSA LIR -> opt -> regalloc
                                             (P5.1-P5.3 live; P5.4-P5.8 native runtime & emitters open; x64.dk demo subset only)
```

### Milestone Reality

- **M1 (`dekker0` Stage 0 Core) — Frozen Reference Oracle:** Type checking, `T?`, overflow traps, dual `.dk`/`.bck` Freeze 0.2 frontend (`U1`), SSA WP VCGen + Tier-0 `QF_LIA`/Octagon wire bounds (`P3.2`/`U2`), zero-dep builtin CDCL(T) `QF_BV` + Octagon + Dual Simplex `QF_LIA` solver (`P3.3`), compositional summaries + Liquid-Types (`F6`) + `[MaxUlp]`/`[AutoF64x2]` (`F20`) + proof cache (`P3.4`), proof-unlocked trap elision/superopt/`verify equivalence`/guided fuzz (`P3.5`), and runnable counterexamples + static WCMC + `DKMETA01` RFC-6962 `.dmeta` Merkle chains (`P3.6`) are live. Stage 0 is frozen as the Core reference oracle until M4 archives it.
- **M2 (`dekker1` Stage 1 Self-Hosting) — Phase 4 Exit Gate Passed (`P4.1`–`P4.5`):** `165/165` Stage 1 conformance PASS (`0` XFAILs in [`tests/conformance/xfail_dekker1.txt`](../tests/conformance/xfail_dekker1.txt)), native CDCL(T) SMT self-verification, byte-for-byte `fmt`/`view`/`doc` parity, and Clang `-Werror` + MSVC `/std:c11` cross-compiler 3-stage bit-exact C23 fixpoint (`dekker2.c == dekker3.c`) pass.
- **M3 (Tier 1 Direct Native Backend) — Partial (`P5.1`–`P5.3` Live; `P5.4`–`P5.7` Open):** `dekker1` lowers all 45 modules through 16-byte `BCAST` RVSDG, verified SoA SSA `LIR`, `opt.dk`, and linear-scan `regalloc.dk` (`[RegCall]`). Direct PE32+/ELF64 emission in [`dekker1/src/x64.dk`](../dekker1/src/x64.dk) still covers only the integer demo subset and fails closed outside it until `P5.4`–`P5.6` land. **Tier 2 C23 remains the real backend.**
- **M4 (`v1.0.0` Native Self-Compile) — Blocked:** Waiting on `P5.4`–`P5.8` (zero-C native runtime, full x86-64/ARM64/WASM emitters, `--verify-codegen`, and zero-C 3-stage native fixpoint). See [`docs/ROADMAP.md`](./ROADMAP.md) and [ADR 0003](./decisions/0003-three-phase-dekker-hardware-proof-and-ulsc.md).
- **Binchkn Unification (`U0`–`U6`, [ADR 0002](./decisions/0002-unify-binchkn-into-dekker.md)) — `U0`–`U3` & `U4` (`BCAST`/LIR/`Dyn`) Live; Remaining `U4`–`U6` Planned:** Phases `U0`–`U2` landed in `dekker0`, `U3` landed across `dekker1` (`P4.1`–`P4.5`), and `P5.1` landed 16B `BCAST` RVSDG + bounded `Dyn<Proto, @G>` in `dekker1`. Remaining `U4` (`CF=1` ABI, `--ct-isa`), `U5` (Phase 6), and `U6` (Phases 7–8) remain **planned**.

## Components & Boundaries

| Component | Location | Responsibility |
| :--- | :--- | :--- |
| **Stage 0 Compiler (`dekker0`)** | [`compiler/`](../compiler/Cargo.toml) | Rust 2021 workspace (`#![forbid(unsafe_code)]`, zero third-party deps) with 6 workspace crates: [`dekker-front`](../compiler/crates/dekker-front/) (dual `.dk`/`.bck` lex/parse, shared SoA AST, `DK-E*` <-> `E_*` diagnostics), [`dekker-dir`](../compiler/crates/dekker-dir/) (DIR IR, type/Freeze 0.2/effect/comptime/policy verification, `MaxSolverMs` ceilings, canonical `fmt`/`--convert`/`--heal`, `view`, `.bcki` `outline`, `doc`, SHA-256), [`dekker-smt`](../compiler/crates/dekker-smt/) (SSA WP VCGen, Tier-0 `QF_LIA`/Octagon wire bounds, zero-dep CDCL(T) `QF_BV`/Octagon/Simplex solver, compositional summaries, Liquid-Types, `[MaxUlp]`, incremental proof cache), [`dekker-c23`](../compiler/crates/dekker-c23/) (Tier 2 C23 emitter, `[AutoF64x2]` `TwoSum`/`TwoProd` `f64x2` promotion, `secret` volatile zeroize & C-lib ABI), [`dekker-cli`](../compiler/crates/dekker-cli/) (CLI driver, `outline`, `view`, `--hole-json`, `--agent-diag`, `spec --agent`, `fix`), and [`fuzz-smoke`](../compiler/fuzz-smoke/) (deterministic fuzz smoke tests), plus standalone libFuzzer harness [`compiler/fuzz/`](../compiler/fuzz/). |
| **Stage 1 Native Compiler (`dekker1`)** | [`dekker1/`](../dekker1/) | Self-hosting native `.dk` compiler (45 forward-only DAG modules under [`dekker1/src/`](../dekker1/src/)): dual `.dk`/`.bck` frontends, `DIR`, `DKMETA01`/manifest, native CDCL(T) SMT prover, full Tier-2 C23 backend, AST `fmt`/`view`, DIR `doc`, `16B BCAST` RVSDG, verified SoA SSA `LIR`, `opt`, `regalloc`, and experimental `x64.dk`. Zero `malloc`. |
| **Guard-Paged C11/C23 Runtime** | [`poc/`](../poc/README.md) | Zero-`malloc` Tier 2 runtime substrate: [`dekker_region.h`](../poc/dekker_region.h) (virtual-memory guard-paged SoA allocator, 32-bit `DkId`, `[Tmr]` voting) plus 10 companion headers (`dekker_region_par.h`, `dekker_tasks.h`, `dekker_hardening.h`, `dekker_interned.h`, `dekker_compress.h`, `dekker_pageflip.h`, `dekker_replay.h`, `dekker_sandbox.h`, `dekker_silicon.h`, `dekker_trace.h`) and 11 standalone C verification/benchmark tests. |
| **Standard Library (`std/`)** | [`std/`](../std/) | 7 capability-free native `.dk` packages (`core`, `collections`, `math_dekker`, `formats`, `autodiff`, `crdt`, `lir_proto`), each split into `src/` implementation and `verify/` proof/test suites. |
| **Showcase Applications** | [`showcase/`](../showcase/) | 3 multi-module reference apps exercising regions, effects, wire parsing, and verification: [`multicore_ecs`](../showcase/multicore_ecs/), [`order_matching`](../showcase/order_matching/), and [`zero_cve_parser`](../showcase/zero_cve_parser/). |
| **Conformance & Differential Harness** | [`tests/conformance/`](../tests/conformance/) · [`scripts/conformance.py`](../scripts/conformance.py) | Differential `.dk` corpus (`pass/`, `compile_fail/`, `prove_pass/`, `prove_fail/`, `run_output/`, `budgets/`) executed across `dekker0` and `dekker1` (with explicit Stage 1 gaps tracked in [`xfail_dekker1.txt`](../tests/conformance/xfail_dekker1.txt); `XPASS` fails CI), plus the 33-test Binchkn `.bck` Rosetta/positive/negative corpus in [`tests/conformance/binchkn/`](../tests/conformance/binchkn/INDEX.md) and reference Verid corpus in [`tests/conformance/verid/`](../tests/conformance/verid/INDEX.md). |
| **Shared Primary Backend Prototype (`backend/`)** | [`backend/`](../backend/README.md) | Standalone `#![forbid(unsafe_code)]`, zero-dep Rust incubation workspace prototyping the shared 3-language middle-end/backend (isolated from `dekker0`/`dekker1`): `primary-ir` (12-law constitutional gate), Stage-A `primary-c11` (freestanding C11/C23 emitter), Stage-B `primary-bcast` (16-byte flat RVSDG lowering & interpreter), and `tri-bridge` (`.dk`/`.bck`/`.vd` differential parity harness). |
| **Language Trials & Research Library (`trials/`, `docs/research/`, `library/`)** | [`trials/`](../trials/README.md) · [`docs/research/`](./research/README.md) · [`library/`](../library/README.md) | Reference and incubation workspaces feeding unification without coupling to production `compiler/` or `dekker1/`: Binchkn v3.0 (`Freeze 0.1`/`0.2`) and clean-slate `Verid` `LL(1)` trials, the 66-language empirical/statistical study (`1,980`-cell syntax dataset), and tri-unification engineering blueprints. |
| **ULSC Incubation Workspace (`ulsc/`)** | [`ulsc/`](../ulsc/README.md) | Isolated clean-room Phase 2/3 prototype (`#![forbid(unsafe_code)]`, zero external deps, 9 crates) incubating bottom-up `x86-64`/`aarch64` silicon condensation (`ulsc-condense`), ISO C11 docking (`ulsc-c11`), and multi-skin RVSDG lenses without coupling to `compiler/` or `dekker1/` during Phase 1 ([ADR 0003](./decisions/0003-three-phase-dekker-hardware-proof-and-ulsc.md)). |
| **Tooling & Benchmarks** | [`tools/`](../tools/) · [`benchmarks/eval50/`](../benchmarks/eval50/) | Zero-dep Python 3 tooling (`test_runner/`, `lsp/`, `mcp/`, `bindgen/`, `import_c/`, `debug/`, `lift/`, `packet/`, `playground/`, `supply_chain/`, `bench/`, `templates/`, `trace/`) and the `eval50/` benchmark suite. |

### Verification & `dekker-smt` Architecture (`P3.2`–`P3.4`)

Stage 0 formal verification in [`compiler/crates/dekker-smt/`](../compiler/crates/dekker-smt/) layers fast compile-time bounds pruning with fail-closed modular CDCL(T) proof discharge:

- **SSA Basic-Block CFG & Linear-DAG WP VCGen ([`ssa_cfg.rs`](../compiler/crates/dekker-smt/src/ssa_cfg.rs), [`wp_vcgen.rs`](../compiler/crates/dekker-smt/src/wp_vcgen.rs)):** Lowers `DIR` functions into deterministic SSA basic-block CFGs with join/loop `phi` nodes and Cooper-Harvey-Kennedy immediate dominators (`idom`s), then emits linear-DAG reachability Weakest-Precondition obligations (`QF_BV` and `QF_LIA`) for unsigned and signed `+`, `-`, `*`, unary `-`, `INT_MIN / -1`, `INT_MIN % -1`, division/remainder-by-zero, shift-width bounds, `Span`/`Slice`/bit-index/bit-slice/wire bounds, `.ProvenTo<T>()` conversions, and typed contracts.
- **Tier-0 Polynomial `QF_LIA` & Wire-Bounds Pass ([`tier0_bounds.rs`](../compiler/crates/dekker-smt/src/tier0_bounds.rs), `Binchkn U2`):** Executes in polynomial time during `dekker0 check` across `.dk` and `.bck`, discharging local interval/Octagon guards, division-guarded multiplications, and dominator-coalesced `must`/slice/wire-offset checks (`offset + width <= max_checked <= len`) while rejecting static Tier-0 bounds or `@max_scratch` violations with `DK-E341`.
- **Zero-Dependency Builtin CDCL(T) Solver ([`dekker-smt/src/solver/`](../compiler/crates/dekker-smt/src/solver/)):** Combines a 2-watched-literal / 1-UIP / VSIDS CDCL SAT core ([`cdcl.rs`](../compiler/crates/dekker-smt/src/solver/cdcl.rs)), an up-to-256-bit `QF_BV` bit-blaster with exact SMT-LIB2 total division and shift semantics ([`bv_lia.rs`](../compiler/crates/dekker-smt/src/solver/bv_lia.rs)), Bagnara-Hill-Zaffanella tight integer Octagon closure ([`octagon.rs`](../compiler/crates/dekker-smt/src/solver/octagon.rs)), and Dutertre-de Moura Dual Simplex with Bland's rule, integer Gomory cuts, and branch-and-bound conflict-core learning ([`simplex.rs`](../compiler/crates/dekker-smt/src/solver/simplex.rs)). `--solver=z3` delegates strictly to external Z3 without silent fallback.
- **Compositional Summaries, Liquid-Types (`F6`), `[MaxUlp]` (`F20`), Fuel (`C4`) & Proof Cache (`C5`):** Call sites verify strictly against callee contract summaries (`call_requires` + `WriteMask` column havoc + `ensures` without re-inlining callee bodies); [`refinement.rs`](../compiler/crates/dekker-smt/src/refinement.rs) synthesizes and propagates path-sensitive Liquid-Type return predicates; [`max_ulp.rs`](../compiler/crates/dekker-smt/src/max_ulp.rs) + [`dekker-c23`](../compiler/crates/dekker-c23/) certify `[MaxUlp(N)]` floating-point drift bounds and opt-in `[MaxUlp(N, AutoF64x2 = true)]` / `[AutoF64x2]` Theodorus Dekker `TwoSum`/`TwoProd` `f64x2` promotion; `MaxSolverMs` / `[policy].max_solver_ms` enforces cooperative solver fuel budgets; and [`proof_cache.rs`](../compiler/crates/dekker-smt/src/proof_cache.rs) persists atomic content-addressed function and module-pass proof results outside the source tree. Stage 1 [`dekker1/src/smt.dk`](../dekker1/src/smt.dk) reached full `0`-XFAIL parity in Phase 4 (`P4.4`).

## Key Invariants & Contracts

1. **Clean-Room Deterministic Stage 0:** `compiler/` enforces `#![forbid(unsafe_code)]` (except standalone `compiler/fuzz/`), zero external Rust crates, and `BTreeMap`/`BTreeSet` ordered structures so diagnostics, IR, and emitted C are deterministic across platforms.
2. **Zero-`malloc` Guard-Paged SoA Runtime:** `dekker1/` and `poc/` never call `malloc`/`free`. Regions reserve virtual address space (`VirtualAlloc` / `mmap`) with permanent `>= 64 KiB` unmapped guard gaps isolating metadata, each SoA column, and each `[Tmr]` replica bank; handles pack a 22-bit slot index and 10-bit generation epoch (`0` = `DK_ID_NONE`); `[Tmr]` reads apply branchless majority voting `(a & b) | (b & c) | (a & c)`.
3. **Fail-Closed Verification:** `dekker0 prove` (`--mode=release`, default) fails closed on unproved, `Unknown`, or `MaxSolverMs`-exhausted obligations and emits `dekker.proofs.json`; `--mode=dev` permits checked runtime traps. Arithmetic lowers with Law 8 overflow traps unless proved safe or explicitly wrapping/saturating.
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
- [Research & Unification Archive](./research/README.md) — master index of the [66-Language Study](./research/language-study/README.md), [Tri-Unification Blueprints](./research/unification/README.md), and incubation baselines.
- [Binchkn Research Archive](./research/binchkn/README.md) — archived `Freeze 0.1` + `v3.0 Freeze 0.2` `LL(1)` specification, 24 monographs, and 200-language census folded into Dekker via [ADR 0002](./decisions/0002-unify-binchkn-into-dekker.md) (`U0`–`U3` & `U4` `BCAST`/LIR/`Dyn` live; remaining `U4`–`U6` planned).
- [Verid Clean-Slate Baseline](./research/verid/README.md) — zero-C-bias `k = 1` `LL(1)` first-principles specification, Rosetta suite, and [Verid Unification Delta](./research/verid/monographs/01-VERID-UNIFICATION-DELTA.md).
- [Assurance Ledger](./assurance-ledger.md) — threat model, attack-surface coverage matrix, accepted risks, and audit sign-off log.

## Decision History

Significant architectural, language-semantic, ABI, and tooling choices are recorded as ADRs under [`docs/decisions/`](./decisions/0000-template.md):

- [ADR 0001 — SHA-1 Repository Rebuild & Interlinked Baseline](./decisions/0001-sha1-history-rebuild-and-interlinked-baseline.md)
- [ADR 0002 — Unify Binchkn into Dekker](./decisions/0002-unify-binchkn-into-dekker.md)
- [ADR 0003 — Three-Phase Dekker, Hardware Proof & Unified Logic Core Roadmap](./decisions/0003-three-phase-dekker-hardware-proof-and-ulsc.md)
