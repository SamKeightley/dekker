---
name: audit-context
description: Use when agent context feels stale to audit commands, links, landmines, and token budget. Skip for routine code edits.
---

# Audit Context Health

Treat repository agent instructions like production code: test them for drift, bloat, and broken references.

Skip defect-escape graduation (`compound-and-prune`) and periodic entropy deletion (`garbage-collect`). This skill reports drift; it does not ship a cleanup PR unless asked.

## Checks to Run

1. **Line and token-rent budget:**
   - Count lines in root `AGENTS.md`. Flag if it exceeds **100 lines**.
   - Run `interlinked budget --target .` to measure the always-loaded floor (root `AGENTS.md` + always-applied shims + `SKILL.md` frontmatter) vs. on-demand bodies. Flag `SKILL.md` descriptions over 160 characters or bloated sharded `AGENTS.md` files (>40 lines).
   - Confirm tool shims (`CLAUDE.md`, `GEMINI.md`, `.cursor/rules/agents.mdc`, `.github/copilot-instructions.md`) stay tiny pointers with zero duplicated rules.

2. **Executable command accuracy:**
   - Cross-check every command in `AGENTS.md` (Install, Dev, Single Test, Full Test, Lint, Typecheck, Build) against real scripts and manifests. Flag missing, broken, or host-OS-incompatible commands.

3. **Link, index, and Canonical Example integrity:**
   - Verify every relative path in `AGENTS.md`, sharded `AGENTS.md` files, `.agents/INDEX.md`, `.agents/rules/`, and `.agents/skills/` exists with exact filename casing.
   - Confirm every installed rule and skill under `.agents/` is registered in `.agents/INDEX.md` and none are listed inline in root `AGENTS.md`.
   - Confirm every Canonical Example path still exists and still reflects current practice.

4. **Bloat, expiry flags, and contradictions:**
   - Flag generic advice with no repo-specific signal, and strip volatile metrics (file counts, LOC totals) from root and sharded `AGENTS.md`.
   - Flag prose already enforced by linters, formatters, or typecheckers, and recurring prose that should graduate into `.agents/fitness.json` or `interlinked guard --target .`.
   - Flag expired `[retire-when: ...]` items (`interlinked check --target .` reports `[EXPIRED]`) and contradictions across `AGENTS.md`, `.agents/rules/`, `docs/decisions/TOMBSTONES.md`, and sharded `AGENTS.md` (Declared-over-Observed).

5. **Ephemeral hygiene:**
   - Check whether `.agents/handoff.md` is gitignored and whether a stale handoff from a finished task should be deleted.

6. **Upstream freshness:**
   - Compare `.agents/interlinked.lock.json` against `upstreamManifestUrl` or run `interlinked check-update --target .` (skip if offline). Recommend a Mode 3 non-destructive upgrade (`upgrade --dry-run`) when drift is real.

## Output

Present a concise health report grouped into **Broken / Stale**, **Delete or Graduate**, and **Recommended Edits**. Wait for user confirmation before deleting project-specific rules unless asked to clean up directly.
