---
description: Evidence-based verification, single/affected/full test progression, test integrity, and the 2-hypothesis stop condition.
---

# Verification Standards

- **No unverified or false-green claims:** Never claim code builds, passes tests, or fixes a bug unless you ran the exact verification command *after* your final edit and observed the output. **Exit code `0` with empty stdout is NEVER proof tests ran**—require observed runner summary lines (e.g., `N passed, 0 failed`) before claiming pass.
- **Single → Affected → Full progression:** Iterate with fast format + compile checks (`fmt` / typecheck) and the **Single Test** command (reading callee signatures first to avoid blind compile retries), verify downstream callers with **Affected / Package Test**, and run full baseline suites with non-fail-fast flags (e.g., `--no-fail-fast`) so one early failure does not mask other packages.
- **Reproduce before fixing:** For bugs, reproduce the failure (ideally with a focused failing test) before editing code, then verify the test passes afterward.
- **2-Hypothesis Stop Condition:** If two targeted hypotheses fail to resolve a bug or failing test, **stop making speculative edits**. Summarize verified facts, ruled-out causes, and invoke `systematic-debug` or escalate to the user.
- **Protect test integrity:** Never weaken assertions, edit passing characterization tests to force a refactor green, delete failing tests, add blanket linter ignores, or mock away the behavior under test.
- **Be explicit about gaps & sandbox limits:** If a check cannot run or fails due to sandbox/OS constraints (missing credentials, read-only caches, blocked DACL/symlink syscalls), classify environment-blocked failures separately from code regressions and state clearly what was *not* verified and why.
- **Report concrete evidence:** List the exact commands executed and their pass/fail results in your handoff.
