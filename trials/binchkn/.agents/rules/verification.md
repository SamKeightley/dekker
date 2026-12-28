---
description: Evidence-based verification, DPI external-entropy grounding, first-green ratchet, monotonic floor-guards, single/affected/full progression, and the 2-hypothesis stop condition.
---

# Verification Standards

- **No unverified or false-green claims:** Never claim code builds, passes tests, or fixes a bug unless you ran the exact verification command *after* your final edit and observed the output. **Exit code `0` with empty stdout is NEVER proof tests ran**—require observed runner summary lines (e.g., `N passed, 0 failed`) before claiming pass.
- **Data Processing Inequality (DPI) External-Entropy Law (`cs.IT`):** Ungrounded self-reflection or closed-loop multi-agent debate cannot create evidential information ($I(E; O^{t+1}) \le I(E; O^t)$)—every retry or critique round must inject a fresh deterministic observation (file read, LSP query, compiler, test, or profiler trace) or classify status as `UNVERIFIED`.
- **No placeholder or stub-success lies:** Never return `Ok`/fake success payloads, silent no-ops, or hardcoded mock data on unimplemented paths—surface explicit `Unsupported` / `NotImplemented` errors across UI, CLI, and automation interfaces.
- **Single → Affected → Full progression:** Iterate with fast format + compile checks (`fmt` / typecheck), `interlinked verify --target . --changed` for fast inner-loop fitness checks, and the **Single Test** command (reading callee signatures first to avoid blind compile retries); verify downstream callers with **Affected / Package Test**, and run full baseline suites with non-fail-fast flags (e.g., `--no-fail-fast`) so one early failure does not mask other packages.
- **Context-Efficient Backpressure:** Wrap noisy test, lint, or build suites with `interlinked run --target . -- <cmd>` (Silent Pass / Loud Fail with automatic stuck-loop detection) so green runs emit compact summaries without polluting context while failures surface full diagnostics.
- **Reproduce before fixing & First-Green Ratchet (`cs.SE`):** Reproduce bugs first (ideally with a focused failing test), then checkpoint immediately once the minimal diff flips `FAIL -> PASS` and clears lint/type/fitness gates—forbid unrequested post-green "cleanup" passes that add termination lag and regression risk.
- **2-Hypothesis Stop Condition:** If two targeted hypotheses fail to resolve a bug or failing test, **stop making speculative edits**. Summarize verified facts, ruled-out causes, and invoke `systematic-debug` or escalate to the user.
- **Monotonic Floor-Guard & test integrity (`cs.GT` Anti-Goodhart):** Never pass a gate by loosening coverage/perf/fitness thresholds, marking tests `.skip`/`#[ignore]`, weakening or deleting assertions, editing characterization tests to force a refactor green, mocking away the unit under test, adding inline lint/SAST suppressions, or trusting exit `0` on empty/errored scanner runs (classify tool outcomes tri-state: `pass` | `fail` | `scanner-error`).
- **Characterization before change (Feathers):** On untested or legacy code, pin observed behavior with characterization tests before editing. Do not weaken those assertions to force a refactor green.
- **Red-Green (Beck):** For new behavior, write a failing test that states the contract, watch it fail for the expected reason, then write the minimal change that makes it pass.
- **Oracle choice by risk tier:** Tier 1 uses focused example tests. Tier 2 adds properties or invariants on the changed contract. Tier 3 uses property-based checks and, where ground truth is hard, differential or metamorphic oracles. Everyday TDD covers ordinary logic; mutation hardening is the `mutation-tdd` pack skill when that pack is installed.
- **Be explicit about gaps & sandbox limits:** If a check cannot run or fails due to sandbox/OS constraints (missing credentials, read-only caches, blocked DACL/symlink syscalls), classify environment-blocked failures separately from code regressions and state clearly what was *not* verified and why.
- **Explicit `Ran` vs. `Not Run` honesty & red-`main` triage:** Report exact checks executed (with observed pass/fail results) vs. checks *not* run (with reason)—never claim an unexecuted check passed. If a failure reproduces identically on unmodified `main`, cite the `main` failure and stop rather than hacking unrelated modules.
- **Approval-Friendly Command Shapes:** When running commands that may prompt for user approval, prefer clean, single, prefix-matchable commands (`git pull`, `git merge`, `cargo test ...`) over chained (`&&`/`;`), wrapped (`bash -c`, `env`, `xargs`), or `$(...)`-substituted strings so clicking **"Always Allow"** generalizes to the whole action family (or register families per-repo via `interlinked autonomy allow "<family>"`).
- **Visible Proof-of-Use Receipt (Tier 2/3):** On Tier 2/3 tasks, end your final summary with the compact 1-line receipt from `interlinked receipt --target .` so the user can verify immediately which gates ran.

## Anti-Rationalization Table ("Iron Laws")

| Excuse | Reality |
| :--- | :--- |
| "Too simple to need a failing test first" | Trivial edits cause silent regressions; reproduce the failure or contract boundary before claiming a fix. |
| "Tests passed before my last 1-line tweak" | Any edit invalidates prior runs—re-run the verification command *after* the final edit. |
| "I'll add tests / verify after finishing" | Unverified code compounds bugs across steps; verify incrementally (`Single → Affected → Full`) as you go. |
| "The linter warning is harmless—let me suppress it" | Blanket ignores hide real defects; fix the root cause or document a narrow, justified rule exception. |
| "One more quick try after 2 failed hypotheses" | Speculative thrashing burns context and corrupts diffs—stop at 2 and switch to `systematic-debug`. |
| "Let me pause after Step 2 and ask if I should continue the approved plan" | Unnecessary mid-plan polling wastes user turns; execute approved plans continuously to completion unless hit by a hard blocker. |
| "Let me stall the entire plan waiting for a minor clarification" | Never stall progress on reversible choices—run unblocked work immediately, proceed with a clean isolated `[ASSUMPTION]` default, and give the user the option to override non-blockingly. |
| "Looks good / should work now" | Confidence is not evidence; require fresh terminal output with observed runner summary lines. |
