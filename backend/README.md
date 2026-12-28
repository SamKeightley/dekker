# Unified 3-Language Primary Backend (`Dekker` · `Binchkn v3.0` · `Verid`)

Zero-dependency, `#![forbid(unsafe_code)]`, deterministic Rust workspace establishing the shared verified semantic substrate, Stage-A freestanding C11/C23 emitter, Stage-B 16-byte (`128-bit`) flat RVSDG (`BCAST`) lowering & reference evaluator, and 3-language differential parity harness for **Dekker (`.dk`)**, **Binchkn v3.0 (`.bck`)**, and **Verid (`.vd`)**.

## Workspace Architecture

1. **`crates/primary-ir` — Unified Verified Core IR & Constitutional Gate**
   - Shared types: scalars (`u8..u64`, `i8..i64`, `f32`, `f64`, `bool`), erased Abelian physical `UnitVec` metadata, constant-time `Secret<T>`, niche-optimized `Option<T>`, value-union `Result<T, E>` (`T ! E`), `Schema`, `Variant`, `Slice<T>`.
   - Memory & handle primitives: 64-byte aligned SoA `ColumnarSlab` with `(Read, Write, Layout)` footprints, existential `@G`-branded `GenPool` & `GenLink` (`64-bit` and `32-bit` with `gen >= 1`, `0` niche, and **saturating tombstone retirement at `MAX`** closing wrap-around ABA), Spectre-v1 masked `SealedPool` (`Coord32`), and lexical `ScratchArena` watermarks.
   - Ownership, effects & arithmetic: `PassMode::{Val, In, InOut, Iso, Secret}`, `@tail` OCap `EffectInterface`s, `@isr(max_stack_bytes)`, `ArithMode::{CheckedTrap, ProvenUnchecked, Wrapping, Saturating}`, and `MustGuard` linear predicates.
   - Pre-codegen constitutional gate (`verify_primary_module`): enforces all 12 laws (`E_LINK_FORGERY`, `E_BRAND_ESCAPE`, `E_BRAND_MISMATCH`, `E_DEAD_POOL_DEREF`, `E_SECOND_CLASS_ESCAPE`, `E_ALIAS_OVERLAP` producing certified `RestrictProof`s, `E_IMMUT_MUTATION`, `E_USE_AFTER_MOVE`, `E_UNIT_MISMATCH`, `E_CAP_ESCALATION`, `E_SECRET_BRANCH`, `E_ISR_VIOLATION`), emits `.dki`/`.bcki`/`.vdi` contract outlines, and formats `--agent-diag` JSONL.

2. **`crates/primary-c11` — Stage-A Boring Freestanding C11/C23 Backend & Runtime**
   - Emits self-contained `primary_runtime.h` and bit-reproducible C11 (`emit_c11_module` / `emit_standalone_c11`) with plain C11 tagged `T ! E` structs, 64-byte aligned SoA arrays, `restrict` / `const restrict` pointer qualifiers driven by `RestrictProof`, saturating-tombstone generational pools, checked/wrapping/saturating arithmetic, explicit `@tail` `const PkrEffectVTable_<Effect>*` OCap vtables, and volatile constant-time `secret` barriers/zeroization.

3. **`crates/primary-bcast` — Stage-B 16-Byte (`128-Bit`) Flat RVSDG Lowering**
   - Implements the exact 16-byte `#[repr(C)]` `BcastNode` (`4 nodes / 64B cache line`) across all **32 opcodes in 6 families**, lowering verified `primary-ir` modules into flat `Vec<BcastNode>` streams with deterministic human-readable disassembly and a reference RVSDG interpreter.

4. **`crates/tri-bridge` — 3-Language Frontend Adapters & Differential Parity Suite**
   - Lowers **Dekker (`.dk`)**, **Binchkn (`.bck`)**, and **Verid (`.vd`)** modules into `primary-ir` and verifies bit-identical parity across Stage-A C11 and Stage-B BCAST across SoA kinematics, branded generational link splicing + saturating-tombstone ABA defense, and constant-time `secret` MAC + `@tail` OCap effect pipelines.

## Verification Commands

```powershell
$env:CARGO_TARGET_DIR="d:\-dev\dekker\build\w3-backend-target"
cargo test --manifest-path d:\-dev\dekker\backend\Cargo.toml --workspace
cargo clippy --manifest-path d:\-dev\dekker\backend\Cargo.toml --workspace --all-targets -- -D warnings
```
