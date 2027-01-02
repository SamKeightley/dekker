# Verid Unification Baseline (Phases 1–4 + Freeze 0.2)

> **Status:** Read-only imported baseline for the Verid + Binchkn unification into Dekker.
> **Governance:** [`docs/decisions/0002-unify-binchkn-into-dekker.md`](../../decisions/0002-unify-binchkn-into-dekker.md) · Research Portal: [`docs/research/README.md`](../README.md) · Companion baseline: [`docs/research/binchkn/README.md`](../binchkn/README.md).

This directory preserves the normative **Verid** Phases 1–4 clean-slate specification, mechanically verified `0`-conflict `LL(1)` (`k = 1`) grammar (`114` terminals, `186` non-terminals, `401` productions), and architectural unification delta monograph. Dekker remains the authoritative implementation codebase; documents here serve as the first-principles design baseline, cognitive chunking reference, and semantic parity oracle during unification.

## Normative Specification & Grammar

| File | Description |
| :--- | :--- |
| [`SPEC.md`](./SPEC.md) | Complete Phases 1–4 first-principles language synthesis, 36-row Evidence Matrix, 8-Axis Bridge, formal `LL(1)` rationale, Rosetta analysis, 6-language cognitive benchmark, and Tombstone critique |
| [`grammar/verid.ebnf`](./grammar/verid.ebnf) | Mechanically verified `0`-conflict `LL(1)` (`k = 1`) EBNF grammar (`114` terminals, `186` non-terminals, `401` productions) |

## Unification & Architectural Monographs (`monographs/`)

| File | Title |
| :--- | :--- |
| [`monographs/01-VERID-UNIFICATION-DELTA.md`](./monographs/01-VERID-UNIFICATION-DELTA.md) | 01 — Verid Unification Delta onto the Dekker + Binchkn Backbone (Shared Freeze 0.2 Invariants vs. 5 Net-New Contributions) |

## Reference Tooling & Shared Primary Backend

| Component | Path | Description |
| :--- | :--- | :--- |
| **Stage-0 Rust Reference Compiler (`verid0`)** | [`trials/verid/compiler/`](../../../trials/verid/compiler/) ([`Cargo.toml`](../../../trials/verid/compiler/Cargo.toml)) | Zero-dependency, `#![forbid(unsafe_code)]` Rust workspace (`verid-front`, `verid-sema`, `verid-cli`) enforcing `LL(1)` continuation lexing/parsing, 3-pass Freeze 0.2 semantic verification, `.vdi` outlines, `--hole-json`, and `--agent-diag` |
| **Mechanical `LL(1)` Prover** | [`trials/verid/prototype/verid_ll1.py`](../../../trials/verid/prototype/verid_ll1.py) | Zero-dependency Python 3 `NULLABLE`/`FIRST`/`FOLLOW` fixed-point `LL(1)` conflict prover and $O(N)$ predictive stack parser |
| **Shared 3-Language Primary Backend** | [`backend/`](../../../backend/) ([`README.md`](../../../backend/README.md)) | Unified `primary-ir` 12-gate constitutional verifier, Stage-A freestanding C11/C23 emitter (`primary-c11`), Stage-B 16-byte `BCAST` RVSDG engine (`primary-bcast`), and 3-language lowering bridge (`tri-bridge`) |

## Conformance Corpus & Rosetta Programs

The companion `.vd` conformance and diagnostic trap corpus resides under [`tests/conformance/verid/`](../../../tests/conformance/verid/):

- [`tests/conformance/verid/INDEX.md`](../../../tests/conformance/verid/INDEX.md) — Corpus index & expected diagnostic table
- `tests/conformance/verid/rosetta/` — 5 end-to-end Rosetta programs (`01_kinematics_dsp.vd` .. `05_verification_specs.vd`)
- `tests/conformance/verid/positive/` — 5 focused positive conformance workloads (`w1_soa_units.vd` .. `w5_inline_laws.vd`)
- `tests/conformance/verid/negative/` — 12 negative Freeze 0.2 diagnostic trap tests (`e_link_forgery.vd` .. `e_loop_ctrl.vd`)
