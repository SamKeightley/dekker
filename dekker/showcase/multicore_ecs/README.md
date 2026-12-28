# Flagship Showcase #2: Multi-Core Lock-Free SoA ECS (`P8.5b` / `R096`)

A deterministic, zero-`malloc`, multi-core Entity-Component-System simulation demonstrating Dekker's column-effect concurrency and zero-cost schema reuse:

- **Shared SoA Schemas (`columns Kinematics` + `include` + `where P : has Kinematics`):** `IntegrateKinematics<P>` monomorphizes across both `Actors[1_024]` and `Projectiles[2_048]` with zero vtables and zero heap indirection.
- **3-Wave Kahn-Scheduled Lock-Free `pipeline TickWorld`:** Automatically schedules `IntegrateKinematics`, `StepThermal`, and `StepShieldRegen` concurrently in Wave 0, `EvaluateStatusFlags` in Wave 1, and `TallyAlerts` in Wave 2—plus an outer `parallel` block stepping `Actors` and `Projectiles` simultaneously.
- **`[Tmr]` Critical Vitals:** `Health` and `Shield` use Triple Modular Redundancy majority voting.
- **Fused SoA Queries:** `FurthestShieldedX` (`max`) and `TotalActiveAlerts` (`sum`) compile into branchless single-pass SIMD loops.

## Build, Inspect, Verify & Run
```sh
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- fmt --check showcase/multicore_ecs/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- inspect showcase/multicore_ecs/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- prove showcase/multicore_ecs/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- run showcase/multicore_ecs/dekker.toml
```
