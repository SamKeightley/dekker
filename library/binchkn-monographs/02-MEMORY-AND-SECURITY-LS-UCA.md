# 02 — Memory, Second-Class Borrows, Generational `Link[T @G]` & Security

← [01 — Research Foundations](./01-RESEARCH-FOUNDATIONS.md) · `Index` (`./INDEX.md`) · Next: `03 — Backend Lowering Roadmap →` (`./03-DIRECT-CODEGEN-AND-PERFORMANCE.md`)

---

## 1. Trade-Offs Across Existing Memory-Management Models

| Memory Model | Representative Languages | Core Strength | Structural Trade-Off Addressed by Binchkn |
| :--- | :--- | :--- | :--- |
| **Manual Heap (`malloc`/`free`)** | C, C++, Zig | Zero GC runtime; exact layout control. | Spatial OOB and temporal Use-After-Free (UAF) cause Undefined Behavior; general heap allocators fragment under churn. |
| **Tracing Garbage Collection** | Go, C#, Java | Zero lifetime annotations; handles arbitrary cycles. | Requires 2x–4x heap headroom for low overhead, emits pointer write barriers, and unsuitable for freestanding ISRs. |
| **Atomic Reference Counting** | Swift, C++ `shared_ptr` | Deterministic eager reclamation without tracing sweeps. | Atomic `LOCK XADD` cache-line traffic on shared copies, per-object header overhead, and cyclic memory leaks. |
| **First-Class Lexical Lifetimes** | Rust (`&'a T`, `&'a mut T`) | Zero-GC compile-time spatial, temporal, and concurrency safety. | Storing and returning `&'a T` references requires explicit lifetime parameters, variance rules, and rejects cyclic graphs without indices or `unsafe`. |
| **Unrewound Bump Arenas** | Classic Regions, Zig `ArenaAllocator` | $O(1)$ bump allocation and $O(1)$ bulk reset. | Allocating temporary buffers inside long-running loops grows arena high-water RAM linearly with loop trip count. |

---

## 2. Reconciled Value Modes & Second-Class Access-Path Borrow Checking

> **Terminology Honesty Note:** Earlier drafts described second-class projections as *"memory safety without a borrow checker."* That phrasing obscured the mechanism. Enforcing disjointness across `in` and `inout` arguments **is a borrow checker**—specifically a **Second-Class Access-Path Borrow Checker** that eliminates first-class `&'a T` reference types, lifetime parameters, and control-flow loan graphs by forbidding borrows from being stored in structs or returned across frames.

### 2.1 How `in` / `inout` Reconcile with `Freeze 0.1` `val` / `mut` / `iso`

Binchkn separates **storage ownership capabilities** (how a binding or heap slot is held) from **second-class call conventions** (how a callee borrows a value for the duration of one call):

- **Storage & Transfer Capabilities (`Freeze 0.1`):**
  - **`val`** *(default `let` binding)*: Deeply immutable value; freely shareable across local scopes and `par` branches.
  - **`mut`** *(`var` binding or mutable pool)*: Exclusive mutable local storage slot.
  - **`iso`**: Linear/affine uniquely owned resource (`Escrow@Created`, `Pool[T]`, `DmaBuf`). Consumed upon move, transferable zero-copy across threads, or mutable in place via typestate transition `e@NextState(...)`.
- **Second-Class Parameter Passing Modes (`Freeze 0.2` Written Law):**
  - **`in T`** *(default when unannotated `x : T`)*: Formalizes `Freeze 0.1`'s inferred non-escaping shared read. Accepts `val`, `mut`, or `iso` arguments without consuming ownership. Small values ($\le 16\text{ B}$) pass in registers; larger values pass by hidden `const restrict` pointer.
  - **`inout T`** *(reconciles `mut T` parameter syntax)*: Scoped exclusive in-place mutation of a caller's `mut` or `iso` place (`p.px += ...`).
  - **The Second-Class Confinement Law:** Neither `in T` nor `inout T` is a first-class type. They **cannot** appear in `schema` fields, `variant` payloads, container elements, or function return types (except synchronous projections explicitly tied to a single `inout` input parameter). At every call site `f(inout a.x, in a.y)`, the checker verifies pairwise **Disjoint Syntactic Access Paths** (`a.x` vs. `a.y` passes; `inout a` vs. `in a.x` fails with `E_ALIAS_OVERLAP`).

---

## 3. Complete `Link[T @G]` Generational Pool Law (Closing ABA & Pool Outliving)

Where data structures require persistent cross-references, DAGs, or mutable cycles (OS scheduler runqueues, ECS worlds, UI trees, compiler CFGs), fields store **copyable branded pool handles (`Link[T @G]`)** rather than raw 64-bit virtual addresses.

### 3.1 Representation, Operations & Saturation Retirement (`Freeze 0.2` Law)

1. **Canonical Layout (`64-bit` Default, `32-bit` Freestanding Opt-In):**
   - `Link[T @G]` packs `(slot : u32, gen : u32)` where `gen >= 1` (`0` is reserved so `Option[Link[T @G]]` / `Link[T @G]?` has a zero-byte niche optimization).
   - `@max_slots(65535)` freestanding topologies may opt into `Link32[T @G]` packing `(slot : u16, gen : u16)`.
2. **Existential Pool-Instance Brand (`@G` — Handles Cannot Outlive Their Pool):**
   - Opening `topology pool of TaskNode { ... }` mints a fresh rank-2 existential brand `@G` bound to `pool`.
   - Because every minted `Link[TaskNode @G]` carries `@G` in its static type, returning or storing a `Link[TaskNode @G]` outside `pool`'s lexical scope fails typechecking (`E_BRAND_ESCAPE`), and passing a link from Pool A into Pool B fails brand unification (`@G1 != @G2`).
3. **Lifecycle Primitives (`mint`, `destroy`, `~>`, `get`):**
   - **`pool.mint(init_val) -> Link[T @G] ! PoolFull`**: Allocates an unused slot (or pops a retired free-list slot) with current active `gen > 0`; fails cleanly via `PoolFull` when capacity is exhausted (no hidden OOM panic).
   - **`pool.destroy(h : Link[T @G]) -> T ! StaleLink`**: Verifies `slot < pool.cap` and `pool.gens[slot] == h.gen`, extracts the value, and increments `pool.gens[slot]`.
   - **Generation Saturation / Tombstone Retirement (Zero Wrap-Around ABA):** If incrementing `pool.gens[slot]` reaches `u32::MAX` (or `u16::MAX` for `Link32`), the slot is marked **permanently retired** and is *never* pushed back onto the free list. A stale handle can therefore **never** match a wrapped generation counter.
   - **`h ~> field` (Fast Direct Dereference — `Freeze 0.1` Trap Law):** Checks `slot < pool.cap` and `pool.gens[slot] == h.gen` against the active `@G` pool in scope. On stale or invalid handle, **`~>` traps/faults deterministically**—it *never* silently yields `None` or a zero default.
   - **`pool.get(h) -> Option[in T]` & `pool.get_mut(h) -> Option[inout T]`**: Explicit recoverable lookup returning `None` when `h` has been destroyed.
4. **Restricted Role of Non-Generational `Coord32`:**
   - Generation-free `Coord32` (`slot & CAPACITY_MASK`) is **not** a general mutable handle; it is permitted strictly inside **append-only / sealed $2^k$-capacity slabs (`SealedPool[T, Cap2K]`)** that expose no `destroy` operation, so temporal ABA reuse cannot occur.
   - *Spectre Scope Accuracy:* On sealed $2^k$ slabs, `slot & CAPACITY_MASK` provides a branchless **per-load Spectre-v1 spatial bounds mitigation** for that array access. It is **not** a language-wide proof against speculative side-channels across generational checks or general branches.

---

## 4. Laminar Escape Strata (`LS-UCA` — Research Lowering Architecture)

While the Stage-0 C11 backend lowers locals to standard C stack frames and explicit `arena`/`topology` structs, the target native memory architecture (`LS-UCA`) routes allocations across four compile-time escape strata:
- **Stratum 0 (Loop-Rewound Scratch Stack):** Non-escaping loop-body temporaries bump-allocate on a dedicated thread scratch cursor and reset to the loop-entry watermark at each iteration back-edge (bounding loop temporary memory to one iteration while loop-carried accumulators live in the parent Stratum).
- **Stratum 1 (Destination-Passing Style `DPS`):** Aggregate-returning functions write results into a caller-supplied `StratumCursor (ptr, limit)` rather than heap-allocating and copying on return.
- **Stratum 2 (Perceus In-Place Slot Reuse):** Consuming an `iso` value and returning a same-sized typestate/variant transition (`e@Funded(...)`) mutates changed fields in place.
- **Stratum 3 (Explicit `Columnar` & `Topology` Slabs):** Caller-sized static slabs in `@profile(freestanding)` or fallible `T ! AllocErr` slabs in `@profile(systems)`.

---

## 5. Non-Memory Security Laws: No-UB, `secret` Taint & OCap Imports

1. **No-UB in Safe Code (`Freeze 0.1` Law):** Signed and unsigned integer `+`, `-`, `*` check overflow deterministically unless explicit wrapping (`+%`, `-%`, `*%`) or saturating (`+|`, `-|`) operators are used; all slice indexing checks bounds unless proven redundant by a dominating `must` / `require` linear inequality.
2. **Constant-Time `secret` Discipline (`Freeze 0.1` Source Gate + Backend Research Goal):**
   - *Implemented Today (`prototype/bck_ll1.py`):* Branching (`when`, `if`, `must`, `match`, `while`) on a `secret`-tainted variable raises `E_SECRET_BRANCH`.
   - *Required Backend Research Goal:* Because optimizing backends (C compilers and LLVM/SSA passes) routinely rewrite branchless `select` expressions back into conditional jumps or emit variable-latency `DIV` instructions, full `secret` soundness requires a **Stage-3 Constant-Latency ISA Whitelist + Volatile Scope-Exit Zeroization** verified by an automated machine-code disassembly test corpus.
3. **Explicit Capability Authority (`using [...]`):** Zero ambient file, network, clock, or FFI authority exists in safe modules; transitive packages cannot escalate beyond the capabilities passed by their caller.
