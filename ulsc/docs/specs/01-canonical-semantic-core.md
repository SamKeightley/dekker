# **01 \- Canonical Semantic Core: Minimal Orthogonal Primitives**

## **1\. Design Axiom: Orthogonality Over Feature Accretion**

Most programming languages accumulate hundreds of overlapping features (exceptions, async/await, generators, callbacks, dependency injection, OOP inheritance, interfaces, garbage collection, RAII, lifetimes). A Canonical Semantic Core (CSC) rejects feature bloat by identifying the minimal set of mathematically orthogonal axes from which virtually every high-level paradigm in modern programming languages can be synthesized without runtime overhead.

To remain fast, provable, and skin-agnostic, every node in the Canonical Semantic Core satisfies three invariants:

1. **Zero Hidden Allocation or Control Flow:** No implicit heap allocations, hidden vtable indirections, or unchecked stack unwinding exist in the Core.
2. **Decidable Local Verification:** Type, capability, region, and effect checking operate modularly at function boundaries so compilation scales linearly with codebase size.
3. **Syntactic Neutrality:** The Core stores semantic structure, canonical symbol IDs, and lossless Trivia/Metadata sidecars (comments, docstrings, layout hints) rather than concrete punctuation.

## **2\. The Six Orthogonal Axes of the Core**

### **Axis 1: Data Layout & Algebraic Value Representation**

Instead of classes, structs, enums, unions, tuples, and primitives existing as disjoint ad-hoc constructs, the Core unifies all data into **Algebraic Layout Types**:

* **Scalars & Fixed Vectors:** Exact-width bitvectors (`u8`..`u128`, `i8`..`i128`, `f16`..`f64`, SIMD lanes `vec<N, T>`).
* **Product Types (`Record`):** Ordered/named fields with explicit layout qualifiers (`Packed`, `Aligned(N)`, `SoA` / Structure-of-Arrays transformation ready, or `ABI(C)`).
* **Sum Types (`Variant`):** Tagged unions with niche-optimized discriminants (e.g., non-null pointer or generational handle niches eliminate tag space overhead).
* **Structural & Nominal Dispatch (`Trait / Signature`):** Pure compile-time typeclasses/interfaces decoupled from data layout. Dynamic dispatch is merely an explicit fat-pointer record `(DataRef, VTableRef)` rather than an implicit object header.

### **Axis 2: Deterministic Memory Topology (Regions & Generational Handles)**

Rather than forcing a false dichotomy between tracing Garbage Collection (high tail-latency, memory overhead) and lexical Borrow-Checker Lifetime Soup (`'a: 'b`), the Core represents memory topology explicitly via two orthogonal primitives:

* **Lexical & Scoped Regions (`Region<Kind>`):** Arena/bump, pool, slab, or stack-frame memory zones with deterministic O(1) bulk reclamation or explicit reset boundaries. Every pointer carries a compile-time `RegionVar` checked for non-escape via linear region typing (Tofte-Talpin style enhanced with local inference).
* **Generational & Indexed Handles (`Handle<T, Pool>`):** For cyclic graphs, ECS architectures, UI trees, and long-lived dynamic entities where lexical lifetimes fail, references compile to 64-bit `(Index32, Generation32)` handles into typed contiguous pools—providing deterministic temporal safety and cache locality with a single predicted integer comparison (or elided entirely when proved invariant inside a loop).

### **Axis 3: Reference Capabilities (Aliasing & Concurrency Discipline)**

Adapted and streamlined from Pony/Deny-Capabilities and linear logic, every reference edge in the Core carries one of four lattice capabilities:

* **`iso` (Isolated):** Unique read/write root to a subgraph. Safe to send across threads (`Send`) with zero copying, or freeze permanently into `val`.
* **`mut` (Mutable):** Exclusive or region-scoped read/write access that cannot alias across concurrent fibers/threads.
* **`val` (Immutable Value):** Globally deeply immutable; freely shareable across threads (`Sync`) and SIMD-vectorizable with strict no-alias guarantees (`noalias` in codegen) without atomic reference counting.
* **`tag` (Identity Only):** Opaque capability permitting equality comparison or actor/channel addressing without dereferencing memory.

### **Axis 4: Algebraic Effects & Handlers (Unified Control Flow)**

This is the single highest-leverage simplification in the Core. Rather than hardcoding separate compiler machinery for `try/catch`, `Result` propagation, `async/await` state machines, `yield` generators, context managers, and global allocators/loggers:

* Every function signature in the Core carries an inferred or explicit **Effect Row**: `Fn(Inputs) -> Output ! {Effects...}`.
* **Tail-Resumptive Effects (Zero-Cost Compile-Time Specialization):** Effects that resume immediately in place (logging, allocator/region injection, dependency injection, metric hooks, checked error short-circuiting) monomorphize down to direct function calls or conditional branches—zero closure allocation, zero coroutine frame.
* **One-Shot Delimited Continuations (Coroutines / Async / Generators):** Effects that suspend and resume at most once compile deterministically into stackless state machines (like Rust/C++20 coroutines) or bounded fiber stacks.
* **Pure Functions (`! {}`):** Empty effect rows prove mathematical purity, unlocking automatic memoization, fearless parallelization, and compile-time evaluation (CTFE).

### **Axis 5: Structured Control & SSA-Structured Hybrid IR (RVSDG / Region-CFG)**

Rather than raw basic-block `goto` spaghetti (which cannot round-trip cleanly back into human skins!), the Core represents intra-function control flow using a **Structured RVSDG (Regionalized Value-State Dependence Graph)**:

* Three structured control nodes suffice: **Sequence/Dataflow**, **Branch/Match** (exhaustive decision trees), and **Loop** (structured tail-controlled or head-controlled fixed-point iteration with explicit loop-carried state).
* Why RVSDG matters: Because control flow remains structured rather than shattered into arbitrary `goto` blocks, **decompilation back into any human syntactic skin (C#, Python, Rust) is clean and deterministic**, while middle-end optimizations (vectorization, dead-code elimination, loop fusion) actually run faster than on traditional SSA CFGs.

### **Axis 6: Refinement Predicates & Proof Obligations (Provability)**

Rather than bolting an external prover onto an unsafe language, contracts live directly on types and effect boundaries:

* **Refinement Guards (`where P(x)`):** Lightweight SMT/abstract-interpretation-decidable predicates on scalars, slice bounds, state-machine transitions, and bit-ranges (e.g., `Idx: usize where Idx < Buf.len`).
* **Two-Tier Verification:** Tier 1 runs sub-millisecond abstract interpretation (interval/octagon domains) during every incremental build to elide bounds checks and generation checks automatically. Tier 2 discharges complex pre/post-condition proof obligations (`requires` / `ensures`) asynchronously via cached SMT queries attached to the content hash of the semantic node.

## **3\. Feature Synthesis Matrix (How Skins Map Familiar Concepts to the Core)**

| Familiar Surface Feature | Underlying Canonical Core Synthesis | Runtime Cost |
| :---- | :---- | :---- |
| Exceptions / `try-catch` / `?` | Short-circuiting `Abort<E>` Algebraic Effect | Conditional branch (no DWARF stack unwinding) |
| `async` / `await` | One-shot `Suspend` Algebraic Effect \+ State Machine lowering | Stackless state struct |
| Dependency Injection / Globals | Ambient Tail-Resumptive `Context<T>` Effect | Inlined parameter / zero overhead |
| Iterators / Generators / `yield` | `Yield<T>` Effect fused via stream/loop optimization | Scalar loop after fusion |
| OOP Classes & Interfaces | `Record` \+ `Signature` \+ optional explicit `(Ptr, VTable)` fat ref | Static call (or 1-hop explicit vtable) |
| GC-like Ergonomic Allocation | Inferred scoped `Region` \+ `Handle<T>` for cyclic escapes | Bump pointer O(1) bulk free |
| Thread Safety / Actor Messaging | `iso` transfer or `val` sharing across execution contexts | Zero locks, zero deep copies |

## **4\. Open Research Frontiers for Phase 2**

1. **Substructural Effect Interaction:** Preventing a multi-shot or suspended continuation from capturing a linear `iso` reference or escaping a lexical `Region` boundary (solved by restricting continuations to at-most-once linearity whenever `iso`/`mut` capabilities are live across suspension points).
2. **Canonical Hashing Modulo Alpha-Equivalence:** Computing cryptographic content hashes (BLAKE3) over Core AST nodes where variable names are stripped into De Bruijn indices for semantic caching, while keeping human identifier tables in a parallel metadata layer so renaming a variable never invalidates compiled binary caches or formal proofs!

