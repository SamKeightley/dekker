# 05 — Concurrency, Embedded SMT Proofs, AI Legibility & Bootstrap Architecture

## 1. One Effect Engine, Four Payoffs

Most languages treat optimization aliasing (`restrict`), concurrency safety (`Send`/`Sync`/mutexes), security isolation, and IDE/agent summarization as four unrelated subsystems. In Dekker, a single **interprocedural column-effect analyzer** computes exact `(Read, Write, Structural)` column footprints across the call graph and powers all four simultaneously:

1. **Guaranteed `noalias` SIMD Optimization:** Distinct `region` columns occupy separate arrays and never alias, allowing unmasked vectorization over dense 64-slot bitset words (`word == ~0ULL`).
2. **Lock-Free `parallel` Verification (`DK-E501`):** `parallel { StepA(d); StepB(d); }` compiles if and only if the branches' transitive column footprints have zero `W/W`, `R/W`, or `S/*` conflicts—catching data races at compile time without locks.
3. **Static Kahn-Scheduled `pipeline` DAGs:** Authors list simulation or processing steps in clear sequential order inside `pipeline TickFrame(...) { ... }`. The compiler constructs the conflict DAG over inferred column footprints and runs **Kahn's topological sort** at compile time to group independent systems into lock-free parallel waves (`Wave 0`, `Wave 1`, ...).
4. **Zero-Grep Agent Context (`dekker context`):** Strips function bodies while printing flattened `region` schemas, transitive `reads`/`writes`/`mutates_layout` footprints, Kahn pipeline waves, contracts, and `claim` blocks—giving AI agents complete architectural truth in a fraction of the tokens.

---

## 2. Why Embed SMT Verification (`dekker-smt` / `dekker prove`)

Conventional testing samples a tiny fraction of possible inputs; formal verification proves properties across **every** input in the domain. Traditional formal-methods tools, however, live outside the compiler in separate languages (TLA+, Coq, Lean, Frama-C) and drift out of sync with production code.

Dekker integrates formal verification directly into the compiler (`dekker-smt`) with three pragmatic design rules:
* **Standard SMT-LIB2 Queries:** Generates auditable `QF_BV` (bitvector) and `QF_LIA` (linear integer arithmetic) `.smt2` scripts for unsigned underflow/overflow guards (`-=`, `+=`), column-sum conservation (`ensures(ok => a.Sum(Balance) == old(a.Sum(Balance)))`), interface postconditions (`ensures(result >= 0)`), and `claim` blocks.
* **Zero Required External Dependencies + Optional `z3` Delegation:** Ships with a fast, deterministic built-in algebraic and dominating-guard prover (`--solver=builtin`) so `dekker0 prove` works out of the box everywhere, while automatically delegating generated `.smt2` scripts to `z3` whenever present (`--solver=auto|z3`) and exporting scripts via `--emit-smt <dir>`.
* **Concrete Counterexamples:** Failed obligations report concrete falsifying assignments (for example, `src.Balance = 0, amt = 1 -> unsigned u64 underflow`) so both humans and AI agents immediately see the missing guard.

---

## 3. Designing for AI Agent Efficiency (`pass@1` Accuracy)

Dekker treats AI coding agents as first-class compiler clients alongside human engineers:

* **One Canonical Form:** Eliminating macros, header files, style configurations, implicit conversions, OOP inheritance, and syntactic synonyms shrinks the search space an agent must navigate.
* **Foreign-Idiom Interceptors (`DK-T001`..`DK-T011`):** Because LLMs have massive training weights for C, C#, and Rust, they naturally reach for `malloc`, `free`, `class`, `null`, `try`/`catch`, `unsafe`, `dyn`, `#include`, `trait`, `impl`, or `using *`. Dekker's lexer and parser intercept these patterns immediately and emit structured translation diagnostics containing the exact canonical Dekker replacement and EBNF production.
* **Version-Locked `< 2,500`-Token Primer (`AGENTS.dekker.md`):** Ships directly in the repository (and via `dekker spec --agent`) so any agent can bootstrap accurate Dekker generation in a single small prompt window.
* **Machine-Native JSON Output (`--json`):** `dekker check --json` and `dekker prove --json` emit zero-dependency strict JSON with exact source spans, diagnostic codes, repair hints, and SMT counterexamples.
* **Contract-First Synthesis (`todo;`):** Architects lock `[ModulePolicy]`, `region` schemas, signatures, contracts, and `claim` blocks with `todo;` bodies so worker agents can synthesize implementations against mathematically checked, hash-locked specifications.

---

## 4. Zero-Dependency Safe Bootstrap & Direct Machine Code

Dekker's compiler follows a strict, auditable self-hosting roadmap:

| Stage | Implementation | Codegen Backend | Architectural Purpose |
|---|---|---|---|
| **Stage 0 (`dekker0`)** | 100% Safe Rust (`#![forbid(unsafe_code)]`, **zero external crates**) | Tier 2 strict `__restrict` C23 linked against `poc/dekker_plane.h` | Verifiable, dependency-free seed compiler structured around flat SoA `Vec` arenas (`SymId`, `ExprId`, `StmtId`) mirroring Dekker's own `region` layout. Even SHA-256 and JSON serialization are implemented natively. |
| **Stage 1 (`dekker1`)** | Native Dekker (`.dk`) | Tier 1 **direct in-memory machine code** (x86-64 / ARM64 / RISC-V) + integrated linker | 1:1 translation of `dekker0`'s arenas into Dekker `region`s. Eliminates both C transpilation and textual `.s` Assembly from production CPU builds (while keeping `--emit=asm` disassembly and Tier 2 `--emit=c23` for audits and legacy targets). |
| **Stage 2/3 (`dekker2` / `dekker3`)** | Native Dekker (`.dk`) | Tier 1 direct native machine code | Bit-exact self-hosting fixpoint (`sha256(dekker2) == sha256(dekker3)`) verified by `dekker.proofs.json`, after which the Stage 0 Rust seed is archived. |

Eliminating textual Assembly and external C compilers in Tier 1 gives Dekker sub-second `dekker dev` builds, zero-SDK cross-compilation, and direct instruction-level authority over security primitives (`[NoSpeculate]` barriers, `[ClearRegisters]`, constant-time `secret<T>`, and `[FaultHardened]` CFI) that external optimizers might otherwise reorder or elide.
