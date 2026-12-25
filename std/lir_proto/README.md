# `Std.Lir` — SoA SSA Low-Level IR Prototype (`P5.1` / `#51`)

Zero-heap, flat Struct-of-Arrays SSA Low-Level IR (`LirFns[256]`, `LirBlocks[1_024]`, `LirInsts[8_192]`) built in pure deterministic Core Dekker as the blueprint for `dekker1/src/lir.dk`:

- **Builder API:** `LirAddFn`, `LirAddBlock`, `LirEmitInst`
- **SSA Verifier (`LirVerifyModule`):** Enforces non-empty functions, valid basic-block terminators, and dominance of operand definitions.
- **Optimizer (`LirFoldConstants`):** Constant-folds `AddI64`, `SubI64`, and `MulI64` into `ConstI64`.
- **Textual IR Dumper (`LirDumpText`):** Emits deterministic SSA disassembly into a lexical `Arena.Scratch`.

## Verify Locally
```sh
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- fmt --check std/lir_proto/dekker.toml std/lir_proto/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- prove std/lir_proto/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- run std/lir_proto/verify/dekker.toml
```
