# `Std.Crdt` (`F22` / `P2.9b`, `#34`)

Zero-heap, capability-free state-based Conflict-Free Replicated Data Types (CRDTs) implemented over fixed-capacity Dekker SoA regions:

- **`GCounterSlots[64]`:** Monotonic grow-only counter with elementwise `max` join.
- **`PNCounterSlots[64]`:** Signed positive/negative counter across replicas.
- **`LWWRegisters[64]`:** Last-Writer-Wins registers with deterministic `(Timestamp, ReplicaId)` tie-breaking.
- **`ORSetSlots[64]`:** Observed-Remove Set with add-wins `(AddEpoch, RemoveEpoch)` lattice merge.

## Verify Locally
```sh
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- fmt --check std/crdt/dekker.toml std/crdt/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- prove std/crdt/verify/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- run std/crdt/verify/dekker.toml
```
