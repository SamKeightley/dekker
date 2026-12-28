# `Std.AutoDiff` (`F14`) & `Std.Tensor` (`F19`) (`P2.9c` / `#34`)

Zero-heap, capability-free forward-mode automatic differentiation and fixed-shape 2D tensor contractions in pure deterministic Core Dekker:

- **`Std.AutoDiff` (`src/autodiff.dk`):** `DualF64` (`DualAdd`, `DualSub`, `DualMul`, `DualDiv`), columnar SoA `DualColumns[256]` gradient sweeps (`DiffSweepQuadratic`), and exact dual-number `NewtonSqrtF64`.
- **`Std.Tensor` (`src/tensor.dk`):** Row-major `Matrix2D` views over `[Static] region TensorSlab[1_024]`, fail-closed `T ! TensorErr` shape checking, `EinsumMatMul`, and `MatrixTrace`.

## Verify Locally
```sh
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- fmt --check std/autodiff/dekker.toml std/autodiff/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- prove std/autodiff/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- run std/autodiff/verify/dekker.toml
```
