---
name: model-check
description: >-
  Authors and runs executable representation invariants (`check_rep()`),
  bounded model checking harnesses (Kani, CBMC, CrossHair), and protocol or
  concurrency models (TLA+, Quint, Alloy, Stateright), capturing minimal
  counterexample traces. Use when designing or verifying safety-critical state
  machines, lock-free algorithms, parsers, or distributed protocols.
---

# Formal Contract & Model-Checking Workflow

Prove safety, termination, and concurrency invariants mechanically—and turn every discovered counterexample into a permanent regression test.

## Ground Rules

- **Zero-Findings Permission:** If all contracts, BMC harnesses, and protocol models verify cleanly within documented bounds, issue **`PASS — Formal Invariants Verified`**.
- **Explicit Bounds & Assumptions:** Always report the exact unwind depth `k`, state-space bounds, fairness assumptions, and any abstracted/stubbed dependencies—never misrepresent a bounded proof as an unbounded proof.

## Workflow

1. **Select Verification Tier & Scope:**
   - *Data structures & stateful modules:* Add or verify `check_rep()` post-mutation hooks, preconditions/postconditions, and loop termination variants in debug/test builds.
   - *Arithmetic, bounds, unsafe & parsers:* Author or run bit-accurate BMC harnesses (**Kani** for Rust, **CBMC** for C/C++, **CrossHair** for Python) with explicit unwind bounds and zero vacuous `assume` predicates.
   - *Concurrency & distributed protocols:* Author or check a **TLA+**, **Quint**, **Alloy**, or **Stateright** model verifying safety invariants and liveness (deadlock, livelock, starvation freedom).
2. **Execute & Check for Vacuity:**
   - Run the verifier/model checker and inspect cover/reachability properties to confirm proof harnesses are non-vacuous (i.e., valid paths actually reach assertions).
   - Verify CI runs the harnesses/specs on changes to the covered implementation so proofs stay synchronized with code.
3. **Capture Minimal Counterexamples:**
   - On any violation, extract the shortest counterexample trace (exact input values or state/interleaving sequence), cite the violated invariant and `file:line`, and add a deterministic unit/simulation regression test reproducing the trace before fixing.
4. **Verdict:** Record checked invariants, tools, bounds (`k` / state counts), and commands in `docs/assurance-ledger.md`, and issue **`PASS`** or **`BLOCKED`**.
