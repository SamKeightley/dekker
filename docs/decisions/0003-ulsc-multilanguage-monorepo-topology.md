# ADR 0003: Multi-Language Monorepo Topology (`ulsc/`, `dekker/`, `binchkn/`, `verid/`, `backend/`, `library/`)

- **Status:** Accepted
- **Date:** 2026-12-29

## Context

With the creation of the **Unified Logic Separation Core (`ULSC`)** (`16B` Plane-0 RVSDG, 3-plane `BCAST`, 7 bifurcated policy switches, and Stratum-0 `.ulsc` silicon proof condensation) alongside **Dekker**, **Binchkn**, **Verid**, and the broader **`New Language Dev`** research corpus, keeping Dekker scattered across the repository root while nesting sibling languages under `trials/` obscured the peer relationship between surface skins and the shared semantic core.

## Decision

1. Move Dekker's compiler, self-hosted `dekker1/`, C11/C23 `poc/` runtime, `std/`, `showcase/`, `tests/`, `tools/`, `scripts/`, `benchmarks/`, and language `docs/` into top-level [`dekker/`](../../dekker/README.md) via `git mv` to preserve full blame history and relative `../dekker1` / `../poc` build paths.
2. Add the complete [`ulsc/`](../../ulsc/README.md) workspace at the repository root.
3. Promote [`binchkn/`](../../binchkn/README.md) and [`verid/`](../../verid/README.md) from `trials/` to top-level sibling language directories alongside [`backend/`](../../backend/README.md).
4. Consolidate all empirical studies, `New Language Dev` architectural syntheses, and executable reference prototypes into [`library/`](../../library/README.md) and [`library/snippets/`](../../library/snippets/run_all_snippets.py).

## Consequences

- New surface languages or domain skins targeting `ULSC` can be added cleanly as top-level peer directories without colliding with Dekker's self-hosting build scripts.
- All existing Dekker relative tool paths (`dekker/compiler` -> `../dekker1`, `../poc`, `../AGENTS.dekker.md`) remain unchanged and verified in CI.
