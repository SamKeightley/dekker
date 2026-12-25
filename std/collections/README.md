# `Std.Collections` (`R089`)

Canonical zero-heap, guard-paged Struct-of-Arrays (SoA) data structures written in pure, deterministic Core Dekker (`forbid_capabilities = ["Net", "Fs", "Ffi"]`):

- **`RingU64` (`RingMeta` + `RingSlots`):** Bounded 256-slot FIFO circular queue.
- **`HashMapU64` (`HashMapBuckets`):** Power-of-two linear-probing hash table with tombstone deletion.
- **`MinHeapU64` (`MinHeapMeta` + `MinHeapItems`):** Binary min-priority queue.
- **`GraphNodes` / `GraphEdges`:** Relational directed graph over epoch-checked `Id<GraphNodes>` handles with zero-heap reachability.

## Verify Locally
```sh
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- fmt --check std/collections/dekker.toml std/collections/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- prove std/collections/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- run std/collections/verify/dekker.toml
```
