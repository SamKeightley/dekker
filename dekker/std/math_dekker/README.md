# `Std.Math.Dekker` (`R088`)

Theodorus Dekker's (1971) namesake error-free floating-point and double-double (`F64x2`, ~106-bit significand) arithmetic package for Dekker Core.

## Highlights
- **Zero heap, zero ambient authority:** Pure `Deterministic`, `NoDynamicGrowth` module forbidding `Net`, `Fs`, and `Ffi`.
- **Error-free transformations:** `QuickTwoSum`, `TwoSum`, `VeltkampSplit` ($2^{27} + 1$), and `TwoProd`.
- **Full `F64x2` arithmetic:** `F64x2Add`, `F64x2Sub`, `F64x2Mul`, `F64x2Div`, `F64x2Neg`.
- **SoA Compensated Summation:** `ExactRegionSum(in DoubleDoubleSamples)` eliminates catastrophic cancellation across region columns.

## Verify Locally
```sh
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- fmt --check std/math_dekker/dekker.toml std/math_dekker/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- prove std/math_dekker/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- run std/math_dekker/verify/dekker.toml
```
