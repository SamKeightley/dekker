# 12 — The 28 Systemic Blind Spots: Partitioned into Language Laws, Library Contracts & Future Tools

← [11 — The Legacy Inertia Gap, Pareto Core & Regrets](./11-POPULARITY-WEIGHTS-PARETO-CORE-AND-PAIN-POINTS.md) · `Index` (`./INDEX.md`) · Next: `13 — Five Frontier Research Theories & Algorithms →` (`./13-FRONTIER-THEORIES-PARADIGMS-AND-ALGORITHMS.md`)

---

## 1. Realistic Scope: Representation Hooks vs. Complete Proofs

> **Reconciliation Note:** In `v2.8`, Section 2 claimed that five zero-overhead language primitives *"solve all 28 blind spots."* That overstated what type syntax alone can prove. Ghost brands (`@Tai`, `@Tenant`) can prevent mixing incompatible clocks or tenant rows, and typestates (`@Flushed`) can enforce call ordering—**but brands and typestates do not by themselves prove Worst-Case Execution Time (WCET), physical NUMA page placement, real NVMe `fsync` media persistence, or backend ISA constant-time execution.**

To turn the 28 blind spots into an actionable engineering agenda without bloating the core compiler, each item is assigned to its honest enforcement layer:
- **Tier A — Core Language & Checker Laws (`8` items):** Enforced directly by the `Freeze 0.1/0.2` grammar and modular semantic checker.
- **Tier B — 5-Ring Standard Library & OS Contracts (`11` items):** Expressed using Binchkn's existing types/brands/typestates, backed by real OS/hardware barriers in `bck.*`.
- **Tier C — Post-Baseline Static-Analysis Passes & External Tooling (`9` items):** Long-horizon research passes (`bck verify`, backend verifiers, or external tools) kept strictly *outside* baseline typechecking.

---

## 2. Complete 28-Blind-Spot Classification Ledger

### Tier A — Core Language & Checker Laws (`Freeze 0.1` / `Freeze 0.2` Scope)

| # | Blind Spot | Language Primitive Involved | What the Core Checker Actually Proves |
| :-: | :--- | :--- | :--- |
| **14** | **Endian-Explicit Safe Wire Reads** | `u16[le]..u64[be]` + `must` bounds | Bounds-checked endian reads (`buf.u32_le(off)`) with zero unaligned pointer-cast UB. |
| **18** | **Hermetic `comptime` Sandboxing** | `const` + `using []` | Compile-time `const` evaluation cannot touch host files, env vars, clocks, or network sockets. |
| **22** | **Capability-Safe Module Imports** | `module ... using [...]` | Imported modules cannot invoke ambient authority beyond capabilities explicitly passed by callers. |
| **—** | *(Foundational)* **Temporal Pool ABA & Forgery** | Unforgeable `Link[T @G]` | No integer-to-handle casts; `@G` blocks pool outliving; saturating `gen` + trapping `~>` stop UAF/ABA. |
| **—** | *(Foundational)* **Aliased Mutation Bugs** | Second-class `in` / `inout` + `iso` | Disjoint syntactic access-path checking prevents aliased mutation without `'a` lifetime annotations. |
| **—** | *(Foundational)* **Structured Loop & Error Totality** | `T ! E`, `must`, `break`/`continue` | Every recoverable failure and loop exit is statically typed with zero hidden stack unwinding. |
| **4a** | **Source-Level Secret Branch/Index Leaks** | `secret` taint qualifier | Rejects branching (`when`/`must`/`match`) or indexing on `secret` values (`E_SECRET_BRANCH`). |
| **15a** | **Quarantined Foreign C ABI Boundary** | `using [UnsafeHw]` + `@tail` | Isolates raw C pointers/MMIO to `UnsafeHw` modules and restricts C callbacks to non-suspending `@tail` effects. |

*(Note: The three foundational laws above anchor Tier A alongside `#4a`, `#14`, `#15a`, `#18`, and `#22`.)*

---

### Tier B — 5-Ring Standard Library & OS Ring Contracts (`bck.*` Scope)

| # | Blind Spot | Stdlib Ring & Mechanism | Required Runtime / OS Backing |
| :-: | :--- | :--- | :--- |
| **8** | **Floating-Point Determinism vs. Fast Math** | `bck.math.det` (`DetF32`/`DetF64`) | Software/strict IEEE-754 operations disabling implicit FMA contraction & subnormal drift where required. |
| **9** | **Multi-Clock Temporal Conflation** | `bck.sys.clock` (`Instant[@Mono \| @Tai \| @Utc \| @Sample]`) | Ghost brands on `Instant` prevent cross-clock subtraction without explicit calendar conversion calls. |
| **10** | **Affine Spaces & Coordinate Frames** | `bck.math.affine` (`Point[@Frame]`, `Vec3[@Frame]`) | Library operator definitions permit `Point - Point -> Vec3` and `Point + Vec3 -> Point`, omitting `Point + Point`. |
| **11** | **Value-Level Conservation Splits** | `bck.core.units` (`Conserved[i64[aud_cents]]`) | Private constructor + `split_ratio` returning remainder-exact `(part, remainder)` tuples. |
| **12** | **Unicode Grapheme & NFKC Stratification** | `bck.core.str` (`Utf8Str`, `NfkcIdent`, `GraphemeIter`) | Explicit library types separating raw UTF-8 slices from normalized security identifiers. |
| **13** | **Crash-Consistency & Durability Horizons** | `bck.sys.fs` (`Staged@Volatile -> @Flushed -> @Anchored`) | Linear typestate transitions gated behind real OS `FUA`/`fsync` + parent-directory `fsync` syscalls. |
| **19a** | **Bounded Queue Saturation Policies** | `bck.sys.sync` (`Channel[T, Cap, Policy]`) | Mandatory capacity + explicit `BlockBounded`, `DropOldest`, or `RejectFull` enum policy (no unbounded queues). |
| **20** | **Cancellation & Saga Rollback Helpers** | `bck.sys.sync` (`Guard` / `compensate` scope) | Linear scope guards executing registered rollback closures on early error exit or cancellation. |
| **23** | **Multi-Tenant `IDOR` & Prompt Provenance** | `bck.sys` (`Row[@Tenant]`, `Untrusted[Str]`) | Session-minted `@Tenant` ghost brand required by DB query capabilities; sanitizer required before control sinks. |
| **24** | **Finite-Cardinality Telemetry** | `bck.frontier.telemetry` | Metric label traits implemented only for finite `variant`/`state` enums (never arbitrary `Str` or `u64`). |
| **28** | **Sensor Freshness Leases** | `bck.sys.clock` (`Lease[T, MaxAge]`) | Wrapper requiring `Clock[@Mono]` witness at `.read(now)` to force explicit handling of `Stale` fallback. |
| **—** | **Hardware DMA Buffer Pinning** | `bck.frontier.gpu` (`DmaTicket[Buf@Pinned]`) | Consumes `iso Buf` during in-flight async I/O so caller cannot mutate or free buffer until completion yields `iso Buf`. |

---

### Tier C — Post-Baseline Research Passes & External Tooling (Not in Core Typechecker)

| # | Blind Spot | Proposed Research Pass / Tool | Why Type Primitives Alone Are Insufficient |
| :-: | :--- | :--- | :--- |
| **1** | **Temporal Schema Evolution (`v1 <-> v2`)** | `morph` compiler pass + residual byte columns | Requires layout offset synthesis and residual preservation (`Ch. 13`, `Ch. 17`), not just type names. |
| **2** | **Physical WCET, Stack & Energy Envelopes** | Post-codegen basic-block cycle/stack analyzer | True WCET and stack depth depend on lowered machine instructions, spills, and microarchitectural latencies. |
| **3** | **Heterogeneous CPU / GPU / NPU Schedules** | `@schedule` kernel lowering backend | Requires distinct SIMT/SPIR-V/PTX backend codegen and host-device descriptor emission. |
| **5** | **Backend ISA Constant-Time Preservation** | Stage-B CT ISA Whitelist + disassembly test corpus | Source `secret` rules cannot stop C/LLVM optimizers from introducing branches or variable-time `DIV` without backend checks. |
| **6** | **Distributed Choreographic Deadlock Proofs** | Multiparty session-type projection tool | Requires global protocol graph projection across multiple binaries. |
| **7** | **Intent-to-Code Causal Provenance** | Content-addressed `bck.lock` spec-edge metadata | Tooling/manifest graph linking requirements and tombstones to `impl_hash` digests. |
| **15b** | **Link-Time Cross-Language FFI Verification** | Custom ELF/PE `.bck_abi` metadata section checker | Requires linker/object-file inspection across C and Binchkn `.o` artifacts. |
| **16/17** | **NUMA Placement & DRAM ECC Fault Recovery** | OS allocator topology bindings & `#MC` ring handlers | Requires OS/kernel physical page binding and hardware machine-check trap integration. |
| **19b/21** | **Deadlock Tarjan SCC, Lyapunov Flow & DST** | `bck verify --flow` & `bck.frontier.dst` simulator | Whole-graph concurrency analysis and deterministic simulation belong in verification harnesses after sequential code runs. |
| **25/26/27** | **`@incremental`, Mutation Oracles & AST Merge** | `bck test --mutate` & `bck merge-driver` | Build/VCS developer tools operating over content-addressed AST hashes. |
