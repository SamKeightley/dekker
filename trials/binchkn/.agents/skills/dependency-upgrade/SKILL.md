---
name: dependency-upgrade
description: Use when upgrading dependencies or lockfiles to vet CVEs, pin behavior, and keep batches small. Skip docs-only version notes.
---

# Dependency Upgrade Workflow

Upgrade third-party packages without mixing unrelated work or shipping unvetted supply-chain risk.

## Trigger & Scope
Run when bumping direct or transitive dependencies, regenerating lockfiles, or applying automated upgrade PRs.

**Skip when:** The diff only edits docs or comments about versions and does not change manifests, lockfiles, or resolved packages.

## Deterministic Pre-Flight
- List each package: current version, target version, SemVer class (patch/minor/major), license, and known CVEs.
- Confirm the upgrade PR is a **small batch**: dependency bumps only (plus required compile/test fixes). Unrelated features fail the batch check.
- Record characterization or smoke tests that pin current behavior of callers.

## Protocol
1. **Vet Before Bump:** Active maintenance, license compatibility, transitive footprint, and zero unmitigated high/critical CVEs. Prefer the smallest bump that fixes the motivating issue.
2. **Characterize Callers:** Pin observed behavior of code that imports the package *before* upgrading when coverage is thin.
3. **Upgrade One Risk Class at a Time:** Patch/minor together only when release notes show no breaking surface; major bumps get their own PR with migration notes.
4. **Regenerate Lockfiles Hermetically:** Use the repo's frozen install (`--locked`/`--frozen`/`npm ci`) after the bump; commit the lockfile in the same PR.
5. **Verify:** Single → Affected → Full tests; re-run characterization; scan for new CVEs. Measure lead time of the upgrade PR.
6. **Rollback Plan:** Keep the previous lockfile reachable; if change-fail signals appear after deploy, revert the lockfile first.

## Kill-List
- Mixing feature work into an upgrade PR.
- Major bumps without reading migration notes or running characterization.
- Floating ranges that ignore the committed lockfile, or upgrades that introduce high/critical CVEs.

## Oracle / Self-Disproof
- Frozen install from the new lockfile succeeds on a clean clone.
- Characterization + affected tests pass; CVE scan shows no new high/critical findings.
- Diff contains only dependency, lockfile, and required compatibility fixes.

## Hard Verdict
- **`PASS — Dependency Upgrade Verified`** with package list, SemVer class, CVE result, and test evidence.
- Otherwise **`BLOCKED — Upgrade Risk`**.
