# `Std.Core` (`P7.1` / `#65`)

Zero-heap, capability-free everyday systems primitives written in pure deterministic Core Dekker (`forbid_capabilities = ["Net", "Fs", "Ffi"]`):

- **`Std.Core.TextBuf` (`src/text_buf.dk`):** ASCII classifiers, `StrStartsWith`/`StrEndsWith`/`StrFindByte`, overflow-checked `ParseU64Decimal`, and arena formatters (`AppendI64`, `AppendBool`, `AppendHexU64`, `AppendKeyValueU64`).
- **`Std.Core.Math` (`src/math_int.dk`):** `MinU64`/`MaxU64`/`ClampU64`, `IsPowerOfTwoU64`, overflow-safe `AlignUpU64`, `CheckedAddU64`/`CheckedSubU64`/`CheckedMulU64`, and `GcdU64`.
- **`Std.Core.Bytes` (`src/bytes.dk`):** Bounds-checked little/big-endian `u32` codecs (`PutLeU32`/`GetLeU32`/`PutBeU32`/`GetBeU32`), constant-time `CtBytesEq`, and 64-bit `Fnv1a64`.

## Verify Locally
```sh
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- fmt --check std/core/dekker.toml std/core/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- prove std/core/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- run std/core/verify/dekker.toml
```
