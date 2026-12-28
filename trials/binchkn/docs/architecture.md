# Architecture Overview — Binchkn

> Keep this document concise and high-signal so any engineer or coding agent can understand the system in one read. Update it when boundaries or data flows change.

## System Summary

Binchkn is a clean-room language laboratory. `SPEC.md` and `spec/` are normative freeze 0.1. `prototype/bck_ll1.py` is the reference checker. `rosetta/` holds freeze-aligned programs; `corpus/` holds fail-closed traps. `docs/` is the v2.2 research record and loses to the freeze on disagreement.

## Components & Boundaries

| Component | Location | Responsibility |
| :--- | :--- | :--- |
| Freeze contract | [`SPEC.md`](../SPEC.md), [`spec/`](../spec/) | Normative freeze 0.1. |
| Grammar | [`grammar/binchkn.ebnf`](../grammar/binchkn.ebnf) | LL(1) surface grammar. |
| Reference checker | [`prototype/bck_ll1.py`](../prototype/bck_ll1.py) | Accept freeze-legal programs; reject corpus traps. |
| Freeze programs | [`rosetta/`](../rosetta/) | Canonical freeze-aligned `.bck`. |
| Negative corpus | [`corpus/`](../corpus/INDEX.md) | Fail-closed traps and original freeze positives. |
| Research record | [`docs/`](./INDEX.md) | v2.2 monographs. Freeze wins on disagreement. |
| Agent harness | [`.agents/`](../.agents/INDEX.md) | Interlinked catalog, lockfile, and Day-2 sensors. |

## Key Invariants & Contracts

- Freeze 0.1 is the implementation contract.
- Grammar stays LL(1) with `k = 1`.
- Bare `=` is illegal.
- Zero third-party Python packages.
- Dekker imports stay forbidden (`allow_dekker_imports = false`).

## External Integrations & Data Stores

- None. The freeze checker and tests use the Python 3.10+ standard library only.

## Decision History

Significant architectural choices are recorded in [`docs/decisions/`](./decisions/0000-template.md). Language graduation tombstones remain in [`docs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](./07-GRADUATION-LEDGER-AND-TOMBSTONES.md).
