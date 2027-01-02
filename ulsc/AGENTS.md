# `ulsc/` — Unified Logic Separation Core

Sharded hub under `../AGENTS.md` and `../.agents/INDEX.md`. Multi-skin semantic core (`16B` Plane-0 RVSDG + 3-plane `BCAST`), recursive Stratum-0 silicon proof condenser (`64B` `UlscCapsule`), and 9-crate zero-dep `#![forbid(unsafe_code)]` Rust 2021 workspace (`crates/ulsc-*`), `.ulsc` silicon catalogs (`isa/`), and zero-dep Python 3 verifiers (`scripts/`, `prototypes/`).

## Local Invariants

- **Zero External Crates & Safe Rust:** Zero third-party deps and `#![forbid(unsafe_code)]` in `crates/ulsc-*`; no `HashMap`/`HashSet` or `.unwrap()` in production Rust; never imitate quarantined `CSC`/`Pi0`/`.psoup`/`.csci` names from `prototypes/` or `docs/specs/01..12`.
- **Fixed Cache-Line Binary Layouts:** Preserve compile-time `const` sizes: `sizeof(UlscNode) == 16`, `sizeof(BcastHeader) == 64`, and `sizeof(UlscCapsule) == 64` (`align == 64`).
- **Canonical References:** [`crates/ulsc-core/src/node.rs`](./crates/ulsc-core/src/node.rs) · [`crates/ulsc-core/src/bcast.rs`](./crates/ulsc-core/src/bcast.rs) · [`crates/ulsc-core/src/switches.rs`](./crates/ulsc-core/src/switches.rs) · [`crates/ulsc-condense/src/lib.rs`](./crates/ulsc-condense/src/lib.rs) · [`isa/x86_64_core.ulsc`](./isa/x86_64_core.ulsc) · [`crates/ulsc-infer/src/lib.rs`](./crates/ulsc-infer/src/lib.rs) · [`crates/ulsc-codegen-native/src/lib.rs`](./crates/ulsc-codegen-native/src/lib.rs)

## Local Commands (Run from `ulsc/`)

- **Build / Test:** `cargo build --workspace` · `cargo test -p <crate> [<test_name> -- --nocapture]` · `cargo test --workspace` · `python3 scripts/ulsc_verifier_suite.py`
- **Lint / Format:** `cargo fmt --all -- --check` · `cargo clippy --workspace --all-targets -- -D warnings`
- **Harness & Prototype Verify:** `interlinked verify --target .` · `python3 prototypes/m0_transcompiler.py`

## Landmines

- **Plane-0 `Origin::Inferred` Bit Masking:** Bit 6 (`0x40`) of `NodeFlags` distinguishes `Explicit` vs `Inferred` annotations for `LogicClean`/`AuditOverlay` lenses and **must** remain masked to `0` during Plane-0 `BCAST` hashing to prevent hash drift.
- **Fail-Closed Silicon Rules:** `R14` (evidence context) and `R15` (cycle fuel) are globally pinned in [`isa/x86_64_core.ulsc`](./isa/x86_64_core.ulsc); dynamic indexed loads require active `2^k - 1` Spectre-PHT masks (`and idx, mask`), and `SecTaint::Secret` must never reach branches, memory indices, or variable-time `idiv`.
- **Strict LF & Windows MSVC:** `.gitattributes` enforces LF (`\n`). On Windows shells where `link.exe` is missing or `~/.cargo/config.toml` points outside sandboxed folders, initialize `vcvars64.bat` and pass `--target-dir target`.

## On-Demand Context Hub

- **Governance & Templates:** `../AGENTS.md` · `../.agents/INDEX.md` · `../.github/pull_request_template.md`
- **Specs & Library:** [`docs/specs/13-ulsc-master-charter-and-grammar.md`](./docs/specs/13-ulsc-master-charter-and-grammar.md) · [`docs/specs/`](./docs/specs/) · [`docs/research/`](./docs/research/) · `../library/README.md` · `../library/snippets/README.md`
- **Project Docs:** [`docs/architecture.md`](./docs/architecture.md) · [`docs/assurance-ledger.md`](./docs/assurance-ledger.md) · [`docs/decisions/0001-ulsc-four-layer-unification-and-policy-switches.md`](./docs/decisions/0001-ulsc-four-layer-unification-and-policy-switches.md)
