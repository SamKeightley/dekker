# ULSC & Dekker Multi-Language Workspace

> Multi-language systems compiler monorepo uniting the **Unified Logic Separation Core (`ulsc/`)**, **Dekker (`dekker/`)**, sibling clean-slate skins (**`binchkn/`**, **`verid/`**), the shared 3-language middle-end (**`backend/`**), and the empirical **Research Library (`library/`)**.

- **Workspaces:** `ulsc/` (Rust 2021 `#![forbid(unsafe_code)]`, `16B` Plane-0 `BCAST`, `.ulsc` Stratum-0 silicon condenser), `dekker/` (`dekker0` Rust Stage 0 + `dekker1` `.dk` Stage 1 + C11/C23 guard-paged runtime), `binchkn/` (Freeze 0.1/0.2 `.bck`), `verid/` (`verid0` `.vd`), `backend/` (`primary-ir`/`c11`/`bcast`/`tri-bridge`), `library/` (+ `library/snippets/`).
- **Single Source of Truth:** This file and `.agents/` govern all coding agents. Check [`.agents/INDEX.md`](./.agents/INDEX.md) and workspace guides ([`ulsc/AGENTS.md`](./ulsc/AGENTS.md), [`dekker/AGENTS.md`](./dekker/AGENTS.md), [`dekker/AGENTS.dekker.md`](./dekker/AGENTS.dekker.md)).

## Commands

| Task | Command |
| :--- | :--- |
| ULSC Test & Verify | `cargo test --manifest-path ulsc/Cargo.toml --workspace` · `python3 ulsc/scripts/ulsc_verifier_suite.py` |
| Dekker Build & Test | `cargo test --manifest-path dekker/compiler/Cargo.toml --workspace` · `python3 dekker/scripts/arch_fitness.py` · `python3 dekker/scripts/conformance.py` |
| Dekker Lint & Primer | `cargo clippy --manifest-path dekker/compiler/Cargo.toml --workspace --all-targets -- -D warnings` · *(from `dekker/compiler/`)* `cargo run --bin dekker0 -- spec --agent --check` |
| Sibling Skins & Backend | `cargo test --manifest-path backend/Cargo.toml --workspace` · `cargo test --manifest-path binchkn/checker/Cargo.toml` · `cargo test --manifest-path verid/compiler/Cargo.toml --workspace` |
| Library Snippets & Harness | `python3 library/snippets/run_all_snippets.py` · `interlinked verify --target .` |

## Boundaries

| Policy | Scope |
| :--- | :--- |
| **Do freely** | Read code, trace crate DAGs, run tests/Clippy/verifiers across workspaces, make focused edits on a feature branch. |
| **Ask first** | Add dependencies, alter `BCAST`/`UlscNode`/`UlscCapsule` binary layouts or Dekker language/ABI contracts, change CI/governance, or merge PRs. |
| **Never do** | Push directly to `main`, pass `--no-verify`, hand-edit `dekker/AGENTS.dekker.md`, add external crates or `unsafe` to compiler workspaces, introduce `HashMap`/`HashSet` in compiler crates, or emit AI co-author trailers. |

## Task-Tier Routing

| Tier | Scope | Required Rigor |
| :--- | :--- | :--- |
| **Tier 1** | Localized fix / 1–2 files | Edit directly, run single workspace test + Clippy `-D warnings`, atomic commit, report concisely. |
| **Tier 2** | Multi-file feature, lens, or refactor | Use `plan-and-verify`, run affected workspace suites + fitness checks, `sync-docs` if surface changed, Draft PR. |
| **Tier 3** | Core IR (`BCAST`/`.ulsc`), language semantics, prover, runtime ABI | Explicit approval, full workspace + 3-stage `dekker2.c == dekker3.c` fixpoint / `ulsc_verifier_suite.py`, update `docs/assurance-ledger.md` & log ADR. |

## Canonical Examples vs. Legacy Quarantine

| Pattern | Canonical Reference (Mirror This) |
| :--- | :--- |
| ULSC 16B RVSDG, 7 Policy Switches & `.ulsc` Condenser | [`ulsc/crates/ulsc-core/src/node.rs`](./ulsc/crates/ulsc-core/src/node.rs) · [`ulsc/crates/ulsc-condense/src/lib.rs`](./ulsc/crates/ulsc-condense/src/lib.rs) |
| Dekker Stage-0 SoA AST, SMT Prover & Stage-1 `.dk` | [`dekker/compiler/crates/dekker-front/src/ast.rs`](./dekker/compiler/crates/dekker-front/src/ast.rs) · [`dekker/dekker1/src/token.dk`](./dekker/dekker1/src/token.dk) |
| Dekker C11/C23 Guard-Paged Region Runtime | [`dekker/poc/dekker_region.h`](./dekker/poc/dekker_region.h) · [`dekker/poc/dekker_region_par.h`](./dekker/poc/dekker_region_par.h) |
| Sibling Language Checkers & Shared Backend | [`binchkn/checker/src/lib.rs`](./binchkn/checker/src/lib.rs) · [`verid/compiler/crates/verid-sema/src/checker.rs`](./verid/compiler/crates/verid-sema/src/checker.rs) · [`backend/crates/tri-bridge/src/lib.rs`](./backend/crates/tri-bridge/src/lib.rs) |

- **Legacy Quarantine (Do Not Imitate):** Pre-unification `CSC`/`Pi0`/`.psoup` names inside historical `ulsc/prototypes/` or `library/snippets/`; pre-rename `plane` comments in `dekker/poc/`; `dekker/tests/conformance/xfail_dekker1.txt` (remove on fix).

## Known Landmines & Non-Obvious Rules

- **Fixed Binary Layouts:** `sizeof(UlscNode) == 16`, `sizeof(BcastHeader) == 64`, `sizeof(UlscCapsule) == 64` in `ulsc/` are compile-time `const` assertions; bit 6 (`Origin::Inferred`) of `NodeFlags` must stay masked during Plane-0 hashing.
- **Dekker Self-Hosting & `AGENTS.dekker.md` Gate:** Run `dekker0 spec --agent --write` from `dekker/compiler/` (writes `../AGENTS.dekker.md`); preserve bit-exact `dekker2.c == dekker3.c` and warning-free C11 compilation.
- **Strict LF Line Endings:** `.gitattributes` enforces LF (`\n`) repo-wide; CRLF breaks `dekker0 fmt --check`, `spec --agent --check`, and Python verifiers.

## On-Demand Context Hub

- **Rules & Skills Catalog:** [`.agents/INDEX.md`](./.agents/INDEX.md)
- **Workspace Guides & Research Library:** [`ulsc/AGENTS.md`](./ulsc/AGENTS.md) · [`dekker/AGENTS.md`](./dekker/AGENTS.md) · [`dekker/AGENTS.dekker.md`](./dekker/AGENTS.dekker.md) · [`library/README.md`](./library/README.md)
- **Architecture & Decisions:** [`docs/architecture.md`](./docs/architecture.md) · [`docs/assurance-ledger.md`](./docs/assurance-ledger.md) · [`docs/decisions/0003-ulsc-multilanguage-monorepo-topology.md`](./docs/decisions/0003-ulsc-multilanguage-monorepo-topology.md) · [`.github/pull_request_template.md`](./.github/pull_request_template.md)
