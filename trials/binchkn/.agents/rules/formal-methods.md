---
description: Universal formal methods standards covering executable Design-by-Contract, representation invariants, bit-accurate bounded model checking (Kani/CBMC/CrossHair), concurrency/protocol model checking (TLA+/Quint/Alloy/Stateright), and CI proof parity.
---

# Formal Methods & Verification Standards

- **Executable Design-by-Contract:** Encode preconditions, postconditions, and explicit loop ranking functions (monotonically decreasing termination variants) as executable assertions on safety-critical functions—never leave critical invariants solely in prose comments.
- **Representation invariants (`check_rep()`):** Equip stateful data structures, allocators, and state machines with a deterministic `check_rep()` invariant verifier invoked automatically after state mutations in debug, property-test, and fuzz builds.
- **Bit-accurate Bounded Model Checking (BMC):** Write symbolic proof harnesses up to an explicit bound `k` using **Kani** (Rust), **CBMC** (C/C++), or **CrossHair** (Python) for arithmetic overflow/underflow, bounds/slice indexing, unsafe invariants, state transitions, and binary parsers. Always document the exact unwind bound `k` and any stubbed assumptions.
- **Protocol & concurrency model checking first:** Before coding consensus protocols, lock-free algorithms, replication protocols, or distributed state machines, author a lightweight **TLA+**, **Quint**, **Alloy**, or **Stateright** specification proving both **safety** (bad states never happen) and **liveness** (deadlock-, livelock-, and starvation-freedom under fairness).
- **Counterexamples become permanent regressions:** Translate every model-checker or BMC counterexample trace into a minimal, deterministic unit or simulation test before fixing the root cause.
- **CI contract-to-code parity:** Execute `check_rep()` suites, BMC harnesses, and model-checker sanity checks in CI on every change to covered modules so formal specs and proofs cannot silently bit-rot away from production code.
