---
name: spec-feature
description: >-
  Use this skill before writing code for ambiguous, open-ended, or Tier 3
  features to clarify actors, non-goals, failure modes, and concrete
  Given/When/Then acceptance criteria in a lean 1-page spec—preventing wasted
  implementation from silent assumptions.
---

# Lean Feature Spec Discovery

Eliminate silent guesswork before writing a single line of code—without heavy waterfall bureaucracy.

## When to Use

- The prompt is open-ended or under-specified (e.g., *"add role-based permissions"*, *"build sync"*).
- The task is Tier 3 (schema, auth, public API, protocol, or cross-cutting architecture).
- Skip for clear Tier 1 fixes or already-specified Tier 2 tasks.

## Steps

1. **Inspect Existing Constraints First:**
   - Check `AGENTS.md`, `docs/architecture.md`, and relevant Canonical Examples so you do not ask questions the codebase already answers.
2. **Ask 3–5 High-Leverage Clarifying Questions (Max):**
   Focus strictly on decisions that change architecture or behavior:
   - **Actors & Permissions:** Who/what triggers this and what are the trust boundaries?
   - **Non-Goals:** What is explicitly *out of scope* for this iteration?
   - **Failure & Edge Modes:** What should happen on invalid input, concurrency conflict, offline/timeout, or partial failure?
   - **Compatibility:** Does this alter any wire format, public API, CLI flag, or stored schema?
3. **Draft a Compact 1-Page Acceptance Spec (<= 35 lines):**
   - **Goal & Non-Goals** (3 bullets max)
   - **Walking-Skeleton Vertical Slice** (smallest runnable end-to-end slice crossing real layers/boundaries to prove wiring before expanding breadth)
   - **Interfaces / Contracts Touched** (API, CLI, schema, or module boundary)
   - **Executable Acceptance Criteria** (3–6 concrete `Given / When / Then` examples covering happy, boundary, and error paths)
   - **Verification Plan** (tests, PBT/mutation/audit checks)
4. **Confirm & Hand Off to Execution:**
   - Wait for a quick user sign-off on the acceptance criteria.
   - For Tier 3 features crossing trust boundaries (auth, crypto, PII, external APIs, or agent/MCP integrations), run `threat-model` first.
   - Proceed directly to `plan-and-verify` (or `mutation-tdd` for spec-first Red-Green implementation).
