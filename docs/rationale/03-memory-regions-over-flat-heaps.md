# 03 — Memory Regions Over Flat Heaps (and Why `plane` Became `region`)

## 1. What a Dekker `region` Actually Is

Dekker eliminates the 1970s assumption of a flat, untyped global heap (`malloc`/`free`). Every persistent container in Dekker is a **`region`**: an **in-memory, columnar (Struct-of-Arrays) fixed-capacity memory region with slot-based `Id<R>` handles**.

A single `region` declaration unifies four hardware and software guarantees:
1. **Physically Separated, Non-Aliasing Columns:** Each declared field occupies its own cache-aligned contiguous array (`noalias`), isolated from neighboring columns by `PROT_NONE` MMU guard pages (in `[GuardPaged]` mode) or mapped directly to fixed SRAM/MPU regions, GPU SSBOs, or radiation-hardened `[Tmr]` triple-modular-redundant banks.
2. **$O(1)$ Slot Management & ABA Safety:** A compact header, 2-level summary bitmask, liveness bitset, and generation-epoch table deliver hardware-accelerated `TZCNT` slot allocation (`Spawn`), reclamation (`Destroy`), and single-check verified cursors (`TryGet`) via 32-bit `Id<R>` handles.
3. **Composable Zero-Cost Layout & Effects:** Reusable `columns` schemas flatten into any `region` via `include` with zero silent shadowing (`DK-E214`). Because columns never alias, compiler-inferred column effects (`R`/`W`/`S`) unlock branchless SIMD vectorization, race-free `parallel` blocks, and Kahn-scheduled `pipeline` DAGs.
4. **Fused Relational Queries:** `query(r) |> where(...) |> sum/max/min(...)` compiles into a single zero-allocation SIMD reduction over live slots.

---

## 2. Why `plane` Was Renamed to `region` (v0.1.6)

In early drafts (`v0.1.0`–`v0.1.5`), Dekker's primary memory primitive was called a `plane` ("Memory Plane"). Before locking the formal verifier (`dekker-smt`) and Stage 1 self-hosting, we audited the keyword against real developer intuition and domain collisions.

### Why `plane` Had Friction
* **Domain Collision:** Dekker explicitly targets 3D graphics, physics engines, aerospace, and robotics—domains where `Plane` already means a geometric 2D plane in 3D space (`normal`, `distance`). Reserving `plane` as a keyword forced awkward workarounds in `Std.Math`.
* **Metaphor Over Literal Meaning:** "Plane" required explanation before a newcomer realized it meant a bounded, typed, columnar physical memory region.

### Candidate Keywords Evaluated

| Candidate | Meaning & Lineage | Why Chosen or Rejected |
|---|---|---|
| **`region`** *(Selected)* | Physical memory region (OS memory regions, Region Calculus) | **Winner.** Immediately communicates a bounded physical/virtual memory region to any developer; pairs naturally with every hardware backing attribute (`[Static] region`, `[GuardPaged] region`, `[Gpu] region`, `[Persistent] region`, `[Legacy] region`) and `variant region`; 1 LLM token; zero collision with 3D geometry. |
| **`zone`** | Kernel typed-slot allocators (Mach/XNU `zalloc`, FreeBSD UMA) | Runner-up. Accurate OS kernel pedigree and 4 characters, but less immediately self-explanatory to non-kernel engineers. |
| **`table`** | Relational columnar table (`columns` + `query`) | Clean match for `columns` and `query`, but causes newcomers to think of SQL disk tables or Lua hash maps rather than guard-paged hardware slabs. |
| **`slab`** | Bonwick kernel slab allocator (Linux/Solaris) | Strong low-level allocator meaning, but feels slightly awkward paired with high-level `query(...)` pipelines and domain records like `Accounts`. |
| **`area`** | Linux `vm_area_struct` / Haiku `create_area` | Plain short synonym for region, but collides with geometric/UI `Area`. |
| **`reg` / `rgn`** | Clipped abbreviations of `region` | Rejected: `reg` collides directly with CPU/MMIO hardware registers; `rgn` looks like cryptic 1990s Win32 shorthand and actually costs *more* LLM tokens than `region`. |

### Clean Terminology Alignment
Adopting `region` required one small terminology adjustment to keep Dekker's vocabulary 100% unambiguous:
* **Law 4** was updated from *"Lexical Region Non-Escape"* to **"Lexical Scope Non-Escape"** (describing stack-scoped `Span<T>` and `Arena` buffers), ensuring `region` refers exclusively to Dekker's columnar `region` memory primitive.
* **DIR** (`Dekker Region IR`) preserves the `DIR` acronym seamlessly.

---

## 3. Orthogonal Compression: Hardware Backing vs. Domain Blocks

A critical architectural decision in Dekker is refusing to invent separate language keywords for every container domain (`TextPlane`, `SignalPlane`, `ImagePlane`, `TensorPlane`). Instead, Dekker separates storage along two completely orthogonal axes:

1. **Hardware Backing Attributes (Compose on Any `region`):**
   `[Static]`, `[GuardPaged]`, `[Resizable]`, `[Persistent]`, `[Gpu]`, `[Shared]`, `[Npu]`, `[Dma(...)]`, `[Ring]`, `[Tiled(N)]`, `[Tmr]`, `[Scrub(...)]`, `[Scrambled]`, `[Legacy]`.
2. **Domain Building Blocks (Authored as Standard `region` Types in `Std`):**
   `Text`, `Tasks<N>`, `Signal<Rate, Ch, Fmt>`, `Image<W, H, Fmt, Color>`, `Tensor<Dims..., Elem>`, plus any user-defined structure (`Octree`, `OrderBook`, `VoxelGrid`).

Because domain containers are ordinary `region` definitions, a developer can write `[Static, Ring, Dma(DeviceWriteOnly)] Signal<48_000.Hz, 64, q31<Pa>>` or `[Gpu, Tiled(64)] Image<640, 480, Rgb8, Srgb>` without needing special-case compiler magic.

---

## 4. Zero-Cost Abstraction Without OOP Classes or Vtables

Rather than inheriting OOP `class` hierarchies, hidden object headers, or runtime vtables (`dyn`), Dekker splits reuse cleanly into three zero-cost primitives:

* **Shared Data Layout:** `columns Kinematics { ... }` + `include Kinematics;` + `where P : has Kinematics` (flattens directly into `noalias` columns; duplicate column names are a hard compile error `DK-E214`).
* **Shared Static Behavior:** `interface Resettable { ... }` + `implement Resettable for Drones { ... }` (100% monomorphized at compile time with contract verification; zero runtime vtables).
* **Runtime Heterogeneity:** `variant region` (stores tagged cases in cache-dense SoA columns instead of heap-allocated polymorphic pointers).
