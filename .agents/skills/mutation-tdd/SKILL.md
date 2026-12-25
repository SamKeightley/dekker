---
name: mutation-tdd
description: >-
  Use this skill to implement features with strict spec-first Red-Green TDD or
  to audit existing test suites with mutation testing, property-based invariants,
  and differential oracles—eliminating hollow tests and proving real defect detection.
---

# Spec-First TDD & Mutation Hardening

Prove that tests actually catch real bugs rather than merely executing lines.

## Workflow A: Building New Logic (Strict Red → Green → Refactor)

1. **Write Executable Acceptance Criteria First:** List concrete input → expected output and error cases from requirements (not from implementation details).
2. **Observe Red:** Write focused failing tests covering all 4 quadrants (happy, boundary/empty, error, idempotency/concurrency). Run the **Single Test** command and verify the test fails for the exact expected reason.
3. **Implement Minimal Green:** Write the cleanest implementation that satisfies the spec without altering test intent.
4. **Add Invariant / Oracle Proof:** For parsers, codecs, state machines, or financial/security logic, add a property-based test or differential check against a simple reference implementation.

## Workflow B: Proving Existing Tests Have Teeth (Mutation Audit)

1. **Run Mutation Testing on the Target Slice:**
   - Rust: `cargo mutants --in-diff <diff>` or `cargo mutants --file <path>`
   - TypeScript/JS: `npx stryker run --incremental`
   - Python: `mutmut run --paths-to-mutate <path>`
   - Go: `gremlins unleash` · C/C++: `mull-runner`
2. **Triage Every Surviving Mutant:**
   - **Equivalent mutant** (semantically identical behavior): document and skip.
   - **Real survivor** (fault went undetected): exposed test blind spot!
3. **Kill Survivors Without Touching Production Code:**
   - Add or tighten assertions in the test suite until every real survivor is killed (unless a survivor exposes genuine dead/redundant production code—remove dead code cleanly).
4. **Report Objective Score:** State total mutants, killed count, equivalent count, and surviving count (target: `0` unexplained survivors on core domain logic).
