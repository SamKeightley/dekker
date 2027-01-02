# `compiler/` — Stage 0 Rust Compiler (`dekker0`)

6-crate Rust 2021 workspace (`dekker-front`, `dekker-dir`, `dekker-smt`, `dekker-c23`, `dekker-cli`, `dekker-fuzz-smoke` in [`Cargo.toml`](./Cargo.toml)). Standalone [`fuzz/`](./fuzz/) is excluded from the workspace and is the sole consumer of `libfuzzer-sys`. Stage 0 (`dekker0`) is feature-frozen as the Core reference oracle until M4.

## Local Invariants

- **Zero External Crates & Safe Rust:** Zero third-party dependencies in the workspace, `#![forbid(unsafe_code)]`, and stable Rust >= 1.88 (required for `slice::as_chunks`).
- **Deterministic Outputs:** Use `BTreeMap`/`BTreeSet` (never `HashMap`/`HashSet`) in IR, JSON, C23 emission, and SMT models so output is byte-reproducible.
- **Fail-Closed Proving:** `dekker0 prove` defaults to `--mode=release`; never treat `Unknown` as `Proven` and never silently fall back from `--solver=z3`. `dekker0 build` warns on proof failure rather than blocking.

## Local Commands (Run from `compiler/`)

- **Test / Targeted Test:** `cargo test --workspace` · `cargo test -p <crate> <test_name>` · `cargo test -p dekker-fuzz-smoke`
- **Lint:** `cargo clippy --workspace --all-targets -- -D warnings`
- **Agent Spec Gate:** `cargo run --bin dekker0 -- spec --agent --write` · `cargo run --bin dekker0 -- spec --agent --check`

## Landmines

- **CWD-Sensitive Spec Path:** `spec --agent --check/--write` defaults to [`../AGENTS.dekker.md`](../AGENTS.dekker.md); always invoke from `compiler/`, keep output `< 2,500` tokens, and keep LF-only (CRLF breaks both `spec --agent --check` and `dekker0 fmt --check`).
- **Diagnostic Table Sync:** Adding an entry to `AGENT_DIAGNOSTIC_HELP` in [`crates/dekker-front/src/diag.rs`](./crates/dekker-front/src/diag.rs) requires updating `explanation_detail()` in [`crates/dekker-cli/src/main.rs`](./crates/dekker-cli/src/main.rs).
