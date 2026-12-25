---
description: High-assurance Rust standards covering deterministic gates (Clippy, Miri, cargo-audit), unsafe invariants, panic-free production paths, async discipline, and fuzz/PBT testing.
---

# Rust Assurance Standards

## Deterministic Gates (Run Before Semantic Audit)
- **Compiler & Linter:** `cargo clippy --all-targets --all-features -- -D warnings` and `cargo fmt --all -- --check`.
- **Supply Chain:** `cargo audit` and `cargo deny check` (vulnerabilities, yanked crates, licenses).
- **Undefined Behavior:** Run `cargo +nightly miri test` on any crate containing `unsafe` or FFI code.
- **Fast Iteration:** `cargo test <test_name> -- --nocapture` before `cargo test --all-targets`.

## Rust Kill-List (Forbid in Production Paths)
- **Panic-free production code:** Never use `.unwrap()`, `.expect()`, `panic!()`, `todo!()`, or unchecked slice indexing (`arr[i]`) on untrusted or runtime-derived data; propagate typed errors via `?` and `.get(...)`.
- **Strict `unsafe` discipline:** Avoid `unsafe` unless required by FFI or proven benchmarked hot paths. Every `unsafe` block MUST carry a `// SAFETY:` comment proving the exact preconditions upheld by callers.
- **Checked arithmetic & conversions:** Never use lossy `as` casts on untrusted sizes/indices; use `TryFrom`/`TryInto` and `.checked_*` / `.saturating_*` arithmetic.
- **Async executor hygiene:** Never hold a `std::sync::Mutex` guard across an `.await` point, and never run blocking filesystem/CPU/network calls directly on an async worker thread (offload via `spawn_blocking`).
- **Path & command safety:** Canonicalize untrusted paths against an allowed base directory (`canonicalize` + `starts_with`), and pass arguments separately to `std::process::Command` (never shell-concatenate).

## Verification, Fitness Functions & Efficiency
- **Architectural Fitness Functions:** Enforce module/layer boundaries via workspace crate DAGs in `Cargo.toml`, `[workspace.lints]` (`clippy::unwrap_used`, `unsafe_code`), and `cargo-deny` crate bans; inspect blast radius with `cargo tree -i <crate>` and iterate via `cargo test -p <crate>` before full workspace runs.
- **Fuzz & Property-Based Testing:** Use `proptest` for parsers, codecs, and state machines, and `cargo-fuzz` (`libFuzzer`) on any parser consuming untrusted bytes.
- **Measure before optimizing:** Avoid premature `clone()` micro-elimination that complicates lifetimes; profile first (`cargo bench` / `criterion` / flamegraph) and focus on algorithmic complexity, lock contention, and unbounded allocations (`Vec::with_capacity` with explicit caps on untrusted lengths).
