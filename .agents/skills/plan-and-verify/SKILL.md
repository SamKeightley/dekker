---
name: plan-and-verify
description: >-
  Use this skill for Tier 2 (multi-file feature or refactor) and Tier 3
  (schema, auth, infra, or architectural) tasks to map blast radius, plan
  upfront, keep diffs focused, and verify via fresh-context review. Skip for
  Tier 1 localized fixes.
---

# Plan and Verify

Execute non-trivial changes reliably on both small and large codebases without over-engineering simple edits.

## Steps

1. **Confirm tier, scope, and blast radius:**
   - Identify the user goal, acceptance criteria, and likely files affected.
   - Check Canonical Examples, **Legacy Quarantine**, and any sharded subdirectory `AGENTS.md`.
   - If modifying a shared utility, public API, or core type, map all downstream consumers structurally (LSP `find-references`, workspace dep-graph, or targeted search) so producer and callers update atomically.
   - **Temporal Co-Change Radar:** Run `interlinked.py cochange` (or `git log --name-only -n 30 -- <target-files>`) to surface hidden logical coupling—files that historically change together without static import edges.
   - Surface ambiguous requirements or risky trade-offs *before* editing.
2. **Draft a compact plan:**
   - Outline 3–6 ordered steps, target files, blast radius, and exact verification commands (single → affected → full).
   - **Subtractive-LOC & Complexity Delta:** Identify dead code, obsolete flags, or redundant wrappers that can be deleted in the same change, and verify planned edits do not inflate cognitive complexity without justification.
   - For Tier 3 changes (schema, public API, auth, infra, new dependencies), wait for explicit user approval before editing.
   - If refactoring legacy or under-tested code, invoke `safe-refactor` to add characterization tests *before* editing production code.
3. **Implement incrementally:**
   - Make focused edits mirroring Canonical Examples; never copy patterns from Legacy Quarantine or bundle drive-by refactors.
4. **Run verification progression:**
   - Iterate with **Single Test**, then run **Affected / Package Test** (on monorepos/workspaces), then the full applicable check suite (tests, lint, typecheck, build) after final edits.
   - If two hypotheses fail on a stubborn error, stop guessing and switch to `systematic-debug`.
5. **Fresh-context Builder / Verifier check:**
   - Inspect `git diff` and `git diff --stat` for stray debug logs, unintended edits, missing edge cases, or unjustified LOC/complexity growth.
   - For high-blast-radius Tier 2/3 changes, delegate a read-only verification pass to a **fresh-context verifier subagent** (given only `git diff`, `AGENTS.md`, and acceptance criteria) to eliminate builder confirmation bias.
   - If you hit a non-obvious trap or made a Tier 3 choice, invoke `compound-and-prune` or `record-decision`.
6. **Report with evidence:**
   - Summarize changes, blast radius checked, exact commands run with pass/fail status, and any open risks.
