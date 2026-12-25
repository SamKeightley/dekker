---
name: orient-codebase
description: >-
  Use this skill at the start of a new session on an unfamiliar or large
  brownfield repository, when resuming from a handoff, or after major
  structural changes to map the active slice rapidly with minimal token waste.
---

# Orient Codebase

Build an accurate mental model quickly—especially on large codebases—without dumping unnecessary files into context.

## Steps

1. **Check for an active session handoff first:**
   - If `.agents/handoff.md` exists, read it immediately to pick up verified facts, ruled-out hypotheses, and the exact next command.
2. **Read high-signal entry points:**
   - Read root `AGENTS.md` (note **Canonical Examples**, **Legacy Quarantine**, and **Known Landmines**) and `docs/architecture.md` (if present).
   - Check if any subdirectory/package you plan to edit contains a local sharded `AGENTS.md` and read it.
   - Scan filenames in `docs/decisions/` only if relevant to your task.
3. **Prefer structural navigation over blind grep:**
   - Read the primary workspace/package manifest (`Cargo.toml`, `package.json`, `pnpm-workspace.yaml`, `pyproject.toml`, `go.mod`, `CMakeLists.txt`).
   - Use structural queries first when tracing symbols or dependencies: LSP (`go-to-definition`, `find-references`, call hierarchy), workspace graph commands (`cargo tree`, `nx graph`, `go list -deps`), or local AST/code-graph MCP tools if installed. Fall back to targeted `ripgrep` only when structural tools aren't available.
   - Skip generated, vendored, and build-artifact directories (respect `.gitignore` / `.cursorignore`).
4. **Check recent git momentum:**
   - Run `git status --short` and `git log -n 10 --oneline` to see active work and conventions.
5. **Jump straight to the active slice:**
   - Open the relevant Canonical Example file from `AGENTS.md` and the specific source/test files for the task—never recursively dump large directory trees.
6. **Flag stale context:**
   - If `AGENTS.md` commands, canonical examples, quarantine rules, or landmines are out of date, note the drift (or run `audit-context` if widespread).
