# Assurance Ledger — Binchkn

> Finite coverage record for bounded, convergent security and fault audits (`convergent-audit`). Keep this file concise: agents skip `Accepted Risk` entries and unchanged `Verified` surfaces instead of re-auditing from scratch.

## Threat Model & Severity Floor

- **Trust Boundaries:** `.bck` source, corpus files, and CLI paths are untrusted input to `prototype/bck_ll1.py`. The freeze contract in `SPEC.md` and `grammar/binchkn.ebnf` is trusted. Interlinked harness files under `.agents/` are local agent tooling.
- **Out of Scope / Attacker Assumptions:** Network services, package supply chain, and a production compiler backend are out of scope for freeze 0.1. Local root compromise is out of scope.
- **Release Gate:** `0 open Blocker / High findings`, deterministic gates green, convergence delta `= 0`. Freeze gates: `python prototype/bck_ll1.py` and `python -m unittest discover -s tests -v`.

## Attack-Surface & Invariant Coverage Matrix

| Surface / Invariant | Location | Lane | Status | Verified Commit | Notes / Proof |
| :--- | :--- | :--- | :--- | :--- | :--- |
| Freeze corpus accept/reject | `corpus/`, `rosetta/` | Soundness | Pending | — | `python prototype/bck_ll1.py` |
| Checker unit tests | `tests/test_bck_ll1.py` | Correctness | Pending | — | `python -m unittest discover -s tests -v` |
| LL(1) `k = 1` and no bare `=` | `grammar/binchkn.ebnf`, `SPEC.md` | Language | Pending | — | Ask first before freeze changes |
| Dekker quarantine | `bck.toml`, `AGENTS.md` | Isolation | Pending | — | `allow_dekker_imports = false` |

> Allowed statuses: `Pending` · `Verified (Tool + Test)` · `Verified (Audit + Retraction)` · `Accepted Risk` · `Open Finding`

## Accepted Risks (Do Not Re-Report Unless Assumptions Change)

| ID | Risk Summary | Rationale / Compensating Control | Approved By & Date |
| :--- | :--- | :--- | :--- |
| _None yet_ | — | — | — |

## Audit Sign-Off History

| Date | Commit | Scope | Deterministic Gate | Confirmed Blocker/High | Verdict |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `<YYYY-MM-DD>` | `<sha>` | Initial setup | Pending | — | Pending |
