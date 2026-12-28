---
name: mutation-tdd
description: Use when building logic or hardening tests via Red-Green, characterization, mutation, and risk-matched oracles. Skip docs-only edits.
---

# Spec-First TDD & Mutation Hardening

Prove that tests catch real bugs rather than merely executing lines.

## Skip
Skip when the diff is docs-only, generated, or has no executable logic. Do **not** skip characterization when editing untested legacy behavior.

## Workflow A: Building or Changing Logic

1. **Characterize first when behavior is untested:** Pin observed current outputs with characterization tests before editing production code. Never weaken those assertions later.
2. **Write executable acceptance criteria:** Concrete input → expected output and error cases from requirements, not from implementation.
3. **Observe Red (Beck):** Cover 4 quadrants (happy, boundary/empty, error, idempotency/concurrency). Run the **Single Test** command and verify failure for the expected reason.
4. **Implement Minimal Green**, then refactor without changing test intent.
5. **Match oracle to risk:**
   - Low risk: example tests are enough.
   - Medium risk (parsers, codecs, state machines, money/authz): add property checks for round-trip, idempotence, and invariants; shrink failures into regression cases.
   - High risk / no closed-form oracle: differential tests vs. a simple reference, or metamorphic relations (permutation, scaling/shift, monotonic filters) with explicit tolerances.

## Workflow B: Proving Existing Tests Have Teeth

1. **Run mutation testing on the target slice:**
   - Rust: `cargo mutants --in-diff <diff>` or `--file <path>`
   - TypeScript/JS: `npx stryker run --incremental`
   - Python: `mutmut run --paths-to-mutate <path>`
   - Go: `gremlins unleash` · C/C++: `mull-runner`
   - **Fallback:** Isolated `git worktree`/scratch copy with a **fresh** target dir; apply 10–20 compile-safe semantic mutants on critical guards; record killed vs. surviving; delete the copy afterward.
2. **Triage survivors:** Equivalent mutants → document and skip. Real survivors → test blind spot.
3. **Kill survivors in tests only** (or delete dead production code the survivor exposed).
4. **Report:** total / killed / equivalent / surviving. Target: `0` unexplained survivors on core domain logic.

## Kill-List
- Changing production code before characterization or a failing spec test exists.
- Property suites on trivial glue, or example-only tests on parsers/money/authz.
- Weakening characterization assertions to make a refactor pass.
