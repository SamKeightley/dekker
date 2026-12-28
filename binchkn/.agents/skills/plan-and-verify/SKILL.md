---
name: plan-and-verify
description: Use on Tier 2/3 tasks to plan blast radius, implement, and verify with evidence. Skip for localized Tier 1 edits.
---

# Plan and Verify

Tier 2/3 spine: plan, implement, verify, and report evidence. Fan out only through `agent-orchestration` when opted in and shards are disjoint. Review through `review-change`.

## Steps

1. **Confirm tier, scope, and blast radius:**
   - Identify the goal, acceptance criteria, and likely files.
   - Check Canonical Examples, Legacy Quarantine, and any sharded `AGENTS.md`.
   - Run `interlinked impact --target . --files <csv>` with LSP `find-references` or workspace graphs so producers, callers, and tests update together.
   - Surface ambiguous requirements before editing. Use `spec-feature` when the prompt is underspecified.

2. **Draft a compact plan:**
   - Outline 3–6 ordered steps, target files, blast radius, and verification commands (`Single → Affected → Full`).
   - Stay single-agent unless `.agents/interlinked.lock.json` enables `multiAgentDefault` **and** the work splits into disjoint shards. In that case, hand fan-out to `agent-orchestration`.
   - Identify dead code or obsolete flags that can be deleted in the same change.
   - For Tier 3, get one upfront plan approval; planned actions inside that scope are then pre-authorized.
   - If refactoring untested legacy code, invoke `safe-refactor` first (Feathers: pin observed behavior with characterization tests before editing).
   - Everyday TDD: write a failing test, then the minimal green change (Beck Red-Green). Choose the oracle by risk: example tests on Tier 1; properties or invariants on Tier 2; property, differential, or metamorphic oracles on Tier 3. Mutation hardening lives in the `mutation-tdd` pack skill when installed.

3. **Execute continuously:**
   - After the plan is defined or approved, run through verification and evidence without pausing to ask whether to continue.
   - On reversible ambiguity, keep unblocked work moving, isolate a recommended `[ASSUMPTION]`, and surface the override in the summary.
   - Halt only for: unplanned irreversible or destructive scope, missing secret or access, or the 2-hypothesis stop (finish independent steps first).
   - Make focused edits mirroring Canonical Examples. No drive-by refactors.

4. **Verify:**
   - Iterate Single Test, then Affected / Package Test, then the full applicable suite after final edits.
   - If two hypotheses fail, switch to `systematic-debug`.

5. **Review:**
   - On Tier 2/3, run `review-change` against the diff, spec, and `AGENTS.md` (fresh-context reviewer when the host has subagents).
   - If you hit a non-obvious trap or made a Tier 3 choice, invoke `compound-and-prune` or `record-decision`.

6. **Report with evidence:**
   - For multi-file changes, present a Change Guide in comprehension order, blast radius checked, exact commands with pass/fail, and open risks.
