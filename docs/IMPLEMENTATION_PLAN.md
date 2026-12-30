# Dekker Master Implementation Plan (`v0.4.1` → `v1.0.0` → `v1.x`)

> [← Documentation Hub](README.md) · [Roadmap](ROADMAP.md) · [Language Specification](dekker-v0.1-spec.md) · [Design Rationale](rationale/README.md) · [ADR 0002 (Binchkn Unification)](decisions/0002-unify-binchkn-into-dekker.md)

This document is the authoritative engineering execution blueprint for **Dekker** (Edition `2027`). It unifies:
- **24 First-Principles Memory Management Inventions (`M1`–`M24`)** — moving decisively beyond tracing GC, reference counting, and node-level borrow checking
- **25 Frontier Compiler & Language Capabilities (`F1`–`F25`)** — high-ambition capabilities made tractable by Dekker's unified SoA Region + Column-Effect + Embedded SMT + Capability core
- **8 Fast-Compilation Engine Principles (`C1`–`C8`)** — targeting **500k–1M+ LOC/sec** clean builds and **<50ms** incremental rebuilds
- **8 Zero-Bloat Binary Architecture Rules (`B1`–`B8`)** — targeting **4–12 KiB** static Hello World executables and zero runtime/monomorphization bloat
- **8 Exceeds-Assembly Ultra-Performance Mechanisms (`U1`–`U8`)** & Day-1 Performance Guardrails
- **6 General-Purpose Stratification Pillars (`G1`–`G6`)** — effortless across CLIs, web servers, games, AI, finance, and kernels
- **8 Effortless Minimum-Step UX Principles (`E1`–`E8`)** — zero-friction joy on top, minimum CPU instructions underneath
- **6 Strategic Ecosystem Jewels (`S1`–`S6`)** — instant JIT REPL, hermetic cross-compilation, verified package registry, reproducible builds, tiny crash breadcrumbs, and native hardware profiling
- **100 Prioritized Engineering Enhancements (`R001`–`R100`)** and **10 Structural Pitfall Mitigations (`P01`–`P10`)**

---

## 1. Guiding Architectural Laws

1. **Architectural Compression (`R100`):** Every feature must compound with Dekker's four foundational pillars—**Guard-Paged SoA `region`s**, the **Interprocedural Column-Effect Lattice**, **Zero-Ambient-Authority Capabilities**, and **Embedded SMT Proofs**. Reject features that add orthogonal complexity without multiplying existing layers.
2. **Minimum-Step Efficiency Everywhere (Human, Agent, Compiler, Binary, Silicon):**
   - **Above the surface (Humans & AI Agents):** Expressing any intent requires the fewest concepts, tokens, and round-trips—delivering joy and zero burnout.
   - **In the toolchain (Compile Time & Binary Size):** Clean builds complete in fractions of a second (`C1`–`C8`), and emitted binaries contain strictly zero unused code, unwind tables, or allocator glue (`B1`–`B8`).
   - **Beneath the surface (Silicon & Runtime):** Every high-level building block lowers to the strictly minimum number of CPU instructions, cache misses, branches, and DRAM bytes (`U1`–`U8`, `E8`).
3. **Invisible Plumbing, Explicit Escape Hatch:** Developers compose clean, joyful building blocks (`List<T>`, `Map<K, V>`, `region`, `r[id].Col`, `query |>`, `async`, `parallel`, `$"..."`) without babysitting lifetimes, alignment, MPK keys, or SMT scripts—yet systems experts can inspect or lock every silicon detail (`dekker inspect perf`, `--emit=asm`, `[Vectorize]`, `[RegCall]`, `[MaxCycles]`).
4. **Zero Dual-Compiler Drift (`P01`):** Stage 0 (`dekker0`) is completed strictly to the Core oracle bar in Phases 0–3, frozen as the differential reference oracle during Stage 1 parity (Phase 4) and Tier-1 native self-hosting (Phase 5), and archived as a historical seed once `dekker1` achieves a native 3-stage bit-exact fixpoint.
5. **Core Before Profiles (`P10`):** Domain Extension Profiles A–D (`v1.1+`) remain strictly gated until Milestone M4 (`v1.0.0`) lands.

---

## 2. Twenty-Four First-Principles Memory Management Inventions (`M1`–`M24`)

Every traditional memory manager approximates undecidable semantic liveness $t_{\text{dead}}$ over an untyped pointer graph. Because Dekker eliminates raw heap pointers and owns the **relational schema**, **interprocedural effect lattice**, **virtual address space**, and **embedded SMT solver** simultaneously, it unifies **24 first-principles memory mechanisms**—all operating invisibly behind simple syntax:

### Group 1 — Static Liveness, Compaction & Ownership (`M1`–`M6`)
| ID | Mechanism | Core Theory & Hardware Realization |
| :--- | :--- | :--- |
| **`M1`** | **Monotonic-Phase Split (`S+` vs. `S-`) & `[Monotonic]` Regions** | Splits structural effects into $\emptyset \sqsubset R \sqsubset W \sqsubset S^+$ (append-only `Spawn`) $\sqsubset S^-$ (`Destroy`). In any `S-`-free scope, validated handles auto-upgrade to compiler-internal `ProvenId<R>` lowering to 0-cycle unchecked loads (`mov`). `[Monotonic]` regions disable `Destroy`, drop epochs completely, unlock 32-bit (4.29B) slots, and execute with zero runtime checks. |
| **`M2`** | **Relational Quiescent Compaction (`Compact`)** | Because every reference has static type `Id<R>` in statically known foreign-key columns, at compiler-verified quiescence points (no live `Id<R>` on stack), `dk_region_compact` packs live rows densely via SIMD compress (`VPCOMPRESSD`/`SVE COMPACT`), resets all slot epochs to `1` (eliminating 10-bit epoch wraparound forever), and remaps foreign-key columns in one linear sweep. Zero tracing GC, zero mid-tick pauses. |
| **`M3`** | **Deferred Bitmask Cascade Ownership (`[CascadeFrom(Parent)]`)** | Foreign-key columns annotated `[CascadeFrom(Parent)]` reclaim orphaned children via vectorized bitset intersection (`child.liveness &= parent_live_gather(child.Parent)`) at DRAM streaming bandwidth (~50 GB/s)—eliminating recursive destructor thrashing, stack overflows, and reference counting. |
| **`M4`** | **Effect-Driven Columnar Copy-on-Write (`[Snapshot]`)** | Leveraging `DIR`'s exact `(ReadMask, WriteMask)` and page-isolated columns, transactional rollbacks and concurrent immutable snapshots share 100% of read-only column pointers verbatim and CoW/shadow-page **exclusively** columns in `WriteMask`. |
| **`M5`** | **Contiguous `SliceBuilder<R>` & `ChunkRange<R>`** | Eliminates intrusive linked-list columns (`NextStmt`/`NextArg`) and manual `u32.MaxValue` null sentinels by backing variable-length children with cache-line-aligned (64-byte) chunked column slabs or region-local contiguous staging builders. |
| **`M6`** | **Temporal-Phase Memory Algebra (`in Phase.X`)** | Promotes coarse program phases (`Parse -> Resolve -> Emit`) to compile-time types on `region`s. `AdvancePhase(r)` transitions a region from `Active` to `Frozen` (issuing `mprotect(PROT_READ)` hardware write-protection + 0-cycle `ProvenId` reads across threads) and `Reclaimed` ($O(1)$ slab drop). Cross-phase references verify via a single phase-order inequality—zero lifetime sigils for arbitrary cyclic graphs. |

### Group 2 — Silicon-Fused, Physical-Page & Bounded-Memory Architecture (`M7`–`M12`)
| ID | Mechanism | Core Theory & Hardware Realization |
| :--- | :--- | :--- |
| **`M7`** | **Hardware-Fused Capability Memory (Intel MPK/PKU & ARM MTE)** | Maps page-isolated SoA columns directly onto silicon protection hardware: assigns protection keys (`WRPKRU`, ~1 cycle) to `[Secret]` and non-writable columns so functions outside `WriteMask` physically fault on illegal writes; lowers `Id<R>` epoch tags onto ARM MTE hardware pointer tags for zero-ALU-instruction UAF detection. |
| **`M8`** | **SMT-Synthesized Whole-Pipeline Physical Page Overlay** | Combines `DIR` column dead-after-read analysis across Kahn `pipeline` waves with SMT size/non-aliasing proofs to physically alias backing pages of dead scratch columns into newly born downstream scratch columns—eliminating intermediate DRAM footprint and maximizing L1/L2 residency. |
| **`M9`** | **Demand-Driven Layout Polymorphism (AoSoA-16 & Bit-Packing)** | Decouples logical `region` schemas from physical tiling: clusters co-accessed random-lookup columns into cache-line-aligned AoSoA-16 SIMD tiles (1 cache miss per entity + full AVX-512/NEON sweeps), auto-packs `bool` columns into 1-bit bitsets (8x density), and supports SMT-bounded `[PackedBits]` integer widths. |
| **`M10`** | **Zero-Copy `[Persistent]` / `[SharedMem]` `mmap`-Native Regions** | Because Dekker regions contain zero raw virtual addresses (only `Id<R>`, `TextId`, `SliceRange<R>`), `[Persistent]` and `[SharedMem]` map SoA regions directly onto NVMe/`mmap`/PMEM with schema+epoch headers and `M4` shadow-page atomic root commits—opening gigabyte datasets in $O(1)$ microseconds with zero deserialization. |
| **`M11`** | **Sub-Graph "Island" Ownership (`OwnedRegion<Schema, Cap>`)** | First-class affine micro-regions supporting arbitrary internal cyclic graphs via compact 16/32-bit `Id<Self>` handles while transferring the entire island across threads/channels as a single move-only token (`move island`) with $O(1)$ bulk teardown. |
| **`M12`** | **SMT Worst-Case Memory Consumption (`MaxMemoryBytes` / WCMC)** | Complements `MaxStackBytes` with a static, SMT-verified whole-program peak memory proof summing stack frames, region reservations, and nested `Arena.Scratch` watermarks—eliminating production OOM crashes mathematically. |

### Group 3 — Next-Generation Compression, Virtualization, Escaping & Hardware-Aware Memory (`M13`–`M24`)
| ID | Mechanism | Core Theory & Hardware Realization |
| :--- | :--- | :--- |
| **`M13`** | **Static Escape-to-Stack & Register-Promoted Micro-Regions** | When `DIR` proves a `region` or `Arena` does not escape its declaring function and has a small SMT-bounded peak slot count (e.g., $\le 64$ elements), the compiler **eliminates OS virtual-memory reservation (`mmap`/`VirtualAlloc`) entirely** and promotes the columns directly onto the CPU stack frame or straight into SIMD vector registers (`ymm`/`zmm`/`v` regs)—turning region operations into 0-allocation pure register math. |
| **`M14`** | **Content-Addressed Deduplicated Regions (`[Interned]` / Hash-Consed SoA)** | Extends `Text` interning to **any** immutable or monotonic `region` (`[Interned] region Types[N]`). Identical rows automatically collapse to a single canonical `Id<R>` via vectorized columnar hashing, turning deep structural equality (`a == b`) into a **single 1-cycle 32-bit integer compare** and cutting AST/IR/graph memory footprint 3x–10x. |
| **`M15`** | **Zero-Storage Algebraic Virtual Columns (`derived` Columns)** | Columns mathematically derivable from other columns (e.g., `derived f32 Speed = Sqrt(VelX * VelX + VelY * VelY);` or `derived bool IsOverdrawn = Balance < 0;`) occupy **zero bytes in RAM** while participating seamlessly in `query |>`, `foreach`, and `where P : has Schema`; the optimizer automatically decides via cost model whether to recompute in registers (saving DRAM bandwidth) or materialize in an `M8` scratch overlay. |
| **`M16`** | **In-RAM Columnar Bit-Plane & Delta Compression (`[Compressed]`)** | Exploits homogeneous SoA columns (timestamps, sorted IDs, slowly varying sensor readings, sparse enums) by storing cold or massive columns in SIMD-decodable 64-element delta/frame-of-reference/dictionary blocks right in RAM—fitting **4x–16x more data inside L2/L3 cache and DRAM** and decoding on the fly in vector registers faster than uncompacted DRAM fetches. |
| **`M17`** | **Zero-Copy Page-Flipping DMA & Ring Ownership (`[PageFlip]`)** | Transfers multi-megabyte network buffers, NVMe blocks, or IPC payloads between threads, processes, or DMA devices by **atomically swapping virtual-memory page-table mappings** (`mremap` / ring-buffer descriptor handoff) under `OwnedRegion` / `OwnedId` affine ownership—moving gigabytes at $O(1)$ CPU cost with zero `memcpy` and zero alias races. |
| **`M18`** | **Asymmetric Write-Delta / Immutable-Base Slabs (`[AppendDelta]`)** | For read-heavy datasets with occasional concurrent updates (databases, ECS worlds, routing tables), splits a region into a densely packed, hardware-`PROT_READ` immutable base slab plus a tiny cache-hot write-delta overlay column—giving lock-free readers zero-contention linear scans and merging deltas deterministically at quiescence (`M2`). |
| **`M19`** | **Frame-Scoped Epoch-Free Transient Slabs (`[Frame]` / Double-Buffered Flip)** | For real-time ticks, HTTP request pools, and render frames, binds a region's lifetime to an explicit cyclic frame barrier (`FlipFrame()`). All handles carry a compile-time `FrameId` token; advancing the frame resets the entire region in **1 instruction (`cursor = 0`)** while statically banning cross-frame handle leaks—zero `Destroy`, zero epochs, zero fragmentation. |
| **`M20`** | **Cache-Set Coloring & Hardware Scratchpad Pinning (`[CacheColor]`, `[PinL2]` / `[Tcm]`)** | Eliminates catastrophic L1/L2 cache-set thrashing (when 8 SoA columns all align to 64 KiB multiples and map to the exact same cache set!) by automatically staggering column base offsets by prime cache-line multiples (`+ 64 * col_idx` inside the guard-paged window) and supporting explicit Tightly-Coupled Memory (`[Tcm]` / SRAM) / Intel CAT cache-way pinning for hard real-time hot columns. |
| **`M21`** | **Cold-Column Lazy Demand Residency & ZRAM-Style In-Memory Tiering (`[Cold]`)** | Separates rarely read metadata columns (debug names, audit logs, error strings) into `[Cold]` virtual ranges with automatic `MADV_COLD`/`MADV_PAGEOUT` hints or compressed in-RAM backing pages so hot inner-loop TLB entries and physical RAM pages are never polluted by cold diagnostic fields. |
| **`M22`** | **Cross-Process Capability-Delegated Shared Memory (`[SharedCap]`)** | Pairs `[SharedMem]` (`M10`) with OS file-descriptor / sealed-memfd capability passing and `DIR` read/write masks: Process A can grant Process B **hardware-enforced read-only access to Columns 0–2 and write access exclusively to Column 3** of a live region without serialization, kernel-copy IPC, or trusting Process B with the rest of Process A's memory. |
| **`M23`** | **Hardware-Verified Entropy-Free Spatial Isolation & Guard-Page Randomization** | Combines Dekker's mandatory $\ge 64\text{ KiB}$ `PROT_NONE` column guard gaps with optional `[HardenedGuard]` randomized inter-column VA offsets (breaking deterministic heap-feng-shui exploits even across FFI boundaries) alongside `[DeterministicAddr]` fixed-offset mode for bit-exact reproducible debugging and `dekker sim`. |
| **`M24`** | **Static Sub-Word & Bitfield Column Fusion (Hardware PEXT/PDEP Packing)** | When an entity has multiple small enums, flags, or SMT-bounded integer columns (`u3`, `u5`, `bool`, 4-state `Tag`), the compiler can transparently pack co-accessed sub-byte columns into a **single 64-bit word per 1–8 entities** using 1-cycle `BEXTR`/`PEXT`/`PDEP` instructions—cutting memory bandwidth up to 8x while presenting clean, independent typed fields in source code. |

---

## 3. Twenty-Five Frontier Compiler & Language Capabilities (`F1`–`F25`)

High-ambition capabilities that historically caused developer burnout in traditional compiler projects, engineered cleanly atop Dekker's unified IR, effect lattice, and SMT engine:

### Group 1 — Verification, Optimization & Effect Foundations (`F1`–`F10`)
| ID | Capability | Architectural Integration |
| :--- | :--- | :--- |
| **`F1`** | **SMT Superoptimization & Equivalence Proofs** | `verify equivalence(RefKernel, SimdKernel)` and SMT-verified peephole/branchless/vectorization rewrites inside the optimizer. |
| **`F2`** | **Polyhedral Cross-Function Pipeline Fusion** | Fuses adjacent `noalias` column stages across a `pipeline` into a single L1-cache-resident tiled pass, cutting DRAM traffic 3x–5x. |
| **`F3`** | **Zero-Cost Monomorphized Algebraic Effect Handlers** | Unifies `[Capability(...)]` with statically resolved effect handlers (`Clock`, `Fs`, `Net`, `Rand`, `Log`)—zero runtime overhead in release, 100% deterministic virtualized simulation in tests. |
| **`F4`** | **Built-In Deterministic Simulation Testing (`dekker sim`)** | Seed-reproducible discrete-event simulator exploring thread schedules, network partitions, disk corruption, clock skew, and `[Tmr]` bit-flip faults bit-for-bit deterministically. |
| **`F5`** | **Affine Typestate Protocol Verification (`protocol`)** | Zero-runtime-cost session/typestate machines over `OwnedId<R>` enforcing legal state transitions (sockets, DMA descriptors, crypto nonces) statically at compile time. |
| **`F6`** | **Dependent Refinement Types & Liquid-Type Inference** | Lightweight SMT-predicated types (`u32 where self < cap`, `NonZeroU64`, `Index<R>`) with automatic inference flowing constraints across signatures without manual boilerplate. |
| **`F7`** | **Compile-Time Multi-Region Relational Query Planner** | Extends `query \|>` to multi-region `join`, `semi_join`, and `group_by` lowered to zero-allocation, SIMD-vectorized hash/merge/bitset plans with static effect inference. |
| **`F8`** | **CEGIS Proof-Guided Synthesis (`dekker synth`)** | Feeds SMT falsifying counterexamples back to local synthesizers or AI agents (`dekker packet` / `dekker mcp`) to fill `todo;` holes until mathematically `PROVEN`. |
| **`F9`** | **Static WCET & Cache-Bound Verification (`[MaxCycles(N)]`)** | Microarchitectural cycle/cache-miss upper-bound verification on Tier-1 LIR paired with loop `decreases`/bound proofs for hard real-time, DSP, HFT, and aerospace code. |
| **`F10`** | **Self-Verifying Translation Validation (`--verify-codegen`)** | Optional SMT semantic-equivalence certification across `DIR → LIR → x64/ARM64` for safety-critical functions (CompCert-class assurance without writing the compiler in Coq). |

### Group 2 — Live Systems, Scientific Accuracy, Distribution & Self-Optimizing Tooling (`F11`–`F25`)
| ID | Capability | Architectural Integration |
| :--- | :--- | :--- |
| **`F11`** | **Function- & Effect-Granular Query Incremental Compiler** | Red-green content-addressed dependency graph keyed by `(fn_ast_hash, inferred_effect_sig, contract_hash)`: editing a function body only recompiles and re-proves that single function unless its inferred `(R, W, S+, S-)` effects or contracts actually change—enabling **<50ms** rebuilds on million-line codebases. |
| **`F12`** | **Zero-Loss Live Hot Code Reloading (`dekker watch --hot`)** | Because persistent state lives exclusively in schema-versioned SoA `region`s (`M10`) and logic lives in stateless functions, `dekker watch --hot` swaps newly compiled Tier-1 machine code in **<20ms** while preserving gigabytes of live region state and automatically migrating added/removed columns in place. |
| **`F13`** | **Deterministic Time-Travel & Reverse Debugging (`dekker replay`)** | Because all side effects enter through explicit `[Capability]` boundaries (`F3`) and all memory mutations occur on `WriteMask` columns (`M4`), recording only capability inputs + periodic column write-deltas lets developers **step backwards through crashes, logic bugs, and parallel runs bit-for-bit deterministically**. |
| **`F14`** | **Compile-Time Automatic Differentiation (`[Diff]`) over SoA Columns** | First-class forward- and reverse-mode AutoDiff operating directly on `region` float columns with statically sized adjoint columns (zero dynamic tape heap allocations), enabling physics simulation, robotics control, and ML training at bare-metal speed. |
| **`F15`** | **SMT-Guided Concolic & Contract-Driven Fuzzing (`dekker fuzz --guided`)** | Automatically generates coverage-guided + SMT-guided fuzz harnesses from `requires`/`ensures` contracts, `wire struct` decoders, and `untrusted<T>` entrypoints—using the solver to punch straight past checksums and magic headers that stall naive fuzzers. |
| **`F16`** | **Compile-Time Energy & Thermal Envelope Optimization (`[LowPower]`)** | Cost-model mode for edge, mobile, drone, and satellite targets that minimizes DRAM activations, batches burst SIMD work to maximize CPU deep-sleep residency, and avoids power-hungry AVX-512 frequency downclocking traps when AVX2 delivers better perf-per-watt. |
| **`F17`** | **Verifiable Live Schema Evolution (`migrate region`)** | Declarative, SMT-verified columnar schema migration blocks for `[Persistent]` (`M10`) regions and `wire struct` protocols—proving data conservation and backward/forward compatibility across application versions at compile time. |
| **`F18`** | **Bi-Directional Partial Evaluation & Multi-Stage `comptime` Specialization** | Guaranteed-terminating `comptime` specialization that compiles runtime-like grammars, regexes, HTTP routers, SQL/query plans, and state tables straight into zero-branch flat native machine code. |
| **`F19`** | **Compile-Time Tensor & Linear Algebra `einsum` Lowering** | Native dimensional-unit-checked Einstein summation (`einsum`) over SoA/tiled regions lowered to cache-blocked AVX-512/AMX/NEON/SME microkernels with zero external BLAS runtime bloat. |
| **`F20`** | **Bounded-Error Floating-Point Verification (`[MaxUlp]` / Auto-Dekker Precision)** | Direct tribute to **Theodorus Dekker**: static affine/interval rounding-error analysis certifying maximum floating-point drift (`[MaxUlp(2)]`), and optionally **auto-promoting only the exact ill-conditioned operations to `f64x2` double-double arithmetic** to hit accuracy targets at minimal cycle cost. |
| **`F21`** | **Proof-Carrying Legacy Binary Lifting & Migration (`dekker lift` / `dekker refine`)** | Lifts legacy C/x86/ARM binaries into quarantined `[Legacy, GuardPaged]` Dekker regions and guides incremental refactoring into safe SoA Dekker with SMT bit-exact equivalence certificates. |
| **`F22`** | **Distributed Conflict-Free Regions (`[Replicated]` / `lattice` Columns)** | Realizes Dekker's `lattice` columns as first-class CRDT join-semilattices (`Max`, `GCounter`, `ORSet`, `LWW`) over SoA regions—giving lock-free, mathematically convergent multi-node state replication with static convergence proofs. |
| **`F23`** | **Quantitative Information Flow & Privacy Budgets (`[PrivacyBudget]`)** | Extends `secret<T>` / `untrusted<T>` with static information-flow channel bounds and compile-time redaction/differential-privacy verification for regulated fintech, healthcare, and security workloads. |
| **`F24`** | **Structural Polymorphism & Identical-Code Folding (`--opt=size`)** | Eliminates C++/Rust generic monomorphization bloat: generic functions parameterized over distinct handle types (`Id<A>` vs `Id<B>`) or isomorphic schemas share **one single physical machine-code body** when layouts/offsets match, slashing binary size and I-cache pressure with zero vtables. |
| **`F25`** | **Zero-Overhead Static Telemetry Probes (`[Trace]` / USDT / eBPF / ETW)** | Compiles `[Trace]` annotations into 5-byte `NOP` sleds costing **0 cycles when disabled** and live-patching into high-resolution latency histograms, flamegraphs, and column-throughput counters when attached in production. |

---

## 4. Ultra-Fast Compilation (`C1`–`C8`) & Zero-Bloat Binary Architecture (`B1`–`B8`)

### Fast-Compilation Architecture (`C1`–`C8`) — Target: `500k–1M+ LOC/sec` Clean, `<50ms` Incremental
No one likes waiting on C++/Rust compile times. Dekker is engineered from commit one to compile at Go/Zig-exceeding speeds even with formal verification:

| ID | Mechanism | How It Eliminates Compile Latency |
| :--- | :--- | :--- |
| **`C1`** | **SIMD-Accelerated Lexing & SoA Compiler Internals** | Lexer uses 32/64-byte SIMD chunk scanning (`AVX2`/`NEON`) for whitespace, comments, identifiers, and strings. Tokens, AST, DIR, and LIR live in flat SoA `region`s (`dekker1` already dogfoods this!)—zero pointer chasing, zero per-node `malloc`, peak L1 cache hit rate inside the compiler itself. |
| **`C2`** | **Embarrassingly Parallel Compiler Pipeline** | Because Dekker bans text preprocessors (`#include`/`#define`) and global implicit macros, every `.dk` file lexes, parses, typechecks, lowers to LIR, and emits machine code **in parallel across all CPU cores** using Dekker's own `parallel` worker pool. |
| **`C3`** | **Zero-Linker Direct In-Memory Binary Emission (Tier 1)** | Bypassing external C compilers, textual `.s` assemblers, and slow system linkers (`ld`/`link.exe`) cuts 60–80% of build wall-time: `dekker dev` writes directly to an in-memory PE32+/ELF64/Mach-O buffer in milliseconds. |
| **`C4`** | **Two-Speed Verification (`--mode=dev` vs `--mode=release`)** | Everyday `dekker dev` / `dekker run` skips heavy `QF_BV`/`QF_LIA` solver queries (relying on instant local checks + 1-cycle runtime traps) so iteration stays sub-second; deep SMT certification runs asynchronously in LSP/CI or on `--release`. |
| **`C5`** | **Function-Granular Incremental Compilation & Proof Cache (`F11`)** | Content-addressed cache keyed by `(fn_ast_sha256, inferred_effects, callee_contracts)` skips re-checking, re-proving, and re-emitting unchanged functions across edits. |
| **`C6`** | **Binary Precompiled `.dmeta` Module Interfaces** | Dependencies export compact binary `.dmeta` tables (types, inferred column effects, contracts, proof roots)—never re-parsing transitive dependency source files or C-style header trees. |
| **`C7`** | **Lazy On-Demand Reachability Lowering** | Only functions, generic instantiations, and `Std` items reachable from `Main()` / exported `c-lib` symbols are lowered to LIR/machine code—importing `Std.Math` adds **0 ms** for unused functions. |
| **`C8`** | **Structural Code Sharing (`F24`)** | Sharing monomorphized bodies across isomorphic handles (`Id<A>`/`Id<B>`) avoids generating and optimizing 50 identical copies of `List.Push` or `Sort`—slashing both compile time and I-cache footprint simultaneously. |

### Zero-Bloat Binary Architecture (`B1`–`B8`) — Hard Size Budgets Enforced in CI
| ID | Mechanism | Binary-Size Outcome |
| :--- | :--- | :--- |
| **`B1`** | **Zero Hidden Runtime by Default** | No garbage collector, no stack unwinder, no RTTI, no locale tables, no `stdio`/`printf` bloat unless explicitly called. |
| **`B2`** | **Table-Free Register Error Handling (`T ! E`)** | Eliminating stack-unwinding exceptions removes entire `.eh_frame` / `.gcc_except_table` / `.pdata` unwinding sections (often 15–30% of C++/Rust binaries). |
| **`B3`** | **Whole-Program Dead-Function, Dead-Column & Dead-Data Stripping** | `DIR` tracks exact column and function reachability across the closed call graph; unreferenced functions, unused region columns, and unreachable error enum strings are stripped *before* codegen. |
| **`B4`** | **Structural Polymorphism & Identical Code Folding (`F24`)** | Eliminates generic template/monomorphization explosion by unifying identical machine-code bodies across distinct `Id<R>` and same-width scalar types. |
| **`B5`** | **Direct Syscall / Minimal IAT Entrypoints** | Tier-1 executables invoke minimal Linux syscalls (`write`/`mmap`/`exit`) or exact Win32 `KERNEL32.dll` IAT entries with zero static `crt0`/`libc` baggage. |
| **`B6`** | **Deduplicated Compact `.rdata` & Suffix-Merged String Pools** | Identical string literals, format fragments, and constant tables merge with tail-suffix sharing (`"err"` shares tail of `"tx_err"`). |
| **`B7`** | **Compact Cold-Path Trap Stubs & Symbol Tables** | Overflow/bounds traps jump to tiny shared 2-byte/5-byte cold trap stubs rather than inlining panic formatting strings and source paths at every arithmetic site (debug locations live in optional DWARF/PDB or compressed trap tables). |
| **`B8`** | **Automated CI Binary-Size Budgets** | Hard CI regression gates on every PR: **Hello World $\le 8\text{ KiB}$** (Linux ELF64) / **$\le 12\text{ KiB}$** (Windows PE32+), **full CLI tools $\le 128\text{ KiB}$**, and **self-hosted `dekker1` compiler $\le 1.5\text{ MiB}$** (including lexer, parser, DIR, SMT solver, fmt, doc, C23, and Tier-1 x64/ARM64 backends!). |

---

## 5. Exceeds-Assembly Ultra-Performance (`U1`–`U8`), General-Purpose (`G1`–`G6`), UX (`E1`–`E8`) & Strategic Jewels (`S1`–`S6`)

### Exceeds-Assembly Ultra-Performance Engine (`U1`–`U8`)
| ID | Mechanism | Minimum-Instruction Plumbing Realization |
| :--- | :--- | :--- |
| **`U1`** | **Write-Only Non-Temporal Streaming Stores (`MOVNT`/`STNP`)** | `DIR` identifies `WriteMask \ ReadMask`; large sweeps bypass Read-For-Ownership (RFO) cache fills, cutting DRAM bandwidth in half. |
| **`U2`** | **Whole-Program Bespoke Calling Conventions (`[RegCall]`)** | Synthesizes custom zero-spill register ABIs across internal call graphs instead of paying SysV/Win64 callee-save overhead. |
| **`U3`** | **Cross-Function Pipeline Fusion (`F2`)** | Collapses modular multi-pass `pipeline` functions into a single L1/register-resident tiled loop (3x–5x DRAM traffic reduction). |
| **`U4`** | **SMT-Verified Bit-Level Superoptimization (`F1`)** | Discovers and proves bit-exact optimal instruction sequences (`VPTERNLOGD`, `PEXT`/`PDEP`, `BEXTR`, carry-flag idioms) replacing branches with 2–3 cycle branchless code. |
| **`U5`** | **Proof-Unlocked Codegen** | Feeds SMT facts (`0 <= i < cap`, `divisor != 0`, `S- == 0` `ProvenId`) directly into LIR to elide checks, turn division into multiply-shift, and emit unmasked 64-element SIMD blocks. |
| **`U6`** | **Multi-Microarchitecture Dispatch & Port Scheduling** | Compiles one source into CPUID-dispatched, port-scheduled kernels (AVX-512, AVX2+FMA, NEON, SVE2/SME) with loop-latency-derived prefetching and 32-byte uop-cache alignment. |
| **`U7`** | **Hardware Memory Subsystem Defaults & Layout Morphing** | Automatic 64-byte alignment, automatic 2 MiB transparent huge pages (`MADV_HUGEPAGE`/`MEM_LARGE_PAGES`), NUMA first-touch commitment, plus `M8`/`M9`/`M20` cache-set coloring. |
| **`U8`** | **Branchless If-Conversion & PGO-Guided Specialization** | Auto-if-converts predictable-cost branches into masked SIMD (`VBLENDVPS`/`CMOV`), guided by static cost models and `dekker build --pgo`; exposed via `dekker inspect perf` roofline estimates and `dekker check --perf`. |

### General-Purpose Stratification (`G1`–`G6`) & Effortless Minimum-Step UX (`E1`–`E8`)
- **`G1` Progressive Stratification:** Zero-ceremony `Std.Env.App` default for everyday scripts/apps; full `[ModulePolicy]` + SMT release proofs for safety-critical systems—one language, zero dialect splits.
- **`G2` Everyday Collections Sugar:** `List<T>`, `Map<K, V>`, `Set<T>`, `StringBuf` backed invisibly by regions/arenas.
- **`G3` Zero-Heap Structured `async`/`await`:** Stackless state machines in `Tasks<N>` SoA regions over `io_uring`/IOCP/`kqueue`.
- **`G4` App Batteries & Interpolation:** Zero-allocation `$"User {id}: {bal}"`, `Std.Net` (TCP/UDP/HTTP/TLS), `Std.Json`, `Std.Toml`, `Std.Cli`.
- **`G5` Full Generics & Non-Escaping Closures:** Monomorphized/structurally-shared `struct Pair<T, U>`, `region Ring<T, const N>`, and zero-heap lambdas.
- **`G6` Instant Onboarding:** `dekker new --template=cli|lib|server|engine|embedded` with single-binary zero-config install.
- **`E1`–`E8` Minimum-Step Joy:** 3-line `void Main()` (`E1`), invisible memory management (`E2`), 1-instruction `r[id].Col` on `ProvenId<R>` + `r.Get(id)?.Col ?? fallback` (`E3`), polymorphic `Print(x)` & dot-pipes (`E4`), bi-directional `var` inference (`E5`), one-step `dekker fix --apply` (`E6`), progressive-disclosure plain-English diagnostics + `--explain` (`E7`), and CI **minimum-instruction building-block audits** (`E8`).

### Strategic Ecosystem Jewels (`S1`–`S6`)
| ID | Jewel | Strategic Value |
| :--- | :--- | :--- |
| **`S1`** | **Instant In-Memory JIT REPL (`dekker repl`)** | Powered by Tier-1 in-memory machine code emission: evaluate expressions, inspect SoA regions, and test SMT proofs interactively in **<5ms** per prompt—giving Python/Julia-grade interactivity in a bare-metal language. |
| **`S2`** | **Zero-SDK Hermetic Cross-Compilation (`--target=...`)** | Compile from any host to `linux-x64`, `win-x64`, `linux-arm64`, `macos-arm64`, or `wasm32` in one flag with **zero external SDKs, C compilers, or linkers**—a massive adoption wedge. |
| **`S3`** | **Capability-Verified Package Registry (`dekker pkg`)** | Every published package automatically displays its compiler-verified capability set, `.dmeta` proof status, binary-size footprint, and zero-build-script guarantee. |
| **`S4`** | **Byte-Exact Hermetic Reproducible Builds** | Deterministic symbol/section ordering, normalized source paths, zero timestamps—compiling on Linux, Windows, or macOS produces the exact same SHA-256 binary for the same target. |
| **`S5`** | **Zero-Bloat Structured Crash Breadcrumbs** | When a runtime trap fires in production, emits a compact, zero-allocation diagnostic record (trap code, PC offset, source line ID, region slot/cap) using `<1 KiB` of code instead of a 2 MiB stack unwinder. |
| **`S6`** | **Hardware-Counter Integrated Profiler (`dekker profile`)** | Built-in `perf_event_open` / ETW / Apple PMU integration mapping L1/L2/L3 cache misses, branch mispredictions, and IPC directly back to Dekker `region` columns and `pipeline` waves. |

---

## 6. Execution Dependency Graph

```text
Phase 0 (Repo Hygiene, Git Compatibility, Conformance Oracle, CI Matrix, E8 Instruction & B8 Size Budgets)
   │
   ▼
Phase 1 (Core Types, G4/G5 Generics+Closures+Interpolation, E1–E5 Ergonomics, F5/F6/F18 Foundations in dekker0)
   │
   ├──► Phase 2 (24 First-Principles Memory Inventions M1–M24, U1/U3/U7, F2/F7/F14/F17/F19/F22 & Static Pool)
   │
   └──► Phase 3 (SSA WP VCGen, Real CDCL(T) Solver, U4/U5, M12, F1/F6/F15/F20 Proofs & Trap Elision)
           │
           ▼
        Phase 4 (Stage 1 `dekker1` Full Core Parity, C1/C2/C5–C8 Fast Compile, B1–B7 Zero Bloat & Self-Verification)
           │
           ▼
        Phase 5 (Tier 1 SSA LIR, RegAlloc, U2/U6/U8, C3, B8, S2/S4/S5, x64/ARM64/WASM, F9/F10/F12/F16/F24 → v1.0.0)
           │
           ├──► Phase 6 (Zero-Trust Security, M7/M22/M23, F3 Effects, F4 `dekker sim`, F13 Replay, F23 & OS Sandboxing)
           ├──► Phase 7 (G1–G4/G6 App Stdlib, `Std.Math.Dekker` `f64x2`, C/Rust/C# FFI Wedge, F21 Lift & `dekker bench`/`profile` S6)
           └──► Phase 8 (LSP, MCP, S1 JIT REPL, S3 Verified Registry, E6/E7 UX, F8 `dekker synth`, F25 Probes, Showcase & RFCs)
```

---

## 7. Phased Implementation Plan

### Phase 0: Repository Hygiene, Conformance Oracle & CI Budgets
**Goal:** Establish a single source of truth, cross-platform sanitizer CI, fuzzing, a differential conformance oracle, and Day-1 instruction-count (`E8`) + binary-size (`B8`) + compile-speed (`C1`–`C8`) regression gates.

- [x] **P0.1 (`R059`) — Eliminate duplicate nested trees:** Remove stale `compiler/compiler/`, `compiler/dekker1/`, and `compiler/poc/` directories; verify relative path lookups in `compiler/crates/dekker-cli/src/main.rs` and `.github/workflows/ci.yml`.
- [x] **P0.2 (`R099`) — Resolve Git SHA-256 ecosystem compatibility:** Migrated `SamKeightley/dekker` to standard Git SHA-1 with a clean layered foundation history (archiving the pre-standards SHA-256 history privately in `SamKeightley/dekker-archive-sha256`; see `docs/decisions/0001-sha1-history-rebuild-and-interlinked-baseline.md`).
- [ ] **P0.3 (`R065`, `P01`) — Differential conformance suite (`tests/conformance/`, `scripts/conformance`):** Build a declarative runner executing positive, compile-fail (asserting exact `DK-E*` codes), prove-pass, prove-fail, and run-output tests across `dekker0`, `dekker1` (C23), and `dekker1` (Tier-1 native).
- [ ] **P0.4 (`R098`, `R068`, `E8`, `B8`) — Cross-platform, sanitizer, instruction-budget & binary-size CI matrix:** Expand `.github/workflows/ci.yml` to Linux (x86-64 + ARM64), Windows (Clang + MSVC), and macOS (ARM64) with ASan/UBSan/TSan, 3-stage `dekker2.c == dekker3.c` fixpoint gating, `LOC/sec` compile-speed tracking, `E8` assembly instruction-count tests, and `B8` binary-size budget tracking.
- [ ] **P0.5 (`R066`) — Fuzzing harnesses (`compiler/fuzz/`):** Add `cargo-fuzz` targets for lexer, parser, `fmt` idempotency (`fmt(fmt(s)) == fmt(s)`), and `check` crash/termination freedom.
- [ ] **P0.6 (`R083`) — Auto-generated `AGENTS.dekker.md` CI gate:** Add `dekker0 spec --agent --write` generating `AGENTS.dekker.md` from live grammar/diagnostic tables; fail CI on drift or $> 2{,}500$ tokens.

**Exit Gate:** Clean single-tree repo, green Linux/Windows/macOS sanitizer CI, baseline conformance + instruction/size budget suite passing, and 100% synced `AGENTS.dekker.md`.

---

### Phase 1: Core Type System, Minimum-Step Ergonomics (`E1`–`E5`, `G4`–`G5`) & Spec Closure (`dekker0`)
**Goal:** Close every open Core item in `docs/dekker-v0.1-spec.md` Appendix D and make Dekker genuinely effortless and joyful to write on Day 1.

- [ ] **P1.1 (`R013`, `P08`) — Strict integer width & signedness checking:** Remove `(Ty::Int { .. }, Ty::Int { .. }) => true` in `compiler/crates/dekker-dir/src/check.rs`; enforce exact width and signedness matching with range-checked context-polymorphic integer literals; update all examples and `dekker1`.
- [ ] **P1.2 (`R014`) — Explicit conversions:** Implement `.ClampTo<T>()`, `.TryTo<T>()`, and `.ProvenTo<T>()` across lexer/parser, `check.rs`, `dekker-c23`, and `dekker-smt`.
- [ ] **P1.3 (`R015`, `R016`, `F18`) — Character literals, `const` & Multi-Stage `comptime` Specialization:** Add byte/char literals (`'a'`, `'\n'`, `'\\'`), typed `const` declarations, and deterministic, pure, step-bounded `comptime` partial evaluation (`F18`).
- [x] **P1.4 (`R017`, `R019`, `R020`, `R021`, `R024`, `E1`, `E4`, `E5`) — Zero-Ceremony Minimum-Step Ergonomics:**
  - `E1`: Zero-boilerplate script/app entry (`void Main()` + optional `namespace` in `Std.Env.App`).
  - `E4`: Unified compile-time-dispatched `Print(...)` replacing `PrintStr`/`PrintU64`/`PrintI64`/`PrintF32`.
  - `E5`: Bi-directional `var` type inference (including `none`, `ok`, `err`, struct literals, lambdas).
  - Range-for (`for (var i in 0..count)`), struct default/shorthand init (`{ X = 1, .. }`, `SpawnDefault()`), `switch` expressions with `T?`/`T ! E` pattern arms, `defer { ... }`, and `Arena.Mark()` / `Arena.Restore(mark)`.
- [x] **P1.5 (`G4`, `G5`) — Full Generics, `const` Generics, Non-Escaping Closures & `$"..."` Interpolation:** Support `struct Pair<T, U>`, `region Ring<T, const N>`, inline/arena-scoped closures (zero hidden heap captures), and compile-time-checked `$"User {id}: {bal}"` interpolation lowering directly to zero-allocation `Arena` writes.
- [x] **P1.6 (`R018`, `R022`, `R023`) — Units, Module Visibility & `wire struct`:** Verify dimensional `unit` exponent algebra (`DK-E312`); enforce `pub` vs module-private visibility + qualified `Mod.Fn` resolution; emit full `wire struct` `[Endian]`/`[Packed]` `TryDecode` & `Encode`.
- [x] **P1.7 (`F5`, `F6`) — Typestate `protocol` & Refinement Type Foundations:** Specify and parse `type Alias = T where <pred>;` refinement types and affine `protocol` state-transition machines over `OwnedId<R>` (`DK-E317`).

**Exit Gate:** All Core language items in Spec Sections 2–4 & Appendix D plus `E1`/`E4`/`E5`/`G4`/`G5`/`F5`/`F6` compile cleanly in `dekker0` with green conformance tests.

---

### Phase 2: All 24 First-Principles Memory Inventions (`M1`–`M24`), Relational Fusion (`F2`, `F7`, `F14`, `F17`, `F19`, `F22`) & Static Parallel Runtime
**Goal:** Implement Dekker's full next-generation memory architecture invisibly beneath clean ergonomic building blocks and replace per-wave OS thread creation with a zero-`malloc` work-stealing pool.

- [x] **P2.1 (`R001`, `M1`, `E2`, `E3`) — `S+`/`S-` Split, `ProvenId<R>` & 1-Instruction `r[id].Col` Access:** Refine DIR access lattice to $\emptyset \sqsubset R \sqsubset W \sqsubset S^+ \sqsubset S^-$. Auto-upgrade validated handles in `S-`-free scopes to `ProvenId<R>` enabling direct `r[id].Col` syntax lowering to a single 0-cycle unchecked load, plus `r.Get(id)?.Col ?? fallback` and `with (var e = r.Get(id)) { ... }`.
- [x] **P2.2 (`R002`, `R011`, `M1`, `M13`, `M19`, `E2`, `P03`) — Automatic `[Monotonic]`, Stack/Register Region Promotion (`M13`), `[Frame]` Transient Slabs (`M19`) & `[Resizable]`:** Auto-infer `[Monotonic]` on `Destroy`-free regions; promote non-escaping small regions to stack/SIMD registers (`M13`); add 1-instruction-reset `[Frame]` slabs (`M19`); enable VA-bounded `[Resizable]` growth by default in `Std.Env.App`.
- [x] **P2.3 (`R004`, `R005`, `P02`, `P03`) — `TrySpawn() -> Id<R>?` & 10-Bit Epoch Policy:** Add fallible `TrySpawn()` alongside trapping `Spawn()`; enforce `[StrictEpoch]` slot retirement at epoch 1023 until quiescent compaction resets epochs.
- [x] **P2.4 (`R003`, `M2`, `P02`) — Relational Quiescent Compaction (`Compact`):** Add compiler quiescence check (no live `Id<R>` on stack) + SIMD-friendly `dk_region_compact` and foreign-key column remap sweep resetting epochs to `1` and restoring 100% dense blocks.
- [x] **P2.5 (`R006`, `R008`, `M11`, `M17`) — Affine `OwnedId<R>`, `Span<T>` Non-Escape, `OwnedRegion` Islands (`M11`) & Page-Flip DMA (`M17`):** Implement `OwnedId<R>` move/release checking (`DK-E315`/`DK-E316`), lexical scope-depth `Span<T>`/`ReadOnlySpan<T>` (Law 4), affine `OwnedRegion<Schema, Cap>` cyclic islands, and $O(1)$ zero-copy page-flip ownership transfers (`M17`).
- [x] **P2.6 (`R007`, `R009`, `R010`, `R012`, `M3`–`M5`, `M14`, `M15`, `M18`, `P06`, `P09`) — Relational Memory Primitives:** Reject aliasing mutable region arguments (`DK-E502`); implement `[CascadeFrom(Parent)]` (`M3`), `[Snapshot]` `WriteMask`-only column CoW (`M4`), `SliceBuilder<R>`/`ChunkRange<R>` (`M5`), `[Interned]` content-addressed hash-consed regions (`M14`), zero-storage `derived` virtual columns (`M15`), and `[AppendDelta]` write-delta/immutable-base slabs (`M18`).
- [x] **P2.7 (`M6`–`M10`, `M16`, `M20`–`M24`, `U1`, `U7`) — Silicon-Fused, Compressed, Persistent & Colored Memory Engine:**
  - `M6`: Temporal-Phase Memory Algebra (`in Phase.X`, `AdvancePhase` with `mprotect(PROT_READ)` hardware freeze).
  - `M7`, `M22`, `M23`: Intel MPK/PKU `WRPKRU` column write-gating + ARM MTE epoch tags + `[SharedCap]` cross-process column-mask delegation + `[HardenedGuard]`/`[DeterministicAddr]` VA modes.
  - `M8`, `M9`, `M16`, `M20`, `M21`, `M24`: Whole-pipeline physical page overlay (`M8`), AoSoA-16 clustering + 1-bit `bool` bitsets (`M9`), in-RAM SIMD bit-plane/delta `[Compressed]` columns (`M16`), prime cache-set coloring + `[PinL2]`/`[Tcm]` (`M20`), `[Cold]` lazy residency (`M21`), and `PEXT`/`PDEP` sub-word column fusion (`M24`).
  - `M10`, `F17`: Zero-copy `[Persistent]`/`[SharedMem]` `mmap`/PMEM-native regions with `M4` atomic commits and `migrate region` SMT-verified schema evolution (`F17`).
  - `U1`, `U7`: Automatic non-temporal streaming stores (`MOVNT`/`STNP`) on `WriteMask \ ReadMask` sweeps, 64-byte alignment, and 2 MiB transparent huge pages.
- [x] **P2.8 (`R025`, `R027`–`R029`, `R032`, `R034`, `P04`) — Static Zero-`malloc` Work-Stealing Thread Pool:** Replace per-wave OS thread creation in `poc/dekker_region.h` with a cache-line-padded (`alignas(64)`) static worker pool, futex/`WaitOnAddress` barriers, NUMA first-touch commitment, dynamic core-count cost model, deterministic trap capture, and `--single-thread-deterministic` CI mode.
- [x] **P2.9 (`R026`, `R030`, `R031`, `R033`, `F2`, `F7`, `F14`, `F19`, `F22`, `U3`, `U8`) — Deterministic Parallelism, Polyhedral Fusion, Relational Query Planner, AutoDiff, Einsum & CRDT Regions:** Add deterministic tree-order `parallel foreach ... reduce(...)`, lock-free `[Ring]` `Channel<OwnedId<R>, Cap>`, explicit SIMD pragmas, polymorphic effect checking, `F2`/`U3` cross-function pipeline fusion, `F7` multi-region `join`/`group_by` queries, `F14` `[Diff]` columnar AutoDiff, `F19` `einsum` tensor contractions, `F22` `[Replicated]` CRDT `lattice` columns, and `dekker check --perf` lints.

**Exit Gate:** All 23 runtime/static memory mechanisms (`M1`–`M11`, `M13`–`M24`), invisible ergonomics (`E2`/`E3`), `U1`/`U3`/`U7`, and the static work-stealing pool pass ASan/TSan/UBSan and beat single-threaded AoS C benchmarks.

---

### Phase 3: SSA WP Verification Engine, Real CDCL(T) SMT Solver & Proof-Unlocked Codegen (`U4`, `U5`, `F1`, `F15`, `F20`, `M12`)
**Goal:** Deliver sound, compositional formal verification that stays completely silent when code is clean, actively strips runtime overhead (`ProvenOps`), certifies floating-point accuracy (`F20`), and superoptimizes hot kernels.

- [x] **P3.1 (`R038`, `R039`, `R046`) — Typed AST Contracts, Loop Invariants & `ghost` Layer:** Parse `requires`, `ensures`, `invariant`, and contextual `decreases(...)` into typed AST `ExprId`s with right-associative `=>` implication and bare `ok` in `ensures`; attach loop `invariant`/`decreases` clauses to `while`/`for`/`for-in`/`foreach`; enforce contract typing/purity/scoping and bidirectional `ghost` non-interference (`DK-E326`); erase `ghost` columns/functions/statements/`ghost { ... }` blocks completely from C23 codegen and memory budgets (`0 B` / `"ghost": true` in `inspect --layout`); verify typed contracts, inductive loop invariants, lexicographic termination measures, and inlined `ghost` helpers in `dekker-smt`.

#### Phase U0–U1: Binchkn Unification Bridge (Before P3.2)
> Executes [ADR 0002](decisions/0002-unify-binchkn-into-dekker.md) (reference archive: [`docs/research/binchkn/README.md`](research/binchkn/README.md)) to unify Binchkn (`Freeze 0.1` + v2.9 monograph) into Dekker before advancing P3.2–P8. Downstream unification upgrades (**Binchkn U2–U6**) are folded directly into Phases 3–8 below.

- [x] **U0 — Binchkn Unification Foundation & Unforgeable Handle Closure:** Record [ADR 0002](decisions/0002-unify-binchkn-into-dekker.md) and unified roadmap, archive Binchkn reference docs under `docs/research/binchkn/`, and immediately close Dekker's `Id<R>` integer-forgery bug (`DK-E328` / `E_LINK_FORGE` rejecting integer forgery, coercion, and arithmetic on `Id<R>`, `ProvenId<R>`, and `OwnedId<R>`) with conformance coverage.
- [x] **U1 — Dual `.dk`/`.bck` `LL(1)` Frontend, Freeze 0.2 Semantic Laws & Agent CLI Tooling:** Landed in Stage 0 (`dekker0`): dual `.dk` (`SyntaxStyle::Classic`) and strict `k=1` `LL(1)` `.bck` Clean C-Brace (`SyntaxStyle::Clean`) frontend (`bck_lexer`, `bck_parser`, cross-dialect `dekker.toml` package linking) lowering into the shared SoA AST/`DIR`; Freeze 0.2 unified semantic checker (`DK-E150`–`DK-E157`, `DK-E329`–`DK-E341`, `DK-E708`, `DK-E715`, `DK-E920`–`DK-E922` with 40-entry `BCK_DIAG_ALIASES` `E_*` parity) enforcing branded `Link[T @G]` / `topology[T] @G` / `Columnar[T, N]` pools, droppable `iso` + second-class `mut`/shared-read disjoint-access-path borrows (`E_MUT_ALIAS`) + slice-origin non-escape (`E_REF_ESCAPE`), `T?` (`some`/`none`) & `T ! E` (`?`, `?>`, `fail`, `must ... else`, `when`, exhaustive `match`, `E_UNUSED_RESULT`/`E_UNUSED_VALUE`), `module ... exports [...]`, `@profile(freestanding|systems|app|script)` / `@isr(@vector, @max_stack)` / `@max_scratch`, value `variant` ADTs + `state` / `e@State(...)` morphing + `schema ... pick [...]` lenses, `using [...]` / OCap handles (`ReadFile`, `WriteDir`), and source-level `secret T` taint (`E_SECRET_BRANCH`/`E_SECRET_INDEX`/`E_SECRET_LEAK`); strict C11/C23 `.bck` lowering in `dekker-c23` with volatile zeroizing drop on `secret` bindings; Stage 0 agent CLI commands (`dekker0 outline` `.bcki`, `dekker0 view --style=classic|clean`, `dekker0 check --hole-json --agent-diag`, `dekker0 fmt --convert=classic|clean --heal`); and 33/33 Binchkn corpus tests green (7 Rosetta + 5 positive + 21 negative).

- [x] **P3.2 (`R035`, `R041`, `P05`, `Binchkn U2`) — SSA Weakest-Precondition (WP) VCGen on DIR & Tier-0 `QF_LIA` Wire Bounds:** Landed in `dekker-smt`: deterministic SSA basic-block CFG with join/loop `phi` nodes and Cooper-Harvey-Kennedy immediate dominators (`idom`s in `ssa_cfg.rs`); linear-DAG reachability Weakest-Precondition VCGen (`wp_vcgen.rs`) for unsigned and signed `+`, `-`, `*`, unary `-`, `INT_MIN / -1`, `INT_MIN % -1`, div/rem-by-zero, shift-width bounds, `Span`/`Slice`/bit-index/bit-slice/wire bounds, and general boolean/linear contracts; and polynomial Tier-0 local `QF_LIA`/Octagon plus dominator-coalesced `must`/wire-bounds verification in `dekker0 check` across `.dk` and `.bck` (`tier0_bounds.rs`, `DK-E341`).
- [x] **P3.3 (`R037`) — Real Zero-Dependency Builtin CDCL(T) Solver:** Landed in `compiler/crates/dekker-smt/src/solver/`: zero-dependency builtin CDCL(T) SMT-LIB2 solver combining a 2-watched-literal / 1-UIP / VSIDS CDCL SAT core (`cdcl.rs`), up-to-256-bit `QF_BV` bit-blaster with exact SMT-LIB2 total division/shift semantics (`bv_lia.rs`), Bagnara-Hill-Zaffanella tight integer Octagon closure (`octagon.rs`), and Dutertre-de Moura Dual Simplex with Bland's anti-cycling rule, integer Gomory cuts, and branch-and-bound conflict-core learning (`simplex.rs`), while preserving strict `--solver=z3` delegation.
- [x] **P3.4 (`R040`, `R042`, `P05`, `F6`, `F20`) — Compositional Summaries, Liquid-Type Inference, Proof Caching & `[MaxUlp]` Dekker Rounding Verification:** Landed in `dekker-smt` and `dekker-c23`: compositional interprocedural callee contract summaries (`call_requires` + `WriteMask` frame havoc + `ensures` without body inlining), path-sensitive Liquid-Type refinement inference and return-predicate propagation (`F6`, `refinement.rs`), `[MaxUlp(N)]` interval + rounding-error certification with opt-in `[MaxUlp(N, AutoF64x2 = true)]` / `[AutoF64x2]` Theodorus Dekker `TwoSum`/`TwoProd` `f64x2` promotion (`F20`, `max_ulp.rs` + `dekker-c23`), cooperative `MaxSolverMs` / `max_solver_ms` fuel budgets (`C4`), and atomic content-addressed incremental proof caching (`C5`, `proof_cache.rs`).
- [x] **P3.5 (`R036`, `F1`, `F15`, `U4`, `U5`) — Proof-Unlocked Codegen, SMT Superoptimization & Concolic Fuzzing:** Landed across `dekker-dir`, `dekker-smt`, `dekker-c23`, and `dekker-cli`: fail-closed `ProvenOps` harvesting in `--mode=release` (`dekker-dir/src/proven_ops.rs` + `dekker-smt/src/superopt.rs`) feeding UBSan-clean unchecked helpers, multi-VC trap elision, power-of-two shift / branchless signed shift / `QF_LIA`-certified Granlund-Montgomery `UnsignedMagicMulU32` division strength reduction, and single-eval `QF_BV`-certified peephole rewrites (`BitOrFromAndPlusXor`, `WrapAddFromAndPlusOr`, `OverflowFreeFloorAvg`) into Classic `.dk` and Clean `.bck` C11/C23 codegen (`dekker0 build/run --release|--prove-elide`); bit-precise `QF_BV` `verify equivalence(RefFn, OptFn)` checking return values, column writes, mutated `ref`/`out` parameters, and runtime trap parity across `.dk` `claim` and `.bck` `verify { check equivalence(...) }` (`F1`); and deterministic SMT-assisted generational concolic fuzzing (`dekker0 fuzz --guided`, `F15`, `concolic.rs`).
- [x] **P3.6 (`R043`–`R045`, `M12`) — Runnable Counterexamples, Static WCMC/Stack Proofs & `.dmeta` Merkle Chains:** Landed across `dekker-dir`, `dekker-smt`, and `dekker-cli`: generalized dialect-matched runnable `.dk`/`.bck` counterexample snippets + Z3 `(get-model)` parsing (`R043`, `counterexample.rs`); static `QF_LIA` `MaxStackBytes` and fail-closed `MaxMemoryBytes` (`M12` WCMC, rejecting recursion, unbounded `[Resizable]` regions, and non-constant `Arena.Scratch(n)`) proofs with simultaneous `Region.Init()` instance multiplicity, concurrent `parallel` scratch summation, and `.bck` slab accounting (`R044`, `budget.rs`); and deterministic `DKMETA01` compact binary `.dmeta` interface artifacts (`C6`, `dmeta.rs`, `dekker0 build --emit=dmeta`, `dekker0 outline/inspect <file.dmeta>`, proof-verified `.dmeta` `extern` dependency loading in `manifest.rs`/`dekker-c23`) chained via RFC-6962 `proof_merkle_root` into `dekker.proofs.json` (`R045`, `proofs.rs`).

**Exit Gate:** `dekker0 prove --mode=release` soundly verifies all Core examples via both builtin CDCL(T) and Z3, elides proven traps in `--release`, and fails closed on all negative proof tests. Freeze `dekker0` as the Core reference oracle.

---

### Phase 4: Stage 1 (`dekker1`) Full Core Parity, Fast-Compile Pipeline (`C1`, `C2`, `C5`–`C8`) & Zero-Bloat Pruning (`B1`–`B4`)
**Goal:** Bring the native `.dk` compiler to 100% Core + tooling parity with `dekker0`, engineer the parallel/incremental fast-compile architecture right inside `dekker1`, and verify `dekker1` itself.

- [x] **P4.1 (`R060`, `E6`, `E7`) — SoA `Diagnostics` Region & Dual `.dk`/`.bck` Frontend Parity (`dekker1/src/diag.dk`, `lexer.dk`, `parser.dk`, `bck_lexer.dk`, `bck_parser.dk`):** Landed in Stage 1 (`dekker1` PR A): moved `src/diag.dk` ahead of `src/lexer.dk` with 120 `DK-*` + 40 Binchkn `E_*` alias explanations, `rustc`-grade human snippets, `repair_patch`, `--json`, and Stage-0-identical `--agent-diag` JSONL; raised slab/text-pool/buffer ceilings (`Tokens[131_072]`, `Exprs[262_144]`, `DkTextPool` `65536/131072`) with companion `Attrs`/`TypeNodes`/`Contracts` SoA regions; implemented 100% Phase 1.3–3.1 Classic `.dk` lex/parse parity (`165/165` conformance `.dk` fixtures parse/reject cleanly) and full Freeze 0.2 `LL(1)` Clean `.bck` lex/parse parity (`33/33` Binchkn `.bck` fixtures); wired structured `EmitDiag` across classic DIR checks (`17` `xfail_dekker1.txt` gaps closed: `21 -> 38` Stage 1 PASS, `144 -> 127` XFAIL) while preserving the 3-stage bit-exact fixpoint.
- [x] **P4.2 (`R063`, `R064`, `C1`, `C2`, `C5`–`C7`, `Binchkn U3`) — Fast-Compile Arena Lexers, Full Stage 1 `DIR`, `.bck` Freeze 0.2 Checker, Binary `.dmeta` & `.bcki` Outlines (`dekker1/src/lexer.dk`, `bck_lexer.dk`, `dir_types.dk`, `dir_memory.dk`, `dir_effects.dk`, `bck_check.dk`, `dir.dk`, `dmeta.dk`, `manifest.dk`):** Landed in Stage 1 (`dekker1` PR B, 20-module forward-only DAG): eliminated both $O(L^2)$ `memchr` scans with $O(1)$ `Arena.ByteAt` + 8-byte `GetU64` whitespace skipping, 4-byte unrolled comment/ident loops, and pre-interned punctuation caches (`C1`, `dekker1 check c23.dk` in `~0.036s`); added full Stage 1 strict typing/comptime/units/wire/generics/closures/refinements/contracts/ghost (`dir_types.dk`), `M1`–`M24` memory & silicon safety (`dir_memory.dk`), 64-bit column-effect inference + Kahn wave scheduler + `C5` fn hashes + `C7` reachability (`dir_effects.dk`), and Clean `.bck` Freeze 0.2 semantic checker + `--hole-json` (`bck_check.dk`, `21/21` negative + `12/12` positive/rosetta `.bck` parity); implemented pure FIPS 180-4 SHA-256, bidirectional Stage 0 <-> Stage 1 byte-compatible fail-closed `DKMETA01` codec + `dekker1 outline` `.bcki` emission (`dmeta.dk`, `C6`/`Binchkn U3`), and pure `dekker.toml` parser + capability/policy/SHA-256 ceilings + `C2` batch planning (`manifest.dk`, `DK-E702`–`E714`, `DK-E230`–`E231`); closed all **87** remaining `compile_fail/*.dk` Stage 1 gaps (`38 -> 125` Stage 1 PASS, `127 -> 40` XFAIL — only P4.3 C23 and P4.4 SMT remain) and preserved Clang + MSVC cross-compiler 3-stage bit-exact fixpoint (`F94E312F...63E9`). Also hoisted Stage 0 `dekker-smt` `canonical_proof_interface_sha256` and switched `proof_cache` disk lookup to on-demand $O(1)$ reads (`dekker0 prove dekker1/dekker.toml --mode=dev` cut from `>129s` to `3.98s`).
- [x] **P4.3 (`P01`, `R036`, `B1`–`B4`, `F24`, `Binchkn U3`) — Full Tier-2 C23 Parity, Structural & Size-Class Polymorphism (`dekker1/src/c23_helpers.dk`, `c23_mem.dk`, `c23_par.dk`, `c23_bck.dk`, `c23_clib.dk`, `c23.dk`, `main.dk`):** Landed in Stage 1 (`dekker1` PR C, 25-module forward-only DAG): implemented concrete `WrapAdd`/`WrapSub`/`WrapMul`/`SatAdd`/`SatSub`/`SatMul` + checked overflow/div/rem/shift traps and `--prove-elide`/`--release` (`R036` pow2 branchless div/rem, Granlund-Montgomery `u32` div/rem, algebraic superopt, `>>` shift elision); ported full `M1`–`M24` regions, wire codecs, spans, silicon layouts (`[BitPacked]`/`[PackedBits]`/`[Compressed]`/`[FuseBits]`/`[Cold]`/`[Mpk]`/`[Persistent]`/`[SharedMem]`/`phase`), `migrate`, `Compact`, `[Replicated]` CRDT merges (`c23_mem.dk`), `DkIdChannel`, `query` joins/aggs, deterministic chunked `parallel foreach ... reduce(...)`, and `DeffWaves` Kahn pipeline dispatch + `--single-thread-deterministic` (`c23_par.dk`); implemented full Clean C-Brace `.bck` C11/C23 module & `--emit=c-lib` header codegen with volatile `dk_bck_zeroize` on all exit paths and constant-time `secret_eq`/padded-struct/variant/slice comparison (`c23_bck.dk`, `12/12` positive+rosetta `.bck` strict C11/MSVC green); added `B3` whole-program dead-function & reachable-column + ghost stripping, fail-closed `B4`/`F24`/`Binchkn U3` Size-Class Polymorphism vs `[Hot]` monomorphization with `_Static_assert` ABI checks, and `--emit=c-lib --header` for `.dk`/`.bck`/`.toml` (`c23_clib.dk`, `c23.dk`); closed **28** Stage 1 XFAILs (all **24** remaining C23 `pass`/`run_output` gaps + **4** `prove_pass` gaps -> `153 PASS / 12 XFAIL / 0 XPASS / 0 FAIL` on `dekker1`, `353 PASS` total) and preserved Clang + MSVC cross-compiler 3-stage bit-exact fixpoint (`ACF3F570...46DF`, 25 modules, 169,808 lines, 8,204,399 C bytes).
- [ ] **P4.4 (`R037`, `R067`, `P06`) — Native SSA WP + CDCL(T) Prover (`dekker1/src/smt.dk`) & Self-Verification:** Port Phase 3 verification into `dekker1`, refactor `dekker1` to use `const`/char literals/`ChunkRange<R>`/`r[id].Col`, and pass `dekker1 prove --mode=release` on `dekker1` itself.
- [ ] **P4.5 (`R061`, `R062`) — AST-Based `dekker1/src/fmt.dk` & Full `dekker1/src/doc.dk`:** Achieve byte-for-byte parity with `dekker0 fmt` and `dekker0 doc` (DIR effects, SoA/TMR tables, Kahn waves, `search-index.json`, multi-module sidebars).

**Exit Gate:** `dekker1` passes 100% of `tests/conformance/` identically to `dekker0`, passes `dekker prove --mode=release` on itself, and passes `sha256(dekker2.c) == sha256(dekker3.c)`.

---

### Phase 5: Tier 1 Native SSA LIR, Zero-Bloat & Exceeds-Assembly Backend (`U2`, `U6`, `U8`, `C3`, `B5`–`B8`, `S2`, `S4`, `S5`) → `v1.0.0`
**Goal:** Ship a blazing-fast, zero-bloat, multi-target native compiler backend in `dekker1`, achieve the native 3-stage bit-exact fixpoint with zero C compiler, and release **`v1.0.0` (Milestone M4)**.

- [ ] **P5.1 (`R047`, `R049`, `P07`, `B3`, `C7`, `Binchkn U4`) — 16-Byte `BCAST` RVSDG Tier & SoA SSA Low-Level IR (`dekker1/src/lir.dk`):** Introduce the 16-byte `BCAST` RVSDG structured IR tier (`GAMMA`/`THETA`/`OMEGA_SIMD`/`STRATUM`/`S0..S3`/`DPS`) feeding `dekker-c23` and flat SoA SSA LIR regions (`LirFns`, `LirBlocks`, `LirInsts`, `LirOps`) with dead-column & dead-function stripping prior to codegen, plus bounded slab-backed `Dyn<Proto, @G>` lowering (zero heap `Box<dyn>`).
- [ ] **P5.2 (`R056`, `U4`, `U5`, `U8`, `F16`, `F24`) — Ultra-Performance & Size-Optimal LIR Optimizer (`dekker1/src/opt.dk`):** Implement constant folding, DCE, CSE, strength reduction, LICM, `F2`/`U3` loop fusion, `U4` SMT superoptimization, `U8` branchless masked SIMD + `--pgo`, `F16` `[LowPower]` perf-per-watt tuning, `F24`/`B4` structural identical-code folding (`--opt=size`), and `dekker inspect perf` roofline estimator.
- [ ] **P5.3 (`R048`, `P07`, `U2`) — Deterministic Linear-Scan Register Allocator & `[RegCall]` Bespoke ABIs (`dekker1/src/regalloc.dk`):** SoA live-interval register allocation respecting Win64/SysV/AAPCS64 externally while synthesizing zero-spill custom `[RegCall]` ABIs across internal call graphs (`U2`).
- [ ] **P5.4 (`R050`, `B1`, `B2`, `B5`, `B7`, `S5`, `Binchkn U4`) — Zero-C, Zero-Bloat Native Runtime & `CF=1` Error ABI (`rt_linux_x64.dk`, `rt_win64.dk`, `rt_arm64.dk`):** Direct syscall / minimal IAT runtime for guard-paged `DkRegion`, `Text`, `Arena`, I/O, static worker pool, selectable `--error-abi=struct|carry-flag` (`CF=1` zero-bloat carry-flag error ABI, `Binchkn U4`), shared 2–5 byte cold trap stubs (`B7`), and `<1 KiB` structured crash breadcrumbs (`S5`)—zero `crt0`, zero unwind tables (`B2`), zero libc.
- [ ] **P5.5 (`R051`–`R053`, `R055`, `R058`, `U1`, `U6`, `C3`, `B6`, `S4`) — Complete x86-64 Backend (`emit_x64.dk`, `obj_elf.dk`, `obj_pe.dk`):** Direct in-memory PE32+/ELF64 emission (`C3`), SSE2/AVX2/AVX-512 SIMD + CPUID dispatch + port scheduling (`U6`), non-temporal streaming stores (`U1`), suffix-merged `.rdata` string pools (`B6`), native `jo`/`jc` overflow traps, `--emit=asm`, DWARF/CodeView line tables, and byte-exact hermetic reproducible headers (`S4`).
- [ ] **P5.6 (`R054`, `U6`, `S2`) — Hermetic Cross-Compilation (`aarch64` + `wasm32`) (`emit_arm64.dk`, `emit_wasm.dk`, `obj_macho.dk`):** Add ARM64 (NEON/SVE2 + MTE `M7`, Mach-O & ELF64) and WebAssembly (`wasm32`) backends enabling zero-SDK one-flag cross-compilation (`dekker build --target=...`, `S2`) from any host OS.
- [ ] **P5.7 (`F9`, `F10`, `F12`, `Binchkn U4`) — Static WCET (`[MaxCycles]`), CT ISA Whitelist (`--ct-isa`), Translation Validation (`--verify-codegen`) & Hot Code Reloading (`dekker watch --hot`):** Add LIR cycle/cache upper-bound proofs (`F9`, `dekker verify --wcet`), Tier-1 constant-time ISA whitelist certification (`dekker verify --ct-isa`, `Binchkn U4`), opt-in SMT `DIR → LIR → Machine` equivalence validation (`F10`), and `<20ms` live machine-code hot-swap preserving live SoA regions (`F12`).
- [ ] **P5.8 (`R057`, `R068`, `P01`, `E8`, `B8`, `C1`–`C8`) — Milestone M4 Native 3-Stage Fixpoint & `v1.0.0` Release:** Self-compile `dekker1 → dekker2 → dekker3` directly via Tier-1 native machine code on Linux x64, Windows x64, and ARM64; assert `sha256(dekker2) == sha256(dekker3)` + verified `dekker.proofs.json` + **$\ge 500\text{k LOC/sec}$ Tier-1 clean compile speed** + **`<50ms` incremental rebuilds** + **Hello World $\le 8\text{ KiB}$ ELF / $\le 12\text{ KiB}$ PE** + **self-hosted `dekker1` $\le 1.5\text{ MiB}$** + green `E8` instruction budgets; archive `compiler/` (`dekker0`) as historical seed.

**Exit Gate:** Zero-C-compiler bit-exact native self-hosting fixpoint on x86-64 and ARM64 meeting all compile-speed, binary-size, and instruction-count budgets; **`v1.0.0` released.**

---

### Phase 6: Zero-Trust Security, Information Flow (`F23`), Algebraic Effects (`F3`), Simulation (`F4`) & Time-Travel Replay (`F13`)
**Goal:** Deliver end-to-end zero-trust authority, constant-time hardware enforcement, virtualizable effect handlers, deterministic simulation testing, and reverse debugging.

- [ ] **P6.1 (`R069`) — Full Capability Matrix:** Enforce `[Capability(Fs | Net | Clock | Env | Proc | Ffi | Mmio | Asm | NonDet)]` across all builtins, `Std`, `extern "C"`, and transitive `dekker.toml` ceilings.
- [ ] **P6.2 (`R070`, `F23`, `Binchkn U5`) — 3-Layer Constant-Time `secret`, Taint & Quantitative Information Flow (`untrusted<T>`, `secret<T>` / `secret T`, `[PrivacyBudget]`):** Enforce `[Sanitizer]` gates on `untrusted<T>`, implement 3-layer constant-time secrecy (source taint `E_SECRET_BRANCH`/`E_SECRET_INDEX`/`E_SECRET_LEAK`, volatile zeroizing drop, and Tier-1 `dekker verify --ct-isa`, `Binchkn U5`), forbid secret-dependent control flow/division/indexing (`DK-E920`), and add Tier-2 `dekker verify --flow` quantitative information-flow and privacy/redaction budgets (`F23`).
- [ ] **P6.3 (`R072`, `R074`) — Hardware Hardening:** Emit volatile register/stack/region scrubbing (`[ClearRegisters]`, `[Secret]`) and speculation barriers (`lfence`/`csdb` for `[NoSpeculate]`).
- [ ] **P6.4 (`R073`) — Auto-Derived OS Sandboxing:** Emit policy-driven Linux `seccomp`/Landlock and Windows AppContainer/Job Object restriction preambles at `Main()` startup derived directly from proven capability ceilings.
- [ ] **P6.5 (`R071`, `R075`, `R076`, `Binchkn U5`) — Lockfiles, `@tail` FFI Stratification, FFI Hardening & SLSA Attestations:** Ship `dekker.lock` (SHA-256 content hashes + pinned capability ceilings), `@tail` FFI stratification (`Binchkn U5`), defensive `--emit=c-lib` FFI entry validators, and SLSA/in-toto SBOM + Capability + Proof JSON bundles.
- [ ] **P6.6 (`F3`, `F4`, `F13`, `Binchkn U5`) — Monomorphized Effect Handlers (`handle ... with`), `dekker sim` & Time-Travel `dekker replay`:** Unify `[Capability(...)]`, `using [...]`, and OCap handle values (`ReadFile`, `WriteDir`) with zero-cost `handle ... with` effect handlers (`F3`, `Binchkn U5`), ship `dekker sim` (`F4`) for seed-reproducible fault/schedule/bit-flip simulation, and ship `dekker replay` (`F13`) reverse debugging via recorded capability inputs + `M4` write-column deltas.

**Exit Gate:** Security & simulation suite proves constant-time codegen, taint isolation, OS sandbox enforcement, verifiable SLSA bundles, bit-exact `dekker sim` replay, and reverse-stepping in `dekker replay`.

---

### Phase 7: General-Purpose Standard Library (`G1`–`G4`, `G6`), Interop Wedge, Lifting (`F21`) & Profiling (`S6`)
**Goal:** Ship a joyful, zero-GC, batteries-included `Std` for everyday apps AND bare-metal systems, turnkey C/C++/Rust/C# interop, legacy lifting, and hardware-counter benchmarking.

- [ ] **P7.1 (`R087`, `R092`, `R093`, `G1`, `G2`, `Binchkn U6`) — 5-Ring Zero-Ambient `Std`, 11 Blind-Spot Types & Everyday Collections:** Structure `Std` into 5 zero-ambient rings (Rings 0–2 strictly OS/MMU/heap-free) with `Std.Env.App` defaults (`G1`), `Std.Core`, `Std.Text`, `Std.Bytes`, `Std.Math`, `Std.Io`, `Std.Fs`, `Std.Time`, `Std.Rand`, the 11 Blind-Spot library types (`Binchkn U6`), and ergonomic `List<T>`, `Map<K, V>`, `Set<T>`, `StringBuf` (`G2`) backed invisibly by regions/arenas.
- [ ] **P7.2 (`R088`, `R089`, `Binchkn U6`) — `Std.Math.Dekker`, Canonical SoA `Std.Collections` & Lossless Diachronic `morph`:** Implement Theodorus Dekker's namesake error-free `TwoSum`, `TwoProd`, and `f64x2` double-double arithmetic (~31 decimal digits), `HashMapRegion<K, V>`, `RingBuffer<T, Cap>`, `PriorityQueueRegion<K, V>`, `GraphRegion<Node, Edge>`, and the 6-combinator lossless diachronic `morph` algebra (`drop_to_residual`, `split_conserved`, `scale_unit`, etc.) inside `migrate region` (`Binchkn U6`).
- [ ] **P7.3 (`G3`, `G4`) — Zero-Heap Structured `async`/`await` & App Batteries:** Lower `async`/`await` into `Tasks<N>` SoA regions over `io_uring`/IOCP/`kqueue` (`G3`); ship `Std.Net` (TCP/UDP/HTTP/TLS), `Std.Json`, `Std.Toml`, and `Std.Cli` (`G4`).
- [ ] **P7.4 (`R090`, `R091`, `G6`, `F21`) — `--emit=c-lib` Bindgen, `dekker import-c`, `dekker lift`/`refine` & Project Templates:** Specify the stable C ABI; auto-generate idiomatic **Rust (`-sys`), C++20, and C# (`LibraryImport`)** bindings; build `dekker import-c <header.h>`; ship proof-carrying legacy C/binary lifting (`F21`); ship `dekker init` / `dekker new --template=cli|lib|server|engine|embedded` (`G6`).
- [ ] **P7.5 (`R094`, `E8`, `S6`) — `dekker bench` & Hardware-Counter `dekker profile`:** Measure wall time, CPU cycles, retired instruction count, L1/L2/L3 cache misses, branch mispredictions, SIMD utilization, and guard-page RSS mapped directly back to `region` columns and `pipeline` waves (`S6`).

**Exit Gate:** C, Rust, and C# hosts link and execute a verified Dekker library via `--emit=c-lib`; building an HTTP+JSON server or CLI tool in Dekker takes `< 50` lines with zero GC and `< 128 KiB` binary size; `dekker bench` + `dekker profile` publish reproducible exceeds-C/asm speedups.

---

### Phase 8: IDE/Agent Tooling, JIT REPL (`S1`), Verified Registry (`S3`), Synthesis (`F8`), Probes (`F25`), Showcase & Governance
**Goal:** Deliver the most joyful human + AI systems ecosystem, real production proof-points, and Edition `2027` long-term governance.

- [ ] **P8.1 (`R077`, `R078`, `S1`) — `dekker lsp`, `dekker mcp` & `<5ms` JIT `dekker repl`:** Ship a `DIR`-backed LSP (hover column effects, `ProvenId` elision badges, live SMT status, go-to-def, one-click quick-fixes), native MCP server for AI agents, and Tier-1 in-memory JIT REPL (`S1`).
- [ ] **P8.2 (`R079`, `R080`, `R082`, `R084`, `E6`, `E7`, `F8`, `F25`, `U8`, `Binchkn U6`) — CLI Power Tools (`dekker cone`), CEGIS Synthesis (`dekker synth --fork`) & Zero-Overhead Telemetry:** Ship `dekker test` (unit + property + `/// # Examples` doc-tests), `dekker fix --apply` (`E6`), `--explain <CODE>` (`E7`), `dekker inspect layout/effects/perf`, `dekker cone` dependency/slice inspector (`Binchkn U6`), `dekker packet`, `dekker synth` / `dekker synth --fork` CEGIS mutant-witness synthesis (`F8`, `Binchkn U6`), and 0-cycle NOP-patched `[Trace]` USDT/eBPF/ETW probes (`F25`).
- [ ] **P8.3 (`R081`, `R085`, `S3`) — Debugger Pretty-Printers, WASM Playground & Capability-Verified Registry (`dekker pkg`):** Ship GDB/LLDB Python pretty-printers + VS `.natvis` for `DkRegion`/`Id<R>`, a WASM browser playground (`check` + `prove` + `--emit=asm`), and the zero-build-script capability/proof-verified package registry (`S3`).
- [ ] **P8.4 (`R086`) — AI `pass@1` & Human Onboarding Evaluation Suite:** Maintain a 50-task systems + general-purpose benchmark tracking first-shot compilation, proof pass rates, and minimum-step token efficiency across releases.
- [ ] **P8.5 (`R096`) — Three Flagship Showcase Applications (`showcase/`):**
  1. Verified financial order-matching engine & ledger (`Std.Env.Finance`)
  2. Lock-free multi-core ECS/physics engine proving 5x–10x SoA+SIMD speedups over AoS C++
  3. Zero-CVE binary network protocol parser embedded into Rust/C++ via `--emit=c-lib`
- [ ] **P8.6 (`R095`, `R097`, `R100`, `P10`) — Formal Semantics Paper & RFC Governance:** Publish the operational semantics & soundness proof sketch for SoA regions + `(R, W, S+, S-)` + Quiescent Compaction + Phase Algebra; establish `rfcs/` Edition `2027` governance before activating post-`v1.0` Domain Extension Profiles A–D.

**Exit Gate:** All 3 showcase apps ship with green `dekker prove --mode=release` ledgers; LSP/MCP/REPL/debugger/playground/registry are live; Edition `2027` RFC governance is active.

---

## 8. Complete Traceability Matrix

| Category | Identifiers | Assigned Tasks |
| :--- | :--- | :--- |
| **First-Principles Memory (`M1`–`M24`)** | `M1`–`M24` | `P2.1` (`M1`), `P2.2` (`M1`, `M13`, `M19`), `P2.4` (`M2`), `P2.5` (`M11`, `M17`), `P2.6` (`M3`–`M5`, `M14`, `M15`, `M18`), `P2.7` (`M6`–`M10`, `M16`, `M20`–`M24`), `P3.6` (`M12`) |
| **Frontier Capabilities (`F1`–`F25`)** | `F1`–`F25` | `P1.3` (`F18`), `P1.7` (`F5`, `F6`), `P2.7` (`F17`), `P2.9` (`F2`, `F7`, `F14`, `F19`, `F22`), `P3.4` (`F6`, `F20`), `P3.5` (`F1`, `F15`), `P4.2` (`F11`), `P4.3` & `P5.2` (`F24`), `P5.2` (`F16`), `P5.7` (`F9`, `F10`, `F12`), `P6.2` (`F23`), `P6.6` (`F3`, `F4`, `F13`), `P7.4` (`F21`), `P8.2` (`F8`, `F25`) |
| **Fast-Compile Architecture (`C1`–`C8`)** | `C1`–`C8` | `P3.4` (`C4`, `C5`), `P3.6` (`C6`), `P4.2` (`C1`, `C2`, `C5`–`C7`), `P4.3` (`C8`), `P5.1` (`C7`), `P5.5` (`C3`), `P5.8` (`C1`–`C8`) |
| **Zero-Bloat Binary Engine (`B1`–`B8`)** | `B1`–`B8` | `P0.4` (`B8`), `P4.3` (`B1`–`B4`), `P5.1` (`B3`), `P5.2` (`B4`), `P5.4` (`B1`, `B2`, `B5`, `B7`), `P5.5` (`B6`), `P5.8` (`B8`) |
| **Exceeds-Assembly Ultra-Perf (`U1`–`U8`)** | `U1`–`U8` | `P2.7` (`U1`, `U7`), `P5.5` (`U1`, `U6`), `P5.3` (`U2`), `P2.9` & `P5.2` (`U3`), `P3.5` & `P5.2` (`U4`, `U5`), `P5.6` (`U6`), `P2.9`, `P5.2` & `P8.2` (`U8`) |
| **General-Purpose Stratification (`G1`–`G6`)** | `G1`–`G6` | `P7.1` (`G1`, `G2`), `P7.3` (`G3`, `G4`), `P1.5` (`G4`, `G5`), `P7.4` (`G6`) |
| **Effortless Minimum-Step UX (`E1`–`E8`)** | `E1`–`E8` | `P1.4` (`E1`, `E4`, `E5`), `P2.1` (`E2`, `E3`), `P2.2` (`E2`), `P4.1` & `P8.2` (`E6`, `E7`), `P0.4`, `P5.8` & `P7.5` (`E8`) |
| **Strategic Ecosystem Jewels (`S1`–`S6`)** | `S1`–`S6` | `P8.1` (`S1`), `P5.6` (`S2`), `P8.3` (`S3`), `P5.5` (`S4`), `P5.4` (`S5`), `P7.5` (`S6`) |
| **100 Enhancements (`R001`–`R100`)** | `R001`–`R100` | Fully mapped across Phases 0–8 (see task tags `R001`–`R100`) |
| **Pitfall Guardrails (`P01`–`P10`)** | `P01`–`P10` | `P01` (`P0.3`, `P4.3`, `P5.8`), `P02` (`P2.3`, `P2.4`), `P03` (`P2.2`, `P2.3`), `P04` (`P2.8`), `P05` (`P3.2`, `P3.4`), `P06` (`P2.6`, `P4.4`), `P07` (`P5.1`, `P5.3`), `P08` (`P1.1`), `P09` (`P2.6`), `P10` (`P8.6`) |
| **Binchkn Unification (`Binchkn U0`–`U6`)** | `U0`–`U6` ([ADR 0002](decisions/0002-unify-binchkn-into-dekker.md)) | `U0` (`[x]`, bridge before `P3.2`), `U1` (`[x]`, bridge before `P3.2`), `U2` (`[x]`, `P3.2`), `U3` (`[x]`, `P4.2` + `P4.3`), `U4` (`P5.1`, `P5.4`, `P5.7`), `U5` (`P6.2`, `P6.5`, `P6.6`), `U6` (`P7.1`, `P7.2`, `P8.2`) |
