---
name: review-change
description: Use when reviewing a diff or PR for spec fit, risk, tests, and docs. Skip when implementing the change.
---

# Review Change

Review a finished diff against the spec. Report findings. Do not rewrite the change unless asked to implement a fix.

## Steps

1. **Context-projected blind input:** Evaluate `git diff` and `git diff --stat` against the spec, `AGENTS.md`, and acceptance criteria *independently* of builder PR prose or commit rationale first, so persuasive narrative cannot mask defects.

2. **Dual-side slicing:** Inspect deleted or altered `old`-side exports, invariants, and repo-wide callers alongside `new`-side hunks, and open untouched companion test, header, interface, or schema files that bind the modified code.

3. **Spec fit (binary):** Check every requirement, edge case, and non-goal. If any requirement is missing, partial, or silently altered, stop and list those gaps before style or architecture notes.

4. **Risk, tests, docs & Protected-Subject Veto:** Inspect modularity, security boundaries, test oracle strength, stray debug logs, unintended files, and docs parity. Apply a **Protected-Subject Veto** to candidate defects in **memory/bounds, concurrency, linkage/ABI, behavioral compatibility, or authZ**: never filter away such a candidate heuristically without a **1-step literal code contradiction** (`file:line` guard directly dominating the path).

5. **Attribution & `Reproduced` vs. `Uncertain` routing:** Separate **Introduced by this change** from **Pre-existing issues**, cite `file:line`, label proof state (`Reproduced` via deterministic trace/test vs. `Uncertain`), and classify each item as:
   - **`Required Fix`** (blocking): Reproduced spec gap, regression, or unrefuted Protected-Subject defect introduced by the diff.
   - **`Acceptance Check`** (blocking until answered): Uncertain boundary or Protected-Subject risk needing a targeted check or test before sign-off.
   - **`Maintainer Choice`** (non-blocking): Design trade-off, optional polish, or pre-existing follow-up.

6. **Ran vs Not Run & no drive-by rewrites:** List executed checks with observed results vs. unrun checks with reason (never treat unrun as passed). Do not expand scope or rewrite working code outside the review request.

## Verdict

- **`PASS`:** Spec fit holds, zero open `Required Fix` or unresolved `Acceptance Check` findings, evidence listed.
- **`FAIL`:** Spec gaps or open `Required Fix` / `Acceptance Check` findings, each attributed to the diff.
