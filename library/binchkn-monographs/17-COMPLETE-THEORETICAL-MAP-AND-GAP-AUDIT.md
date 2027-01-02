# 17 — Complete Theoretical Map & Reconciled 12-Hole Gap Audit

← [16 — Master Implementation Plan](./16-MASTER-IMPLEMENTATION-PLAN.md) · `Index` (`./INDEX.md`) · Next: `18 — Canonical Clean C-Brace Syntax Guide →` (`./18-COMPREHENSIVE-DUAL-SYNTAX-GUIDE.md`)

---

## 1. Six-Layer Reconciled Architecture Map

| Layer | Formal Mechanism | Canonical `.bck` Surface | Stage-A C11 Baseline vs. Stage-B Research Target |
| :--- | :--- | :--- | :--- |
| **L1: Syntax** | Strict $k=1$ `LL(1)` Clean C-Brace | `{ ... }`, `//`, `[T]`, `(...)`, `:=`/`<-`/`+=`/`==`, `break`/`continue` | Live in `prototype/bck_ll1.py` (`Flavour C` is non-parsed view only). |
| **L2: Types & Brands** | Sum/Product ADTs + Abelian Units + Rank-2 Brands | `schema`, `variant`, `state`, `f32[m/s]`, `@G`, `@Tenant`, `@Tai` | Complete compile-time erasure (`0` runtime wrapper bytes). |
| **L3: Borrows & Pools** | Second-Class Access-Path Borrows + Generational Pools | `in`, `inout`, `iso`, `val`, `mut`, `Link[T @G]`, `~>`, `pool.get` | **Stage A:** C11 `restrict` ptrs + `(u32 slot, u32 gen)` pool slabs. **Stage B:** Laminar Strata `S0..S3` + `DPS`. |
| **L4: Errors & Guards** | Value Error Union + Modular `QF_LIA` Guards | `T ! E`, `must ... else fail`, `?`, `?>`, `require`, `ensure` | **Stage A:** Tagged C11 value structs. **Stage B:** Test `CF=1` Carry-Flag ABI. |
| **L5: Capabilities** | OCap Algebraic Effects + `@tail` / `@isr` Rules | `effect`, `using [...]`, `@tail`, `@isr`, `handle ... with` | **Stage A:** `const VTable*` C parameter (`@tail`). **Stage B:** Fiber/state-machine `async`. |
| **L6: Security & Evolution** | Constant-Time Taint + Residual Schema Morphisms | `secret`, `@since(N)`, research `morph` & external `fork` | **Stage A:** Source `E_SECRET_BRANCH` + volatile zeroize. **Stage B:** CT ISA whitelist + SIMD `morph` lenses. |

---

## 2. Reconciled 12-Hole Adversarial Gap Audit

| # | Audited Design Question | Failure Mode If Ignored | Reconciled Law (`Freeze 0.1/0.2` vs. Research Goal) |
| :-: | :--- | :--- | :--- |
| **1** | **Pool Slot Recycling (ABA) & Stale Dereference Law** | Spatial slot masking does not stop ABA slot reuse after deletion; returning a silent default hides use-after-destroy bugs. | **`[Freeze 0.2 Law]`** `Link[T @G]` stores `(slot: u32, gen: u32)` with **saturating tombstone retirement at `u32::MAX`**. **`h ~> field` traps/faults deterministically on stale generation** (`Freeze 0.1` rule); recoverable lookup uses **`pool.get(h) -> Option[in T]`**. Non-generational `Coord32` is legal *only* on sealed append-only pools lacking `destroy`. |
| **2** | **Can a `Link[T @G]` Outlive Its Pool?** | Returning a handle after its backing slab is freed or reset causes temporal dangling access or cross-pool confusion. | **`[Freeze 0.2 Law]`** Every `topology pool of T { ... }` mints an existential instance brand `@G`. Any type mentioning `@G` cannot escape `pool`'s lexical scope (`E_BRAND_ESCAPE`), and `Link` cannot be forged from integers. |
| **3** | **Variable-Sized Aggregate Returns Without Hidden `malloc`** | Returning a dynamic `Vec[T]` or formatted `Str` requires knowing where storage lives. | **`[Freeze 0.2 Law / Stage-B DPS]`** `Str` uses 23-byte inline SSO; dynamic collections take an explicit target `Arena` / `Pool` handle (or hidden caller `StratumCursor (ptr, limit)` in Stage-B `DPS`) returning `T ! AllocErr`. |
| **4** | **Closures Without First-Class `&'a` Lifetimes** | Higher-order helpers (`filter`, `upsert`, callbacks) need local context without leaking dangling pointers. | **`[Freeze 0.2 Law]`** **Scoped Block Closures** may borrow `in`/`inout` locals but cannot be stored or returned; **Escaping Closures** may capture only `val` copies, `iso` moves, or `Link[State @G]`. |
| **5** | **Heterogeneous Collections Without Heap `Box<dyn>`** | UI trees and plugin tables sometimes store mixed concrete types behind one protocol. | **`[Research Goal]`** `Dyn[Proto @G]` packs `(Link[Bytes @G], vtable_id: u16)` into an arena-backed heterogeneous slab—zero per-item `malloc`. |
| **6** | **Loop Accumulators vs. Loop-Scratch Rewinding** | Rewinding loop scratch memory every turn would corrupt data appended to an outer list. | **`[Stage-B Law]`** Two-watermark rule: outer accumulators allocate on the parent frame's Stratum (`R12`), while only non-escaping loop temporaries bump `R13` above `R12` and reset per iteration. |
| **7** | **In-Flight Hardware DMA / `io_uring` Buffer Safety** | Freeing or mutating an arena while NVMe/NIC/GPU DMA is writing to it corrupts physical memory. | **`[Ring-3/4 OS Law]`** Submitting async DMA consumes `iso Buf@Cpu` and returns linear `DmaTicket[Buf@Pinned]`; buffer memory remains inaccessible and unfreeable until completion returns `iso Buf@Cpu`. |
| **8** | **Structured Loop Early Exits** | Early grammars omitted `break` and `continue`, forcing awkward boolean flags in scan loops. | **`[Fixed & Live in v2.9]`** `break` and `continue` are restored to the `LL(1)` grammar and statically gated by `_loop_depth > 0` (`E_LOOP_CTRL`). |
| **9** | **Backend Optimizer Reintroducing `secret` Branches** | C compilers and LLVM peepholes frequently turn branchless ternary math back into conditional jumps or variable-time `DIV`. | **`[Research Goal]`** Pair the live source-level `E_SECRET_BRANCH` gate with volatile C11 barriers in Stage A and a **Constant-Latency ISA Whitelist + Disassembly Test Corpus** in Stage B. |
| **10** | **Fallible Allocation & MMU-Free Freestanding Operation** | Hidden OOM panics break kernel drivers, ISRs, and storage engines without virtual-memory overcommit. | **`[Freeze 0.2 Law]`** `@profile(freestanding)` uses caller-provided static slabs only; `@profile(systems)` allocation APIs (`Pool.mint`, `Vec.try_push`, `Arena.alloc`) return `T ! AllocErr` / `PoolFull`. |
| **11** | **Inferred Authority Visibility Under Module Ceilings** | Eliding `using [...]` on internal functions risks hiding side effects from external callers or auditors. | **`[Freeze 0.2 Law]`** `bck outline` (`.bcki`) **always** expands and prints the exact inferred `using [...]` capability set and `@Brand` parameters on every exported signature. |
| **12** | **Data Loss on Down-Version Schema Rollback (`v2 -> v1`)** | Rolling a node back after dropping or refactoring a field silently destroys persisted user fields. | **`[Research Goal]`** Diachronic `morph` routes dropped fields to `drop_to_residual` (an opaque preserved byte column) rather than deleting bytes, allowing lossless `v2 -> v1 -> v2` round-trips. |
