---
name: garbage-collect
description: Use periodically or post-release to sweep entropy, expired landmines, and dead links. Skip for mid-task feature work.
---

# Garbage Collect

Periodic entropy sweep: retire expired items, refresh stale evidence, and ship a small cleanup PR. Instruction-drift diagnosis belongs to `audit-context`. Graduating a repeated defect into a fitness gate belongs to `compound-and-prune`.

## Steps

1. **Run harness diagnostics:**
   - Execute `interlinked doctor --target .` (Python fallback: `python interlinked.py doctor --target .`) to surface a prioritized health score and concrete findings.

2. **Sweep bounded entropy:**
   - **Retire expired landmines and tombstones:** Delete or resolve `[retire-when: ...]` items whose trigger date or version has passed across `AGENTS.md`, sharded `AGENTS.md`, `.agents/rules/`, and `docs/decisions/TOMBSTONES.md`.
   - **Roll up pending fragments:** Consolidate pending `docs/fragments/` entries via `interlinked fragment rollup --target . --into <doc.md>`.
   - **Refresh stale assurance evidence:** Update drifted commit SHAs or stale entries in `docs/assurance-ledger.md` only after re-verifying the affected checks.
   - **Prune dead surfaces:** Fix or remove broken internal doc links, orphaned references, unused exports, or obsolete prose already enforced by linters or `.agents/fitness.json`.
   - **Declared contracts:** Align drifted paths with the current repository. Ask before altering human-declared policies.

3. **Ship a strictly scoped cleanup Draft PR:**
   - Keep the sweep bounded (`<= 200` LOC net diff, zero unrelated behavioral changes).
   - Run the full applicable test/lint suite (for example via `interlinked run --target . -- <cmd>`) and confirm `interlinked doctor --target .` improves with zero regressions.
   - Open a concise cleanup Draft PR summarizing retired items, health-score delta, and verification evidence.
