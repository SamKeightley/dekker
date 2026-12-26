---
name: agent-orchestration
description: >-
  Use this skill to structure complex, multi-part, or critical coding tasks
  using scale-invariant agentic patterns that work identically for 1 sequential
  agent or N parallel worktree agents—including Contract-First Fan-Out/Fan-In
  and frontier verification patterns (Clean-Room Blind Test/Impl, Differential
  Oracles, Mutation-Guided Hardening, and Seeded DST Loops).
---

# Scale-Invariant Agentic Orchestration

Apply the simplest deterministic workflow that fits the task—never spawn open-ended multi-agent chaos when a tight linear loop suffices.

## Ground Rule: Workflows Before Autonomy

- Prefer **predefined, verifiable workflows** (fixed stage gates + deterministic checks) over open-ended autonomy.
- Earn every extra agent or review cycle with a concrete need: disjoint parallelism, fresh-context independence, or blind verification.

## The Scale-Invariant Pattern: Contract-First Fan-Out / Fan-In

Runs identically whether **1 agent executes sequentially across stages** OR **N agents execute concurrently in isolated git worktrees**:

1. **Contract & Interface Freeze (1 Architect Pass):**
   - Lock narrow public types/traits/schemas, Given/When/Then acceptance criteria (`spec-feature`), and **disjoint file ownership** per slice.
   - Commit/land the shared contract *first* so downstream slices never fight over shared interfaces or lockfiles.
2. **Spec-Driven Red Gate:**
   - Author executable spec tests + negative/adversarial attack tests against the frozen contract *before* implementation.
3. **Isolated Slice Execution (1 Sequential Loop OR N Parallel Worktrees):**
   - Each slice implements strictly inside its owned files against the frozen contract, passing `Single → Affected` tests locally.
   - **Parallel Build-Lock Isolation:** For concurrent workers in compiled workspaces (Cargo, CMake, Gradle, Bazel), either assign each worker a private build directory (e.g., `CARGO_TARGET_DIR=build/wN-target`) OR enforce a **Single-Writer Build Lock** (workers edit owned files and run lightweight format/static hygiene checks while the coordinator executes unified compile/test verification) to prevent lock contention and formatting fixup cycles.
4. **Fresh-Context Evaluator-Optimizer (Hard Cap `<= 2` Cycles):**
   - An isolated read-only **Verifier** (fresh subagent or fresh session given *only* `git diff`, the contract, and deterministic gates—zero builder confirmation bias) audits correctness, security, and architecture. Stop and escalate to the user if unresolved after 2 cycles.
5. **Deterministic Gate & Compound:**
   - Run the full deterministic suite + `sync-docs` + `compound-and-prune` before opening a Draft PR. Keep foundational setup/bootstrap commits cleanly separated from subsequent feature or remediation branches.

## Frontier Patterns (Use on High-Assurance & Critical Subsystems)

- **Clean-Room Blind Test vs. Implementation:** One pass/agent authors the spec + adversarial attack tests *without seeing the implementation*; a separate pass/agent implements strictly from the spec *without reading internal test assertions* (receiving only pass/fail output). Eliminates tautological AI test fraud.
- **Differential Reference Oracle:** Implement critical math, crypto, codecs, or consensus twice—(a) a tiny, obviously-correct reference model and (b) the optimized production implementation—then fuzz 100k+ inputs proving **bit-exact equivalence**.
- **Mutation-Guided Convergence (`mutation-tdd`):** Feed *only* surviving mutants (`cargo-mutants`/`Stryker`/`mutmut`) to an isolated test-hardening pass (forbidding production edits) until `0` real survivors remain.
- **Seeded DST / Chaos Loop:** Drive networking, concurrency, or storage under a seeded deterministic simulator; pass any failing seed + minimal event trace directly to the fixing pass for 1-shot deterministic reproduction.
