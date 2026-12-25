---
description: Universal cryptography, wire protocol, and deterministic state-machine standards covering constant-time execution, secret zeroization, CSPRNG/AEAD, official external test vectors, Sans-I/O determinism firewalls, and canonical encodings.
---

# Cryptography, Protocols & Determinism Standards

- **Constant-time & secret lifecycle hygiene:** Eliminate secret-dependent branches, table lookups, and early-exit comparisons in all cryptographic and MAC/signature/token verification paths. Zeroize keys, seeds, and nonces with volatile wipes on drop, never expose secrets via `Debug`/`Display`/logs, and use OS CSPRNGs exclusively (never non-cryptographic PRNGs).
- **Authenticated encryption & domain separation:** Use modern AEAD schemes with unique nonces, explicit domain-separation tags across distinct signing/hashing contexts, and checked exact integer arithmetic (never floating-point) for financial, balance, or conservation math.
- **External vector & clean-room proof:** Prefer audited libraries by default—or, in repos enforcing a **Zero-Dependency / Clean-Room** policy, verify every implemented primitive (hashes, AEAD, KDFs, classical/post-quantum signatures & KEMs, ZK circuits) against official **NIST CAVP/ACVP & RFC test vectors**, differential oracles, and fuzzers.
- **Sans-I/O deterministic cores:** Isolate pure protocol/consensus/ledger state machines from network sockets, disk I/O, threads, wall-clock time, ambient randomness, floating-point math, and non-deterministic `HashMap` iteration (use `BTreeMap`/sorted slices). Enforce the boundary mechanically with automated firewall and layer-DAG tests.
- **Frozen canonical encodings & golden vectors:** Never silently alter wire layouts, serialized framing, WAL record formats, domain tags, or golden test vectors—require explicit Tier 3 approval and versioned activation for any breaking wire/protocol change.
- **Adversarial negative & soundness testing:** Pair every positive test with explicit rejection tests for forged signatures/proofs, non-canonical encodings/field elements, trailing bytes, zero/identity curve points, replay/double-spend attempts, and truncated/malformed frames.
