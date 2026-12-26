---
name: compound-and-prune
description: >-
  Use this skill after solving a tricky bug, uncovering an environment/tool
  landmine, or noticing recurring agent mistakes—classifying defect escapes,
  enforcing Token-Rent Accounting to graduate repeated prose rules into
  .agents/fitness.json or deterministic tooling, and pruning stale context.
---

# Compound and Prune

Make the repository smarter after hard lessons while actively fighting context rot.

## Step 1: Closed-Loop Defect Escape Telemetry & Non-Discoverable Filter

1. **Tag the Harness Escape Class** for every non-trivial bug fix (choose the single root harness gap):
   - `Missing-Spec`: Ambiguous requirement or edge mode omitted before coding -> tighten `spec-feature` / contracts.
   - `Rule-Ignored`: Existing prose rule was violated -> triggers **Token-Rent Accounting** in Step 2.
   - `Missing-Fitness-Gate`: Structural, dependency, or complexity drift escaped -> add a deterministic gate in `.agents/fitness.json` or CI.
   - `Weak-Test-Oracle`: Tests passed despite the defect -> upgrade oracle with property-based, metamorphic, or mutation tests (`mutation-tdd`).
   - `Novel-Landmine`: Genuine non-discoverable environment, OS, or API trap -> proceed to Step 2/3.
2. **Apply the Non-Discoverable Filter:** Ask *would a fresh agent discover this in 2 seconds from manifests, types, or the file tree?*
   - **If YES:** Do not record prose. Skip to Step 4 to prune stale rules.
   - **If NO:** Proceed to Step 2.

## Step 2: Token-Rent Accounting & Rule Graduation (Tooling > Prose)

Every line of always-loaded prose pays recurring context rent on every turn:
- **2-Strike Graduation Rule:** Any prose rule tagged `Rule-Ignored` **twice** forfeits its prose budget—it **must** graduate mechanically into `.agents/fitness.json`, a linter/formatter rule, a strict compiler/typestate check, or an automated test, and be **evicted from prose**.
- **Proactive Graduation Check:** Before writing any new English instruction, verify whether a deterministic tool can enforce it instead:
  - *Code/style/bug rule:* Linter rule, formatter setting, strict type/typestate check, unit/PBT/metamorphic test, or git hook.
  - *Architectural boundary rule:* Fitness function in `.agents/fitness.json` or stack-native guard (Rust crate DAG / `cargo-deny`, TS `dependency-cruiser` / `no-restricted-imports`, Python `import-linter` / `tach`, Go `internal/` / `depguard`, CMake `PRIVATE` targets).
- **If deterministic enforcement is possible:** Implement (or propose) the mechanical check and **delete** any prose rule it supersedes.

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
