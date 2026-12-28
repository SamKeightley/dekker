# Binchkn (`/bin/chkn`) — Agent Routing Map (`v3.0` / `Freeze 0.1` Reconciled)

> Standalone language research lab extending `Freeze 0.1`: single Clean C-Brace $k=1$ `LL(1)` `.bck` grammar, second-class `in`/`inout` borrows, generational `Link[T @G]` handles, `T ! E` errors, and OCap `using [...]` effects.

- **Live Stack:** Zero-dependency Python 3.10+ checker (`prototype/bck_ll1.py`), Clean C-Brace Rosetta corpus (`rosetta/`), unit tests (`tests/test_bck_ll1.py`).
- **Quarantine & Epistemic Rule:** Strictly isolated from Dekker. Never report paper proposals (`BCAST`, native `CF=1` ABI, heuristic survey weights) as implemented compiler facts.

## Commands

| Task | Command |
| :--- | :--- |
| Verify Rosetta + 6 Traps + Freeze 0.2 Sema | `python prototype/bck_ll1.py` |
| Run Freeze 0.2 Semantic Pass & Expanded Outline | `python prototype/bck_ll1.py sema --outline <file.bck>` |
| Run Unit Test Suite | `python -m unittest discover -s tests -v` |
| Compact JSONL Diagnostics | `python prototype/bck_ll1.py check --agent-diag rosetta/` |
| Inspect `??` Synthesis Holes | `python prototype/bck_ll1.py check --hole-json <file.bck>` |
| Emit `.bcki` Contract Outline | `python prototype/bck_ll1.py outline <file.bck>` |
| Heal C-isms & Format | `python prototype/bck_ll1.py fmt --heal <file.bck>` |

## Canonical References

| Topic | File |
| :--- | :--- |
| Status & `Freeze 0.1` Reconciliation | [`docs/00-STATUS-AND-FREEZE-RECONCILIATION.md`](./docs/00-STATUS-AND-FREEZE-RECONCILIATION.md) |
| Documentation Index (`00`–`23`) | [`docs/INDEX.md`](./docs/INDEX.md) |
| Borrows & Generational `Link[T @G]` Law | [`docs/02-MEMORY-AND-SECURITY-LS-UCA.md`](./docs/02-MEMORY-AND-SECURITY-LS-UCA.md) |
| Reconciled `LL(1)` EBNF Grammar | [`docs/04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md`](./docs/04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md) |
| Implementation Plan (Checker + C11 First) | [`docs/16-MASTER-IMPLEMENTATION-PLAN.md`](./docs/16-MASTER-IMPLEMENTATION-PLAN.md) |
