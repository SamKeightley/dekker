# Effects & Concurrency

> **Status:** Core (Implemented in `dekker-dir` and `dekker-c23`).

## 1. Column-Effect Lattice

Every function's memory footprint is inferred automatically as a set of `ColumnEffect` triples `(Region, Column, Access)`:

| Access Kind | Notation | Produced By |
|---|---|---|
| **Read** | `R(R.Col)` | Reading `cursor.Col` via `foreach`, `TryGet`, `TryGetAt`, or `query` |
| **Write** | `W(R.Col)` | Assigning `cursor.Col = ...` or compound-assigning `cursor.Col += ...` (adds both `R` and `W`) |
| **Structural** | `S(R)` | Calling `r.Spawn(...)` or `r.Destroy(id)` |

Effects propagate to a fixed point across the call graph, remapping generic `where P : has Schema` schema parameters back to the caller's concrete `Region` names.

## 2. Conflict Relation

Two effects $e_1 = (R_1, C_1, A_1)$ and $e_2 = (R_2, C_2, A_2)$ **conflict** if and only if $R_1 = R_2$ and:
1. $A_1 = \text{Struct}$ or $A_2 = \text{Struct}$, **or**
2. $C_1 = C_2$ and ($A_1 = \text{Write}$ or $A_2 = \text{Write}$).

Reads on the same column never conflict; writes to distinct columns of the same region never conflict.

## 3. `parallel` Race Checking (`DK-E501`)

For every `parallel { B_1; B_2; ...; B_k; }` block, `dekker-dir` checks all pairs $(i, j)$ with $i < j$. If any effect in $B_i$ conflicts with any effect in $B_j$, compilation fails with **`DK-E501`**.

## 4. Kahn Topological Wave Scheduling (`pipeline`)

For `pipeline Name(...) { S_0; S_1; ...; S_{n-1}; }`:
1. Compute the full transitive effect set $E(S_i)$ of each step.
2. Add a directed dependency edge $i \to j$ whenever $i < j$ and $E(S_i)$ conflicts with $E(S_j)$ (strictly preserving sequential semantics).
3. Partition nodes into level-synchronous **waves** via Kahn's algorithm. All steps in the same wave are proven mutually conflict-free and lock-free.

## 5. Zero-`S(R)` Static Epoch Elision

If a function (and all of its transitive callees) has **no `S(R)` structural effect** on region `R`, then `R` is **structurally frozen** throughout that function's execution: no slot can be destroyed or recycled while the function runs.

Once a handle `id` (not reassigned locally) passes `r.TryGet(id, out var a)` in a structurally frozen scope, subsequent `r.TryGet(id, out var b)` lookups on the same handle elide redundant bounds, liveness, and epoch checks in Tier 2 C23 codegen, reusing the validated slot index directly.
