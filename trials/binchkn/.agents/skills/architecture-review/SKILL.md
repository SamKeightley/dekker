---
name: architecture-review
description: Use on new or brownfield repos to audit complexity, clones, dead code, complecting, and layer ratchets. Skip typo-only diffs.
---

# Objective Architecture & Health Review

Replace vague "is the code clean?" impressions with measured structural evidence and actionable ratchet thresholds.

## Skip
Skip when the diff is typo-only, comment-only, or formatting-only and does not change module boundaries, state, control flow, or public interfaces.

## Ground Rules
- **Zero-Findings Permission:** If structural metrics pass and boundaries are clean, report **`PASS — Healthy Architecture`** without inventing stylistic churn.
- **No Unjustified Abstractions:** Never recommend splitting cohesive code into shallow wrappers or forcing DRY across <3 unrelated sites.

## Steps
1. **Run Objective Health Scanners:**
   - Cognitive Complexity: list functions exceeding `15`.
   - Clones: `npx jscpd .` (or a local sliding-window fallback if scanners are unavailable).
   - Dead code / unused deps: `knip`, `cargo-udeps`, `vulture`, or `deadcode`.
   - Boundary fitness: import/layer checks or `cargo tree` / `nx graph` / `go list -deps` for cycles or inverted deps.
2. **Essential vs Accidental & Complecting Sample:**
   - On hotspots, list mutable state and control flags. If deleting one leaves the domain invariant intact, flag it as **accidental**.
   - Flag complecting: one construct that braids two independent change axes (state+control, policy+mechanism, identity+value). Prefer simple (uncomplected) over easy (familiar/nearby).
   - Also flag mixed I/O in pure logic, shallow pass-through wrappers, flag-heavy abstractions, and duplicated business rules.
   - **Token-economy (`agent-legibility.md`):** buried public contracts, dynamic symbol lookups, junk-drawer `utils`, commented-out dead code.
3. **Deliver Ratchet Action Plan:** Group findings into **Structural Blockers**, **Ratchet Cleanup**, and **CI Ratchet Config**.
