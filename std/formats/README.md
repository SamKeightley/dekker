# `Std.Formats` (`P7.3b` / `#67`)

Zero-heap, capability-free streaming format and CLI parsers written in pure deterministic Core Dekker (`forbid_capabilities = ["Net", "Fs", "Ffi"]`):

- **`Std.Formats.Json` (`src/json.dk`):** Fail-closed JSON tokenizer (`JsonTokens[1_024]`, `T ! JsonErr`) validating escapes, numbers, literals, and nesting depth, plus `JsonFindFieldValueSlot`.
- **`Std.Formats.Toml` (`src/toml.dk`):** Bounded TOML `[section]` and `key = value` parser (`TomlEntries[256]`) with comment stripping and quoted-string unwrapping.
- **`Std.Formats.Cli` (`src/cli.dk`):** Zero-allocation `--flag` / `--key=value` / positional argument scanner (`CliFlags[64]`).

## Verify Locally
```sh
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- fmt --check std/formats/dekker.toml std/formats/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- prove std/formats/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- run std/formats/verify/dekker.toml
```
