# Flagship Showcase #3: Zero-CVE Bounded Binary Wire Parser (`P8.5c` / `R096`)

A memory-safe, zero-`malloc`, zero-capability binary packet protocol decoder and encoder engineered to eliminate entire classes of parser CVEs (buffer over-reads, integer wraparound on length fields, unvalidated tags, and ambient I/O):

- **Compile-Time Protocol Constants & Byte Literals:** Uses `const u8 MagicByte0 = 'D'`, `const u32 MaxPayloadBytes = 256`, and `variant region ParsedFrames[FrameSlabCapacity]`.
- **Fail-Closed Validation (`T ! ParseErr`):** Rejects truncated headers/payloads, invalid magic/version bytes, unknown frame tags, oversized length headers (`> 256`), and FNV-1a 32-bit checksum mismatches before accessing payload fields.
- **Exhaustive `variant region` Tag Dispatch (`DK-E320`):** Decoded `Ping`, `Telemetry`, and `Command` frames live in flat SoA columns and are traversed via an exhaustive `switch (f.Tag)`.
- **Zero Ambient Authority:** `[ModulePolicy]` forbids `Net`, `Fs`, and `Ffi`, ensuring untrusted packet parsing runs in complete isolation.

## Build, Verify & Run
```sh
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- fmt --check showcase/zero_cve_parser/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- prove showcase/zero_cve_parser/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- run showcase/zero_cve_parser/dekker.toml
```
