---
name: audit-context
description: >-
  Use this skill periodically or when agent instructions feel stale, bloated,
  or noisy to verify that AGENTS.md commands, links, canonical examples, and
  rules are accurate, minimal, and under the token budget.
---

# Audit Context Health

Treat repository agent instructions like production code: test them for drift, bloat, and broken references.

## Checks to Run

1. **Line & Token Budget:**
   - Count lines in root `AGENTS.md`. Flag if it exceeds **100 lines**.
   - Check that all tool shims (`CLAUDE.md`, `GEMINI.md`, `.cursor/rules/agents.mdc`, `.github/copilot-instructions.md`) remain tiny pointers with zero duplicated rules.
2. **Executable Command Accuracy & Host-OS Portability:**
   - Cross-check every command in `AGENTS.md` (Install, Dev, Single Test, Full Test, Lint, Typecheck, Build) against the repo's real scripts/manifests (`package.json`, `pyproject.toml`, `Cargo.toml`, `Makefile`, etc.). Flag missing, broken, or shell/OS-incompatible commands (e.g., bash-only `&&` chains on Windows PowerShell 5.1, or OS store-alias stubs like `python3` when `python` is the active interpreter).
3. **Link, Index & Canonical Example Integrity:**
   - Verify every relative path in `AGENTS.md`, sharded `AGENTS.md` files, `.agents/INDEX.md`, `.agents/rules/`, and `.agents/skills/` exists on disk with exact filename casing (for case-sensitive CI filesystems).
   - Confirm every installed rule and skill under `.agents/` is registered in `.agents/INDEX.md` (and none are listed inline in root `AGENTS.md`).
   - Confirm every file in the **Canonical Examples** table still exists and still reflects current best practice.
4. **Bloat & Redundancy Audit:**
   - Flag generic engineering advice that adds no repo-specific signal.
   - Flag prose rules that are already enforced by linters, formatters, or typecheckers (candidates to delete).
   - Flag recurring prose rules that *should* graduate into a deterministic check.
   - Flag contradictory rules across `AGENTS.md`, `.agents/rules/`, and sharded subdirectory `AGENTS.md` files.
5. **Ephemeral Hygiene:**
   - Check whether `.agents/handoff.md` is gitignored and whether a stale handoff file from an old completed task should be deleted.
6. **Upstream `interlinked` Version Freshness:**
   - Compare `.agents/interlinked.lock.json` (`interlinkedVersion` / `interlinkedCommit`) against `upstreamManifestUrl` (`https://raw.githubusercontent.com/SamKeightley/interlinked/main/manifest.json`) or run `interlinked.py check-update --target .` (skip gracefully if offline).
   - Flag version drift (or pre-lockfile `.agents/` installs lacking `.agents/interlinked.lock.json`) and recommend a **Mode 3 non-destructive upgrade** (`upgrade --dry-run`) so the repository stays aligned with the latest upstream rules and skills.

## Output

Present a concise health report grouped into **Broken / Stale**, **Delete or Graduate**, and **Recommended Edits**. Wait for user confirmation before deleting project-specific rules unless asked to clean up directly.
