---
name: protocol-audit
description: >-
  Use this skill to run a bounded verification pass on any code dealing with
  cryptography, keys/tokens, wire codecs, financial ledgers, or deterministic
  protocols—checking constant-time & zeroization hygiene, NIST/RFC vectors,
  determinism firewalls, adversarial soundness, and canonical wire integrity.
---

# Convergent Cryptography & Protocol Audit

Verify cryptographic correctness, wire determinism, and adversarial soundness with concrete evidence and zero speculation.

## Ground Rules

- **Zero-Findings Permission:** If all cryptographic, determinism, vector, and negative-soundness checks pass, issue **`PASS — Crypto & Protocol Invariants Verified`**.
- **Never Edit Frozen Vectors Silently:** If a golden wire or cryptographic test vector fails, treat it as a code regression unless an explicitly approved protocol version bump is underway.

## Checks

1. **Determinism Firewall & Clean-Room Gate:**
   - Run `#![no_std]` / core-isolation builds, crate-DAG layer tests, firewall tests, and dependency-policy checks.
   - Scan deterministic protocol modules for forbidden ambient sources (`HashMap`, floats, wall-clock time, filesystem/network/thread I/O, mutable globals, or unquarantined `unsafe`).
2. **Official Test Vectors & Golden Pinning:**
   - Run official NIST CAVP/ACVP, RFC, domain-separation, wire-codec, and storage/WAL golden vector suites; confirm 100% bit-exact match.
3. **Adversarial Negative & Soundness Coverage:**
   - Confirm failing/rejection tests exist for tampered ciphertexts/signatures/proofs, nonce reuse, non-canonical encodings, trailing bytes, invalid/identity points, replay attacks, integer overflow/underflow in balance/conservation math, and malformed/truncated network frames.
4. **Side-Channel & Secret Lifecycle Review:**
   - Inspect key/token handling paths for secret-dependent branches or indexing, non-constant-time equality, missing volatile zeroization on drop, and accidental secret logging.
5. **Verdict:** Record verified surfaces and commit SHA in `docs/assurance-ledger.md` and issue **`PASS`** or **`BLOCKED`**.
