---
name: agent-orchestration
description: Use to fan out disjoint Tier 2/3 shards when multi-agent is opted in. Skip when shards are coupled or the lockfile leaves it off.
---

# Agent Orchestration

Fan-out mechanics for opted-in, disjoint shards. Planning, blast radius, and evidence live in `plan-and-verify`. Diff review lives in `review-change`. High-assurance patterns: [`references/frontier-patterns.md`](./references/frontier-patterns.md).

## Gate

- `multiAgentDefault` defaults to **false**. Fan out only when the lockfile enables it, the host supports subagents, and shards are disjoint.
- Keep sequential, tightly dependent steps in one thread.
- Tier 1 stays single-agent.

## Pipeline

1. **Wave 0 — Conductor contracts:**
   - Run `interlinked orchestrate plan --target . --goal "<goal>" --files <csv> --write-tasks` to partition non-overlapping glob leases (keep co-change-coupled files in one shard).
   - Land shared types, schemas, and acceptance criteria before workers start.

2. **Wave 1 — Disjoint workers:**
   - Spawn isolated workers (or `.claude/agents/interlinked-worker.md`) from the generated briefs.
   - Each worker claims a lease: `interlinked tasks claim --id <id> --owner <agent> --owner-pid <pid> --files "<globs>"`, edits only leased globs, runs `Single → Affected` via `interlinked run --target . -- <cmd>`, and closes with `interlinked tasks done --id <id> --evidence "..."`.
   - Compiled workspaces: private build dirs per worker, or a single-writer build lock.
   - Record per-shard notes with `interlinked fragment new` instead of shared append-only logs.

3. **Fan-in:**
   - Preview and explicitly merge verified worker worktrees. Never auto-merge blindly.
   - Run `interlinked orchestrate verify --target .` (lease escapes, task evidence, `verify --changed`, `guard`, `cochange`, `pr-check`).

4. **Review handoff:** After fan-in, run `review-change` on the integrated diff. Route blocking defects to the owning shard (escalate after 2 cycles).

## Long-horizon loop

For multi-task DAGs, one atomic node per clean context:

1. `interlinked tasks ready --target .`
2. Claim one task and lease, then work in a fresh session scoped to that lease.
3. Implement and verify under `interlinked run`.
4. Commit, then `interlinked tasks done` with evidence.
5. Repeat until no ready tasks remain.

On reversible shard ambiguity, continue unblocked shards with an isolated `[ASSUMPTION]`. Pause a shard only for hard blockers.
