# 15 — `BCAST` 128-Bit RVSDG Intermediate Representation (Stage-B Research Design)

← [14 — Second-Class Borrows, Compression & Read Views](./14-DUAL-FLAVOUR-COGNITIVE-COMPRESSION.md) · `Index` (`./INDEX.md`) · Next: `16 — Master Implementation Plan →` (`./16-MASTER-IMPLEMENTATION-PLAN.md`)

---

## 1. Status & Role After the Stage-A C11 Backend

> **Implementation Status:** `BCAST` is an **unimplemented Stage-B middle-end IR design**, scheduled *after* the `Freeze 0.1/0.2` AST checker and Stage-A boring C11 backend run end-to-end. It specifies how a future self-hosted native compiler can represent structured control flow, linear effects, and generational `Link[T @G]` operations in cache-dense 16-byte records without depending on LLVM.

---

## 2. Proposed 16-Byte (`128-Bit`) RVSDG Node Layout (`4 Nodes / 64B Cache Line`)

```text
 0                   1                   2                   3
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|   opcode (8)  |str|mod| flags |          type_id (16)         |  Bytes 0..3
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                     in_a / sym_or_const_id (32)               |  Bytes 4..7
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                     in_b / region_start_idx (32)              |  Bytes 8..11
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                     in_c / packed_src_span (32)               |  Bytes 12..15
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

- **`opcode` (`u8`):** 32 orthogonal RVSDG opcodes across 6 families.
- **`flags` (`u8`):** Escape Stratum (`S0..S3`), parameter mode (`in`, `inout`, `iso`, `secret`), and region purity bit.
- **`type_id` (`u16`):** Deduplicated module Type Intern Table index `(byte_size, align, unit_vec_id, brand_id)`.
- **`in_a`, `in_b`, `in_c` (`3 x u32`):** Three inline operand indices supporting ternary operations (`FMA`, `SELECT`, `LINK_STORE`).

---

## 3. Reconciled 32-Opcode Algebra (Aligned with Generational `Link[T @G]` & `break`/`continue`)

| Family | Opcodes (`32` Total) | Semantic Role |
| :--- | :--- | :--- |
| **0. Terminals & Holes (4)** | `CONST`, `PARAM`, `SYM_REF`, `HOLE` | Literals, `in`/`inout`/`iso`/`secret` ports, BLAKE3 symbol refs, and `??` synthesis holes. |
| **1. Pure Value Algebra (9)** | `ADD`, `SUB`, `MUL`, `DIV`, `FMA`, `BIT_LOGIC`, `CMP`, `SELECT`, `GRAD` | Checked/wrapping arithmetic, comparisons, branchless `SELECT`, and research reverse-mode `GRAD` over pure regions. |
| **2. Aggregates & Links (6)** | `PACK`, `FIELD`, `MORPH_STATE`, `LINK_TRAP_OP`, `LINK_OPT_GET`, `DIACHRONIC` | `LINK_TRAP_OP` lowers `~>` (bounds + generation check $\to$ deterministic trap on mismatch); `LINK_OPT_GET` lowers `pool.get` $\to$ `Option`; `DIACHRONIC` is reserved for `morph` lenses. |
| **3. Structured Regions (6)** | `GAMMA`, `THETA`, `OMEGA_SIMD`, `PAR_NURSERY`, `STRATUM`, `FN_REGION` | `GAMMA` (`when`/`match`), `THETA` (`for`/`repeat` loops carrying structured `break`/`continue` exit predicates), `OMEGA_SIMD` (`Columnar` loops), `PAR_NURSERY` (`par`). |
| **4. Guards & Exits (4)** | `MUST`, `FAIL_RET`, `CONTRACT`, `FORK_LAW` | `MUST` (`QF_LIA` guard), `FAIL_RET` (`return` / `fail`), `CONTRACT` (`require`/`ensure`), `FORK_LAW` (external CEGIS witness). |
| **5. Effects & Rollbacks (3)** | `EFF_CALL`, `HANDLE`, `COMPENSATE` | Threads explicit linear state edges ($\sigma_0 \to \sigma_1$) for `using [...]` capability calls, `handle` mocks, and Saga rollbacks. |
