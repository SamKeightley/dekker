# Normative Design Spec: First-Principles Memory Architecture (`M1`–`M24`)

> [← Implementation Plan](../IMPLEMENTATION_PLAN.md) · [Types & Memory Reference](../reference/types-and-memory.md) · [Effects & Concurrency](../reference/effects-and-concurrency.md)

This document defines the exact compiler data structures, type-system rules, diagnostic codes, and runtime contracts for Dekker's **Phase 2 first-principles memory engine** so `dekker0`, `dekker1`, and `poc/dekker_region.h` remain 100% consistent.

---

## 1. `M1` — Structural Effect Split (`S+` vs. `S-`), `ProvenId<R>` & `r[id].Col` (`P2.1`)

### 1.1 Effect Lattice
Replace the single 3-level `ColumnAccess` enum with a 4-level ordered lattice:

$$\emptyset \sqsubset \text{Read} \sqsubset \text{Write} \sqsubset \text{Spawn}\ (S^+) \sqsubset \text{Destroy}\ (S^-)$$

- `r.Spawn(...)`, `r.TrySpawn(...)` emit `ColumnEffect { region: R, column: "*", access: Spawn }`.
- `r.Destroy(id)`, `r.Compact(...)` emit `ColumnEffect { region: R, column: "*", access: Destroy }`.
- **Conflict rule (`DK-E501`):** Both `Spawn` and `Destroy` conflict with any concurrent access (`Read`, `Write`, `Spawn`, `Destroy`) on the same region `R` inside `parallel` or `pipeline` waves.

### 1.2 Flow-Sensitive `ProvenId<R>` Promotion
Inside any function body, the compiler maintains a flow-sensitive set `proven_handles: BTreeMap<VarName, RegionName>`:
1. **Introduction:**
   - `var id = r.Spawn();` inserts `(id, R)` into `proven_handles` (note: `r.TrySpawn()` returns `Id<R>?` and promotes the unwrapped binding inside `if (r.TrySpawn() is some var id)`).
   - `if (r.TryGet(id, out var e)) { ... }` inserts `(id, R)` inside the live branch.
   - `if (!r.TryGet(id, out var e)) { return ...; }` inserts `(id, R)` for statements following the early exit.
   - A `region` declared `[Monotonic]` promotes **every** `Id<R>` value to `ProvenId<R>` automatically (zero `Destroy` exists on `R`).
2. **Invalidation (Soundness Invariant):**
   - Any statement or callee with inferred effect `Destroy(R)` (`S-(R)`) immediately clears all entries for `R` from `proven_handles`.
   - Reassignment of variable `id` (`id = ...`) clears `id` unless the RHS is itself a `ProvenId<R>`.
   - Entering a loop body (`while`, `for`, `foreach`) clears handles for any region `R` that has `Destroy(R)` anywhere inside the loop body.

### 1.3 Direct Ergonomic Access `r[id].Col` (`E3`)
- **Grammar:** `Postfix ::= ... | "[" Expr "]" "." Ident` (disambiguated cleanly from bit-indexing `intExpr[bit]` by receiver type: `Region` vs. `Int`).
- **Typing rule:**
  - Valid iff receiver has type `Region(R)` and index has type `Id<R>` that is currently in `proven_handles` for `R` (or `R` is `[Monotonic]`).
  - If `id` is not proven live, emit **`DK-E314`** (`handle cannot be indexed directly because region R may destroy slots in this scope; use r.TryGet(id, out var e) or r.Get(id)?.Col`).
  - Writes `r[id].Col = val;` also require mutable `r` (rejecting `in R` with `DK-E306`).
- **Lowering (1 instruction):** Emits direct unchecked `dk_R_get_Col(r, dk_id_slot(id))` / `col_Col[id & 0x3FFFFFu]`—**0 epoch checks, 0 liveness bit checks, 0 branches**.

---

## 2. `M2` — Relational Quiescent Compaction & `[StrictEpoch]` (`P2.3`, `P2.4`)

### 2.1 `[StrictEpoch]` Slot Retirement (`P02`)
- Packed `DkId`: bits `[21:0]` = 22-bit slot index, bits `[31:22]` = 10-bit generation epoch (`1..=1023`, `0` reserved for `DK_ID_NONE`).
- On `dk_region_destroy(p, id)`:
  - If `p->generations[slot] == 1023u`, mark `slot` in `p->retired` bitset, increment `p->retired_count`, and **do not** set the free bit in `summary_l1`/`summary_l2`.
  - Otherwise increment `p->generations[slot] += 1u` and mark slot available in `summary_l1`/`summary_l2`.
- Result: ABA epoch wraparound is mathematically impossible in safe code.

### 2.2 Quiescence Verification & `r.Compact(ref dep1, ...)`
- **Static Quiescence Rule (`DK-E503`):** `r.Compact(...)` is valid iff no local variable of type `Id<R>`, `Id<R>?`, or `Cursor<R>` is live *after* the `Compact` call in the current function (and `Compact` cannot run inside a `parallel` block or `foreach` loop over `R` or any dependent region).
- **Runtime Algorithm (`dk_region_compact`):**
  1. Allocate/borrow `uint32_t scratch_remap[p->capacity]`.
  2. Walk live slots `0..high_water_word` in ascending order; assign `new_slot = 0, 1, ..., live_count - 1`, setting `scratch_remap[old_slot] = new_slot` (and `UINT32_MAX` for dead/retired slots) while `p->generations` still holds pre-compaction epochs.
  3. For every dependent foreign-key column `(dep_plane, col_idx)` passed by `ref`:
     - Walk live slots `s` of `dep_plane`; read `DkId h = col[s]`.
     - If `h != DK_ID_NONE` and `old_slot < p->capacity` and `scratch_remap[old_slot] != UINT32_MAX` and `dk_id_epoch(h) == p->generations[old_slot]`, rewrite `col[s] = dk_id_make(scratch_remap[old_slot], 1u)`.
     - Otherwise rewrite `col[s] = DK_ID_NONE`.
  4. Compact every column (including all 3 `[Tmr]` replica banks) in ascending order (`new_slot <= old_slot` guarantees zero overlap hazards).
  5. Rebuild `liveness` (`[0..live_count)` all 1s), clear `retired` (`retired_count = 0`), reset `generations[0..capacity)` to `1u`, update `high_water_word = ceil(live_count / 64)`, and rebuild `summary_l1`/`summary_l2`.

---

## 3. `M3`, `M4`, `M5`, `M11` — Relational Ownership, CoW & Chunked Children (`P2.5`, `P2.6`)

- **`DK-E502` (Mutable Region Aliasing):** Reject any call `F(r, r)` where the same local/parameter region variable is passed to two parameters of `F` and at least one of those parameters is mutable (not `in`). Prevents C23 `restrict` UB by construction.
- **Affine `OwnedId<R>` (`DK-E315` / `DK-E316`):** Acquired via `r.AcquireOwned() -> OwnedId<R>` (or `TryAcquireOwned() -> OwnedId<R>?`), consumed by `move id` into a channel/function or `r.Release(move id)`. Use after `move` emits `DK-E315`; scope exit without move/release emits `DK-E316`.
- **`[CascadeFrom(Parent)]` (`M3`):** On `child.SweepOrphans(in parent)` (or automatically at `pipeline` wave boundaries when `S-(Parent)` occurred in the preceding wave), tests `(parent.liveness[slot >> 6] >> (slot & 63)) & 1 && parent.generations[slot] == epoch` and clears dead child bits in $O(N/64)$ vectorized time.
- **`[Snapshot]` (`M4`):** A `snapshot(r) { ... }` block clones only columns in `WriteMask(body)` into shadow slabs, sharing 100% of `ReadMask`-only column pointers verbatim; commit swaps column base pointers atomically in $O(\text{written\_cols})$, rollback drops shadows in $O(1)$.
- **`ChunkRange<R>` (`M5`):** Fixed-stride (8-slot / 64-byte) bucketed child spans eliminating `NextStmt`/`NextArg` linked-list columns and `u32.MaxValue` null sentinels.

---

## 4. Diagnostic Code Reservations (Phase 2)

| Code | Trigger |
| :--- | :--- |
| `DK-E314` | Direct `r[id].Col` access on handle not proven live (`S-(R)` possible) |
| `DK-E315` | Use of affine `OwnedId<R>` or `OwnedRegion` after `move` |
| `DK-E316` | Affine `OwnedId<R>` or `OwnedRegion` dropped without `Release` / `move` |
| `DK-E502` | Passing the same mutable region variable to multiple parameters in one call |
| `DK-E503` | Non-quiescent `r.Compact(...)` while live `Id<R>` / cursor escapes across call |
