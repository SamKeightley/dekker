---
name: agent-orchestration
description: Use to fan out disjoint Tier 2/3 shards when multi-agent is opted in. Skip when shards are coupled or the lockfile leaves it off.
---

# Agent Orchestration

Fan-out mechanics for opted-in, disjoint shards. Planning, blast radius, and evidence live in `plan-and-verify`. Diff review lives in `review-change`. High-assurance patterns: [`references/frontier-patterns.md`](./references/frontier-patterns.md).

## Gate

- `multiAgentDefault` defaults to **false**. Fan out only when the lockfile enables it, the host supports subagents, and shards are disjoint.
- **USL Coupling Fan-Out Cap:** Cap worker count $N \le \lfloor\sqrt{(1-\hat{\sigma})/\hat{\kappa}}\rfloor$ from merge/build serialization $\hat{\sigma}$ and cross-shard co-change/interface coupling $\hat{\kappa}$—shrink $N$ (down to `1`) whenever $\hat{\kappa} > 0$ threatens retrograde coordination overhead.
- **Depth-2 Delegation Cap:** Restrict delegation trees to at most **Depth 2** (`Conductor -> Worker`, plus at most one bounded leaf verifier/helper; forbid recursive subagent chains).
- Keep sequential, tightly dependent steps in one thread. Tier 1 stays single-agent.

## Pipeline

1. **Wave 0 — Conductor contracts & Goal-Ancestry Envelope:**
   - Run `interlinked orchestrate plan --target . --goal "<goal>" --files <csv> --write-tasks` to partition non-overlapping glob leases (keep co-change-coupled files in one shard).
   - Stamp every worker brief with a **Goal-Ancestry Envelope** (`Root Goal -> Parent Task ID -> Leased Globs + Acceptance Oracle`) and land shared types/schemas before workers start.

2. **Wave 1 — Disjoint workers & MAST Liveness/Receipt Invariants:**
   - Spawn isolated workers (or `.claude/agents/interlinked-worker.md`) from the generated briefs.
   - Each worker claims a lease: `interlinked tasks claim --id <id> --owner <agent> --owner-pid <pid> --files "<globs>"`, edits only leased globs, runs `Single → Affected` via `interlinked run --target . -- <cmd>`, and closes with `interlinked tasks done --id <id> --evidence "..."`.
   - **MAST Post-Edit Runner Receipt & Persisted-State Liveness:** Require an observed test/gate runner summary *after* the worker's final edit before `tasks done` (blocking premature completion), and forbid prose-only `"waiting"`/`"running"` status claims without a live persisted run ID, timer ID, or task-ledger blocker ID.
   - Compiled workspaces: private build dirs per worker, or a single-writer build lock.
   - Record per-shard notes with `interlinked fragment new` instead of shared append-only logs.

3. **Fan-in & `[ASSUMPTION]` Contagion Check:**
   - Preview and explicitly merge verified worker worktrees. Never auto-merge blindly.
   - Reconcile all `[ASSUMPTION:<task-id>]` tags across shards: if any upstream `<task-id>` assumption is falsified at fan-in, quarantine and re-verify every dependent shard before merging.
   - Run `interlinked orchestrate verify --target .` (lease escapes, task evidence, `verify --changed`, `guard`, `cochange`, `pr-check`).

4. **Review handoff:** After fan-in, run `review-change` on the integrated diff. Route blocking defects to the owning shard (escalate after 2 cycles).

## Long-horizon loop

For multi-task DAGs, one atomic node per clean context:

1. `interlinked tasks ready --target .`
2. Claim one task and lease, then work in a fresh session scoped to that lease.
3. Implement and verify under `interlinked run` (recording a fresh post-edit runner receipt).
4. Commit, then `interlinked tasks done` with evidence.
5. Repeat until no ready tasks remain.

On reversible shard ambiguity, continue unblocked shards with an explicit `[ASSUMPTION:<task-id>]` tag and record consuming task dependencies so falsification invalidates dependents cleanly. Pause a shard only for hard blockers.
