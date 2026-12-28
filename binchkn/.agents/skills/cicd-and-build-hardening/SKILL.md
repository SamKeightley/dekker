---
name: cicd-and-build-hardening
description: Use when editing CI or builds to enforce pins, SHA-locked Actions, small DORA batches, and OIDC. Skip local README-only edits.
---

# CI/CD & Build Pipeline Hardening

## Trigger & Scope
Run when creating or modifying CI workflows, build scripts, Makefiles/Justfiles, devcontainers, toolchains, or test runners.

**Skip when:** The diff is local README-only or comment-only and does not change CI, build, toolchain, or test-runner machinery.

## Deterministic Pre-Flight
- Inspect workflow YAML, toolchain pins, lockfiles, current critical-path CI wall-clock, cache hits, and recent flake rate.
- Record current batch size (changed lines / intents per PR), lead time (commit→production or merge→release), and change-fail rate if the pipeline reports them.

## Protocol
1. **One-Command Cold Clone:** Clean clone builds and passes fast checks with one documented command.
2. **Hermetic Toolchains & SHA-Pinned Actions:** Exact versions/digests; `--frozen`/`--locked` lockfiles; 40-char Action SHAs; minimal `permissions:`.
3. **Sub-60s DAG Fast Feedback:** Lint, typecheck, and affected unit tests finish in `<60s`; slow tiers run later without blocking fast signal.
4. **DORA Batch & Lead-Time Gates:** Fail or split PRs that exceed `~400` changed lines or mix unrelated intents. CI must be able to report lead time for the change; missing measurement is a gap, not a pass.
5. **Anti-Flake Quarantine:** Never mask flakes with blind retries; stress `N`× under load or quarantine with a tracked deadline.
6. **OIDC Zero-Long-Lived Secrets:** Short-lived workload identity on deploy jobs; no untrusted PR metadata in `run:` shells.

## Kill-List
- Floating Action tags, `write-all` permissions, or PR-title shell interpolation.
- Serial fast-path jobs `>60s`, blind retry wrappers, or mega-batches that make lead time unmeasurable.

## Oracle / Self-Disproof
- **Cold-Clone:** Single verify command in a clean worktree/container exits `0`.
- **Flake Stress:** Modified tests `N`× under load with `0` intermittent failures.
- **DORA Sample:** Show batch size, lead-time measurement path, and latest change-fail rate (or explicitly record that the pipeline cannot yet measure them and block claiming delivery health).

## Hard Verdict
- **`PASS — CI/CD & Build Hardened`** when cold-clone, pins, sub-60s DAG, flake stress, OIDC, and DORA measurement gates hold.
- Otherwise **`BLOCKED — Pipeline Hardening Defect`**.
