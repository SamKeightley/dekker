---
name: orient-codebase
description: Use at session start, from a handoff, or on unfamiliar repos to map tasks and slices. Skip when already oriented on the same task.
---

# Orient Codebase

Build a short working model. Lost-in-the-Middle: keep always-on context small, load only what the current task needs, and never dump skill bodies or large trees into context.

## Steps

1. **Handoff, queue, and lockfile posture:**
   - If `.agents/handoff.md` exists, read it for verified facts, ruled-out hypotheses, and the next command.
   - If `.agents/tasks.json` exists, run `interlinked orchestrate status --target .` (or `interlinked tasks ready --target .`) before picking work.
   - If `.agents/interlinked.lock.json` exists, note `multiAgentDefault` (default `false`) and `posture` (`standard`, `raised`, or `locked`):
     - Orchestrate only when the lockfile enables multi-agent work **and** shards are disjoint. Otherwise stay single-agent and use `plan-and-verify` for Tier 2/3.
     - **`standard`:** Normal `AGENTS.md` Boundaries apply.
     - **`raised`:** Ask before adding dependencies, modifying auth/crypto/build/CI/persistence boundaries, or making external network calls; require a fresh-context review on Tier 2+.
     - **`locked`:** Read-only audit / untrusted PR triage—zero file writes, zero commits, zero mutating shell commands, and zero outbound network calls.

2. **High-signal entry points:**
   - Read root `AGENTS.md` (Canonical Examples, Legacy Quarantine, Known Landmines) and `docs/architecture.md` if present.
   - Read `docs/decisions/TOMBSTONES.md` if present.
   - Read a local sharded `AGENTS.md` only for directories you will edit.
   - Read `.agents/INDEX.md` as a **catalog** of rule and skill names plus when-to-use lines. Open a `SKILL.md` body only when the current task needs that skill.

3. **Structural navigation:**
   - Read the primary workspace manifest (`Cargo.toml`, `package.json`, `pyproject.toml`, `go.mod`, `CMakeLists.txt`).
   - Prefer LSP, workspace graphs, or `interlinked map --target . --max-tokens 1500` (`--changed` when resuming dirty work). Use targeted `ripgrep` for literal lookups.
   - Skip generated, vendored, and build-artifact directories. Prefer `git ls-files` or depth-1 listings before recursing.

4. **Git momentum:** Run `git status --short` and `git log -n 10 --oneline`.

5. **Active slice:** Open the Canonical Example and the source/test files for the task. Load only the skill whose description matches this task; do not treat solve-the-prompt as proof the right skill fired.

6. **Stale context:** If commands, examples, quarantine, or landmines drifted, note it (or run `audit-context` if widespread). If lockfile `interlinkedVersion` is behind upstream, mention `interlinked check-update --target .` and offer `upgrade --dry-run`—never auto-upgrade mid-task; skip silently when offline.
