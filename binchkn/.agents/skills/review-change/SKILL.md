---
name: review-change
description: Use when reviewing a diff or PR for spec fit, risk, tests, and docs. Skip when implementing the change.
---

# Review Change

Review a finished diff against the spec. Report findings. Do not rewrite the change unless asked to implement a fix.

## Steps

1. **Collect the review packet:** Read `git diff` and `git diff --stat` against the base, the spec or prompt, `AGENTS.md`, and any acceptance criteria. Treat builder narrative as unverified unless the diff supports it.

2. **Spec fit (binary):** Check every requirement, edge case, and non-goal. If any requirement is missing, partial, or silently altered, stop and list those gaps before style or architecture notes.

3. **Risk, tests, and docs:** After spec fit passes, inspect modularity, security boundaries, test oracle strength, stray debug logs, unintended files, and docs parity for public-surface changes.

4. **Diff-attributed findings:** Separate **Introduced by this change** (blocking) from **Pre-existing issues** (follow-ups that do not block sign-off). Each finding cites `file:line` from the diff.

5. **Ran vs Not Run:** List checks executed with observed results, and checks not run with the reason. Never treat an unexecuted check as passed.

6. **No drive-by rewrites:** Do not expand scope, restyle unrelated code, or change working behavior outside the review request.

## Verdict

- **`PASS`:** Spec fit holds, no blocking introduced findings, evidence listed.
- **`FAIL`:** Spec gaps or blocking introduced findings, each attributed to the diff.
