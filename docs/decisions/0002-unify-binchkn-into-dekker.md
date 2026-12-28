# 0002: Unify Binchkn into Dekker (Dual-Frontend, Unified Memory, Effect & Verification Core)

- **Status:** Accepted
- **Date:** 2026-12-28

## Context

`SamKeightley/dekker` and `SamKeightley/Binchkn` (Freeze 0.1 specification + v2.9 research monograph, archived for reference in [`docs/research/binchkn/README.md`](../../dekker/docs/research/binchkn/README.md)) were developed in parallel to solve overlapping systems-programming problems: deterministic memory safety without a tracing GC or lifetime-sigil sprawl, zero-ambient-authority capabilities, fail-closed verification, bare-metal predictability, and AI-agent-friendly syntax and tooling.

Maintaining two separate languages creates three compounding liabilities:

1. **Duplicated compiler and verification investment:** Both projects require a self-hosted compiler, an SMT verification engine, a deterministic IR/backend, a zero-ambient standard library, and an agent/LSP tooling stack. Splitting effort across two codebases slows both toward production maturity.
2. **Complementary strengths left siloed:** Dekker brings guard-paged Structure-of-Arrays (SoA) `region`s, interprocedural column-effect concurrency (`R`/`W`/`S+`/`S-`), Kahn `pipeline` DAGs, `[Tmr]` fault tolerance, and a working 3-stage bit-exact C23 bootstrap (`dekker0` + `dekker1`). Binchkn brings a strict `k=1` `LL(1)` Clean C-Brace surface (`.bck`), unforgeable branded handles (`Link<T, @G>` / `SealedPool[T, Cap2K]`), freestanding caller-backed pools, second-class disjoint-access-path borrows, 16-byte `BCAST` RVSDG structured IR, Size-Class Polymorphism, 3-layer constant-time secrecy, lossless 6-combinator diachronic schema `morph`ing, a 5-Ring OS/MMU/heap-free `Std`, and agent-native CLI tooling (`outline`, `--hole-json`, `--agent-diag`, `cone`, `synth --fork`).
3. **Immediate soundness gap in Dekker:** Dekker's existing `Id<R>` handle semantics permitted integer forgery / integer coercion edge cases that violate unforgeable handle soundness. Closing this immediately via **`DK-E328`** (`E_LINK_FORGE`) establishes the shared unforgeable handle foundation before further Phase 3+ verification lands.

## Decision

Unify **Binchkn** into **Dekker** so only **one language** exists, adopting Binchkn's architectural inventions onto Dekker's compiler, runtime, and verification backbone. Wherever Binchkn and Dekker designs conflict, **implement both sides cleanly over one shared internal representation** rather than dropping capabilities or breaking existing Dekker code:

1. **Dual Frontend over One Shared SoA AST & DIR:**
   - Support both `.dk` (classic C-family syntax) and `.bck` (strict `k=1` `LL(1)` Clean C-Brace syntax) parsing into a single shared SoA AST and `DIR`.
   - Provide lossless bidirectional projection and source conversion via `dekker view --style=classic|clean` and `dekker fmt --convert`.
2. **Unified Unforgeable Memory Lattice:**
   - Immediately close Dekker's `Id<R>` integer-forgery bug (`DK-E328` / `E_LINK_FORGE`): `Id<R>`, `ProvenId<R>`, and `OwnedId<R>` are unforgeable opaque handles that cannot be forged from integers, coerced to integers, or used in integer arithmetic.
   - Support both compact 32-bit `Id<R>` (22-bit slot + 10-bit epoch) and branded 64-bit `Link<T, @G>` / `SealedPool[T, Cap2K]`.
   - Support both `[GuardPaged]` virtual-memory regions and caller-backed freestanding `[PowerOfTwo]` / `[Static]` regions for OS/MMU-free targets.
   - Support both linear/affine `OwnedId`/`protocol` and droppable `iso` ownership, alongside second-class `in`/`inout` disjoint-access-path borrows (`E_MUT_ALIAS`) and slice-origin non-escape (`E_REF_ESCAPE`).
3. **Errors & Control Flow:**
   - Unify `T?` / `Option[T]` and `T ! E` (`?`, `?>`, `fail`) with unused-result rejection (`E_UNUSED_RESULT`).
   - Support both classic `if`/`switch` and Clean `must ... else fail` / `when` / `match` control forms.
   - Support both struct-return and zero-bloat carry-flag error lowering via `--error-abi=struct|carry-flag` (`CF=1`).
4. **Modules & Execution Profiles:**
   - Support both `namespace` + `pub` and `module ... exports [...] [using [...]]`.
   - Unify stratification under `@profile(freestanding|systems|app|script)`, with bare-metal `@isr(@vector, @max_stack)` and `@max_scratch` bounds.
5. **Capabilities, Effects & Agent Outlines:**
   - Unify `[Capability(...)]`, `using [...]`, object-capability (OCap) handle values (`ReadFile`, `WriteDir`), `@tail` FFI stratification, and zero-cost `handle ... with` algebraic effect handlers.
   - Emit full inferred interface expansions (`.bcki`) via `dekker outline` (backed by `.dmeta`).
6. **Typestates, ADTs & Lenses:**
   - Support both `protocol` / `OwnedId` / `variant region` and value `variant` ADTs, plus `state` / `e@State(...)` in-place morphing and `schema ... pick [...]` projection lenses.
7. **3-Layer Constant-Time Secrecy:**
   - Enforce `secret<T>` / `secret T` source-level taint (`E_SECRET_BRANCH`, `E_SECRET_INDEX`, `E_SECRET_LEAK`), volatile zeroizing drop on scope exit/reclaim, and Tier-1 binary verification via `dekker verify --ct-isa` against a constant-time ISA whitelist.
8. **Middle-End IR, Polymorphism & Bounded Dynamic Dispatch:**
   - Introduce a 16-byte `BCAST` RVSDG structured IR tier (`GAMMA`, `THETA`, `OMEGA_SIMD`, `STRATUM`, `S0..S3`, `DPS`) feeding both Tier 2 `dekker-c23` and Tier 1 SoA SSA `LIR`.
   - Pair Size-Class Polymorphism with explicit `[Hot]` monomorphization to prevent binary/I-cache explosion while keeping hot paths maximally specialized.
   - Support bounded slab-backed `Dyn<Proto, @G>` dynamic dispatch with zero heap `Box<dyn>` allocation.
9. **3-Tier Verification Ladder:**
   - **Tier 0 (`dekker check`):** Fast polynomial static checking — local `QF_LIA` & dominator-coalesced `must`/wire bounds, disjoint-access-path borrows, taint, and capability checks.
   - **Tier 1 (`dekker prove`):** Fail-closed SSA weakest-precondition VCGen + builtin CDCL(T) / external Z3 solver.
   - **Tier 2 (Opt-in):** `dekker verify --flow|--ct-isa|--wcet` and `dekker synth --fork` (CEGIS mutant-witness synthesis).
10. **Lossless Diachronic Evolution & 5-Ring `Std`:**
    - Embed the 6-combinator lossless `morph` algebra (`drop_to_residual`, `split_conserved`, `scale_unit`, etc.) inside `migrate region`.
    - Structure `Std` as a 5-Ring zero-ambient library (Rings 0–2 strictly OS-, MMU-, and heap-free) with `Std.Env.App` ergonomic sugar and the 11 Blind-Spot library types.

### Phased Rollout & Milestone Discipline

Unification executes incrementally without invalidating Dekker's Milestone reality (`M1`–`M3` Partial, `M4` Blocked):

- **Phase U0 (Foundation — Current):** Record this ADR, archive Binchkn reference materials under `docs/research/binchkn/`, update the unified roadmap ([`docs/IMPLEMENTATION_PLAN.md`](../../dekker/docs/IMPLEMENTATION_PLAN.md)), and close `DK-E328` (`E_LINK_FORGE`) across `dekker0` and conformance tests.
- **Phase U1 (Unification Bridge — Before P3.2):** Land the dual `.dk`/`.bck` `LL(1)` frontend, Freeze 0.2 semantic laws, agent CLI tools (`outline`, `--hole-json`, `--agent-diag`, `view`), and pass 100% of the Binchkn Rosetta + negative corpus.
- **Phases U2–U6 (Folded into Phases 3–8):** Integrate Tier-0 `QF_LIA` wire bounds (P3.2), Size-Class Polymorphism & `.bcki`/`.dmeta` (P4), 16B `BCAST` RVSDG + `CF=1` ABI + `--ct-isa` + `Dyn<Proto, @G>` (P5), 3-layer `secret` + `@tail` + `handle ... with` + `verify --flow` (P6), 5-Ring `Std` + 11 Blind-Spot types + `drop_to_residual` `morph` (P7), and `dekker cone` + `dekker synth --fork` (P8).

## Alternatives Considered

- **Keep Dekker and Binchkn as two separate languages:** Avoids reconciling syntax and IR differences up front, but permanently doubles compiler, prover, runtime, stdlib, and tooling maintenance while fragmenting adoption.
- **Replace Dekker's surface and runtime outright with Binchkn Freeze 0.1:** Forces a rewrite of `dekker1` (breaking the verified 3-stage bit-exact C23 fixpoint), breaks existing `std/` and `showcase/` packages, and sacrifices Dekker's guard-paged SoA and column-effect concurrency substrate.
- **Cherry-pick isolated Binchkn features without the dual frontend or unified lattice:** Leaves Binchkn's strict `LL(1)` `.bck` grammar, branded `Link<T, @G>`/`SealedPool`, `BCAST` RVSDG tier, and 5-Ring freestanding `Std` orphaned, failing the goal of consolidating both designs into a single complete language.

## Consequences

- **Positive:** One unified language, compiler, prover, and ecosystem; immediate elimination of `Id<R>` integer-forgery (`DK-E328` / `E_LINK_FORGE`); both classic C-family and strict `LL(1)` Clean C-Brace ergonomics over a single AST/DIR; seamless scaling from OS/MMU-free freestanding rings (Rings 0–2) up to guard-paged multi-core apps; preserves all existing Phase 0–3.1 verified progress and the 3-stage `dekker2.c == dekker3.c` fixpoint.
- **Trade-offs / Risks:** Dual-frontend maintenance requires strict round-trip testing (`dekker view` / `dekker fmt --convert`) so `.dk` and `.bck` never diverge semantically; expanding diagnostics and syntax must stay within the `< 2,500`-token `AGENTS.dekker.md` CI budget; Stage 1 (`dekker1`) parity scope grows and must be tracked honestly in `tests/conformance/xfail_dekker1.txt` before M4; documentation must strictly distinguish completed U0 work from planned U1–U6 phases.
