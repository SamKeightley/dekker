---
name: release-and-supply-chain
description: Use before tagging releases to verify reproducible builds, SBOM/SLSA, canaries, and change-fail gates. Skip unreleased drafts.
---

# Release & Supply-Chain Integrity Audit

## Trigger & Scope
Run before cutting a SemVer release, publishing artifacts, or modifying release, signing, or rollout workflows.

**Skip when:** The branch is an unreleased draft with no tag, publish, or rollout change.

## Deterministic Pre-Flight
- Inspect release flags, path remapping, archive scripts, SBOM/VEX, signing, and rollout manifests.
- Confirm lockfiles, vulnerability gates, SemVer bump, batch size of the release, lead time of included changes, and current change-fail rate.

## Protocol
1. **Bit-Exact Reproducible Builds:** `SOURCE_DATE_EPOCH`, path remapping, sorted archives, normalized metadata, deterministic compression.
2. **SBOM & VEX:** CycloneDX or SPDX per shipped artifact, plus VEX triage of known CVEs.
3. **SLSA Provenance:** Signed attestation bound to artifact digest and source commit SHA.
4. **DORA Release Gate:** Release batch stays small and single-intent where possible. Record lead time for included changes. If change-fail rate is rising versus the prior window, block promotion until the failing class has a guard or rollback proof.
5. **Canary / Flag Rollouts & Auto-Rollback:** Incremental cohorts, soak windows, live SLI comparison; abort on error-rate, p99, or health-probe regression.

## Kill-List
- Artifacts with host paths, wall-clock timestamps, or non-deterministic tar headers.
- Releases without SBOM, signed provenance, or digest-pinned checksums.
- Big-bang 100% flips, or promotion while change-fail rate is rising and unguarded.

## Oracle / Self-Disproof
- **Double-Build:** Two builds with identical `SOURCE_DATE_EPOCH` yield identical SHA-256.
- **Attestation & Rollback:** Offline verify SLSA + SBOM digest; simulate canary failure and confirm automatic rollback.
- **DORA Evidence:** Attach batch size, lead time, and change-fail rate for this release window.

## Hard Verdict
- **`PASS — Release & Supply Chain Verified`** with artifact SHA-256 digests and DORA measurements.
- Otherwise **`BLOCKED — Release Integrity Failure`**.
