# Binchkn Unification Baseline (Freeze 0.1 + v2.9)

> **Status:** Read-only imported baseline for the Binchkn-into-Dekker unification.
> **Governance:** [`docs/decisions/0002-unify-binchkn-into-dekker.md`](../../decisions/0002-unify-binchkn-into-dekker.md).

This directory preserves the normative Binchkn Freeze 0.1 specification, LL(1) grammar, deferred-feature ledger, and key v2.2/v2.9 architectural reconciliation monographs imported from the standalone Binchkn research repository. Dekker remains the authoritative implementation codebase; documents here serve as the design baseline and parity reference during unification.

## Normative Specification & Grammar

| File | Description |
| :--- | :--- |
| [`SPEC.md`](./SPEC.md) | Binchkn core specification, Freeze 0.1 (top-level index and authority rules) |
| [`DEFERRED.md`](./DEFERRED.md) | Features intentionally deferred out of Freeze 0.1 |
| [`grammar/binchkn.ebnf`](./grammar/binchkn.ebnf) | Authoritative LL(1) EBNF grammar for Freeze 0.1 |

### Specification Chapters (`spec/`)

| File | Chapter |
| :--- | :--- |
| [`spec/01-lexicon.md`](./spec/01-lexicon.md) | 01 — Lexicon |
| [`spec/02-grammar.md`](./spec/02-grammar.md) | 02 — Grammar notes |
| [`spec/03-modules-profiles.md`](./spec/03-modules-profiles.md) | 03 — Modules, names, and profiles |
| [`spec/04-types.md`](./spec/04-types.md) | 04 — Types |
| [`spec/05-places-ownership.md`](./spec/05-places-ownership.md) | 05 — Places and ownership |
| [`spec/06-control-errors.md`](./spec/06-control-errors.md) | 06 — Control flow and errors |
| [`spec/07-memory.md`](./spec/07-memory.md) | 07 — Memory |
| [`spec/08-capabilities-secrets.md`](./spec/08-capabilities-secrets.md) | 08 — Capabilities and secrets |
| [`spec/09-runtime-ffi.md`](./spec/09-runtime-ffi.md) | 09 — Runtime, prelude, and FFI |
| [`spec/10-diagnostics.md`](./spec/10-diagnostics.md) | 10 — Diagnostics |
| [`spec/11-semantics.md`](./spec/11-semantics.md) | 11 — Semantics |

## Unification & Architectural Monographs (`monographs/`)

| File | Title |
| :--- | :--- |
| [`monographs/00-FREEZE-RECONCILIATION.md`](./monographs/00-FREEZE-RECONCILIATION.md) | 00 — Freeze 0.1 and the v2.2 research record |
| [`monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md`](./monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md) | 00 — Executive Status, Freeze 0.1 Reconciliation & Epistemic Ledger |
| [`monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](./monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md) | 07 — Graduation Ledger & Counterfactual Tombstones |
| [`monographs/10-DEKKER-BINCHKN-OMNI-AND-THE-MISSING-HORIZON.md`](./monographs/10-DEKKER-BINCHKN-OMNI-AND-THE-MISSING-HORIZON.md) | 10 — Comparing Consensus Designs, Omni-200, the Dekker Lab & Binchkn |
| [`monographs/12-TWENTY-EIGHT-BLIND-SPOTS-AND-UNIFICATION.md`](./monographs/12-TWENTY-EIGHT-BLIND-SPOTS-AND-UNIFICATION.md) | 12 — The 28 Systemic Blind Spots: Partitioned into Language Laws, Library Contracts & Future Tools |
| [`monographs/15-BCAST-128BIT-RVSDG-ALGEBRA.md`](./monographs/15-BCAST-128BIT-RVSDG-ALGEBRA.md) | 15 — `BCAST` 128-Bit RVSDG Intermediate Representation (Stage-B Research Design) |
| [`monographs/19-STANDARD-LIBRARY-AUDIT-AND-DUAL-SPEC.md`](./monographs/19-STANDARD-LIBRARY-AUDIT-AND-DUAL-SPEC.md) | 19 — Standard Library Audit & Five-Ring OS/Freestanding `bck.*` Specification |
| [`monographs/22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md`](./monographs/22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md) | 22 — Architectural Cohesion & The Twelve Reconciled Constitutional Laws |

## Conformance Corpus & Rosetta Programs

The companion `.bck` test corpus is imported under [`tests/conformance/binchkn/`](../../../tests/conformance/binchkn/):

- [`tests/conformance/binchkn/INDEX.md`](../../../tests/conformance/binchkn/INDEX.md) — Corpus index
- `tests/conformance/binchkn/rosetta/` — 7 end-to-end Rosetta programs (`01_verlet_soa.bck` .. `07_scavenge_logs.bck`)
- `tests/conformance/binchkn/positive/` — 5 positive conformance workloads (`w0_runqueue.bck` .. `w4_cli.bck`)
- `tests/conformance/binchkn/negative/` — 21 negative diagnostic tests (`e_*.bck`)
