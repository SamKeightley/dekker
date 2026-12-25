# RFC NNNN: Short Title

- **Status:** Draft | Accepted | Implemented
- **Target Phase / Edition:** Phase X / Edition `2027`
- **Tracking Issue:** `#...`

## 1. Motivation & Minimum-Step UX
What human/agent problem does this solve, and how does it keep surface syntax joyful and low-friction?

## 2. Architectural Compression Check
How does this compound with SoA `region`s, the Column-Effect Lattice, Capabilities, and Embedded SMT?

## 3. Normative Grammar, Typing & Effect Semantics
Exact EBNF additions, type rules, effect lattice impacts, and `DK-E*` / `DK-T*` diagnostics.

## 4. Lowering & Minimum-Instruction Plumbing
Exact C23 (`dekker-c23`) and Tier-1 LIR (`lir.dk`) lowering, instruction-count (`E8`) and binary-size (`B8`) impact.

## 5. Verification & Fail-Closed Rules
SMT proof obligations (`--mode=dev` vs. `--mode=release`) and soundness invariants.

## 6. Conformance Tests & Alternatives Rejected
List positive, compile-fail, prove-pass, prove-fail, and run-output fixtures.
