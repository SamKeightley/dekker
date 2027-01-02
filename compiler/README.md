# Dekker Stage 0 Bootstrap Compiler (`dekker0`)

> [← Documentation Hub](../docs/README.md) · [Stage 1 Native Compiler (`dekker1`)](../dekker1/README.md) · [Roadmap](../docs/ROADMAP.md)

This directory contains **`dekker0`**, the Stage 0 bootstrap seed compiler for the **Dekker** programming language (Edition `2027`).

> **Note on Bootstrap Layout:** `dekker0` is structured as a Rust Cargo workspace (`crates/`) solely to bootstrap Stage 1 (`dekker1`). Dekker itself uses plain standard terminology (**Module**, **Namespace**, **Library**, **Application**, **Package**, **Workspace**, **Plugin**, and **`Std`**) and static **`interface`** / **`implement`** declarations. With `dekker1` (`v0.4.0`) at full Phase 4 parity (`165/165` conformance PASS, `0` XFAILs) and a 45-module Stage 1 self-hosting fixpoint (Phase `P5.1`–`P5.3` live), `dekker0` serves as the **frozen Stage 0 reference oracle** until `v1.0.0` (M4) archives it.

## Architectural Principles

- **100% Safe Rust (`#![forbid(unsafe_code)]`):** Enforced at the workspace level and in every crate root.
- **Zero Third-Party Dependencies:** Pure Rust `std` only (including native FIPS 180-4 SHA-256 and zero-dependency JSON diagnostic/proof serializers).
- **Dekker-Shaped SoA Arenas:** Symbols (`SymId`), expressions (`ExprId`), statements (`StmtId`), and spans live in flat `Vec` columns for a 1:1 translation into native Dekker `region`s in Stage 1 (`dekker1`).
- **Interprocedural Effect & Concurrency Engine:** Fixed-point call-graph propagation infers transitive `reads`/`writes`/`mutates_layout` column footprints, rejects data races inside `parallel { ... }` blocks (`DK-E501`), and schedules `pipeline` DAGs into lock-free parallel waves via Kahn's topological sort.
- **Zero-Config Canonical Formatter (`dekker0 fmt`):** Non-configurable AST + comment formatter enforcing same-line `{` (1TBS style), mandatory `{ }` blocks (`DK-E131`), BODMAS + partial-precedence grouping (`DK-E145`), canonical `camelCase` locals/parameters (`DK-E012`), and sorted `using` imports.
- **Embedded SMT Formal Verification (`dekker-smt` / `dekker0 prove`):** Zero-dependency `QF_BV` / `QF_LIA` Verification Condition Generator proving unsigned overflow/underflow freedom, column-sum conservation (`ensures(ok => a.Sum(Balance) == old(a.Sum(Balance)))`), interface postconditions, and `claim` blocks—with concrete counterexamples on failure and optional `z3` delegation + `--emit-smt` `.smt2` export.
- **Zero-`S(R)` Static Epoch Elision & `SliceRange<R>`:** Automatically elides redundant `TryGet` generation-epoch checks inside structurally frozen scopes (zero `Spawn`/`Destroy` effect), and provides packed `SliceRange<R>` (`Offset`, `Len`, `TryGetAt`, `.Slot`) for zero-heap variable-length AST/graph children.
- **Tier-2 C23 Bootstrap, `#line` Debugging & `--emit=c-lib` Adoption Wedge:** Emits strict, warning-free `__restrict` C23 with `#line` directives for native `.dk` debugging, exports public `.h` C/C++/Rust/C# ABI headers + SMT-verified `dekker.proofs.json` via `--emit=c-lib`, and executes standalone `.dk` Applications out-of-tree (`DEKKER_BUILD_DIR` or OS temp dir) via `dekker0 run`.

## Build, Test & Run

Run these commands from the repository root (works on Linux, macOS, and Windows PowerShell):

```bash
cd compiler

# Run all unit tests & strict Clippy checks
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

# Verify zero-config canonical formatting across all examples and dekker1
cargo run --bin dekker0 -- fmt --check \
  examples/telemetry.dk examples/ledger.dk examples/pipeline_sim.dk \
  examples/ast_arena.dk examples/compiler_core.dk examples/native_x64.dk \
  examples/pkg_demo/dekker.toml ../dekker1/dekker.toml

# Run formal SMT verification across examples and dekker1
cargo run --bin dekker0 -- prove examples/telemetry.dk
cargo run --bin dekker0 -- prove examples/ledger.dk --json
cargo run --bin dekker0 -- prove examples/pipeline_sim.dk
cargo run --bin dekker0 -- prove examples/ast_arena.dk
cargo run --bin dekker0 -- prove examples/compiler_core.dk
cargo run --bin dekker0 -- prove examples/native_x64.dk
cargo run --bin dekker0 -- prove examples/pkg_demo/dekker.toml
cargo run --bin dekker0 -- prove ../dekker1/dekker.toml

# Run standalone Dekker Applications end-to-end
cargo run --bin dekker0 -- run examples/ledger.dk
cargo run --bin dekker0 -- run examples/pipeline_sim.dk
cargo run --bin dekker0 -- run examples/ast_arena.dk
cargo run --bin dekker0 -- run examples/compiler_core.dk
cargo run --bin dekker0 -- run examples/pkg_demo/dekker.toml
cargo run --bin dekker0 -- run ../dekker1/dekker.toml

# Export a linkable C/C++/Rust/C# library header + verified proof manifest
cargo run --bin dekker0 -- build examples/ledger.dk --emit=c-lib \
  -o build/ledger_lib.c --header build/ledger_lib.h --proofs build/ledger_lib.proofs.json

# Inspect Semantic Skeletons (inferred transitive column effects & Kahn pipeline waves)
cargo run --bin dekker0 -- context examples/ledger.dk
cargo run --bin dekker0 -- context examples/pipeline_sim.dk
cargo run --bin dekker0 -- context examples/telemetry.dk
```
