# **13 \- Spec 10: ISO C11/C23 Verified Frontend (dekker cc), As-If Proofs & CompCert-DIR Provenance Bridge**

## **1\. Strategic Thesis: The ISO C "As-If" Rule \+ Formal Translation Validation**

Veteran systems developers care not only about surface punctuation, but also about predictable low-level execution semantics. Unlike garbage-collected, exception-unwinding languages (Python, C#, Java) whose implicit shared-heap reference semantics clash with deterministic region memory, **ISO C11/C23 (§5.1.2.3)** defines program meaning via an *abstract machine* in which only **observable behavior** is constrained:

* Accesses to volatile-qualified objects.  
* Data written to files/I/O streams or passed across external ABI boundaries.  
* Exact return values and externally visible memory state at program/function boundaries.

Pairing a spec-exact ISO C11/C23 frontend (`dekker cc`) with Dekker's shared Semantic Core (`DIR` / `BCAST`) and embedded CDCL(T) SMT equivalence prover (`verify equivalence`) solves the behind-the-scenes behavior challenge rigorously:

* **Observable Fidelity**: Every strictly conforming C construct produces the exact observable result mandated by ISO C11/C23, backed by machine-checked translation validation.  
* **Undefined Behavior (UB) Converted to Compile-Time Proofs**: Because ISO C places zero requirements on Undefined Behavior (signed integer overflow, out-of-bounds indexing, use-after-free, shift-past-width, uninitialized reads), catching C UB statically via Weakest-Precondition SMT proofs (or deterministic cold guard traps in `--mode=dev`) remains strictly conforming while closing the primary root causes of C CVEs.  
* **Zero-FFI Mixed `.c` \+ `.dk` Workspaces**: Legacy `.c` libraries and native `.dk` modules compile into the exact same `DIR` semantic graph, obey `dekker.toml` `[ModulePolicy]` capability ceilings, and share `DkStore`'s sub-50ms `NativeThunk` patcher.

## **2\. Positioning Against Program Synthesis, Refinement & Hardware Toolchains**

Evaluating existing "requirements-to-bare-metal" paradigms clarifies why none replaces Dekker \+ `dekker cc` standalone, while identifying specific proven mechanisms harvested into Dekker's architecture:

| Paradigm & Representative Systems | Why It Stalls as a Standalone General Toolchain | What Dekker \+ dekker cc Harvests Directly |
| :---- | :---- | :---- |
| **1\. Program Synthesis** (*Rosette, Sketch, Synquid*) | Exponential AST search spaces typically hit solver timeouts beyond \~20-100 LOC once loops and mutable state interact. | **Bounded Hole & Superoptimizer Synthesis**: Restrict `QF_BV` synthesis to localized `??` holes and `@hot` basic-block superoptimization (`U4`), plus decidable Liquid-Type bound propagation (`F6`). |
| **2\. Stepwise Refinement & Verified Systems** (*CompCert, seL4, Cogent, F\*/Low\*, Dafny*) | High manual proof cost (\~20 person-years for seL4), conservative optimization ceilings (CompCert), GC reliance (Dafny), or omitted loops (Cogent). | **Formal Memory & Crypto Rules**: Adopt **CompCert's `(BlockId, Offset)` memory model**, **Cogent's** GC-free linear capability lowering, and **Low\* (HACL\*)** constant-time `secret` discipline. |
| **3\. Hardware & Silicon Synthesis** (*Vitis HLS, Chisel, Clash, SpinalHDL*) | Targets fixed FPGA/ASIC Verilog gate pipelines rather than general CPU/OS process binaries and dynamic topologies. | **Future `@profile(hardware)` Backend**: Pure `using []` `noalias` Dekker kernels with exact bit-widths retain a clean future lowering path to pipelined RTL. |
| **4\. Neuro-Symbolic LLM \+ Verifier Loops** (*LLM \+ Verus, Dafny, Lean, Rust*) | Stalled by multi-second `cargo`/LLVM rebuilds, cascading `'a` lifetime refactors, and unbounded Z3 quantifier timeouts. | **Purpose-Built Neuro-Symbolic Substrate**: Sub-50ms `DkStore` native thunk patching \+ `.bcki`/`.csci` cones \+ decidable `QF_LIA` checks \+ mutant disambiguation. |

## **3\. CompCert `(BlockId, Offset)` Provenance Mapped onto Dekker `DIR`**

Lowering C pointers to flat 64-bit integers too early destroys object-boundary provenance. Following CompCert's formal memory model (Leroy & Blazy), `DIR` represents every live address value over disjoint logical blocks `Vptr(b, delta)` with explicit permission lattice transitions (`Freeable -> Writable -> Readable -> Empty`):

| CompCert Formal Memory Axiom | ISO C Abstract-Machine Meaning | Direct Realization in Dekker DIR & Runtime |
| :---- | :---- | :---- |
| **1\. Logical Pair `Vptr(b, delta)`** | Pointer arithmetic `Vptr(b, delta) + k` remains associated with block `b` and cannot legally cross into block `b'`. | **Dekker `(RegionVar, SlotIdx)` / `Link[T @G]`**: Identity binds to a typed `region` slab and element slot rather than an unrestricted virtual address. |
| **2\. Monotonic Fresh `BlockId`s** | `alloc` mints a fresh block `b`; `free(b)` drops permissions to empty so stale dereferences fail cleanly without ABA reuse. | **Generational Epochs (`@StrictEpoch` & 64-bit `epoch_tag`)**: Physical slots recycle safely behind monotonic epochs retiring at cap until quiescent `Compact()`. |
| **3\. Permission Lattice Drop** | Blocks step downward from `Writable` to `Readable` to `Empty`; frozen blocks reject mutation. | **DIR `(R, W, S+, S-)` & `RegionState`**: Matches `MutableExclusive -> SealedImmutable` and promotes handles to zero-check `ProvenId[R]` in `S-`\-free scopes. |
| **4\. Symbolic Pointer Fragments** | Assembling arbitrary integers into a pointer yields `Vundef` rather than a forgeable capability. | **Unforgeable Handle Invariant**: `DIR` Pass 1 bans integer-to-handle casts in safe `.dk` and verified `.c` code, closing handle-forgery holes across both frontends. |

## **4\. The Four-Tier `DIR` Provenance Lattice (Unifying `.c` and `.dk`)**

`DIR` classifies every address-like SSA value into four tiers based on static escape and byte-observation analysis:

| DIR Provenance Tier | Source Constructs Lowered Here (.dk & .c) | Physical Memory Layout | Spatial & Temporal Lowering |
| :---- | :---- | :---- | :---- |
| **Tier 0: `ProvenCoord(R, slot)`** | Dekker `ProvenId[R]` in `S-`\-free scopes; non-escaping C arrays `struct T a[N]` with proved `0 <= i < N`. | **Transposable SoA / AoSoA-16** (`64B` aligned `noalias` SIMD columns). | Direct `[col_base + slot * stride]` load/store; bounds and epoch checks statically elided. |
| **Tier 1: `GenHandle(R, @G, slot, gen)`** | Dekker `Id[R]` / `OwnedId[R]`; `Link[T @G]`; typed C pool allocations without raw byte casts. | **Transposable SoA / AoSoA-16** with dense slot \+ epoch metadata. | Branchless Spectre-safe mask (`slot & cap_mask`) \+ epoch compare when `S-` can intervene. |
| **Tier 2: `ScopedBorrow(base, off, mut)`** | Second-class `in` / `inout` / `Span[T]`; ISO C `restrict` pointers and non-escaping `T *p` arguments. | **Inherits target block layout** (column projection or C struct slice). | Lexical non-escape verified in `DIR` Pass 3; zero heap headers or refcounts. |
| **Tier 3: `RawCBlockPtr(plane, blk, off)`** | Escaping C `struct Foo*`, `memcpy` as `unsigned char*`, `offsetof`, `union` byte punning, `uintptr_t` casts, FFI structs. | **Locked ISO C ABI (`wire struct` / `@Packed`)** in isolated guard-paged `@Legacy` plane. | CompCert `(blk, off)` bounds \+ live-epoch checks; physically isolated by `PROT_NONE` guard pages from native Dekker regions. |

## **5\. Five Decidable Conditions (`C-SOA-1..5`) for Behind-the-Scenes C-to-SoA SIMD Transposition**

An ISO C11/C23 array or pool `struct Body world[N]` legally transposes behind the scenes into 64-byte-aligned SoA SIMD columns when five decidable `DIR` conditions hold on block `b0`:

* **`C-SOA-1` (Closed Block Provenance)**: All pointers reaching `b0` trace solely to a local/module array or matched non-escaping allocation site.  
* **`C-SOA-2` (Typed Field Projection Only)**: Every memory access resolves to `i * sizeof(T) + offsetof(T, field_k)` of declared type `tau_k` (no `unsigned char*` padding walks or `union` byte punning).  
* **`C-SOA-3` (No Cross-Field Address Ordering)**: No `&world[i].px < &world[i].py` or `uintptr_t` field-offset arithmetic occurs (element comparisons `p < q` rewrite algebraically to index comparisons `idx(p) < idx(q)`).  
* **`C-SOA-4` (Boundary Confinement)**: Pointers into `b0` do not cross into `volatile` accesses, DMA rings, or opaque external binaries (or use a verified gather/scatter boundary adapter).  
* **`C-SOA-5` (Disjoint Write Aliasing)**: Multi-pointer C parameters either carry `restrict`, trace to distinct `BlockId`s, or execute a 1-cycle entry interval overlap guard dispatching between the SoA/SIMD fast path and exact sequential C semantics.

### **Convergence Example: ISO C11 and Dekker Lowering to One Identical DIR Kernel**

```
// Input A: Standard ISO C11 (`physics.c` compiled via `dekker cc`)
struct Body { float px, py, vx, vy; };

void step_bodies(struct Body * restrict world, size_t n, float dt) {
    if (dt <= 0.0f) return;
    for (size_t i = 0; i < n; ++i) {
        world[i].px += world[i].vx * dt;
        world[i].py += world[i].vy * dt;
    }
}
```

```
// Input B: Unified Precision C-Brace Dekker (`Physics.dk`)
@Vectorize
fn StepBodies(world : inout Bodies, dt : in f32[s])
    require dt > 0.0[s]
{
    for b in world {
        b.Px += b.Vx * dt
        b.Py += b.Vy * dt
    }
}
```

Both inputs lower to the exact same Tier-0 `ProvenCoord` `noalias` column FMA loop (`col.load.noalias` \-\> `fma.f32` \-\> `col.store.noalias`), certified for observable bit-equivalence by `verify equivalence`.
