---
description: Core software design standards covering Ousterhout deep modules, Functional Core / Imperative Shell, Rule of Three vs. knowledge-DRY, build-vs-buy minimalism (with clean-room exception), cross-platform env hygiene, and fitness functions.
---

# Engineering Standards

- **Prefer deep modules over shallow wrappers (Ousterhout):** Hide substantial complexity behind simple, narrow interfaces and pull edge-case handling *downward* inside modules. Avoid splitting cohesive logic into fragmented pass-through wrappers.
- **Functional Core, Imperative Shell:** Keep pure business rules, calculations, and state transitions side-effect-free and deterministic (trivially testable without mocks); isolate I/O, DB, HTTP, and UI in thin outer adapters.
- **Knowledge-DRY vs. Rule of Three (AHA):** Enforce **strict single-source-of-truth DRY** for business rules, schemas, constants, and security checks. For coincidental code similarity, wait for **3 concrete instances** before abstracting—never merge unrelated paths into a flag-heavy generic helper.
- **Make illegal states unrepresentable & cap complexity:** Encode invariants in types/enums where supported, separate commands from queries (CQS), and keep function **Cognitive Complexity <= 10–15**.
- **Build vs. Supply-Chain Minimalism (3-Zone Rule):**
  - *Build natively:* Core product IP and trivial utilities solvable in `<50–100` lines of standard library (zero `left-pad` micro-packages).
  - *Adopt audited libraries:* Commodity high-risk domains (cryptography, OAuth/OIDC, complex format/timezone/SQL/HTML parsers) unless the repo enforces a **Zero-Dependency / Clean-Room** policy—in which case never add external deps, and verify custom primitives with official external test vectors (NIST CAVP/ACVP, RFCs), differential oracles, and fuzzing.
  - *Isolate SDKs:* Wrap replaceable third-party SDKs/vendors behind a thin internal Anti-Corruption Layer so domain logic never depends on vendor types.
- **Cross-platform & reproducible dev hygiene:** Validate required env vars fail-fast at startup (keeping `.env.example` in sync), use platform-agnostic path APIs (`PathBuf`, `path.join`, `pathlib.Path`), and respect pinned toolchain files.
- **Mirror canonical examples, map blast radius & use fitness functions:** Follow Canonical Examples (never **Legacy Quarantine**), trace callers structurally before changing shared signatures, enforce boundaries via deterministic tooling/fitness functions, fail loudly at boundaries, and update living docs in the same change.
