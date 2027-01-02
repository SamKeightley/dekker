# Tri-Unification Engineering Execution Suite (`Dekker` + `Binchkn v3.0` + `Verid` + `Primary Backend`)

> **Architectural Scope:** Actionable post-`U0` engineering blueprint for unifying **Dekker (`.dk`)**, **Binchkn v3.0 `Freeze 0.2` (`.bck`)**, **Verid v0.1 (`.vd`)**, and the **Shared Primary Backend (`primary-ir`, `primary-c11`, `primary-bcast`, `tri-bridge`)** into one clean-room, self-hosting systems compiler without breaking the verified 3-stage `dekker2.c == dekker3.c` fixpoint.

- **Governing ADR & Architecture:** [ADR 0002 — Unify Binchkn into Dekker](../../decisions/0002-unify-binchkn-into-dekker.md) · [Architecture Overview](../../architecture.md) · [Implementation Plan](../../IMPLEMENTATION_PLAN.md) · [Generated Core Primer (`AGENTS.dekker.md`)](../../../AGENTS.dekker.md)
- **Archived & Trial Inputs Audited:** [Master Research Portal](../README.md) · [66-Language Research Suite](../language-study/README.md) · [Binchkn Unification Baseline](../binchkn/README.md) · [Binchkn v3.0 `Freeze 0.2` Trial (`trials/binchkn/`)](../../../trials/binchkn/docs/00-STATUS-AND-FREEZE-RECONCILIATION.md) · [Verid Baseline](../verid/README.md) · [Verid Trial (`trials/verid/`)](../../../trials/verid/README.md) · [Shared Primary Backend (`backend/`)](../../../backend/Cargo.toml)

---

## 1. Audited Ground-Truth Snapshot Across All Four Codebases

A read-only code audit across all four workspaces in this repository establishes the exact baseline from which unification executes:

| Codebase | Workspace Path | Current Verified Capabilities | Critical Audit Findings & Unification Gaps |
| :--- | :--- | :--- | :--- |
| **1. Dekker Stage 0, Stage 1 & Runtime** | [`compiler/`](../../../compiler/Cargo.toml) · [`dekker1/`](../../../dekker1/dekker.toml) · [`poc/`](../../../poc/dekker_region.h) · [`std/`](../../../std/) | 6 zero-dep `#![forbid(unsafe_code)]` Rust 2021 crates; guard-paged SoA `DkRegion` (`10`-bit `1023` epoch saturation on 32-bit `DkId`); `[Tmr]` 3-bank voting; column-effect concurrency; fail-closed `dekker-smt`; 3-stage `dekker2.c == dekker3.c` fixpoint. | 1. [`Ty::is_integerish()`](../../../compiler/crates/dekker-dir/src/check.rs) still admits `Ty::Id` & `Ty::ProvenId` (must be closed by `DK-E328` / `E_LINK_FORGERY`).<br>2. Lacks Rank-2 `@G` pool brand confinement (`E_BRAND_ESCAPE`, `E_BRAND_MISMATCH`, `E_DEAD_POOL_DEREF`) and 64-bit `Link<T, @G>`.<br>3. Lacks general second-class `in`/`inout` syntactic access-path borrow checking (`E_SECOND_CLASS_ESCAPE`, `E_ALIAS_OVERLAP`).<br>4. [`poc/dekker_hardening.h`](../../../poc/dekker_hardening.h) exists but is **never `#include`d** by [`dekker-c23`](../../../compiler/crates/dekker-c23/src/lib.rs), and `secret<T>` source taint is unimplemented. |
| **2. Binchkn `v3.0` (`Freeze 0.2`)** | [`trials/binchkn/`](../../../trials/binchkn/docs/23-FREEZE-02-SEMANTIC-CHECKER-PASS.md) · [`checker/`](../../../trials/binchkn/checker/src/lib.rs) · [`prototype/`](../../../trials/binchkn/prototype/bck_sema.py) | Strict $k=1$ `LL(1)` Clean C-Brace surface (`.bck`); synchronized Python (`bck_sema.py`) & zero-dep `#![forbid(unsafe_code)]` Rust (`checker/src/lib.rs`) 3-pass `Freeze 0.2` verifier (`23/23` Rosetta + adversarial tests); `.bcki` outlines, `??` `--hole-json`, JSONL `--agent-diag`. | Upgrades ADR 0002's `v2.9` baseline with executable 3-pass judgments (`E_BRAND_ESCAPE`, `E_BRAND_MISMATCH`, `E_DEAD_POOL_DEREF`, `E_SECOND_CLASS_ESCAPE`, `E_ALIAS_OVERLAP`) and Ruling #1 (retiring hybrid C-family parsing inside `.bck` so `<T>` lookahead never contaminates `k=1` `LL(1)`). |
| **3. Verid `v0.1` (`verid0`)** | [`trials/verid/compiler/`](../../../trials/verid/compiler/Cargo.toml) · [`verid-front`](../../../trials/verid/compiler/crates/verid-front/src/lib.rs) · [`verid-sema`](../../../trials/verid/compiler/crates/verid-sema/src/checker.rs) | Zero-dep `#![forbid(unsafe_code)]` Rust 2021 compiler (`verid0`) over a mechanically proven `0`-conflict $k=1$ `LL(1)` grammar ([`verid.ebnf`](../../../trials/verid/grammar/verid.ebnf)); 3-pass `Freeze 0.2` checker; 5 Rosetta `.vd` modules (`01`–`05`). | Contributes 5 net-new capabilities not yet in Dekker: `law { forall ... }` dual SMT/PBT specs, `simulate(.seed) with { ... }` deterministic effect replay, `untrusted Slice<u8>` $\to$ `.as_checked_slice()` ingress taint (`E_UNTRUSTED_DEREF`), $k=1$ `Type.{ field := val }` / `.arg := val` literals, and unified `with [Read, Write, Cap]` signatures. |
| **4. Shared Primary Backend** | [`backend/`](../../../backend/Cargo.toml) · [`primary-ir`](../../../backend/crates/primary-ir/src/lib.rs) · [`primary-c11`](../../../backend/crates/primary-c11/src/lib.rs) · [`primary-bcast`](../../../backend/crates/primary-bcast/src/lib.rs) · [`tri-bridge`](../../../backend/crates/tri-bridge/src/lib.rs) | Zero-dep `#![forbid(unsafe_code)]` Rust 2021 middle/back-end enforcing all 12 constitutional laws (`verify_primary_module`), `RestrictProof` generation, freestanding Stage-A C11 (`primary_runtime.h`), and 16-byte (`128`-bit) 32-opcode `BCAST` RVSDG (`4 nodes / 64B cache line`) + differential evaluator across `.dk`, `.bck`, and `.vd`. | Standalone workspace outside `compiler/Cargo.toml`; [`tri-bridge/src/dekker.rs`](../../../backend/crates/tri-bridge/src/dekker.rs) currently lowers a synthetic subset (`DekkerSubsetModule`) rather than full [`dekker-dir::DirModule`](../../../compiler/crates/dekker-dir/src/lib.rs), and `BcastModule` is not yet wired into Tier-1 `LIR` ([`std/lir_proto/src/lir.dk`](../../../std/lir_proto/src/lir.dk)). |

---

## 2. Suite Navigation Map

| Document | Engineering Mission & Deliverables |
| :--- | :--- |
| **[`01-BINCHKN-V3-SUPERIOR-SEMANTICS-INTO-DEKKER.md`](./01-BINCHKN-V3-SUPERIOR-SEMANTICS-INTO-DEKKER.md)** | **ADR 0002 (`v2.9`) vs. Binchkn `v3.0 Freeze 0.2` Reconciliation & Upgrade Specification:** Rank-2 Skolem `@G` brand confinement (`E_BRAND_ESCAPE`, `E_BRAND_MISMATCH`, `E_DEAD_POOL_DEREF`) + saturating tombstone retirement (`10`-bit `1023`, `16`-bit `65535`, `32`-bit `UINT32_MAX`), second-class `in`/`inout` disjoint access-path borrow checking + certified `restrict`, isolated multi-frontend `LL(1)` discipline, 3-layer `secret<T>` taint + C11 `volatile` barriers, Agent Ergonomics Triad, `@profile`/`@isr`, and 5-Ring `Std` mapped to exact `compiler/`, `poc/`, `std/`, and `dekker1/` files. |
| **[`02-VERID-INTO-DEKKER-UNIFICATION-PLAN.md`](./02-VERID-INTO-DEKKER-UNIFICATION-PLAN.md)** | **Verid (`.vd`) Tri-Unification Plan:** Folding `verid-front` into `compiler/crates/dekker-verid-front`, cross-dialect `dekker.toml` module linking, porting Verid's 5 net-new capabilities (`law { forall ... }`, `simulate(.seed) with { ... }`, `untrusted` $\to$ `.as_checked_slice()`, `Type.{ field := val }` / `.arg := val`, unified `with [Read, Write, Cap]`) across all frontends, and extending [`scripts/conformance.py`](../../../scripts/conformance.py) with `tests/conformance/verid/`. |
| **[`03-PRIMARY-BACKEND-INTEGRATION-PLAN.md`](./03-PRIMARY-BACKEND-INTEGRATION-PLAN.md)** | **Shared Primary Backend Convergence Plan:** Merging `backend/crates/{primary-ir,primary-c11,primary-bcast,tri-bridge}` into [`compiler/Cargo.toml`](../../../compiler/Cargo.toml), lowering `dekker-dir` $\to$ `primary-ir` $\to$ `primary-c11` (Rings 0–2 freestanding) / `dekker-c23` (Rings 3–4 guard-paged VM) + `primary-bcast` (16B RVSDG) $\to$ Tier-1 SoA SSA `LIR`, while preserving `#![forbid(unsafe_code)]`, zero external crates, and `dekker2.c == dekker3.c` at every commit. |

---

## 3. End-to-End Phased Execution Architecture

```mermaid
flowchart TD
    P1["Phase 1: Post-U0 Semantic Review & Handle Hardening<br/>(DK-E328 audit, ADR 0002 v2.9 -> v3.0 reconciliation, diag table budget)"]
    P2["Phase 2: Binchkn v3.0 Freeze 0.2 Upgrades into Dekker<br/>(@G brands, saturating tombstones, in/inout access paths, isolated .bck LL(1), 3-layer secret, Agent Triad, 5-Ring Std)"]
    P3["Phase 3: Verid (.vd) Tri-Unification<br/>(dekker-verid-front, law forall SMT+PBT, simulate replay, untrusted ingress taint, Type.{...}, unified with [...])"]
    P4["Phase 4: Shared Primary Backend Convergence<br/>(dekker-dir -> primary-ir -> primary-c11 / dekker-c23 + 16B primary-bcast -> Tier-1 SoA SSA LIR)"]

    P1 --> P2
    P2 --> P3
    P2 --> P4
    P3 --> P4
```

---

## 4. Master Phased Execution Checklist & Exit Gates

### Phase 1 — Post-`U0` Semantic Review & Handle Foundation (`U0 -> U0.5`)

- [ ] **P1.1 Audit `DK-E328` (`E_LINK_FORGERY`) Completeness:** Confirm `Ty::Id` and `Ty::ProvenId` are removed from `Ty::is_integerish()` in [`compiler/crates/dekker-dir/src/check.rs`](../../../compiler/crates/dekker-dir/src/check.rs) so `Id<R>`, `ProvenId<R>`, and `OwnedId<R>` reject integer literals, numeric casts, bitwise/arithmetic operators, and raw struct/call construction across free functions, `implement` methods, `lambda`s, `query |>` stages, and `comptime` evaluators.
- [ ] **P1.2 Reconcile ADR 0002 (`v2.9`) with Binchkn `v3.0 Freeze 0.2`:** Log an amendment note / successor ADR linking [ADR 0002](../../decisions/0002-unify-binchkn-into-dekker.md) to [`01-BINCHKN-V3-SUPERIOR-SEMANTICS-INTO-DEKKER.md`](./01-BINCHKN-V3-SUPERIOR-SEMANTICS-INTO-DEKKER.md) adopting the 12 `Freeze 0.2` diagnostic rules, isolated per-dialect `LL(1)` frontends, and C11 `volatile` constant-time barriers.
- [ ] **P1.3 Reserve Unified Diagnostic Code Block (`DK-E328`..`DK-E342`):** Register concise `< 15`-word repair guidance in [`compiler/crates/dekker-front/src/diag.rs`](../../../compiler/crates/dekker-front/src/diag.rs) and verify `dekker0 spec --agent --check` stays strictly `< 2,500` tokens.
- **Exit Gate 1:** `cargo test --manifest-path compiler/Cargo.toml --workspace`, `dekker0 spec --agent --check`, and `python3 scripts/conformance.py` pass with `0` integer-to-handle forgery escapes.

### Phase 2 — Binchkn `v3.0 Freeze 0.2` Superior Semantics into Dekker (`U1`)

- [ ] **P2.1 Rank-2 `@G` Branded Pools & Saturating Tombstones:** Implement `DK-E329` (`E_BRAND_ESCAPE`, $d_{\text{target}} \ge \Delta(\widehat{G}_{\text{pool}})$), `DK-E330` (`E_BRAND_MISMATCH`), and `DK-E337` (`E_DEAD_POOL_DEREF`) in `dekker-dir`; add 64-bit `DkLink64` (`UINT32_MAX` saturation), 32-bit `DkLink32` (`UINT16_MAX` saturation), and Spectre-v1-masked `DkSealedPool` alongside 10-bit `1023`-saturated `DkId` in [`poc/dekker_region.h`](../../../poc/dekker_region.h).
- [ ] **P2.2 Second-Class `in`/`inout` Disjoint Syntactic Access-Path Borrow Checker:** Add [`borrow_paths.rs`](../../../compiler/crates/dekker-dir/src/) enforcing `DK-E331` (`E_SECOND_CLASS_ESCAPE`), `DK-E332` (`E_ALIAS_OVERLAP`), and `DK-E306` (`E_IMMUT_MUTATION`), and thread `RestrictProof` certificates into [`dekker-c23`](../../../compiler/crates/dekker-c23/src/lib.rs).
- [ ] **P2.3 Isolated `.bck` `k=1` `LL(1)` Frontend (`dekker-bck-front`):** Add stateless Clean C-Brace lexer/parser crate lowering `.bck` into the shared SoA `Module` AST without polluting `.bck` with `.dk`'s `<T>` or prefix-type lookahead; wire `dekker view --style=classic|clean` and `dekker fmt --convert` strictly over the type-checked AST.
- [ ] **P2.4 Three-Layer `secret<T>` Taint & Optimizer-Proof C11 Barriers:** Enforce `DK-E333` (`E_SECRET_BRANCH`), `DK-E334` (`E_SECRET_INDEX`), and `DK-E335` (`E_SECRET_LEAK`) in `dekker-dir`; reconcile `pkr_ct_barrier_u64`/`pkr_secure_zeroize` into [`poc/dekker_hardening.h`](../../../poc/dekker_hardening.h) (strict `-std=c11 -Wpedantic -Werror` clean); auto-emit barriers and scope-exit volatile zeroization in `dekker-c23`.
- [ ] **P2.5 Agent Ergonomics Triad, `@profile`/`@isr`, & 5-Ring `Std`:** Ship `dekker0 outline` (`.dki`/`.bcki`), `dekker0 check --hole-json` (`??`), `dekker0 check --agent-diag` (JSONL), `@profile(freestanding|systems|app|script)` + `[Isr(Vector, MaxStackBytes)]` (`DK-E338`), fallible `T ! AllocErr` / `T ! PoolFull` Ring 0–2 APIs, and `@Volatile -> @Flushed -> @Anchored` OS `fsync` typestates in Ring 3.
- **Exit Gate 2:** 100% of `trials/binchkn/rosetta/01..07.bck` and all 16 `Freeze 0.2` positive/negative semantic traps pass through `dekker0`; `dekker2.c == dekker3.c` holds bit-for-bit.

### Phase 3 — Verid (`.vd`) Tri-Unification (`U2`)

- [ ] **P3.1 Migrate `verid-front` to `compiler/crates/dekker-verid-front`:** Wire `.vd` extension dispatch into `dekker-cli` and `dekker-dir::manifest` (`dekker.toml` mixed `.dk`/`.bck`/`.vd` packages).
- [ ] **P3.2 Land Verid's 5 Net-New Capabilities Across Unified `DIR`:**
  1. `law Name { forall ... }` dual `dekker-smt` `QF_BV`/`QF_LIA` universal proof + `dekker0 test --laws` shrinking PBT runner.
  2. `simulate(.seed := S) with { on Effect.op(...) -> ... }` Pass-3 capability discharge + zero-alloc stack `PkrEffectVTable_*` C11/C23 lowering.
  3. `untrusted Slice<u8>` $\to$ `.as_checked_slice()` boundary integrity taint (`DK-E336` / `E_UNTRUSTED_DEREF`).
  4. $k=1$ `Type.{ field := val }` record literals & `.arg := val` named call arguments (`DK-E339`).
  5. Unified `with [Read(R.Col), Write(R.Col), MutatesLayout(R), Cap]` signature normalization & `.vdi` outlines.
- [ ] **P3.3 Tri-Dialect Conformance Suite:** Extend [`scripts/conformance.py`](../../../scripts/conformance.py) to run `tests/conformance/{binchkn,verid}/` including all 5 Verid Rosetta `.vd` programs (`01`–`05`).
- **Exit Gate 3:** `dekker0` checks, proves, and executes `.dk`, `.bck`, and `.vd` modules in one package; all 5 Verid Rosetta modules and `law`/`simulate`/`untrusted` tests pass.

### Phase 4 — Shared Primary Backend Convergence (`U3`–`U5`)

- [ ] **P4.1 Workspace Merge:** Add `primary-ir`, `primary-c11`, `primary-bcast`, and `tri-bridge` to [`compiler/Cargo.toml`](../../../compiler/Cargo.toml) under `[workspace.lints.rust] unsafe_code = "forbid"`.
- [ ] **P4.2 Full `dekker-dir` $\to$ `primary-ir` Bridge:** Lower full `DirModule` into `PrimaryModule` and run `verify_primary_module` as the unified pre-codegen constitutional gate.
- [ ] **P4.3 Dual Stage-A C Lowering (`primary-c11` + `dekker-c23`):** Route `@profile(freestanding)` / Ring 0–2 targets through `primary-c11` (`primary_runtime.h`, zero OS/MMU) and guard-paged multi-core / `dekker1` bootstrap targets through `dekker-c23` enriched with `primary-ir`'s `RestrictProof` and `secret` barriers.
- [ ] **P4.4 Stage-B 16-Byte `BCAST` RVSDG $\to$ Tier-1 SoA SSA `LIR`:** Lower `VerifiedModule` $\to$ `BcastModule` (`4 nodes / 64B cache line`) $\to$ Tier-1 `LIR` ([`std/lir_proto/src/lir.dk`](../../../std/lir_proto/src/lir.dk) $\to$ `dekker1/src/lir.dk`) + `dekker0 verify --ct-isa`.
- **Exit Gate 4:** Bit-exact 3-stage `sha256(dekker2.c) == sha256(dekker3.c)` passes; `tri-bridge` proves byte-identical Stage-A C11 and identical 16-byte `BCAST` node streams across `.dk`, `.bck`, and `.vd` equivalents; `0` external crates and `0` `unsafe` blocks in `compiler/`.

---

## 5. Non-Negotiable Invariants Enforced at Every Commit

1. **Clean-Room Zero-Dependency Law:** `compiler/` must never add third-party crates from `crates.io` and must preserve `#![forbid(unsafe_code)]` across every workspace member.
2. **Deterministic Collections & LF Hygiene:** Use `BTreeMap`/`BTreeSet` exclusively for symbol tables, inferred effects, composite C typedef ordering, and outlines; enforce LF (`\n`, `0` `\r` bytes) everywhere.
3. **3-Stage Self-Hosting Fixpoint:** Every change touching `dekker-front`, `dekker-dir`, `dekker-c23`, `poc/`, or `dekker1/` must pass `sha256(dekker2.c) == sha256(dekker3.c)` and compile warning-free under `-std=c11 -Wall -Wextra -Wpedantic -Werror` (Clang/GCC) and `/std:c11 /W4 /WX` (MSVC).
4. **Generated `AGENTS.dekker.md` Token Budget:** Adding keywords, builtins, policy keys, or `AGENT_DIAGNOSTIC_HELP` entries must pass `dekker0 spec --agent --check` (`< 2,500` tokens, zero byte drift).
5. **Honest Stage-1 Parity Tracking:** Any new Stage-0 conformance fixture not yet supported by `dekker1/src/*.dk` must be recorded with its exact failure signature in [`tests/conformance/xfail_dekker1.txt`](../../../tests/conformance/xfail_dekker1.txt) and removed immediately upon Stage-1 implementation (`XPASS` fails CI).
