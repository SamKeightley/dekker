# Binchkn (`/bin/chkn`) — Edition v3.0 (`Freeze 0.1` Reconciled)

> *Within Arenas Scavenged* — a clean-slate systems-to-scripting language research laboratory grounded on **`Freeze 0.1` (`SPEC.md`)**: single-surface Clean C-Brace $k=1$ `LL(1)` syntax, second-class `in`/`inout` access-path borrows + `iso` transfers, unforgeable generational `Link[T @G]` pools, explicit `using [...]` Object-Capability effects, `T ! E` value errors, and `.bcki` contract outlines.

---

## Executive Status (`Freeze 0.1` Live Snapshot vs. Research Roadmap)

See [`docs/00-STATUS-AND-FREEZE-RECONCILIATION.md`](./docs/00-STATUS-AND-FREEZE-RECONCILIATION.md) for the complete four-tier epistemic ledger:
- **Live & Tested Today (`prototype/bck_ll1.py`):** Clean C-Brace `{ ... }` + `//` $k=1$ `LL(1)` lexer/parser, banned bare `=` (`E_BARE_EQ`), structured `break`/`continue` loop gate (`E_LOOP_CTRL`), `in`/`inout`/`iso`/`val`/`mut`/`secret` branch-taint gate (`E_SECRET_BRANCH`), `@isr` arena/par rejection, `.bcki` outliner, `??` hole JSON inspector, `--agent-diag`, and `7` Rosetta `.bck` modules.
- **Immediate Next Job (`Freeze 0.2`):** Complete modular type/unit unifier, Second-Class Access-Path Borrow Checker, `@G` pool-scope confinement on generational `Link[T @G]`, and a boring freestanding C11 backend.
- **Long-Horizon Research Goals:** 16-byte `BCAST` RVSDG, direct native codegen & `CF=1` ABI benchmarks, backend Constant-Time ISA whitelist corpus, 5-Ring `bck.*` stdlib, residual-preserving `morph`, DST harness, and opt-in flow/CEGIS tools.

## Quarantine Boundary

Binchkn is strictly isolated from the sibling Dekker compiler lab—zero shared code and zero ungraduated design drift. Mechanisms must pass all four gates in [`docs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](./docs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md).

## Documentation Library (`docs/00` – `docs/23`)

Start at [`docs/00-STATUS-AND-FREEZE-RECONCILIATION.md`](./docs/00-STATUS-AND-FREEZE-RECONCILIATION.md), browse [`docs/INDEX.md`](./docs/INDEX.md), or open [`docs/binchkn_v3_0_analytical_report.pdf`](./docs/binchkn_v3_0_analytical_report.pdf).

## Run the Live Checker & Unit Tests

```bash
python prototype/bck_ll1.py
python prototype/bck_ll1.py sema rosetta/
python -m unittest discover -s tests -v
```
