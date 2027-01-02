# Dekker

> Deterministic systems programming language built on guard-paged SoA Memory Regions, column-effect concurrency, zero-trust capabilities, fail-closed SMT proofs, and a self-hosting compiler (`dekker0` Rust Stage 0 + `dekker1` native `.dk` Stage 1).

- **Stack:** Rust 2021 (`compiler/`, zero external deps, `#![forbid(unsafe_code)]`), native Dekker `.dk` (`dekker1/`, `std/`, `showcase/`), C11/C23 guard-paged runtime (`poc/`), zero-dep Python 3 tooling (`scripts/`, `tools/`).
- **Single Source of Truth:** This file and `.agents/` govern all coding agents. Check `.agents/handoff.md` (if present), [`AGENTS.dekker.md`](./AGENTS.dekker.md) (compiler-generated Dekker syntax primer), and local `AGENTS.md` files.

## Commands

| Task | Command |
| :--- | :--- |
| Build (`dekker0`) | `cargo build --manifest-path compiler/Cargo.toml --bin dekker0` |
| Single Test | `cargo test --manifest-path compiler/Cargo.toml -p <crate> <test_name> -- --nocapture` |
| Affected / Package Test | `cargo test --manifest-path compiler/Cargo.toml -p <crate>` · `python`/`python3 tools/test_runner/dekker_test.py std/ showcase/` |
| Full Test | `cargo test --manifest-path compiler/Cargo.toml --workspace` · `cargo test --manifest-path compiler/Cargo.toml -p dekker-fuzz-smoke` · `python`/`python3 scripts/conformance.py` |
| Lint / Format | `cargo clippy --manifest-path compiler/Cargo.toml --workspace --all-targets -- -D warnings` · *(from `compiler/`)* `cargo run --bin dekker0 -- spec --agent --check` · `interlinked verify --target .` · `interlinked pr-check --target . --base <base> --max-loc 400 --strict` |
| Prove (Fail-Closed) | `cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- prove <file.dk\|dekker.toml>` |

## Boundaries

| Policy | Scope |
| :--- | :--- |
| **Do freely** | Read code, trace callers/graphs, run local tests/linters/builds, make focused edits on a feature branch. |
| **Ask first** | Add/upgrade dependencies, alter public language/ABI/runtime contracts, rename/delete shared modules, change CI/infra, merge PRs, or do broad refactors. |
| **Never do** | Push directly to `main`, pass `--no-verify`, force-push shared branches, commit secrets, hand-edit `AGENTS.dekker.md`, add external crates or `unsafe` to `compiler/`, weaken checks/characterization tests, imitate quarantined legacy patterns, or guess past 2 failed bug hypotheses. |

## Task-Tier Routing

| Tier | Scope | Required Rigor |
| :--- | :--- | :--- |
| **Tier 1** | Localized fix / 1–2 files | Edit directly, run single test + lint, atomic commit, report concisely. No ceremony. |
| **Tier 2** | Multi-file feature or refactor | Brief plan + blast-radius check (`plan-and-verify` / `safe-refactor`), affected suite, `sync-docs` if public surface changed, fresh-context diff review, Draft PR. |
| **Tier 3** | Language semantics, prover, runtime ABI, architecture | Explicit approval upfront, full suite + 3-stage fixpoint, `sync-docs`, fresh-context verifier, Draft PR, log ADR (`record-decision`). |

## Canonical Examples vs. Legacy Quarantine

| Pattern | Canonical Reference (Mirror This) |
| :--- | :--- |
| Stage 0 SoA AST & zero-dep determinism | [`compiler/crates/dekker-front/src/ast.rs`](./compiler/crates/dekker-front/src/ast.rs) · [`compiler/crates/dekker-dir/src/sha256.rs`](./compiler/crates/dekker-dir/src/sha256.rs) |
| Bounded fail-closed SMT solver | [`compiler/crates/dekker-smt/src/solver/mod.rs`](./compiler/crates/dekker-smt/src/solver/mod.rs) |
| Stage 1 native `.dk` compiler module | [`dekker1/src/token.dk`](./dekker1/src/token.dk) |
| Idiomatic Core `.dk` & pure stdlib | [`showcase/multicore_ecs/src/world.dk`](./showcase/multicore_ecs/src/world.dk) · [`std/core/src/math_int.dk`](./std/core/src/math_int.dk) |
| Tier 2 C11/C23 guard-paged runtime | [`poc/dekker_region.h`](./poc/dekker_region.h) · [`poc/dekker_region_par.h`](./poc/dekker_region_par.h) |

- **Legacy Quarantine (Do Not Imitate):** Pre-rename `plane` names in `poc/`/`dekker-c23` comments (never use in new `.dk`; keep existing C ABI symbols intact) and `tests/conformance/xfail_dekker1.txt` (now `0` entries — zero-XFAIL regression gate; `XPASS` or new untracked XFAILs fail CI).

## Known Landmines & Non-Obvious Rules

- **Generated `AGENTS.dekker.md` Gate:** CI checks byte-for-byte drift and `< 2,500` tokens. After changing lexer/builtin/diagnostic/policy tables, run `cargo run --bin dekker0 -- spec --agent --write` from `compiler/` (CWD-sensitive; LF-only).
- **Milestone Reality (Do Not Overclaim):** M1 (`dekker0`) is the **Frozen Reference Oracle**; M2 (`dekker1`) is **Phase 4 Complete** (45 modules, `0` XFAILs); M3 (`P5.1`–`P5.3`) is live; M4 (`v1.0.0` native self-compile) is **Blocked** on `P5.4`–`P5.8`. Tier 2 C23 remains the production backend until M4.
- **Strict LF Line Endings:** `.gitattributes` enforces LF (`\n`); CRLF breaks `dekker0 fmt --check` and `spec --agent --check`.
- **Mandatory Interlinked Commit & PR Size Gates (NEVER BYPASS):** Every commit MUST pass the atomic "And" test (`<= 400` non-lockfile LOC; never lump multiple parallel workers or unrelated fixes into one wave commit), and every Draft PR MUST pass `interlinked pr-check --target . --base <base> --max-loc 400 --strict` and `interlinked verify --target .` before pushing/opening. Slice larger work into small vertical stacked PRs (`<= 400` LOC each) and keep new Stage 1 modules modular (`<= 1,500` lines per `.agents/fitness.json`).
- **Clean-Room & Fixpoint Laws:** Zero third-party crates & `#![forbid(unsafe_code)]` in `compiler/` (except standalone `compiler/fuzz/`); `BTreeMap`/`BTreeSet` for deterministic output; zero `malloc` in `dekker1/`/`poc/`; emitted C must compile warning-free (`-std=c11 -Wall -Wextra -Wpedantic -Werror` on Clang/GCC, `/std:c11` on MSVC) and preserve bit-exact `dekker2.c == dekker3.c`.

## On-Demand Context Hub

- **Rules & Skills Catalog:** [`.agents/INDEX.md`](./.agents/INDEX.md) *(read `INDEX.md` for installed core, stack, and domain packs)*
- **Language Primer & Sharded Hubs:** [`AGENTS.dekker.md`](./AGENTS.dekker.md) · [`compiler/AGENTS.md`](./compiler/AGENTS.md) · [`dekker1/AGENTS.md`](./dekker1/AGENTS.md) · [`poc/AGENTS.md`](./poc/AGENTS.md) · [`ulsc/AGENTS.md`](./ulsc/AGENTS.md)
- **Project Docs:** [`docs/architecture.md`](./docs/architecture.md) · [`docs/assurance-ledger.md`](./docs/assurance-ledger.md) · [`docs/decisions/`](./docs/decisions/0000-template.md) · [`.github/pull_request_template.md`](./.github/pull_request_template.md)
