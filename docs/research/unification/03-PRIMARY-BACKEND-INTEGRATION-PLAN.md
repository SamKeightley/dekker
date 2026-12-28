# 03 — Shared Primary Backend (`primary-ir` / `primary-c11` / `primary-bcast`) Integration Plan

← [02 — Verid into Dekker Unification Plan](./02-VERID-INTO-DEKKER-UNIFICATION-PLAN.md) · [Master Unification Hub](./README.md)

---

## 1. Audited Baseline: `backend/crates/*` vs. `compiler/crates/*`

The standalone workspace [`backend/Cargo.toml`](../../../backend/Cargo.toml) already implements a complete, battle-tested, clean-room middle-end and dual-stage backend for all three dialects:

| Crate in `backend/crates/` | LOC & Hygiene Audit | Verified Deliverables Today |
| :--- | :--- | :--- |
| **[`primary-ir`](../../../backend/crates/primary-ir/src/lib.rs)** | Rust 2021, `#![forbid(unsafe_code)]`, `0` external deps, `BTreeMap`/`BTreeSet` only | `PrimaryModule`, `PrimaryType` (`ColumnarSlab`, `GenPool`, `GenLink`, `SealedPool`, `SealedCoord`, `Secret`, `UnitVec`), `verify_primary_module` (12 constitutional laws + `RestrictProof` + fixed-point `inferred_caps` & `estimated_stack_bytes`), `emit_contract_outline` (`.dki`/`.bcki`/`.vdi`), `format_agent_diag_jsonl`. |
| **[`primary-c11`](../../../backend/crates/primary-c11/src/lib.rs)** | Rust 2021, `#![forbid(unsafe_code)]`, depends only on `primary-ir` | `emit_c11_module`, `emit_standalone_c11`, and [`emit_primary_runtime_header`](../../../backend/crates/primary-c11/src/runtime_hdr.rs) (`primary_runtime.h`: freestanding zero-OS/zero-`malloc` C11 substrate with `PKR_ALIGNAS(64)`, `PKR_RESTRICT` column pointers, `PkrLink64`/`PkrLink32` saturating tombstones, `PkrCoord32` Spectre-v1 mask, checked/wrap/sat ALU, `pkr_ct_barrier_u64`/`pkr_secure_zeroize`, and `@tail` `PkrEffectVTable_*`). |
| **[`primary-bcast`](../../../backend/crates/primary-bcast/src/lib.rs)** | Rust 2021, `#![forbid(unsafe_code)]`, depends only on `primary-ir` | `#[repr(C)] BcastNode` (`size_of == 16` bytes, `4 nodes / 64B cache line`), all 32 opcodes across 6 families (`F0_TERMINALS`..`F5_EFFECTS`, `GAMMA`, `THETA`, `OMEGA_SIMD`, `PAR_NURSERY`, `STRATUM`, `FN_REGION`, `EscapeStratum::S0..S3`), `lower_to_bcast`, `disassemble_bcast`, and reference `BcastEvaluator`. |
| **[`tri-bridge`](../../../backend/crates/tri-bridge/src/lib.rs)** | Rust 2021, `#![forbid(unsafe_code)]`, depends on `primary-{ir,c11,bcast}` | Differential equivalence harness verifying byte-identical Stage-A C11, identical 16B `BCAST` RVSDG node streams, and IEEE-754 bit-exact native C11 vs. `BcastEvaluator` execution across Dekker, Binchkn, and Verid workloads (`w1` Verlet SoA, `w2` saturating-tombstone ABA splice, `w3` constant-time MAC + `@tail` OCap, `w4` `SealedPool`). |

### Why Integration Must Be Staged (The `dekker2.c == dekker3.c` Bootstrap Constraint)

Stage-1 [`dekker1/`](../../../dekker1/dekker.toml) (`12` `.dk` modules, `~15k` LOC) compiles via [`dekker-c23`](../../../compiler/crates/dekker-c23/src/lib.rs) against [`poc/dekker_region.h`](../../../poc/dekker_region.h) (using guard-paged `DkRegion`, `variant region Exprs/Stmts/Decls`, `SliceRange<R>`, `Text`, `Arena.Scratch`, and `FsReadFile`/`FsWriteFile`) and re-emits its own C23 via [`dekker1/src/c23.dk`](../../../dekker1/src/c23.dk). Ripping out `dekker-c23` or altering its default C output format uncoordinatedly would break `sha256(dekker2.c) == sha256(dekker3.c)`.

Instead, `primary-ir` becomes the **universal verified middle-end gate**, feeding **two complementary C backends** (`primary-c11` for OS/MMU-free freestanding Rings 0–2; `dekker-c23` for guard-paged multi-core Rings 3–4 & `dekker1` self-hosting) plus **`primary-bcast` $\to$ Tier-1 SoA SSA `LIR`** for native non-C machine codegen!

---

## 2. Unified Workspace Topology (`compiler/Cargo.toml`)

### 2.1 Target `compiler/Cargo.toml` Membership

Move `backend/crates/{primary-ir,primary-c11,primary-bcast,tri-bridge}` under `compiler/crates/` (leaving a thin re-export or updating root CI paths once migrated) so a single `cargo test --manifest-path compiler/Cargo.toml --workspace` and `cargo clippy ... -- -D warnings` governs the entire compiler under `[workspace.lints.rust] unsafe_code = "forbid"` and **zero external crates**:

```toml
[workspace]
resolver = "2"
members = [
    "crates/dekker-front",
    "crates/dekker-bck-front",
    "crates/dekker-verid-front",
    "crates/dekker-dir",
    "crates/primary-ir",
    "crates/dekker-smt",
    "crates/primary-c11",
    "crates/dekker-c23",
    "crates/primary-bcast",
    "crates/tri-bridge",
    "crates/dekker-cli",
    "fuzz-smoke",
]

[workspace.package]
version = "0.3.0"
edition = "2021"
license = "MIT"
rust-version = "1.88"

[workspace.lints.rust]
unsafe_code = "forbid"
```

### 2.2 Acyclic Crate Dependency & Lowering Pipeline

```mermaid
flowchart TD
    F1["dekker-front (.dk)"] --> DIR["dekker-dir<br/>(SoA schema flattening, type/unit/comptime,<br/>column effects, Kahn pipeline waves)"]
    F2["dekker-bck-front (.bck k=1 LL(1))"] --> DIR
    F3["dekker-verid-front (.vd k=1 LL(1))"] --> DIR

    DIR --> PIR["primary-ir<br/>(verify_primary_module: 12 Constitutional Laws,<br/>RestrictProof, ISR stack budget, .dki/.bcki/.vdi outlines)"]
    DIR --> SMT["dekker-smt<br/>(Fail-closed QF_BV / QF_LIA VCGen + law forall)"]

    PIR --> PC11["primary-c11<br/>(Stage-A Freestanding C11 + primary_runtime.h<br/>Rings 0-2: zero OS, zero MMU, @tail vtables)"]
    PIR --> DC23["dekker-c23<br/>(Tier-2 Guard-Paged C11/C23 + poc/dekker_region.h<br/>Rings 3-4: VM guard gaps, [Tmr], threads, dekker1 fixpoint)"]
    PIR --> BCAST["primary-bcast<br/>(Stage-B 16-Byte Flat RVSDG: 4 nodes / 64B line,<br/>32 opcodes, S0..S3 escape strata, BcastEvaluator)"]

    BCAST --> LIR["Tier-1 SoA SSA LIR<br/>(std/lir_proto/src/lir.dk -> dekker1/src/lir.dk<br/>-> regalloc -> ELF64 / PE32+ / ARM64 + --ct-isa)"]
    PC11 --> TRI["tri-bridge & dekker-cli"]
    DC23 --> TRI
    BCAST --> TRI
    SMT --> TRI
```

**Dependency Discipline (Zero Cycles, Zero External Crates):**
- `primary-ir` has **zero** dependencies (pure stdlib `BTreeMap`/`BTreeSet`).
- `dekker-dir` depends on `dekker-front` and `primary-ir` (emitting `PrimaryModule` + `VerifiedModule` via `dekker_dir::lower_dir_to_primary`).
- `primary-c11` and `primary-bcast` depend **only** on `primary-ir`.
- `dekker-c23` depends on `dekker-front`, `dekker-dir`, and `primary-ir` (consuming `VerifiedModule::restrict_proofs` and `inferred_caps`).
- `dekker-cli` and `tri-bridge` orchestrate all frontends, `dekker-dir`, `primary-ir`, `dekker-smt`, `primary-c11`, `dekker-c23`, and `primary-bcast`.

---

## 3. Exact IR Lowering Contracts

### 3.1 `dekker-dir` (`Module` + `DirModule`) $\to$ `primary-ir` (`PrimaryModule`)

Replace the synthetic [`tri-bridge/src/dekker.rs`](../../../backend/crates/tri-bridge/src/dekker.rs) subset adapter with a complete production bridge `compiler/crates/dekker-dir/src/to_primary.rs`:

| `dekker-dir` Construct | `primary-ir` Lowering Target ([`primary-ir/src/ast.rs`](../../../backend/crates/primary-ir/src/ast.rs) & [`types.rs`](../../../backend/crates/primary-ir/src/types.rs)) |
| :--- | :--- |
| `DirPolicy.environment` (`Freestanding` / `Sys` / `App` / `Script`) | `PrimaryModule.profile: ExecProfile::{Freestanding, Systems, App, Script}` + `module_ceiling_caps` computed from `Allowed \ ForbidCapabilities`. |
| `StructDecl` & `ColumnsDecl` | `SchemaDecl { name, brand_param, states, fields }` (preserving `UnitVec` dimensions from `check::UnitDim`). |
| `EnumDecl` & value `VariantDecl` | `VariantDecl { name, cases: BTreeMap<String, Option<PrimaryType>> }`. |
| `[Monotonic]` / dense `DirRegion` (`is_static` or fixed capacity) | `ColumnarSlabDecl` + `PrimaryType::ColumnarSlab { name, schema, capacity }` with `ColumnFootprint` populated from `DirFn.inferred_effects`. |
| Recyclable `DirRegion` (`Id<R, @G>` / `Link<T, @G>` / `Link32<T, @G>`) | `PrimaryType::GenPool { schema, brand, width: Bits32 \| Bits64, capacity }` + `PrimaryType::GenLink` (`GenPoolScope`, `PoolMint`, `PoolDestroy`, `PoolGet`, `LinkDeref`, `LinkStore`). |
| `[PowerOfTwo, Monotonic]` `SealedPool<T, Cap2K>` | `PrimaryType::SealedPool { schema, brand, pow2_capacity }` + `PrimaryType::SealedCoord { mask: pow2_capacity - 1 }` (`SealedMint`, `SealedRead`). |
| `using var buf = Arena.Scratch(N)` | `PrimaryStmt::ScratchScope { arena_name, max_bytes: N, body }` + `PrimaryType::ScratchArena` (`E_SECOND_CLASS_ESCAPE` & ISR budget checked automatically!). |
| Checked `+`/`-`/`*`/`/`, proven-safe ops, `+%`/`-%`/`*%`, `+|`/`-|`/`*|` | `PrimaryExpr::Binary { op, mode: ArithMode::{CheckedTrap, ProvenUnchecked, Wrapping, Saturating} }` (eliding trap checks whenever `dekker-smt` marks the obligation `ProofStatus::Proven`!). |
| `secret<T>`, `CtEq`, `CtSelect`, `Declassify`, scope-exit drop | `PrimaryType::Secret`, `PrimaryExpr::{WrapSecret, CtEq, CtSelect, DeclassifySecret}`, and automatic `PrimaryStmt::Zeroize` at lexical scope exits. |
| `[Capability(Eff)]`, `Effect.op(...)`, `simulate` / `handle ... with` | `EffectInterface` (`is_tail_resumptive`, `is_isr_safe`) + `PrimaryExpr::EffectCall` (plus local handler devirtualization / stack vtable binding). |

### 3.2 `primary-bcast` (16-Byte RVSDG) $\to$ Tier-1 SoA SSA `LIR` (`dekker1/src/lir.dk`)

[`primary-bcast`](../../../backend/crates/primary-bcast/src/lib.rs) packs 4 structured RVSDG nodes into every 64-byte CPU cache line (`BcastNode { opcode: u8, flags: u8, type_id: u16, in_a: u32, in_b: u32, in_c: u32 }`). Rather than lowering AST directly to x86-64 bytes as in the integer demo [`dekker1/src/x64.dk`](../../../dekker1/src/x64.dk), Stage-B lowers `BcastModule` deterministically into the flat SoA SSA `LIR` specified in [`docs/architecture/02-tier1-ssa-lir-spec.md`](../../architecture/02-tier1-ssa-lir-spec.md) and prototyped in [`std/lir_proto/src/lir.dk`](../../../std/lir_proto/src/lir.dk):

| `BcastOpcode` Family ([`primary-bcast/src/lib.rs`](../../../backend/crates/primary-bcast/src/lib.rs)) | RVSDG Semantics & `BcastFlags` | Tier-1 SoA SSA `LIR` Lowering (`LirFns`, `LirBlocks`, `LirInsts`) |
| :--- | :--- | :--- |
| **`F0_TERMINALS`** (`CONST`, `PARAM`, `SYM_REF`, `HOLE`) | Typed constants, function params, SSA symbol refs (`HOLE` rejected pre-codegen). | `LirOp::ConstInt` / `ConstFloat` / `Copy` from entry-block virtual parameter registers. |
| **`F1_VALUE_ALG`** (`ADD`, `SUB`, `MUL`, `DIV`, `FMA`, `BIT_LOGIC`, `CMP`, `SELECT`, `GRAD`) | `flags[7:6]` encodes `ArithMode` (`0=CheckedTrap`, `1=ProvenUnchecked`, `2=Wrap`, `3=Sat`); `SELECT` is branchless `cmov` / mask for `secret<T>`. | `CheckedTrap` $\to$ `LirOp::{AddTrap, SubTrap, MulTrap, UDivTrap}` branching to shared cold `Trap` breadcrumb stub; `ProvenUnchecked`/`Wrap` $\to$ single-cycle `Add`/`Sub`/`Mul`; `SELECT` $\to$ branchless `CMOVcc` / bitwise mask (constant-time `--ct-isa` safe!). |
| **`F2_AGG_LINKS`** (`PACK`, `FIELD`, `MORPH_STATE`, `LINK_TRAP_OP`, `LINK_OPT_GET`, `DIACHRONIC`) | Zero-niche `0` `Option<GenLink>`, `T ! E` union packing, `noalias` SoA column loads/stores, saturating-tombstone generational checks. | `FIELD` (`ColumnRead`/`ColumnWrite`) $\to$ `LirOp::Load`/`Store`/`StoreNT` tagged with `Extra = noalias_col_group_id` from `RestrictProof`; `LINK_TRAP_OP` $\to$ bounds + liveness + generation compare (`CondBr` to `Trap`); `MORPH_STATE` $\to$ in-place register/slot update with zero copy. |
| **`F3_REGIONS`** (`GAMMA`, `THETA`, `OMEGA_SIMD`, `PAR_NURSERY`, `STRATUM`, `FN_REGION`) | Structured branches, structured loops, SIMD dense 64-slot kernels, `EscapeStratum` (`S0Register`, `S1Scratch`, `S2ScopedPool`, `S3ModuleSlab`). | `GAMMA` $\to$ diamond `CondBr` + merge `Phi` (or branchless `CMOV` when pure & `<= 2` ALU ops); `THETA` $\to$ loop header/latch `LirBlocks` with exact `LoopDepth` for linear-scan spill weighting; `OMEGA_SIMD` $\to$ 4-wide SSE2/AVX2/NEON vector block; `STRATUM::S0Register` $\to$ scalarized virtual registers (`0` stack traffic); `S1Scratch`/`S2ScopedPool` $\to$ fixed `StackAlloc` frame offset. |
| **`F4_GUARDS`** (`MUST`, `FAIL_RET`, `CONTRACT`, `FORK_LAW`) | Dominating bounds/header guards (`MUST`), `T ! E` early error exit (`FAIL_RET`), erased contracts. | `MUST` $\to$ `ICmp` + cold `Trap` (coalesced across dominators); `FAIL_RET`: under `--error-abi=struct` returns `(RAX=is_err, RDX=payload)`; under `--error-abi=carry-flag` sets x86-64 `STC` (`CF=1`, `RAX=err_code`) vs `CLC` (`CF=0`, `RAX=ok_val`) for 1-byte `jc` propagation at `?` sites! |
| **`F5_EFFECTS`** (`EFF_CALL`, `HANDLE`, `COMPENSATE`) | `@tail` OCap vtable calls, local `simulate`/`handle` discharge, LIFO `defer`/zeroize cleanup (`COMPENSATE`). | `EFF_CALL` $\to$ direct `Call` when `HANDLE` statically binds a local `simulate` arm, otherwise indirect `Call` through `[eff_vtable + op_offset]` passing `[eff_vtable + ctx_offset]`; `COMPENSATE` $\to$ volatile byte-zero loop emitted before `Ret`. |

---

## 4. Five-Commit Atomic Integration Sequence (Preserving Fixpoint & Clean-Room Rules)

Every commit in this sequence is self-contained, reviewable, and keeps CI green without flag days:

### Commit `C1` — Workspace Unification (`0` Behavior Change to `dekker0`)
- **Action:** Move `backend/crates/{primary-ir,primary-c11,primary-bcast,tri-bridge}` into `compiler/crates/` and add them to [`compiler/Cargo.toml`](../../../compiler/Cargo.toml) inheriting `[workspace.lints.rust] unsafe_code = "forbid"`.
- **Verification:** `cargo test --manifest-path compiler/Cargo.toml --workspace` runs all existing Dekker tests **plus** all `primary-ir` (12 constitutional laws), `primary-c11`, `primary-bcast` (16B node layout & 32 opcodes), and `tri-bridge` (4 differential 3-language workloads) tests in one workspace. `dekker0` binary output is byte-for-byte unchanged.

### Commit `C2` — Production `dekker-dir` $\to$ `primary-ir` Constitutional Gate & `dekker0 outline`
- **Action:** Implement `compiler/crates/dekker-dir/src/to_primary.rs` (`lower_dir_to_primary`) and run `primary_ir::verify_primary_module` at the tail of `lower_to_dir` in [`compiler/crates/dekker-dir/src/lib.rs`](../../../compiler/crates/dekker-dir/src/lib.rs). Expose `dekker0 outline` (`.dki`/`.bcki`/`.vdi`) and `dekker0 check --agent-diag` in [`dekker-cli/src/main.rs`](../../../compiler/crates/dekker-cli/src/main.rs) backed directly by `primary_ir::{emit_contract_outline, format_agent_diag_jsonl}`.
- **Fixpoint Safety:** Audit [`dekker1/src/*.dk`](../../../dekker1/src/main.dk) against `verify_primary_module` first (fixing any latent borrow/brand issues in `dekker1/src/*.dk` if flagged) before enabling hard rejection, ensuring `dekker1` passes all 12 constitutional laws cleanly.

### Commit `C3` — Dual Stage-A C Backends (`--backend=c23|primary-c11`) & `--emit=bcast`
- **Action:**
  - Wire `primary-c11` (`emit_c11_module` / `emit_standalone_c11` + `primary_runtime.h`) into `dekker0 build` and `dekker0 run`:
    - Default for `@profile(freestanding)` (`Std.Env.Freestanding`) modules: **`primary-c11`** (zero OS headers, zero `VirtualAlloc`/`mmap`, compile-verified with `-ffreestanding -nostdlib`!).
    - Default for `Std.Env.Sys` / `Std.Env.App` and `dekker1/dekker.toml`: **`dekker-c23`** (`poc/dekker_region.h` guard-paged virtual memory & thread pool).
  - Add `dekker0 build --emit=bcast` (emitting `.bcast` binary / `disassemble_bcast` cache-line text) and `dekker0 eval-bcast` (running `BcastEvaluator` for instant zero-C-compiler differential interpretation).

### Commit `C4` — Runtime Header & `RestrictProof` Convergence (`dekker-c23` $\leftrightarrow$ `primary_runtime.h` + `dekker1/src/c23.dk`)
- **Action:**
  - Factor shared portable C11 primitives (`DkLink64`/`PkrLink64`, `DkLink32`/`PkrLink32`, `DkCoord32`/`PkrCoord32`, checked/wrap/sat integer helpers, and `dk_ct_barrier_u64`/`dk_secure_zero` from [`poc/dekker_hardening.h`](../../../poc/dekker_hardening.h)) so `poc/dekker_region.h` and `primary_runtime.h` share identical ABI layouts.
  - Inject `VerifiedModule::restrict_proofs` and `secret` scope-exit zeroization into [`dekker-c23/src/lib.rs`](../../../compiler/crates/dekker-c23/src/lib.rs), and **mirror any emitted C formatting changes targeting `dekker1`'s subset into [`dekker1/src/c23.dk`](../../../dekker1/src/c23.dk) in the exact same commit** so `sha256(dekker2.c) == sha256(dekker3.c)` never drifts for even a single commit!

### Commit `C5` — `primary-bcast` $\to$ Tier-1 SoA SSA `LIR` Bridge & Native Stage-1 Port (`Phase 5` / `M4`)
- **Action:**
  - Implement `compiler/crates/primary-bcast/src/to_lir.rs` lowering `BcastModule` into SoA SSA `LIR`, and promote [`std/lir_proto/src/lir.dk`](../../../std/lir_proto/src/lir.dk) + `bcast.dk` into [`dekker1/src/`](../../../dekker1/src/) feeding [`dekker1/src/x64.dk`](../../../dekker1/src/x64.dk) (and `arm64.dk` / `wasm.dk`), plus `dekker0 verify --ct-isa` disassembly verification.
  - Retire solved entries from [`tests/conformance/xfail_dekker1.txt`](../../../tests/conformance/xfail_dekker1.txt) as `dekker1` parity closes toward Milestone `M4`.

---

## 5. Mandatory Per-Commit Verification Gate Script

Every commit across Phases 1–4 must pass all six automated checks before landing on a feature branch or Draft PR:

1. **Zero External Dependencies & `#![forbid(unsafe_code)]` Gate:**
   - `cargo clippy --manifest-path compiler/Cargo.toml --workspace --all-targets -- -D warnings`
   - Verify `compiler/Cargo.lock` contains **only** workspace member packages (`0` external crates).
2. **Generated `AGENTS.dekker.md` Drift & `< 2,500`-Token Gate:**
   - *(from `compiler/`)* `cargo run --bin dekker0 -- spec --agent --check`
3. **Full Workspace Unit, Fuzz-Smoke & 3-Language Differential Suite:**
   - `cargo test --manifest-path compiler/Cargo.toml --workspace`
   - `cargo test --manifest-path compiler/Cargo.toml -p dekker-fuzz-smoke`
   - Includes `tri-bridge` asserting `strip_provenance(c_dk) == strip_provenance(c_bck) == strip_provenance(c_vd)`, `bcast_dk.nodes == bcast_bck.nodes == bcast_vd.nodes`, and native C11 == `BcastEvaluator` bit-exact execution.
4. **Strict C11/C23 Warning-Free Compilation Gate (Both `primary_runtime.h` & `poc/dekker_*.h`):**
   - Clang/GCC: `clang -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror`
   - MSVC: `cl /nologo /std:c11 /W4 /WX`
5. **3-Stage Bit-Exact Self-Hosting C23 Fixpoint Gate:**
   - `dekker0 build dekker1/dekker.toml -o dekker1.c` $\to$ compile `dekker1` $\to$ `dekker1 build dekker1/dekker.toml dekker2.c` $\to$ compile `dekker2` $\to$ `dekker2 build dekker1/dekker.toml dekker3.c` $\to$ assert **`sha256(dekker2.c) == sha256(dekker3.c)`**.
6. **Differential Conformance & Stdlib/Showcase Verification:**
   - `python3 scripts/conformance.py`
   - `python3 tools/test_runner/dekker_test.py std/ showcase/`
