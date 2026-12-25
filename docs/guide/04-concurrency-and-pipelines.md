# 04 — Column-Effect Concurrency & Pipelines

Because every column in a Dekker `region` is a separate non-aliasing array, the compiler can statically analyze which columns each function reads, writes, or structurally mutates—turning data-race prevention and pipeline scheduling into compile-time checks.

`dekker0` checks column conflicts (`DK-E501`) and schedules Kahn `pipeline` waves. The C23 runtime dispatches independent work through a bounded worker pool. Set `DEKKER_SINGLE_THREAD=1` or compile with `DK_SINGLE_THREAD_DETERMINISTIC` to execute its jobs sequentially for deterministic comparisons. Parallel foreach bodies that cannot be proven slot-local remain sequential.

## Reusable Schemas (`columns` + `include`) & Static Interfaces

Share column layouts without class inheritance or vtables:

```dekker
columns Kinematics1D {
    [Align(64)] f32<m> PosX;
    [Align(64)] f32<mps> VelX;
}

interface Resettable {
    u32 ResetFlags() ensures(result >= 0);
}

[Static, Tmr]
region Drones[1_024] {
    include Kinematics1D;
    f32 TempC;
    u32 StatusWord;
}

implement Resettable for Drones {
    u32 ResetFlags() {
        foreach (var e in self) {
            e.StatusWord = 0;
        }
        return 0;
    }
}
```

Generic functions constrained by `where P : has Kinematics1D` monomorphize statically over every matching region with zero runtime dispatch overhead.

## Verified Lock-Free `parallel` Blocks

The compiler computes transitive column effects across the entire call graph:
- `R(Region.Column)` — Column read
- `W(Region.Column)` — Column write
- `S(Region)` — Structural layout mutation (`Spawn` / `Destroy`)

Inside a `parallel { ... }` block, two branches may run concurrently if and only if they have no `W`/`W`, `W`/`R`, or `S`/`*` conflict on the same column. Any conflict triggers compile-time error **`DK-E501`**.

```dekker
// StepMotion writes PosX; CoolThermals writes TempC -> disjoint, verified lock-free!
void ParallelPrep(Drones d, f32<s> dt) {
    parallel {
        StepMotion(d, dt);
        CoolThermals(d);
    }
}
```

## Kahn-Scheduled `pipeline` DAGs

A `pipeline` declares a sequence of system calls. The compiler builds the exact read/write dependency graph and partitions steps into level-synchronous lock-free **waves** using Kahn's topological sort:

```dekker
pipeline TickFrame(Drones d, f32<s> dt) {
    StepMotion(d, dt);     // Wave 0 (writes PosX)
    CoolThermals(d);       // Wave 0 (writes TempC — runs concurrently with StepMotion)
    EvaluateAlerts(d);     // Wave 1 (reads PosX & TempC, writes StatusWord)
}
```

## Fused Relational Queries (`query |>`)

Relational pipelines fuse into a single cache-friendly bitset sweep over the region's 64-bit liveness mask with zero intermediate allocations:

```dekker
f32<m> MaxArmedAltitude(in Drones d) {
    return query(d)
        |> where(e => e.StatusWord[12])
        |> max(e => e.Altitude)
        ?? 0.0f<m>;
}
```

Next: [05 — Formal Verification & Policy Gates](05-formal-verification.md).
