# 0001: Unify Multi-Skin Semantic Core and Stratum-0 Silicon Condensation Under ULSC with Bifurcated Policy Switches

- **Status:** Accepted
- **Date:** 2026-12-29

## Context

Across the design of Dekker, Binchkn (`v2.2`–`v2.9`), Menhir, and multi-skin projection lenses, three recurring tensions threatened to fragment the toolchain:

1. **Concrete Syntax Friction vs. Formal Verification:** Developers accumulate 30–40 years of career muscle memory in C#/C++, Python, Rust/ML, or ISO C syntax, yet maintaining $N$ separate frontends/typecheckers causes $O(N)$ semantic drift.
2. **Top-Down Verification Blindness:** Proving contracts only on a high-level AST leaves lowering, register allocation, stack spills, and variable-latency opcodes unverified at the silicon level.
3. **Seven Conflicting Language-Design Forks (`D1..D7`):** Strict `k=1 LL(1)` vs multi-skin ergonomics, 64-bit generational handles vs 32-bit `2^k` Spectre-masked coordinates, `in`/`inout` projections vs `val`/`mut`/`iso` capabilities, portable tagged-struct `Result` vs `CF=1` Carry-Flag error ABI, static layer monomorphization vs `@tail` `R14` vtables, line-1 contract spines vs zero-import paths, and dev runtime guards vs `QF_LIA` proof elision + `S0LoopScratch` rewind.

## Decision

1. **Lock `ULSC` as the Unified Four-Layer Architecture:**
   - **Unified Logic Separation Core (`ulsc-core`):** 16-byte topological postorder `UlscNode` RVSDG arena + 64-byte 3-plane `BCAST` wire format separating De Bruijn semantics (Plane 0), `WordVec` human identifiers (Plane 1), and `TriviaSidecar` comments (Plane 2).
   - **ULSC Locally Separates & Condenses (`UlscCapsule::compose`):** Associative 64-byte cache-line-aligned monoid condensing atomic ISA rules into basic blocks, loops, and functions in $O(1)$ bitwise composition.
   - **Upward-Lifted Silicon Calculus (`isa/*.ulsc`, `ulsc-condense`):** Stateless `k=1 LL(1)` silicon separation-logic rules enforcing pinned `R14`/`R15`, constant-time `secret` whitelists, volatile secret stack wipes, and Spectre-PHT power-of-two masking during direct machine-byte emission (`ulsc-codegen-native`).
   - **Unboxed Laminar Strata Core (`ulsc-infer`):** 5-pass modular whole-function inference synthesizing `tag < val < mut < iso` capabilities and `S0..S3` memory strata with `Origin::Inferred` masked out of Plane-0 digests.
2. **Implement Both Sides of All Seven Conflicts via `PolicySwitches`:**
   - Keep one invariant Plane-0 RVSDG representation and expose `PolicySwitches` (`portable_baseline()` vs `bare_metal_roofline()`) across `ulsc-lens`, `ulsc-codegen-c23`, and `ulsc-codegen-native`.

## Alternatives Considered

- **Binary-Only Projectional Repository Storage (Model C standalone):** Rejected as Day-1 on-disk source format because opaque binary source blobs break standard `git diff`, GitHub PR review, and `ripgrep` without custom drivers; adopted instead as the 3-plane `BCAST` cache/MCP sidecar paired with canonical/multi-skin UTF-8 files (Spec 02).
- **Forcing One Hardcoded Side on Conflicts `D1..D7`:** Rejected because portable FFI/sanitizer builds genuinely favor `Generational64Recycle` + `PortableTaggedStruct` + `TailEvidenceVTable`, whereas sealed inner kernels favor `MaskedPow2Coord32` (`-47.6%` `.text` bytes) + `CF=1` Carry-Flag ABI (`-39.5%` `.text` bytes vs `gcc -O3`).
- **Metaphorical / Non-Recursive Acronym Candidates (`BinJuice`, `Protolith`, `Gilgai`, `SLCA`, `USPC`):** Rejected due to registry/domain collisions or failure to express the mathematical fixed-point law `ULSC = Condense(ULSC &* ULSC)`.

## Consequences

- **Positive:** Comment edits, variable renames, and skin switches (`.bck` <-> `.dek` <-> `.pyk` <-> `.rsk`) produce zero Plane-0 `semantic_root_hash` churn; `.ulsci` Markov cones cut agent/human context tokens by `61.7%`–`66.1%`; `UlscCapsule::compose` enables parallel multi-core hardware proof condensation.
- **Trade-offs / Risks:** Every official surface skin and both backend lowering targets (`ulsc-codegen-c23` and `ulsc-codegen-native`) must maintain total coverage over the 32 Plane-0 `Opcode` variants, enforced via differential parity tests.
