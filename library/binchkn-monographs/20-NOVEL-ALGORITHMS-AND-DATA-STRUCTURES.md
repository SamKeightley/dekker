# 20 — Candidate Language-Aligned Data Structures & Research Algorithms

← [19 — 5-Ring Standard Library Specification](./19-STANDARD-LIBRARY-AUDIT-AND-DUAL-SPEC.md) · `Index` (`./INDEX.md`) · Next: `21 — Core Building Blocks & Honest Repository Map →` (`./21-ATOMIC-BUILDING-BLOCKS-AND-CODEBASE-MAP.md`)

---

## 1. Research Scope & Handle Distinction

Once Binchkn's `Freeze 0.2` checker and Stage-A/B backends are operational, its static invariants (`Columnar[T, N]` disjointness, generational `Link[T @G]` vs. sealed `SealedPool[T, Cap2K]`, `QF_LIA` `must` bounds, and `secret` rules) provide a clean testbed for seven specialized data structures and algorithms. *(All seven are **research designs to implement and benchmark**, not completed measurements.)*

| # | Candidate Structure / Algorithm | Required Invariant | Target Hypothesis to Benchmark |
| :-: | :--- | :--- | :--- |
| **1** | **Sealed SIMD Wavefront Graphs (`SWCG`)** | Immutable `SealedPool[Node, Cap2K]` (no `destroy`, so 32-bit `slot & MASK` needs no generation check) | Pack 16 neighbor indices per 512-bit vector for branchless masked `VPGATHERDD` BFS/shortest-path sweeps. *(Dynamic mutable graphs use generational `Link[Node @G]` instead.)* |
| **2** | **Dual-Watermark Scratch Divide & Conquer** | Scoped scratch `Arena` watermarks + caller destination buffer | Run recursive mergesort / BVH construction in $O(N)$ pre-sized scratch memory with zero per-level `malloc`/`free`. |
| **3** | **Dominator-Coalesced Wire Parsers** | `QF_LIA` difference-bound `must` pass | Coalesce sequential fixed-offset `must buf.len >= k` header checks into a single dominating entry bound check. |
| **4** | **Residual-Safe Diachronic `BPlusSlab`** | Per-page `schema_ver` tag + `ComposeDiachronicLens` + residual byte slab | Project older `v1` leaf records on read while writing split/dirty pages in `v2` without eager table downtime or rollback data loss. |
| **5** | **Constant-Time Scan `SecretMap[K, V, N]`** | `secret` branch/index ban + Stage-B CT ISA Whitelist | Branchless full-array SIMD `cmpeq` + bitwise select lookup avoiding data-dependent L1 cache-line timing leaks. |
| **6** | **Linear Slab-Batch SPSC / MPSC Queues** | `iso` ownership transfer of full fixed-capacity batch slabs | Transfer entire filled slabs across worker threads by `iso` handle without per-element atomic reference counting or epoch GC. |
| **7** | **Log-Space Checkpointed Loop Adjoints** | Pure `using []` bounded loops + research `grad` pass | Apply Griewank-Walther binomial checkpointing on scratch arenas so reverse-mode AD uses $O(\log_2 T)$ step snapshots. |
