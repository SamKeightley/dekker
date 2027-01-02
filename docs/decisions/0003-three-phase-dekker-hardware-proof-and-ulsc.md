# 0003: Three-Phase Roadmap — Complete Dekker, Hardware-to-Spec Proofs, and Unified Logic Core

- **Status:** Accepted
- **Date:** 2027-01-02

## Context

This repository consolidates several complementary efforts under one roof:

1. **Dekker (`compiler/`, `dekker1/`, `poc/`, `std/`, `showcase/`):** The authoritative self-hosting systems language and compiler. Stage 0 (`dekker0`) is feature-frozen as the Core reference oracle; Stage 1 (`dekker1`) has reached `165/165` (`0` XFAILs) Core parity (`P4.1`–`P4.5`) and landed the 16-byte `BCAST` RVSDG, SoA SSA `LIR` + verifier, LIR optimizer, and deterministic register allocator (`P5.1`–`P5.3`), while Tier-1 native emission (`P5.4`–`P5.8`) and Phases 6–8 remain open.
2. **Multi-dialect & shared backend incubation (`trials/`, `backend/`, [ADR 0002](./0002-unify-binchkn-into-dekker.md)):** Clean C-Brace (`.bck`), Verid (`.vd`), and `primary-ir`/`primary-c11`/`primary-bcast` proofs of concept.
3. **ULSC (`ulsc/`):** Early clean-room prototypes of a 16-byte RVSDG Unified Logic Separation Core (`ulsc-core`), Stratum-0 `x86-64`/`aarch64` silicon droplet condensers (`ulsc-condense`, `ulsc/isa/*.ulsc`), and ISO C11 docking (`ulsc-c11`).

Without an explicit phased charter, effort fragments across unverified prototypes before Dekker finishes self-hosting, or tries to cram binary systems semantics, fixed-point decimal COBOL, relational SQL, and dynamic scripting languages into one monolithic IR.

## Decision

Execute the repository's long-term vision in **three sequential, gate-driven phases**, using Dekker's completed implementation as the concrete engineering guide for the formal stack that follows:

### Phase 1 — Complete Dekker (`P5.4`–`P5.8` + Phases 6–8)

Finish Dekker completely before beginning Phase 2 implementation:

- **Tier-1 Native Self-Hosting (`P5.4`–`P5.8`, Milestone M4 / `v1.0.0`):** Land the zero-C native runtime + `CF=1` error ABI (`P5.4`), x86-64 PE32+/ELF64 emitters (`P5.5`), ARM64/WASM cross-compilation (`P5.6`), static WCET / `--ct-isa` / `--verify-codegen` translation validation (`P5.7`), and the zero-C 3-stage bit-exact native fixpoint (`P5.8`).
- **Full Security, Ecosystem & Tooling (`Phases 6–8`):** Complete the capability matrix, 3-layer constant-time `secret`, OS sandboxing, monomorphized `handle ... with` effects, `dekker sim`/`replay` (Phase 6); 5-ring `Std`, `Std.Math.Dekker`, zero-heap `async`, C/Rust/C# FFI wedge, and `dekker bench`/`profile` (Phase 7); and LSP, MCP, JIT REPL, verified registry, showcase apps, and Edition 2027 RFC governance (Phase 8).

### Phase 2 — Bottom-Up Formal Hardware Proof Logic Meeting Dekker's Specification

Use Dekker's completed `DIR -> 16B BCAST RVSDG -> SoA SSA LIR -> x86-64/ARM64` pipeline as the reference target to build a formal upward-bubbling proof layer (graduating `ulsc-condense` and `ulsc/isa/*.ulsc` from prototype to verified proof engine):

1. **Stratum-0 ISA Axiom Catalogs:** Formalize x86-64 and ARM64 bit-vector, status-flag (`CF/OF/ZF/SF`, `NZCV`), register, memory, trap, and MMU guard-page semantics validated against real hardware and differential oracles.
2. **Compositional Upward Condensation (`Condense(A &* B)`):** Prove associative Separation-Logic frame/footprint composition lifting instruction droplets to basic blocks, loops (`THETA`), calling conventions (`Win64`/`SysV`/`AAPCS64`/`RegCall`), and guard-paged `DkRegion` invariants (`[StrictEpoch]`, `ProvenId`, `WriteMask`).
3. **Meet Dekker's Specification in the Middle:** Close the loop via `--verify-codegen` translation validation so Dekker's high-level contracts (`requires`/`ensures`, overflow freedom, column non-interference, constant-time `secret`, `MaxMemoryBytes`/`MaxStackBytes`) are discharged against condensed hardware semantics rather than trusted codegen.

### Phase 3 — Unified Logic Core Language (`ULSC`) & Multi-Language Spec Translators

Evolve the verified `BCAST`/Separation-Logic substrate into a **minimal, fail-closed Unified Logic Core** extended by **pluggable formal theory modules**, translating certified core subsets of external language specifications in three waves (failing closed outside each certified subset):

| Wave | Target Languages | Core Theory Modules & Translation Scope |
| :--- | :--- | :--- |
| **Wave 1 (Systems Core)** | **C (C11/C23)**, **Rust** | **C:** Pointer provenance, `restrict -> &*`, explicit overflow/aliasing UB obligations or checked traps (extending `ulsc-c11`). **Rust:** Ownership/borrowing (`&`/`&mut` -> affine/disjoint access paths), drop elaboration, quarantined `unsafe` trust boundaries. |
| **Wave 2 (High-Assurance & Legacy)** | **Ada (SPARK)**, **Pascal**, **COBOL** | **Ada/Pascal:** Subranges, fixed-point types, `Pre`/`Post` contracts, deterministic layouts. **COBOL:** Pluggable exact base-10 fixed-point decimal (`PIC`/`COMP-3`), fixed-width `REDEFINES` overlays, explicit `ON SIZE ERROR` and rounding semantics. |
| **Wave 3 (Data & Dynamic)** | **SQL**, **TypeScript**, **JavaScript**, **Python** | **SQL:** Pluggable relational algebra, three-valued `NULL` logic, bag/set and transaction semantics over columnar SoA slabs. **TS/JS/Python:** Dynamic tagged-value/object-graph heap theory, arbitrary-precision integers (Python -> `QF_LIA`), explicit exception/event-loop control edges, and TS gradual-type boundary guards. |

### Epistemic Boundaries (What This ADR Does Not Claim)

- **Phase 1 is in progress:** `P5.4`–`P5.8` and Phases 6–8 are open; Milestone M4 remains **Blocked** and Tier 2 C23 remains Dekker's real backend today.
- **Phases 2 and 3 are planned:** `ulsc/` is an isolated incubation prototype. No hardware condensation rule or external language translator is claimed verified until its certified subset, negative fail-closed tests, and differential/proof gates pass CI.

## Alternatives Considered

- **Start multi-language translation before completing Dekker:** Skips finishing Dekker's native emitter, translation validation (`F10`), and full ecosystem, leaving the unified core without a battle-tested self-hosted compiler and formal proof anchor.
- **One monolithic "Omni-200" IR covering all languages upfront:** Mixing binary machine arithmetic, base-10 COBOL decimals, three-valued SQL, and dynamic JS/Python objects in a single undifferentiated IR destroys decidability and solver soundness. Pluggable theory modules over a minimal kernel isolate complexity per wave.
- **Attempt full, uncurated language specifications on Day 1:** Unbounded legacy and dynamic edge cases stall soundness indefinitely; certified fail-closed core subsets (Clight-class C, MIR-class Rust, SPARK-class Ada, ANSI SQL Core) deliver verifiable guarantees incrementally.

## Consequences

- **Positive:** Focuses immediate engineering effort on finishing Dekker (`P5.4`–`P5.8` and Phases 6–8); ensures `P5.7` (`--verify-codegen`, `--ct-isa`, WCET) doubles as the formal seam into Phase 2; prevents IR bloat when scaling from C/Rust to COBOL, SQL, and dynamic languages.
- **Trade-offs / Risks:** Defers production C/Rust/COBOL/SQL/JS/Python frontends until Dekker and bottom-up hardware proof condensation mature; requires keeping `ulsc/` isolated from `compiler/` and `dekker1/` during Phase 1 so the 3-stage `dekker2.c == dekker3.c` fixpoint and `AGENTS.dekker.md` token gates stay clean.
