# ULSC — Unified Logic Separation Core

> Multi-skin semantic core (`16B` Plane-0 RVSDG + 3-plane `BCAST`), recursive Stratum-0 silicon proof condenser (`ULSC = Condense(ULSC &* ULSC)` -> `64B` `UlscCapsule`), and zero-dependency `#![forbid(unsafe_code)]` Rust compiler workspace.

- **Stack:** Rust 2021 (`crates/ulsc-*`, zero external deps, `#![forbid(unsafe_code)]`), `.ulsc` LL(1) silicon axiom catalogs (`isa/`), freestanding ISO C11/C23 oracle codegen, direct x86-64/ELF64 native codegen, zero-dep Python 3 reference verifiers (`scripts/`, `prototypes/`).
- **Single Source of Truth:** This file and `.agents/` govern all coding agents. Check `.agents/handoff.md` (if present) and [`.agents/INDEX.md`](./.agents/INDEX.md).

## Commands

| Task | Command |
| :--- | :--- |
| Build | `cargo build --workspace` |
| Single Test | `cargo test -p <crate> <test_name> -- --nocapture` |
| Affected / Package Test | `cargo test -p <crate>` |
| Full Test | `cargo test --workspace` · `python3 scripts/ulsc_verifier_suite.py` |
| Lint / Format | `cargo fmt --all -- --check` · `cargo clippy --workspace --all-targets -- -D warnings` |
| Harness & Prototype Verify | `interlinked verify --target .` · `python3 prototypes/m0_transcompiler.py` |

## Boundaries

| Policy | Scope |
| :--- | :--- |
| **Do freely** | Read code, trace crate DAGs, run local tests/Clippy/verifiers, make focused edits on a feature branch, and execute approved plans to completion. |
| **Ask first** | *(Unless covered by an approved plan)* Alter `BCAST` wire headers, `UlscNode` 16B layout, `UlscCapsule` 64B ABI, `.ulsc` LL(1) grammar, `PolicySwitches`, CI workflows, or `.agents/` governance. |
| **Never do** | Push directly to `main` unasked, pass `--no-verify`, add external crates or `unsafe` to `crates/ulsc-*`, introduce `HashMap`/`HashSet` or `.unwrap()` in production Rust, emit AI co-author trailers, or imitate quarantined `csc-*` prototype names in `crates/ulsc-*`. |

## Task-Tier Routing

| Tier | Scope | Required Rigor |
| :--- | :--- | :--- |
| **Tier 1** | Localized fix / 1–2 files | Edit directly, run single test + Clippy `-D warnings`, atomic commit, report concisely. |
| **Tier 2** | Multi-crate feature, lens, or switch | Use `plan-and-verify`, run affected crates + `scripts/ulsc_verifier_suite.py`, `sync-docs` if surface changed. |
| **Tier 3** | Plane-0 IR, `BCAST` wire format, `.ulsc` silicon rules, native codegen ABI | Explicit approval, `translator-verify` / `protocol-audit`, full Rust + Python suite, update `docs/assurance-ledger.md` & log ADR (`record-decision`). |

## Canonical Examples vs. Legacy Quarantine

| Pattern | Canonical Reference (Mirror This) |
| :--- | :--- |
| 16B RVSDG Arena & 3-Plane `BCAST` Codec | [`crates/ulsc-core/src/node.rs`](./crates/ulsc-core/src/node.rs) · [`crates/ulsc-core/src/bcast.rs`](./crates/ulsc-core/src/bcast.rs) |
| 7 Bifurcated Y-Junction Policy Switches | [`crates/ulsc-core/src/switches.rs`](./crates/ulsc-core/src/switches.rs) |
| Stratum-0 `.ulsc` Parser & 64B `UlscCapsule` Monoid | [`crates/ulsc-condense/src/lib.rs`](./crates/ulsc-condense/src/lib.rs) · [`isa/x86_64_core.ulsc`](./isa/x86_64_core.ulsc) |
| 5-Pass Capability & `S0..S3` Stratum Inference | [`crates/ulsc-infer/src/lib.rs`](./crates/ulsc-infer/src/lib.rs) |
| Direct x86-64 / `CF=1` / Zero-Linker `ELF64` Emitter | [`crates/ulsc-codegen-native/src/lib.rs`](./crates/ulsc-codegen-native/src/lib.rs) |

- **Legacy Quarantine (Do Not Imitate):** Pre-unification `CSC` / `Pi0` / `.psoup` / `.csci` naming inside historical milestone scripts (`prototypes/m0_transcompiler.py`..`m3_native_pi0_suite.py`) and early specs (`docs/specs/01..12`)—keep those historical proofs intact, but use `ULSC` / `Ulsc*` / `.ulsc` / `.ulsci` exclusively in `crates/ulsc-*` and `isa/`.

## Known Landmines & Non-Obvious Rules

- **Fixed Cache-Line Binary Layouts:** `sizeof(UlscNode) == 16`, `sizeof(BcastHeader) == 64`, and `sizeof(UlscCapsule) == 64` (`align == 64`) are compile-time `const` assertions; breaking them invalidates Plane-0 binary caches and cache-line packing.
- **Plane-0 `Origin::Inferred` Bit Masking:** Bit 6 (`0x40`) of `NodeFlags` distinguishes `Explicit` vs `Inferred` annotations for `LogicClean`/`AuditOverlay` lenses and **must** remain masked to `0` during Plane-0 `BCAST` hashing so materializing exports causes zero hash drift.
- **Fail-Closed Silicon Rules:** `R14` (evidence context) and `R15` (cycle fuel) are globally pinned in `isa/x86_64_core.ulsc`; dynamic indexed loads require active `2^k - 1` Spectre-PHT masks (`and idx, mask`), and `SecTaint::Secret` must never reach branches, memory indices, or variable-time `idiv`.
- **Strict LF & Windows MSVC Environment:** `.gitattributes` enforces `LF` (`\n`). On Windows shells where `link.exe` is not on default `PATH` or `~/.cargo/config.toml` points outside sandboxed folders, initialize `vcvars64.bat` and pass `--target-dir target`.

## On-Demand Context Hub

- **Rules & Skills Catalog:** [`.agents/INDEX.md`](./.agents/INDEX.md) *(read `INDEX.md` for installed core, stack, and domain packs)*
- **Master Charter, Specs & Library:** [`docs/specs/13-ulsc-master-charter-and-grammar.md`](./docs/specs/13-ulsc-master-charter-and-grammar.md) · [`docs/specs/`](./docs/specs/) · [`docs/research/`](./docs/research/) · [`library/README.md`](./library/README.md) · [`library/snippets/README.md`](./library/snippets/README.md)
- **Project Docs:** [`docs/architecture.md`](./docs/architecture.md) · [`docs/assurance-ledger.md`](./docs/assurance-ledger.md) · [`docs/decisions/0001-ulsc-four-layer-unification-and-policy-switches.md`](./docs/decisions/0001-ulsc-four-layer-unification-and-policy-switches.md) · [`.github/pull_request_template.md`](./.github/pull_request_template.md)
