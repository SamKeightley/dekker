---
name: compound-and-prune
description: >-
  Use this skill after solving a tricky bug, uncovering an environment/tool
  landmine, or noticing recurring agent mistakes—capturing non-discoverable
  lessons, graduating repeated rules into deterministic tooling, and pruning
  stale prose so context stays lean.
---

# Compound and Prune

Make the repository smarter after hard lessons while actively fighting context rot.

## Step 1: Apply the Non-Discoverable Filter

Ask: *Would a fresh agent discover this in 2 seconds from manifests, types, or the file tree?*
- **If YES:** Do not record it. Skip to Step 4 if stale rules already exist.
- **If NO** (e.g., an undocumented CLI flag, a library bug, an impossible tool path, a subtle architectural invariant): proceed to Step 2.

## Step 2: Rule Graduation Check (Tooling & Fitness Functions > Prose)

Before writing any English instruction, check whether the failure can be prevented **deterministically**:
- **Code/style/bug rule:** Can a linter rule, formatter setting, strict compiler/type check, unit/PBT test, or git hook catch it automatically?
- **Architectural boundary rule:** Can an **architectural fitness function** (e.g., Rust workspace crate DAG / `cargo-deny`, TS `dependency-cruiser` / `no-restricted-imports`, Python `import-linter` / `tach`, Go `internal/` / `depguard`, CMake `PRIVATE` targets) enforce it mechanically?
- **If YES:** Implement (or propose) the deterministic check instead of adding prose—and **delete** any existing prose rule that the check now supersedes.

## Step 3: Place Remaining Prose in the Narrowest Scope

If prose is genuinely needed, put a single crisp bullet (1–2 lines max) in the most local place:
1. **Subdirectory-only trap:** Local sharded `<subdir>/AGENTS.md`.
2. **Domain policy or workflow:** `.agents/rules/*.md` or `.agents/skills/<name>/SKILL.md`.
3. **Repo-wide recurring landmine:** Root `AGENTS.md` under **Known Landmines & Non-Obvious Rules**.

Include *why* or the *trigger condition* (e.g., *"Never use `X` on Windows—silently hangs; use `Y` instead"*), and prefer pointing to a real file over pasting code snippets.

## Step 4: Prune Before You Finish

1. Check root `AGENTS.md` line count—it must remain **under 100 lines**.
2. Scan for any outdated, redundant, or linter-duplicated bullet and delete or consolidate it.
3. If `AGENTS.md` is still over budget, move specialized details into a sharded subdirectory `AGENTS.md` or an on-demand skill.
