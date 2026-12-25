---
description: Evidence-based verification, single/affected/full test progression, test integrity, and the 2-hypothesis stop condition.
---

# Verification Standards

- **No unverified claims:** Never claim code builds, passes tests, or fixes a bug unless you ran the exact verification command *after* your final edit and observed the output.
- **Single → Affected → Full progression:** Iterate with the fast **Single Test** command, verify downstream callers with the **Affected / Package Test** command on multi-package repos, and run the full relevant suite before Tier 2/3 handoff.
- **Reproduce before fixing:** For bugs, reproduce the failure (ideally with a focused failing test) before editing code, then verify the test passes afterward.
- **2-Hypothesis Stop Condition:** If two targeted hypotheses fail to resolve a bug or failing test, **stop making speculative edits**. Summarize verified facts, ruled-out causes, and invoke `systematic-debug` or escalate to the user.
- **Protect test integrity:** Never weaken assertions, edit passing characterization tests to force a refactor green, delete failing tests, add blanket linter ignores, or mock away the behavior under test.
- **Be explicit about gaps:** If a check cannot run (missing credentials, external service, unconfigured runner), state clearly what was *not* verified and why.
- **Report concrete evidence:** List the exact commands executed and their pass/fail results in your handoff.
