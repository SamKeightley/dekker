# Dekker RFC Process & Edition `2027` Governance

Every substantial change to **Dekker Core**, the **Memory Model (`M1`–`M24`)**, the **Effect/SMT Plane**, or **Domain Extension Profiles (`v1.1+`)** passes through a lightweight, high-rigor RFC process.

## The Five Architectural-Compression Gates (`R100`)

Before an RFC can be accepted, it must explicitly prove:
1. **Compounds with the Core Pillars:** Does it strengthen Guard-Paged SoA `region`s, the Interprocedural Column-Effect Lattice, Zero-Ambient-Authority Capabilities, or Embedded SMT Proofs?
2. **Minimum-Step Efficiency Above & Below (`Law 2`):** Does everyday user/agent syntax stay clean and effortless while lowering to the minimum number of CPU instructions, cache misses, and DRAM bytes?
3. **Zero Hidden Overhead (`B1`–`B8` / `C1`–`C8`):** Does it preserve zero global heap, zero GC, zero unwind tables, fast compile throughput, and hard binary-size budgets?
4. **Fail-Closed Verification Semantics:** How does it behave under `--mode=dev` vs. `--mode=release` and `dekker prove`?
5. **Conformance & Self-Hosting Parity:** What conformance fixtures (`tests/conformance/`) and `dekker1` parity requirements gate stabilization?

## Lifecycle
1. Copy `rfcs/0000-template.md` to `rfcs/NNNN-short-title.md` and open a PR.
2. Link the corresponding issue from `docs/IMPLEMENTATION_PLAN.md`.
3. Once merged, track implementation against conformance tests and CI budgets.
