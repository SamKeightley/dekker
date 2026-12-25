# Normative Design Spec: Tier-1 SoA SSA Low-Level IR (`dekker1/src/lir.dk`)

> [← Implementation Plan](../IMPLEMENTATION_PLAN.md) · [Codegen Backends](../toolchain/backends.md)

To self-compile `dekker1` directly to x86-64, ARM64, and WASM32 without an external C compiler (`Phase 5 / Milestone M4`), Tier-1 codegen must NOT emit raw machine bytes straight from the AST. Instead, `dekker1` lowers typed `DIR` through a compact, target-independent **SoA SSA Low-Level IR (`LIR`)**.

---

## 1. Pipeline Overview

```text
.dk source ─► lexer.dk (SIMD) ─► parser.dk ─► dir.dk (typed DIR + effects)
                                                    │
                                                    ▼
                                              lir.dk (SoA SSA LIR + B3 reachability)
                                                    │
                                                    ▼
                                              opt.dk (constfold, DCE, CSE, LICM, U4/U5/U8)
                                                    │
                                                    ▼
                                            regalloc.dk (Linear Scan + U2 [RegCall])
                                                    │
                        ┌───────────────────────────┼───────────────────────────┐
                        ▼                           ▼                           ▼
                 emit_x64.dk                 emit_arm64.dk                emit_wasm.dk
            (obj_elf.dk / obj_pe.dk)    (obj_macho.dk / obj_elf.dk)       (.wasm module)
```

---

## 2. Flat SoA LIR Regions (`zero malloc`, 100% Native Dekker)

Every LIR entity is stored in a `[Monotonic]` SoA `region` indexed by compact 32-bit `u32` IDs:

```dekker
enum LirType : u8 {
    Void = 0,
    I8, I16, I32, I64,
    F32, F64,
    Ptr,            // 64-bit native address (region base, col ptr, stack slot)
}

enum LirOp : u8 {
    // Constants & Moves
    ConstInt = 1, ConstFloat, ConstAddr, Copy, Phi,
    // Integer ALU (with trap flag bit for Law 8 checked vs wrap/sat)
    Add, Sub, Mul, SDiv, UDiv, SRem, URem,
    AddTrap, SubTrap, MulTrap, SDivTrap, UDivTrap,
    And, Or, Xor, Shl, LShr, AShr, Neg, Not,
    // Float ALU (SSE2 / NEON)
    FAdd, FSub, FMul, FDiv, FNeg,
    // Conversions & Bit Ops
    ZExt, SExt, Trunc, IntToFloat, FloatToInt, BExtr,
    // Comparisons (produce 0/1 in I8/I64)
    ICmpEq, ICmpNe, ICmpSLt, ICmpSLe, ICmpULt, ICmpULe,
    FCmpEq, FCmpNe, FCmpLt, FCmpLe,
    // Memory (guaranteed noalias tag carried from DIR!)
    StackAlloc, Load, Store, StoreNT,   // StoreNT = U1 non-temporal streaming store
    // Control Flow & Calls
    Br, CondBr, Switch, Call, CallReg, Ret, Trap,
}

[Monotonic]
region LirFns[8_192] {
    TextId Name;
    u32 BlockFirst;
    u32 BlockCount;
    u32 ParamCount;
    u32 FrameBytes;
    u8 AbiKind;         // 0 = SysV/Win64 external, 1 = U2 bespoke [RegCall]
    u8 Reachable;       // B3 dead-function stripping bit
}

[Monotonic]
region LirBlocks[65_536] {
    u32 FnId;
    u32 InstFirst;
    u32 InstCount;
    u32 PredFirst;
    u32 PredCount;
    u32 LoopDepth;      // Used by regalloc spill weighting & LICM
}

[Monotonic]
region LirInsts[524_288] {
    LirOp Op;
    LirType Ty;
    u32 SrcA;           // Virtual register / SSA value ID (or constant payload lo)
    u32 SrcB;           // Virtual register / SSA value ID (or constant payload hi)
    u32 Extra;          // Block target / call symbol / noalias column group ID
    u32 Line;           // Source line for DWARF / CodeView / S5 breadcrumbs
    u8 PhysReg;         // Assigned by regalloc.dk (255 = spilled)
    u32 SpillOff;       // Stack frame offset if spilled
}
```

---

## 3. Core Dekker Lowering Contracts

| Dekker Construct | LIR Lowering |
| :--- | :--- |
| **`region` column read (`ProvenId` / `M1`)** | Single `Load` from `col_base + (slot << log2(elem_size))` with `noalias` column ID. |
| **`region` `TryGet(id, out var e)`** | Bounds compare + liveness bit test + 10-bit epoch compare (`CondBr` to cold miss block). |
| **`foreach (var e in r)`** | Dual-path loop over `liveness[w]`: full `0xFFFF_FFFF_FFFF_FFFF` words enter an unbranched 64-slot inner loop; sparse words loop via `TZCNT`/`CTZ`. |
| **`T?` (`Id<R>?` vs scalar)** | `Id<R>?` lowers to a single `I32` with `0` niche; scalar `T?` lowers to two SSA scalar values `(is_some: I8, val: T)` in registers (zero struct stack traffic!). |
| **`T ! E` (`?` propagation)** | Returns `(is_ok: I8, payload: T/E)` directly in register pair (`RAX`/`RDX` on x64, `X0`/`X1` on ARM64)—zero `.eh_frame` unwind tables (`B2`). |
| **`Arena.Scratch(N)` & `Text`** | Calls minimal zero-C native runtime (`rt_linux_x64.dk` / `rt_win64.dk` / `rt_arm64.dk`) backed directly by `mmap` / `VirtualAlloc`. |
| **Overflow traps (`AddTrap`, etc.)** | Single `jo`/`jc` branch to a shared 2–5 byte cold trap stub (`B7`) encoding an `S5` crash breadcrumb (line + trap code). Elided to plain `Add` when `ProvenOps` (`U5`) certifies safety. |

---

## 4. Target Size & Speed Budgets (`C1`–`C8`, `B1`–`B8`)

- **Clean Tier-1 compile speed:** $\ge 500{,}000\text{ LOC/sec}$ (parallel per-file front-end + linear-scan regalloc + direct in-memory PE/ELF/Mach-O emission).
- **Hello World binary size:** $\le 8\text{ KiB}$ static ELF64 (Linux), $\le 12\text{ KiB}$ PE32+ (Windows).
- **Self-hosted `dekker1` Tier-1 binary:** $\le 1.5\text{ MiB}$, achieving bit-exact 3-stage fixpoint `sha256(dekker2) == sha256(dekker3)`.
