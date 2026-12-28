---
description: CI/CD, container hardening, supply-chain security, DORA delivery checks (small batches, lead time, change-fail rate), dependency upgrades, and SemVer release hygiene.
---

# DevOps, Containers & Release Standards

- **Skip:** Local README-only or comment-only diffs that do not change CI, build, containers, dependencies, release, or rollout machinery.
- **Hardened containers:** Multi-stage builds; pin base images by version (digest in production); non-root `USER`; `.dockerignore`; no build toolchains in runtime images.
- **Least-privilege, SHA-pinned CI:** Pin third-party Actions to full 40-character SHAs; minimal `permissions:` (default `contents: read`); never interpolate untrusted PR titles/bodies into `run:` shells.
- **Dependency vetting:** Before adding a package, verify maintenance, license, transitive footprint, and zero high/critical CVEs. Prefer stdlib for `<50–100` line utilities. Commit lockfiles. Use `dependency-upgrade` for bumps.
- **DORA delivery checks (decidable):**
  - **Small batches:** Prefer PRs `<= 400` changed lines and one deployable intent. A batch that mixes unrelated features, upgrades, and refactors fails the check unless split.
  - **Lead time:** Measure commit-to-production (or merge-to-release) duration for the change; a pipeline that cannot report lead time fails the delivery check.
  - **Change-fail rate:** Track deploys that need rollback, hotfix, or incident. A rising change-fail rate blocks risky promotion until the failing class is guarded.
  - Deployment frequency is an outcome of small batches + green change-fail rate, not a reason to skip gates.
- **SemVer, reproducibility, SLSA & safe self-updates:** `MAJOR.MINOR.PATCH`; Conventional Commit changelogs; bit-for-bit reproducible builds; CycloneDX/SPDX SBOM; signed SLSA provenance. Self-updaters verify signatures/hashes, trial-health-check, swap atomically, and roll back on failed self-check.
- **Release-note fragments:** Per-PR fragments under `release_notes/{breaking,added,changed,fixed}/` with inline `## Migration` steps.
- **Self-excluding CI greppers:** Banned-token greps must not match themselves (`tod[o]!|FIXM[E]`). Refuse automated self-updates while user/agent work is running.

## Kill-List
- `:latest` runtime images, floating Action tags, `permissions: write-all`.
- Mega-batches that hide lead time or mix unrelated intents.
- Promoting a release while change-fail rate is rising and unguarded.
