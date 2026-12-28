# Type System & Memory Model

> **Status:** Core. Runtime packing and C23 lowering exist in `dekker0` v0.2.0, `dekker1` v0.4.1, and `poc/dekker_region.h`. `dekker0 check` type-checks programs, C23 lowering traps overflow, and `T?` lowers to tagged optionals (`Id<R>?` uses the `DK_ID_NONE` niche). Handle layout follows the runtime and spec: 22-bit slot + 10-bit epoch.

## 1. Primitive Types & C ABI Mapping

| Dekker Type | Width | Signedness / Format | Tier 2 C23 Type |
|---|---|---|---|
| `bool` | 1 byte | `true` / `false` | `bool` |
| `u8` / `byte`, `i8` | 8-bit | Unsigned / Two's complement | `uint8_t`, `int8_t` |
| `u16`, `i16` | 16-bit | Unsigned / Two's complement | `uint16_t`, `int16_t` |
| `u32`, `i32` | 32-bit | Unsigned / Two's complement | `uint32_t`, `int32_t` |
| `u64`, `i64` | 64-bit | Unsigned / Two's complement | `uint64_t`, `int64_t` |
| `f32`, `f64` | 32 / 64-bit | IEEE-754 binary32 / binary64 | `float`, `double` |
| `str` | Pointer | Null-terminated UTF-8 view | `const char *` |
| `TextId` | 32-bit | 1-based interned string handle (`0` = empty) | `DkTextId` (`uint32_t`) |
| `Id<R>`, `OwnedId<R>` | 32-bit | `[31:22]` 10-bit epoch, `[21:0]` 22-bit slot (`0` reserved as empty handle) | `DkId` (`uint32_t`) |
| `ProvenId<R>` | 32-bit | Zero-check proven-live handle (`S-`-free scope or `[Monotonic]` region) | `DkId` (`uint32_t`) |
| `SliceRange<R>` | 64-bit | `{ uint32_t Offset; uint32_t Len; }` | `DkSliceRange` |
| `ChunkPool<R>` | Pool handle | Guard-paged pool of 64-byte cache-line chunk nodes (`M5`) | `DkChunkPool` |
| `ChunkRange<R>` | 96-bit | `{ DkId head; DkId tail; uint32_t len; }` chunk chain handle (`M5`) | `DkChunkRange` |
| `SliceBuilder<R>` | Builder handle | Zero-`malloc` VM-backed contiguous handle staging buffer (`M5`) | `DkSliceBuilder` |
| `Span<T>`, `ReadOnlySpan<T>` | 128-bit | Lexical non-escaping `{ T *ptr; uint32_t len; }` / `{ const T *ptr; uint32_t len; }` view | `DkSpan_<T>`, `DkRoSpan_<T>` |
| `OwnedRegion<Schema, Cap>` | Region handle | Affine move-only SoA cyclic sub-graph island (`M11`) | `DkRegion` + typed column struct |
| `Channel<OwnedId<R>, Cap>` | Channel handle | Bounded lock-free cache-line-padded MPMC ring (`R030`, power-of-two `Cap >= 2`) | `DkChannel` |

Physical units (`f32<m>`, `f32<s>`, `f32<mps>`, `f32<m/s^2>`) are zero-cost compile-time dimensional refinements checked via integer exponent algebra (`*`, `/`, `^`, dimensionless cancellation; mismatches and cyclic unit definitions fail closed with `DK-E312`) and erased to their underlying scalar type in codegen.

## 2. Guard-Paged SoA Region Layout (`poc/dekker_region.h`)

A `region R[Cap]` reserves a single contiguous virtual address range partitioned into OS-page-aligned slabs separated by `PROT_NONE` / `PAGE_NOACCESS` guard pages:

```text
[ Guard Page ] [ Metadata: liveness bitset + epoch array + free stack ] [ Guard Page ]
[ Column 0 (64B-aligned) ] [ Guard Page ]
[ Column 1 (64B-aligned) ] [ Guard Page ]
...
```

- **Law 2 (Column Disjointness):** Every column pointer carries C `restrict` semantics; distinct columns never overlap.
- **Law 3 (Type-Stable Memory):** Virtual backing pages for a column retain a fixed element type until `dk_region_free` releases the entire region.
- **Dense/Sparse Iteration:** `DK_REGION_FOREACH_BLOCK` inspects 64-bit liveness words; full `0xFFFF_FFFF_FFFF_FFFF` blocks execute branchless 64-element vectorizable loops, while sparse blocks iterate only set bits via `ctzll`.

## 3. Triple-Modular Redundancy (`[Tmr]`)

When a region or column carries `[Tmr]`, the runtime allocates **three independent page-isolated banks** (`bank 0`, `bank 1`, `bank 2`) per column:
- **Writes** replicate bit-exact values across all three banks (`dk_tmr_write_f32` / 64-bit / 32-bit bank broadcast).
- **Reads** perform branchless bitwise majority voting: $(a \land b) \lor (b \land c) \lor (a \land c)$, transparently correcting any single-event upset (SEU) bit flip with zero branching.

## 4. `variant region` & `T ! E` Layouts

- **`variant region R[Cap]`:** Column 0 holds synthesized `enum RTag` (`1..=N`). Case-specific columns share flat SoA column slots across the region; conflicting types for the same column name across cases are rejected by **`DK-E215`** (Law 3).
- **`T ! E`:** Lowers to `typedef struct DkRes_T_E { bool is_ok; T ok; E err; }` (omitting `.ok` when `T == void`), avoiding stack unwinding and RTTI completely.

## 5. Monomorphized Generics, Closures & Zero-Heap Interpolation

- **Monomorphized generics & `const` generics:** `struct Pair<T, U>`, `region Ring<T, const N>[N]`, and generic functions specialize deterministically into concrete structs (`Pair__u32__i32`), regions (`Ring__u32__16`), and functions (`Fold__u32`) before verification and C23 emission. Cyclic generic types and zero-capacity `const` regions fail closed with `DK-E303`.
- **Non-escaping closures (`fn(P1, P2) -> R`):** Lower to a 16-byte stack fat pointer (`typedef struct DkFn_<P>__<R> { R (*fn)(void *env, ...); void *env; }`) pointing to a stack-allocated capture struct—strictly zero `malloc`. Returning a closure, storing a closure in a `struct` field or `region` column, or reassigning a closure variable is rejected at compile time (`DK-E303`).
- **String interpolation (`$"..."`):** Compile-time checked against printable scalar/string expressions (`DK-E303` on non-formattable types) and allowed only in direct zero-heap sinks (`Print($"...")`, `arena.Append($"...")`, `arena.Format($"...")`, or literal-only `$"..."`).

## 6. `wire struct` Binary Layouts & Endian-Safe Codecs

A `wire struct` enforces deterministic, zero-UB wire serialization and deserialization (`DK-E314` on violation):

- **Attributes:** Must declare `[Endian(Big)]` or `[Endian(Little)]`. Without `[Packed]`, every field and the struct tail must satisfy natural alignment with zero implicit padding; with `[Packed]`, fields pack contiguously at exact byte offsets.
- **Pointer-free fields:** Allowed field types are fixed-width scalars (`bool`, `u8`/`byte`..`u64`, `i8`..`i64`, `f32`/`f64` with optional physical units), `enum`s with an explicit integer backing type (`enum Kind : u8`), and acyclic nested `wire struct`s. Pointers (`str`), handles (`Id<R>`, `TextId`, `SliceRange<R>`), `Arena`, `Text`, `T?`, `T ! E`, `fn(...)`, and plain non-wire `struct`s are rejected.
- **Generated codecs & static assertions:** Every `wire struct T` exposes `T.WireSize` (`u32`), `T.Encode(buf, val) -> bool`, and `T.TryDecode(buf, [offset,] out var val) -> bool`. Emitted C11/C23 performs bounds-checked byte-by-byte endian assembly (validating `bool` in `{0, 1}` and `enum` discriminants fail-closed with zero unaligned pointer casts) and emits `_Static_assert` checks for wire sizes, scalar widths, and (for non-packed scalar structs) exact `sizeof` and `offsetof` invariants.

## 7. Dependent Refinement Types & Affine Typestate `protocol`s

- **Dependent refinement types (`F6`):** Top-level aliases (`type NonZeroU64 = u64 where self != 0;`) and inline refinements (`u32 where self < cap idx`) attach boolean predicates over `self` and sibling parameters/constants to scalar types. `dekker0 prove` lowers refinement predicates directly into `QF_LIA` SMT proof obligations (assuming parameter refinements at function entry, verifying call-site arguments, local initializers/assignments, and return values fail-closed). In C23 codegen, refinement aliases and inline predicates erase completely to their underlying scalar types with zero runtime overhead.
- **Affine typestate `protocol`s (`F5`):** A `protocol` declares a finite state machine with one `[Initial]` state (or the first declared state), explicit `on Event -> Target;` edges, and at least one `[Terminal]` (or edge-free) state. Protocol-tagged handles `OwnedId<Region, Proto.State>` are statically affine (`DK-E317` on violation):
  - `r.Spawn()` / `r.SpawnDefault()` can initialize handles only in the protocol's initial state.
  - Functions annotated with `[Transition(Proto.Event)]` consume one `move OwnedId<R, Proto.From>` and return `OwnedId<R, Proto.To>` (or `void` with `r.Destroy(h)` when `To` is terminal).
  - Use-after-move, double-close, illegal state transitions, leaking a non-terminal handle on scope exit/return/overwrite, inconsistent branch consumption, loop consumption without rebinding, closure capture, and storing protocol handles in structs/columns/regions/constants are rejected statically (`DK-E317`).
  - **Zero runtime overhead:** `OwnedId<Region, Proto.State>` erases directly to `DkId` (`uint32_t`), and `OwnedId<Region, Proto.State>?` uses `DK_ID_NONE` niche packing.

## 8. Monotonic-Phase Effects (`S+` / `S-`), `ProvenId<R>` & Direct Column Sugar

The `DIR` column-effect lattice splits structural effects into append-only growth and handle-invalidating deletion: $\emptyset \sqsubset R \sqsubset W \sqsubset S^+ \sqsubset S^-$ (where `S+` covers `Spawn`/`SpawnDefault`/`TrySpawn`/`TrySpawnDefault` and `S-` covers `Destroy`):

- **`ProvenId<R>`:** A zero-runtime-overhead handle type (`DkId` in C23) statically certified live for region `R`. Fresh handles from `r.Spawn()` / `r.SpawnDefault()`, unwrapped handles from `if (r.TrySpawn() is some var id)` / `r.TrySpawnDefault()` in an `S-`-free scope, and handles validated via `TryGet(id, out var e)` or `with (var e = r.Get(id))` are tracked as proven-live within an `S-`-free scope and may be passed where `ProvenId<R>` is expected. Any `S-(R)` effect (`r.Destroy(...)` or a callee carrying `S-(R)`) immediately invalidates all proven handles (including pending `TrySpawn()` optionals) for `R` in the enclosing scope.
- **`[Monotonic]` regions:** Annotating `[Monotonic] region R[Cap] { ... }` forbids `Destroy` (`S-(R)` is statically excluded), so every `Id<R>` handle is unconditionally proven-live for direct column indexing.
- **Direct column access (`r[id].Col`):** Reads, writes, and compound assignments (`r[id].Col`, `r[id].Col = v`, `r[id].Col += v`) lower directly to zero-check column loads/stores when `R` is `[Monotonic]`, `id` is a `ProvenId<R>`, or `id` is proven-live in the current `S-`-free scope. Indexing an unproven `Id<R>` (or after an `S-(R)` invalidation) fails closed with **`DK-E318`**.
- **Safe fallible access (`r.Get(id)?.Col` & `with`):**
  - `r.Get(id)?.Col` performs an epoch-checked lookup returning `ColType?` (`none` if stale), composing cleanly with coalesce (`r.Get(id)?.Col ?? fallback`).
  - `with (var e = r.Get(id)) { ... } else { ... }` (with optional `else`) binds a live row cursor `e` for the body—equivalent to `if (r.TryGet(id, out var e)) { ... } else { ... }`—and treats `id` as proven-live inside the `with` body until an `S-(R)` effect occurs.

## 9. Automatic `[Monotonic]`, Stack Promotion (`M13`), `[Frame]` Slabs (`M19`) & `[Resizable]`

Four zero-ceremony memory lowering modes build directly on Guard-Paged SoA regions and `DIR` effect/escape analysis:

- **Automatic `[Monotonic]` inference (`M1`):** When whole-module effect analysis proves a `region` has zero `Destroy` calls (`S-(R)` absent) and is not `[Frame]`, the compiler automatically lowers it in epoch-free `[Monotonic]` mode—omitting epoch/liveness/free-stack metadata pages and unlocking full 32-bit epoch-free slots (`1..=2^32 - 2`). Explicit `[Monotonic]` additionally makes append-only monotonicity part of the region's type-level contract so `Id<R>` is unconditionally proven-live across function boundaries and `Destroy` is rejected (`DK-E306`).
- **Stack/register micro-region promotion (`M13`):** When `DIR` escape analysis proves a local non-resizable `region` has capacity $\le 64$ slots and does not escape its declaring function, OS virtual-memory reservation (`mmap`/`VirtualAlloc`) is eliminated completely:
  - Monotonic or `[Frame]` micro-regions never passed to callees lower to a plain stack struct with direct column arrays, enabling scalar/register promotion by the backend.
  - Non-escaping micro-regions that use `Destroy` or are passed to non-escaping callees lower to a 64-byte-aligned stack-backed `DkRegion` buffer with zero OS syscalls.
- **`[Frame]` transient slabs (`M19`):** `[Frame] region R[Cap] { ... }` allocates an epoch-free linear slab bound to an explicit cyclic frame barrier. Calling `r.FlipFrame()` resets the entire region in $O(1)$ (`cursor = 0`, `r.LiveCount == 0`) with zero `Destroy` calls and zero fragmentation. Cross-frame handle leaks—using a `[Frame]` handle after `FlipFrame()`, returning it from a function, or storing `Id<R>` / `ProvenId<R>` in a `struct` field or `region` column—fail closed at compile time with **`DK-E319`**.
- **`[Resizable]` VA-bounded physical page growth:** `[Resizable] region R[InitCap] { ... }` reserves a contiguous virtual address window up front and lazily commits physical pages in OS page-granularity chunks as `Spawn()` exceeds `InitCap`. Column base pointers never relocate (`realloc`-free), so handles spawned prior to growth remain valid and bit-exact. `[Resizable]` is permitted by default in `Std.Env.App` (`NoDynamicGrowth = false`) and statically forbidden under `[ModulePolicy(NoDynamicGrowth = true)]` with **`DK-E707`**.

## 10. Fallible `TrySpawn()`, Trapping `Spawn()` & `[StrictEpoch]` 10-Bit Retirement

- **Trapping `Spawn()` / `SpawnDefault()`:** `r.Spawn()`, `r.SpawnDefault()`, and variant `r.Spawn(RTag.Case)` return a live `Id<R>` and **trap deterministically** (exit code `1`) if capacity is exhausted or every remaining slot is retired.
- **Fallible `TrySpawn() -> Id<R>?` & `TrySpawnDefault() -> Id<R>?`:** `r.TrySpawn()`, `r.TrySpawnDefault()`, and variant `r.TrySpawn(RTag.Case)` return `Id<R>?` packed using the `DK_ID_NONE` (`0`) niche—yielding `none` without trapping when capacity is exhausted. Unwrapping via `if (r.TrySpawn() is some var id)` yields a proven-live handle for `r[id].Col` access in an `S-`-free scope (invalidated by any intervening `S-(R)` mutation, failing closed with **`DK-E318`**). Calling `TrySpawn` / `TrySpawnDefault` on a read-only `in R` parameter is rejected with **`DK-E306`**.
- **`[StrictEpoch]` 10-bit retirement & `r.RetiredCount`:** Annotating `[StrictEpoch] region R[Cap] { ... }` opts out of automatic `[Monotonic]` inference and enforces strict 10-bit generation-epoch tracking (`1..=1023`, with `0` reserved for `DK_ID_NONE`). Each `r.Destroy(id)` advances the slot's epoch; destroying a slot at epoch `1023` permanently retires that slot instead of wrapping back to `1`, preventing ABA handle aliasing until quiescent compaction (`Compact`) resets epochs. `r.RetiredCount` (`u32`) reports the number of retired slots (reducing usable capacity to `Cap - r.RetiredCount`). Combining `[StrictEpoch]` with `[Monotonic]` (`DK-E303`) or `[Frame]` (`DK-E319`) is a compile error.

## 11. Relational Quiescent Compaction (`M2`, `r.Compact(ref deps...)`)

Because every persistent handle in Dekker carries static region identity (`Id<R>` / `Id<R>?`) inside statically known foreign-key columns, `r.Compact(ref dep1, ref dep2, ...)` reclaims fragmentation and permanently retired `[StrictEpoch]` slots without tracing GC or heap allocation:

- **Zero-`malloc` dense packing & epoch reset:** `dk_region_compact` packs all live rows densely toward slot `0` in-place using a zero-`malloc` slot remap table (stack-allocated for small capacities or region-backed virtual memory for larger slabs), resets every live slot's generation epoch to `1`, clears all retired slots (`r.RetiredCount == 0`, restoring full usable capacity `Cap`), and preserves `r.LiveCount` and column sums (`r.Sum(Col)`).
- **Self-FK & cross-region FK remapping:** Compaction automatically remaps self-referential `Id<R>` / `Id<R>?` columns on `r` as well as every `Id<R>` / `Id<R>?` foreign-key column in every dependent region passed by `ref` (including `[Tmr]`-replicated data and FK columns across all three banks). References targeting live rows are rewritten to their new dense slot with epoch `1`; dangling references targeting previously destroyed rows are deterministically nullified to `DK_ID_NONE` (`0` / `none`).
- **Static quiescence & relational completeness (`DK-E503`, `DK-E306`, `DK-E319`):**
  - **`DK-E503`:** Fails closed if any `Id<R>`, `ProvenId<R>`, `Id<R>?`, or cursor to `R` remains live across `r.Compact(...)`; if `Compact()` is called inside `foreach`, `parallel`, or `parallel foreach`; if any dependent region in the module holding `Id<R>` / `Id<R>?` columns is omitted from the `ref` argument list; or if a dependent region is passed more than once.
  - **`DK-E306`:** Rejects calling `Compact()` on a read-only `in R` region, passing a read-only `in Dep` dependent region by `ref`, or compacting a `[Monotonic]` region.
  - **`DK-E319`:** Rejects calling `Compact()` on a `[Frame]` region (which resets in $O(1)$ via `FlipFrame()`).
- **SMT verification semantics:** `dekker0 prove` preserves `r.Sum(Col)` conservation contracts and `r.LiveCount` guards across `r.Compact(...)`, while invalidating pre-compaction `r.RetiredCount` guards (and cursor/column guards) fail-closed.

## 12. Affine `OwnedId<R>`, `Span<T>` Non-Escape, `OwnedRegion` Islands (`M11`) & `[PageFlip]` (`M17`)

- **Affine `OwnedId<R>` (`R006`):** Single-argument `OwnedId<R>` (distinct from protocol-tagged `OwnedId<R, Proto.State>`) enforces move-once slot ownership at transfer boundaries while erasing to the same 32-bit `DkId` representation:
  - Acquire with `r.AcquireOwned() -> OwnedId<R>` (trapping when full) or `r.TryAcquireOwned() -> OwnedId<R>?` (returning `none` via `DK_ID_NONE` niche when full).
  - Owned handles support direct column indexing `r[id].Col`, explicit transfer via `move id` (bindings, `move OwnedId<R>` parameters, and returns), and explicit reclamation via `r.Release(move id)`.
  - Using an `OwnedId<R>` after `move` or `Release` fails closed with **`DK-E315`**; exiting scope without moving or releasing an acquired `OwnedId<R>` fails closed with **`DK-E316`**.
- **First-class `Span<T>` / `ReadOnlySpan<T>` (`R008`, Law 4):** Non-escaping contiguous slice views with `.Len` (`u32`), bounds-checked element indexing `sp[i]`, sub-slicing `sp.Slice(offset, len)`, and implicit `Span<T>` → `ReadOnlySpan<T>` coercion:
  - Created via `arena.AsBytes() -> Span<u8>`, `str.AsBytes() -> ReadOnlySpan<u8>`, and `r.ColumnSpan(Col) -> Span<ColType>` (or `ReadOnlySpan<ColType>` on `in R`).
  - Writing through `ReadOnlySpan<T>` (`sp[i] = v`) fails closed with **`DK-E306`**.
  - Static lexical scope-depth tracking enforces Law 4 fail-closed with **`DK-E311`**: `Span<T>` / `ReadOnlySpan<T>` cannot be returned from a function, stored in `struct` fields, `region` columns, or `const`s, captured by a closure, assigned to an outer-scope variable from a deeper owner, or used after owner invalidation (`Reset`, `Restore`, `FlipFrame`, `Compact`, `move`, `Drop`, `PageFlip`).
- **Affine `OwnedRegion<Schema, Cap>` cyclic sub-graph islands (`M11`):** An affine, move-only SoA micro-region instantiated from a `columns` schema (`columns NodeCols { u64 Label; Id<Self>? Next; }`) via `OwnedRegion<NodeCols, 64>.Init()`:
  - Supports arbitrary internal cyclic graphs via compact `Id<Self>` / `Id<Self>?` handles (`Spawn`, `TrySpawn`, `Destroy`, `r[id].Col`, `foreach`, `LiveCount`) with zero borrow-checker annotations.
  - Ownership transfers as a single move-only token (`move island`, `return move island;`, `move OwnedRegion<Schema, Cap>` parameters) and tears down in $O(1)$ via explicit `island.Drop()` or lexical `using var island = ...;` scope exit.
  - Using an `OwnedRegion` after `move` or `Drop()` fails closed with **`DK-E315`**; letting a plain `var` `OwnedRegion` go out of scope without `using`, `Drop()`, or `move` fails closed with **`DK-E316`**.
- **`[PageFlip]` zero-copy ownership transfer (`M17`):** Annotating `[PageFlip] region DmaSlab[Cap] { ... }` enables $O(1)$ zero-copy backing ownership transfers between compatible slabs without `memcpy`:
  - `dst.PageFlip(move src)` releases `dst`'s prior backing, transfers `src`'s backing pages and metadata into `dst` in $O(1)$, and marks `src` moved (any subsequent use of `src` fails closed with **`DK-E315`**; scope-exit cleanup of a moved `using var src` is a safe no-op).
  - `a.PageFlipSwap(ref b)` exchanges the backing allocations and metadata of `a` and `b` in $O(1)$ while keeping both slabs live.

## 13. Relational Memory Primitives (`DK-E502`, `M3`–`M5`, `M14`, `M15`, `M18`)

- **Mutable region aliasing rejection (`DK-E502`, Law 2):** Passing the same region variable more than once to a call (including `r.Method(r)` where implicit `self` aliases an explicit argument) fails closed with **`DK-E502`** whenever any aliased parameter is mutable. Passing the same region to multiple `in` parameters (`ReadBoth(r, r)`) is legal.
- **Deferred bitmask cascade ownership (`[CascadeFrom(Parent)]`, `M3`):** Annotating a non-optional foreign-key column `[CascadeFrom(Parent)] Id<Parent> ParentId;` declares parent-child ownership (`[CascadeFrom(Parent)]` requires a non-optional `Id<Parent>` column; optional `Id<Parent>?` or mismatched column types fail closed with **`DK-E303`**):
  - `child.SweepOrphans(parent) -> u32` scans live child rows and reclaims every orphan whose parent handle is no longer live (supporting both epoch-checked and `[Monotonic]` parents) without recursive destructor chains.
  - Inside a `pipeline`, whenever a wave performs `S-(Parent)` (`Destroy` on `Parent`), the compiler automatically schedules topological post-wave orphan sweeps for every dependent `[CascadeFrom(Parent)]` region parameter.
- **Effect-driven columnar Copy-on-Write snapshots (`[Snapshot]`, `M4`):** Annotating `[Snapshot] region R[Cap] { ... }` enables transactional `snapshot (r) { ... }` scopes:
  - `DIR` computes the exact physical column `WriteMask` for each `snapshot` body and shadows **only** modified columns (sharing 100% of read-only columns zero-copy).
  - Normal block exit commits and releases the shadow buffer; `r.Rollback()` or early error propagation (`?` / `return err`) restores liveness, epochs, counts, and written columns atomically. Nested `snapshot (r)` scopes on the same region fail closed with **`DK-E303`**.
- **Chunked & contiguous child ranges (`ChunkPool<R>`, `ChunkRange<R>`, `SliceBuilder<R>`, `M5`):** Eliminates intrusive linked-list columns with zero `malloc`:
  - `ChunkPool<R>.Init(maxChunks)` allocates a guard-paged slab of 64-byte (`DK_CHUNK_SLOTS = 8`) cache-line chunk nodes; `ChunkRange<R>.Empty()` initializes an empty range with `.Len`, `pool.Push(ref range, id)`, `pool.Get(range, idx)`, `pool.Clear(ref range)`, and `foreach (var id in pool.Iter(range))`.
  - `SliceBuilder<R>.Init(cap)` allocates a VM-backed staging buffer supporting `sb.Push(id)`, `sb.Get(idx)`, `sb.Reset()`, `sb.AsSliceRange(off) -> SliceRange<R>`, `sb.Len`, and `foreach (var id in sb)`.
- **Content-addressed hash-consed regions (`[Interned]`, `M14`):** `[Interned] region R[Cap] { ... }` maintains a VM-backed open-addressed hash index alongside monotonic SoA columns:
  - `r.Intern(c0, ...) -> Id<R>` (trapping when full) and `r.TryIntern(c0, ...) -> Id<R>?` return the canonical deduplicated handle for identical rows; `r.Find(c0, ...) -> Id<R>?` probes without inserting.
  - Rows are immutable after creation: writing to any column of an `[Interned]` region fails closed with **`DK-E306`**.
- **Zero-storage algebraic virtual columns (`derived`, `M15`):** `derived <Type> <Name> = <Expr>;` declares a read-only virtual column occupying **0 bytes in RAM** (excluded from physical column storage and stack/memory budgets):
  - Works seamlessly in `e.Col`, `r[id].Col`, `foreach`, `query(...) |>`, and `r.Sum(Col)`, with transitive physical column read effects tracked in `DIR`.
  - Writing to a `derived` column fails closed with **`DK-E306`**; cyclic `derived` column dependencies fail closed with **`DK-E303`**.
- **Zero-storage verification columns (`ghost`, `R046`):** `ghost <Type> <Name>;` inside `region` or `columns` declarations defines a verification-only column occupying **0 physical bytes** (`physical_index: None`):
  - Excluded from physical SoA column banks, `[Tmr]` replication, C23 emission, and static `MaxMemoryBytes` / `MaxStackBytes` memory budgets (`dekker0 inspect --layout` reports `0 B`, `banks=0`, and `"ghost": true`).
  - Readable and writable only in `ghost` scope (and readable in specification contracts); any non-ghost runtime read or write fails closed with **`DK-E326`**.
- **Immutable-base / write-delta overlay slabs (`[AppendDelta]`, `M18`):** `[AppendDelta]` or `[AppendDelta(Cap)]` pairs a densely packed base slab with a VM-backed multi-column delta overlay:
  - `r.FreezeBase()` hardware write-protects (`PROT_READ`) all base columns; subsequent column writes record into the delta overlay while reads transparently shadow base values.
  - `r.DeltaCount` (`u32`) reports pending delta entries, `r.DiscardDeltas()` rolls back all pending deltas in $O(1)$ clear, and `r.FlushDeltas() -> u32` atomically merges deltas into the base slab and re-freezes base protection.

## 14. Silicon & Layout Memory Engine (`M6`–`M10`, `M16`, `M20`–`M24`, `U1`, `U7`, `F17`)

Dekker's Silicon & Layout Memory Engine binds high-level `region` schemas directly to hardware protection keys, cache geometry, sub-word packing, compression, persistent mappings, and non-temporal streaming stores, all inspectable via `dekker0 inspect --layout [--json]`:

- **Temporal-phase memory algebra (`M6`, `DK-E321`):**
  - `phase Compile { Parse -> Resolve -> Emit; }` declares an ordered stage sequence; `region Ast[Cap] in Compile.Parse { ... }` binds a region to a concrete stage.
  - `r.Freeze()` / `r.AdvancePhase()` transitions the region from mutable to hardware-enforced read-only (`mprotect(PROT_READ)` / `VirtualProtect(PAGE_READONLY)`); subsequent direct writes or passing a frozen region to a mutable parameter (without `in`) fail closed at compile time with **`DK-E321`**.
  - `r.Reclaim()` releases the slab in $O(1)$; any subsequent read, write, or method call on `r` fails closed with **`DK-E321`**. Cross-phase references must obey the declared stage order.
- **Hardware-fused capability memory (`M7`):**
  - `[Mpk]` assigns Intel MPK/PKU protection-key gating (`WRPKRU` with portable `mprotect` fallback) to non-writable columns outside a function's `DIR`-inferred `WriteMask`.
  - `[Mte]` enables ARM Memory Tagging Extension (MTE) hardware tag-checking hooks on column backing slabs and `Id<R>` epoch tags.
- **Whole-pipeline physical page overlay (`M8`):**
  - Columns annotated `[Scratch]` participating in a `pipeline` undergo Kahn-wave live-range analysis in `DIR`; scratch columns with strictly disjoint wave lifetimes (`last_wave(A) < first_wave(B)`) are grouped into physical page alias groups (`overlay_groups`), sharing physical backing pages to minimize DRAM footprint without aliasing live data.
- **Demand-driven layout polymorphism & sub-word bitfield fusion (`M9`, `M24`, `DK-E322`):**
  - `[BitPacked]` packs `bool` columns into 1-bit bitsets (8x density).
  - `[PackedBits(W)]` (`1 <= W <= 64`, within the backing integer width) packs narrow integer columns and emits SMT range proof obligations (`0 <= val < 2^W` for unsigned) verified fail-closed by `dekker0 prove`.
  - `[AoSoA(W)]` (such as `[AoSoA(16)]`) uses a **per-column tiled slab** layout rather than interleaving unrelated columns into shared cache lines—preserving Dekker's Law-1/Law-2 column-effect lock-free parallelism (`parallel` / `pipeline` disjoint column writes) without introducing cross-column cache-line false sharing, while aligning each column's `W`-lane SIMD tiles to cache-line boundaries.
  - `[FuseBits(Group)]` fuses multiple narrow `[PackedBits(W)]` columns (totaling $\le 64$ bits per group) into a single physical 64-bit word column accessed via shift/mask or hardware `BEXTR`/`PEXT`/`PDEP` instructions. Invalid widths, non-integer targets, or group sums exceeding 64 bits fail closed with **`DK-E322`**.
  - **Layout incompatibility rules (`DK-E322`):** `[AppendDelta]` cannot be combined with `[BitPacked]`, `[PackedBits(W)]`, `[Compressed]`, `[FuseBits(Group)]`, or `[AoSoA(W)]` columns, and calling `r.Compact()` on a region containing `[Compressed]` columns is rejected statically with **`DK-E322`**.
- **In-RAM columnar compression (`M16`, `DK-E322`):**
  - `[Compressed]`, `[Compressed(FoR)]`, and `[Compressed(Delta)]` store integer columns in 64-element SIMD-decodable frame-of-reference or delta-encoded blocks directly in RAM, transparently encoding writes and decoding reads while slashing memory bandwidth. Applying `[Compressed]` to non-integer columns or calling `r.Compact()` on a `[Compressed]` region fails closed with **`DK-E322`**.
- **Zero-copy `[Persistent]`, `[SharedMem]`, `[SharedCap]` & live schema evolution (`M10`, `M22`, `F17`, `DK-E323`, `DK-E324`, `DK-E706`):**
  - `[Persistent]` (`R.OpenPersistent(path)`, `r.Sync()`, `r.Commit()`), `[SharedMem]` (`R.OpenShared(name)`), and `[SharedCap]` map pointer-free SoA regions directly onto file/shared-memory backings tagged with a deterministic 64-bit `schema_hash_u64` header. Both `R.OpenPersistent(path)` and `R.OpenShared(name)` require `[Capability(Fs)]` on the enclosing function or pipeline (**`DK-E706`** if omitted). Including pointer-bearing columns (such as `str`) or invoking `OpenPersistent`/`OpenShared` without the corresponding region attribute fails closed with **`DK-E324`**.
  - `[SharedCap]` delegates per-column hardware read/write permissions across processes aligned with `DIR` `ReadMask`/`WriteMask` boundaries.
  - `migrate region Old -> New { keep Col; rename A -> B; drop C; add D = expr; transform X -> Y = expr; requires(...); ensures(...); }` declares an SMT-verified schema evolution executed via `oldR.MigrateTo(newR)`. Both endpoints must be `[Persistent]` and every source and target physical column must be covered exactly once with type-compatible clauses (**`DK-E323`**). `requires(...)` clauses are enforced at runtime on every migrated source row (aborting/failing closed on violating rows) and checked for satisfiability by `dekker0 prove`, while conservation contracts such as `ensures(New.Sum(Y) == Old.Sum(X))` are verified fail-closed by `dekker0 prove`.
- **Cache coloring, cold tiering, guard-page hardening & streaming stores (`M20`, `M21`, `M23`, `U1`, `U7`, `DK-E324`):**
  - `[CacheColor]` staggers column base offsets by prime cache-line multiples (`cache_color_stride`) to eliminate L1/L2 cache-set conflict misses; `[PinL2]` hints L2 residency; `[Tcm]` places `[Static]` regions/columns into tightly-coupled SRAM (`[Tcm]` without `[Static]` fails with **`DK-E324`**).
  - `[Cold]` marks rarely read columns for lazy demand residency; `r.AdviseCold(Col)` issues `MADV_COLD`/`MADV_DONTNEED` (or Windows `DiscardVirtualMemory`/working-set) hints to keep hot TLB entries clean.
  - `[HardenedGuard]` randomizes inter-column guard-gap VA offsets against layout-predictable exploits, while `[DeterministicAddr]` locks fixed offsets for reproducible builds and simulation. Combining `[HardenedGuard]` with `[ModulePolicy(Deterministic = true)]` or `[DeterministicAddr]` fails closed with **`DK-E324`**.
  - `[HugePages]` (`U7`) opts regions into 2 MiB transparent huge-page backing (`MADV_HUGEPAGE`).
  - `[StreamWrite]` (`U1`) marks dense write-only `foreach` loops (`WriteMask \ ReadMask`, tracked per loop in `DirFn.stream_write_cols`) for non-temporal streaming stores (`MOVNT`/`STNP` with portable fallback and `SFENCE` drain) that bypass Read-For-Ownership cache fills.

## 15. Multi-Region Queries (`F7`), Columnar AutoDiff (`F14`), Static Tensor `einsum` (`F19`) & `[Replicated]` CRDT Regions (`F22`)

- **Compile-time multi-region relational query planner (`F7`, `DK-E325`):**
  - `query(lhs)` supports `|> join(rhs, (a, b) => ...)` (at most one active `join` cursor pair) and `|> semi_join(rhs, (a, b) => ...)` combined with 1- or 2-parameter `where`, `map`, bounded `group_by`, and terminal `count()` (returns `u32`), `any()` / `any(...)` (returns `bool`), `sum(...)`, `min(...)`, or `max(...)` (return `T?`; `none` on empty match).
  - `dekker-dir` lowers each join into a zero-`malloc` execution plan (`DirModule.multi_query_plans`): `DirectForeignKey` ($O(1)$ probe when comparing `a.FkCol == b` / `a.FkCol == b.Id` / `.Slot == .Slot`), `HashEquiJoin` (open-addressed hash table, stack-allocated for static `Cap <= 1024` or temporary VM slab for larger/`[Resizable]` regions), or `NestedLiveScan` (64-slot liveness-word scan), while recording exact `Read` column effects on all referenced regions.
- **Compile-time AutoDiff (`[Diff]`, `F14`, `DK-E325`):**
  - Marking a stored physical `f32` or `f64` region column `[Diff] f64 Weight;` (cannot combine with `derived`, `[BitPacked]`, `[PackedBits]`, `[Compressed]`, or `[FuseBits]`) synthesizes a zero-`malloc` physical shadow adjoint column `GradWeight` (`e.GradWeight` / `r[id].GradWeight`, rejected on name collision or `> 64` columns) and region helper `r.ZeroGrads()` (`DK-E306` on `in R`).
  - Marking a scalar `f32`/`f64`-returning function (with `f32`/`f64` first parameter) `[Diff]` synthesizes a forward-mode dual derivative (`dk_grad_<Fn>`) invoked via `Grad(Fn, x, ...)`, returning $d\text{Fn}/dx_0$ (preserving physical unit quotient `ret_unit / x0_unit`).
  - Marking a `void` region kernel (whose first parameter is a region) `[Diff]` synthesizes a zero-tape reverse-mode adjoint sweep (`dk_grad_bwd_<Kernel>`) invoked via `GradBackward(Kernel, r, ...)` after seeding output adjoint columns (for example `r.ZeroGrads();` then `e.GradLoss = 1.0;`). Non-differentiable `[Diff]` column types or unsupported impure constructs fail closed with **`DK-E325`**.
- **Static `[Shape]` tensor regions & dimensional-unit-checked `einsum` (`F19`, `DK-E312`, `DK-E325`):**
  - `[Shape(D0, D1, ...)] region Tensor[Cap] { f64<Unit> Val; }` binds a static rank-1..4 positive integer/`const` tensor shape onto a non-variant single-physical-column flat numeric (`f64`, `f32`, `i64`, `i32`, `u64`, `u32`; non-packed, non-compressed, non-`[Tmr]`) region whose dimension product must equal `Cap` (**`DK-E325`** on mismatch). Unannotated single-column numeric regions default to rank-1 `[Cap]`.
  - `einsum("ik,kj->ij", a, b, out)` (1–3 inputs of rank 1..4, output rank 0..4; scalar contractions such as `einsum("i,i->", u, v)` return the scalar type directly) statically verifies index syntax, operand ranks, contracted/output dimension equality (**`DK-E325`**), output mutability/non-aliasing (**`DK-E306`** / **`DK-E325`**), and physical `unit` exponent product across inputs vs. output (**`DK-E312`**), lowering to zero-`malloc` SIMD-annotated nested contraction loops.
- **Conflict-free `[Replicated]` CRDT regions & `lattice` columns (`F22`, `DK-E325`):**
  - `[Replicated] region State[Cap] { ... }` requires strictly pointer-free columns and requires every physical non-companion column to declare a join-semilattice strategy `lattice(Kind)`: built-in `Max` / `Min` (any integer), `GCounter` (unsigned integer), `BitOr` / `BitAnd` / `ORSet` (`OrSet`) (unsigned integer or `bool`), `LWW` (`Lww`) (`lattice(LWW, clock = UpdatedAt)` or `lattice(LWW, clock = UpdatedAt, replica = NodeId)` paired with physical unsigned integer companion column(s)), or a pure top-level scalar `lattice T JoinFn(T a, T b) { ... }` function. Using `lattice(...)` outside `[Replicated]`, leaving non-companion `[Replicated]` columns unmerged, placing `lattice(...)` on a `derived` column, or declaring an impure/non-scalar/mismatched `lattice` function fails closed with **`DK-E325`**.
  - `dst.Merge(src)`, `dst.MergeFrom(src)`, and `Merge(dst, src)` perform lock-free, allocation-free per-slot semilattice convergence (snapshotting pre-merge columns so multiple `LWW` columns share unclobbered clocks and tie-breakers; rejecting `in dst` with **`DK-E306`**, self-aliasing with **`DK-E502`**, and concurrent `parallel` conflicts with **`DK-E501`**). `dekker0 prove` mechanically discharges `crdt_idempotence`, `crdt_commutativity`, and `crdt_associativity` obligations fail-closed (**`DK-P001`**).
