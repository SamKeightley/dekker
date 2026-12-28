# Effects & Concurrency

> **Status:** Core (Implemented in `dekker-dir` and `dekker-c23`).

## 1. Column-Effect Lattice

Every function's memory footprint is inferred automatically as a set of `ColumnEffect` triples `(Region, Column, Access)`:

| Access Kind | Notation | Produced By |
|---|---|---|
| **Read** | `R(R.Col)` | Reading `cursor.Col` via `foreach`, `TryGet`, `TryGetAt`, or `query` |
| **Write** | `W(R.Col)` | Assigning `cursor.Col = ...` or compound-assigning `cursor.Col += ...` (adds both `R` and `W`) |
| **Structural** | `S(R)` | Calling `r.Spawn(...)` or `r.Destroy(id)` |

Effects propagate to a fixed point across the call graph, remapping generic `where P : has Schema` schema parameters back to the caller's concrete `Region` names.

## 2. Conflict Relation

Two effects $e_1 = (R_1, C_1, A_1)$ and $e_2 = (R_2, C_2, A_2)$ **conflict** if and only if $R_1 = R_2$ and:
1. $A_1 = \text{Struct}$ or $A_2 = \text{Struct}$, **or**
2. $C_1 = C_2$ and ($A_1 = \text{Write}$ or $A_2 = \text{Write}$).

Reads on the same column never conflict; writes to distinct columns of the same region never conflict.

## 3. `parallel` Race Checking (`DK-E501`)

For every `parallel { B_1; B_2; ...; B_k; }` block, `dekker-dir` checks all pairs $(i, j)$ with $i < j$. If any effect in $B_i$ conflicts with any effect in $B_j$, compilation fails with **`DK-E501`**.

## 4. Kahn Topological Wave Scheduling (`pipeline`)

For `pipeline Name(...) { S_0; S_1; ...; S_{n-1}; }`:
1. Compute the full transitive effect set $E(S_i)$ of each step.
2. Add a directed dependency edge $i \to j$ whenever $i < j$ and $E(S_i)$ conflicts with $E(S_j)$ (strictly preserving sequential semantics).
3. Partition nodes into level-synchronous **waves** via Kahn's algorithm. All steps in the same wave are proven mutually conflict-free and lock-free.

## 5. Zero-`S(R)` Static Epoch Elision

If a function (and all of its transitive callees) has **no `S(R)` structural effect** on region `R`, then `R` is **structurally frozen** throughout that function's execution: no slot can be destroyed or recycled while the function runs.

Once a handle `id` (not reassigned locally) passes `r.TryGet(id, out var a)` in a structurally frozen scope, subsequent `r.TryGet(id, out var b)` lookups on the same handle elide redundant bounds, liveness, and epoch checks in Tier 2 C23 codegen, reusing the validated slot index directly.

## 6. Declared & Polymorphic Interface Effect Contracts (`R033`, `DK-E504`)

Functions, `implement` methods, and `interface` method signatures may declare explicit column and layout effect ceilings:

- `reads(p.Col1, p.Col2)` — permits `Read` on the listed columns (or all columns of `p` when written `reads(p)`).
- `writes(p.Col)` — permits `Read` and `Write` on the listed columns (or all columns of `p` when written `writes(p)`).
- `mutates_layout(p)` — permits structural `Spawn` and `Destroy` operations on region `p` (column reads and writes still require `reads(...)` or `writes(...)`).

`dekker-dir` verifies effect contracts fail-closed:
1. **Declared function & method ceilings (`DK-E504`):** Any transitive `Read`, `Write`, `Spawn`, or `Destroy` on a parameter/`self` region exceeding the function or method's declared `effects` ceiling fails with **`DK-E504`**.
2. **Interface sub-effect conformance (`DK-E504`):** Every `implement Interface for Target` method must be a sub-effect of its `InterfaceMethodSig.effects` contract (and respect `in` region parameters), failing with **`DK-E504`** on violation.
3. **Polymorphic `where T : Interface` propagation (`DK-E501`, `DK-E306`):** Calls through `where T : Interface` propagate the interface method's declared effects to callers for `parallel` race checking (**`DK-E501`**) and reject invoking mutating interface contracts (`writes` / `mutates_layout`) on read-only `in` region bindings (**`DK-E306`**).

## 7. Polyhedral Cross-Function `pipeline` Wave Fusion (`F2` / `U3`)

After Kahn wave scheduling, `dekker-dir` identifies maximal contiguous runs of single-step waves operating over the same pipeline region parameter where each stage is a pure, single-pass, structural-mutation-free `foreach` / `parallel foreach` kernel without cross-slot random reads, global reductions, or incompatible layouts (`[Mte]`, `[AppendDelta]`, `[AoSoA]`, `[Compressed]`, `[BitPacked]`, `[PackedBits]`, `[FuseBits]`). Tier 2 C23 emission collapses each fused wave group (`DirPipeline.fused_wave_groups`) into a single loop pass annotated with `DK_SIMD_LOOP_PRAGMA`, hoisting `restrict` column base pointers once and executing producer-consumer stages back-to-back in L1 cache and registers without intermediate barriers.

## 8. Deterministic Tree-Order Parallel Reductions (`R026`)

`parallel foreach (var e in r) reduce(acc1 : op1, acc2 : op2, ...) { ... }` executes deterministic data-parallel reductions across the static worker pool:

- **Supported operators & accumulator types:** `+`, `*`, `min`, `max`, `&`, and `|` over mutable outer scalar variables of type `u32`, `u64`, `i32`, `i64`, `f32`, or `f64` (`&` and `|` require integer accumulators; any other operator fails parsing with **`DK-E140`**).
- **Canonical updates:** Loop bodies update each accumulator exclusively via canonical associative statements (`acc += x;`, `acc = acc + x;`, `acc = acc +% x;`, `acc *= x;`, `acc = acc * x;`, `acc = acc *% x;`, `if (x < acc) { acc = x; }`, `if (x > acc) { acc = x; }`, `acc = Min(acc, x);`, `acc = Max(acc, x);`, 2-arm min/max `switch`, `acc = acc & mask;`, `acc = acc | flag;`). Attaching `reduce(...)` to a non-`parallel` `foreach`, declaring duplicate/shadowed/`const`/`in` accumulators, reading an accumulator mid-loop outside a canonical update, mutating an outer variable without `reduce(...)`, or using `break`, `return`, `snapshot`, or `defer` inside the loop fails closed with **`DK-E504`** (undeclared accumulators emit **`DK-E302`**).
- **Bit-exact determinism:** Per-block partial accumulators fold in a fixed binary-tree topology indexed by 64-slot block ID rather than thread completion order, guaranteeing bit-identical results across `1..N` worker threads even for IEEE-754 `f32`/`f64` sums.

## 9. Bounded Lock-Free `[Ring]` `Channel<OwnedId<R>, Cap>` (`R030`)

`Channel<OwnedId<R>, Cap>` is a zero-`malloc`, cache-line-padded bounded MPMC ring buffer (`DkChannel` / `DkIdChannel` in `poc/dekker_region_par.h`) that transfers affine `OwnedId<R>` slot ownership across threads without copying row payloads:

- **Capacity, region & `[Ring]` invariants (`DK-E504`):** `Cap` must be a compile-time power of two (`literal` or `const`) with `Cap >= 2`. `[Frame]` regions cannot be carried across a `Channel`. The `[Ring]` attribute takes no arguments and is valid only on `Channel<OwnedId<R>, Cap>` declarations (such as `[Ring] type JobChan = Channel<OwnedId<Jobs>, Cap>;`), fields, or function returns—applying `[Ring]` to non-`Channel` items fails closed with **`DK-E504`**.
- **Affine ownership API:**
  - `using var ch = Channel<OwnedId<R>, Cap>.Init();` (or `.Create()`) initializes and scopes teardown.
  - `ch.Send(move id)` (`void`) requires explicit `move` (**`DK-E504`** if omitted), spins until the handle is enqueued, and traps if `ch` is closed.
  - `ch.TrySend(move id)` (`OwnedId<R>?`) returns `none` on enqueue success or `some(id)` returning ownership to the caller if the ring is full or closed (`if (ch.TrySend(move id) is some var unsent) { r.Release(move unsent); }`); discarding the returned optional leaks ownership (**`DK-E316`**).
  - `ch.TryRecv()` (`OwnedId<R>?`) and `ch.TryRecv(out var id)` (`bool`) yield a live `OwnedId<R>` that must be moved or released (`r.Release(move id)`) before scope exit (**`DK-E316`**; post-move/release use emits **`DK-E315`**).
  - Teardown and inspection helpers: `ch.Close()`, `ch.Drop()`, `ch.Len` / `ch.Len()` (`u32`), `ch.Capacity` / `ch.Capacity()` (`u32`), and `ch.IsClosed` / `ch.IsClosed()` (`bool`). Calling mutating methods on an `in` channel fails closed with **`DK-E306`**.

## 10. Auto-Vectorizable Loop Analysis & SIMD Pragmas (`R031`)

`dekker-dir` classifies dense `foreach` and `parallel foreach` loops over scalar numeric columns into `DirFn.vectorizable_loops` when the body avoids opaque calls (permitting pure `Abs`, `Min`, `Max`, `Clamp`), early exits (`return`/`break`/`continue`/`?`), nested loops, `query(...)`, indirect lookups, and sub-word/compressed/delta/MTE writes (`[BitPacked]`, `[PackedBits]`, `[FuseBits]`, `[Compressed]`, `[AppendDelta]`, `[Mte]`). Tier 2 C23 emits portable `DK_SIMD_LOOP_PRAGMA` hints (`clang loop vectorize(enable)` on Clang, `GCC ivdep` on GCC, `loop(ivdep)` on MSVC) on proven vectorizable loops. Run `dekker0 check --perf` to report vectorization blockers as **`DK-W801`** warnings.
