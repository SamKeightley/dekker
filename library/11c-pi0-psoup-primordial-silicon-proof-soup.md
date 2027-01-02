# **14 \- Spec 11: Pi0 (.psoup) Primordial Silicon Proof-Soup & Upward CHAM Condensation Engine**

## **1\. Architectural Motivation: Why Proofs Must Bubble Upward from Silicon**

Conventional verified toolchains operate exclusively **top-down**: source-level contracts are proved over an abstract high-level AST and then handed down to unverified lowering, instruction-selection, and register-allocation passes that can silently introduce variable-latency instructions on cryptographic secrets, defensive stack spills, or pointer-provenance drift.

**Pi0 (`.psoup`)** inverts that flow by grounding verification at **Stratum 0 (the CPU ISA)** using a **Chemical Abstract Machine (CHAM) over Bit-Vector Separation Logic**:

* Machine state at any clock edge is modeled as a commuting multiset ("soup") of disjoint silicon resource droplets joined by the separating conjunction `&*`.  
* Because droplets joined by `&*` occupy physically non-overlapping resources (distinct registers, ALU flags, or disjoint CompCert `(BlockId, Offset, Width)` byte slices), each instruction reacts locally on only the droplets it consumes and produces, leaving all surrounding caller state untouched by construction (the Separation Logic Frame Rule).  
* Sequential instructions cancel transient intermediate droplets algebraically, condensing raw machine instructions upward into **Block Molecules (Stratum 1\)**, **Canonical `DIR` / `BCAST` Contracts (Stratum 2\)**, and **ISO C11 (`dekker cc`) / Dekker (`.dk`) Surface Semantics (Stratum 3\)**.

## **2\. Four-Stratum Upward Condensation Hierarchy**

Nominal cycle figures and static elision behavior vary by target microarchitecture (such as Zen 5, Lion Cove, or Apple M-series) and caller interval context.

| Stratum | Representation | What Lives in the Soup | Hardware Facts Bubbled Upward |
| :---- | :---- | :---- | :---- |
| **Stratum 3: Surface Docking** | ISO C11/C23 (`dekker cc`) & Dekker (`.dk`) | C pointers (`T * restrict`), signed C math, Dekker `region`, `Id[R]`, `service`/`provide`. | Docks C11 Undefined Behavior obligations (signed overflow, div-by-zero, OOB) and Dekker `require`/`ensure` contracts onto condensed capsules. |
| **Stratum 2: Canonical Core** | `DIR` / `BCAST` RVSDG (`16B` nodes) | `ProvenCoord`, `GenHandle`, `(R, W, S+, S-)` column masks, linear state edges. | Loop invariants (`THETA`) and branches (`GAMMA`) fold block molecules into function-level WCET, `MaxStackBytes`, and `T ! E` contracts. |
| **Stratum 1: Block Molecules** | Tier-1 `LIR` & `Pi0CondensedSummary` (`64B`) | Condensed basic-block transitions, `KnownBits` intervals, Carry-Flag (`CF=1`) error exits. | Exact 64-bit register clobber bitmasks (`U2`), verified stack frame depth, `secret` constant-time cleanliness, RFO streaming store flags (`U1`), and `U5` elidable branches. |
| **Stratum 0: Primordial Soup** | **Pi0 (`.psoup`)** ISA Reaction Catalog | Fixed bit-vectors (`bv8..bv512`), `CF`/`OF`/`ZF`, `(blk, off, width, perm)` slices, taint tags. | Ground-truth silicon semantics for every emitted x86-64 / ARM64 opcode. |

## **3\. Declarative `k=1` LL(1) `.psoup` Grammar & 30-Rule x86-64 Kernel**

The `.psoup` catalog parses in single-pass linear `O(N)` time with zero backtracking:

```
PsoupFile ::= IsaHeader RuleDecl* EOF
IsaHeader ::= "isa" IDENT "{" "pinned" ":" "[" IdentList "]" "flags" ":" "[" IdentList "]" "}"
RuleDecl  ::= "rule" IDENT "(" ParamList? ")" "{"
                "op"       ":" IDENT ","
                "cyc"      ":" INT ","
                "stack"    ":" SIGNED_INT ","
                "ct_safe"  ":" BOOL ","
                "rfo_free" ":" BOOL
              "}"
```

### **The Four Core Instruction Families in `isa/x86_64_core.psoup` (30 Rules)**

* **Scalar & Masked-Coordinate Memory (6 Rules)**: `mov_r64_r64`, `mov_r32_imm`, `mov_r32_m32`, `mov_m32_r32`, `mov_r32_m32_idx`, `mov_zero_volatile_m32` — enforces CompCert `(BlockId, Offset)` provenance, rejects `Secret` base/index operands (`E_SECRET_ISA_LEAK`), requires `2^k - 1` masking on dynamic indices (`E_UNPROVEN_SPATIAL_IDX`), and clears dirty secret stack debt on volatile wipes.  
* **Checked & Constant-Time ALU (9 Rules)**: `add_r32_r32`, `sub_r32_r32`, `imul_r32_r32`, `idiv_r32`, `and_r32_imm`, `xor_r32_r32`, `shl_r32_imm`, `cmp_r32_r32`, `cmovcc_r32_r32` — tracks exact `OF`/`CF`/`ZF` bit-vector overflow equations, flags `idiv_r32` as `ct_safe: false`, recognizes `xor r, r` architectural zeroing/taint-clearing, and allows `Secret` predicates inside branchless `cmovcc`.  
* **256-Bit SoA SIMD & Non-Temporal Streaming (6 Rules)**: `vmovaps_ymm_m256_masked`, `vmovaps_m256_ymm`, `vmovntps_m256_ymm`, `vaddps_ymm`, `vmulps_ymm`, `vfmadd231ps_ymm` — confines vector accesses within power-of-two masked capacities and marks write-only streaming slabs (`rfo_free: true`, `U1`).  
* **Flags, Carry-Flag Error ABI, Cycle Fuel & Stack Frame (9 Rules)**: `clc`, `stc`, `jo_cold_trap`, `jc_cold_fail`, `sub_r15_fuel_jle`, `sub_rsp_imm`, `add_rsp_imm`, `vzero_volatile_m256`, `ret` — protects pinned executive registers (`r14` `CoreShard*` and `r15` cycle fuel), bounds un-yielded cycle windows (`<= 256` cycles), tracks `CF=1` value-error exits, verifies `rsp` balance at `ret`, and identifies proof-dead `jo`/`jc` guards (`U5`).

## **4\. Worked Condensation Trace: x86-64 Silicon \-\> ISO C11 (`step_counter`)**

Consider a standard ISO C11 function compiled via `dekker cc`:

```
int step_counter(int * restrict counter, int delta) {
    int next = *counter + delta;
    *counter = next;
    return next;
}
```

### **Condensed Stratum-1 Block Molecule**

Reacting `mov eax, [rdi]` \-\> `add eax, esi` \-\> `jo .L_cold_ovf` \-\> `mov [rdi], eax` \-\> `clc` \-\> `ret` cancels intermediate droplets and yields:

```
molecule @step_counter.bb0 {
    requires_soup:
        ptr(rdi : block(Blk_Counter, 0)) &*
        mem(Blk_Counter, 0, 4, RW == V0) &*
        reg(esi : bv32 == Delta)
    bubbled_obligation:
        not sadd_ovf32(V0, Delta)
    ensures_soup:
        mem(Blk_Counter, 0, 4, RW == (V0 + Delta)) &*
        reg(eax : bv32 == (V0 + Delta)) &*
        flag(CF == false)
    condensed_physics:
        cyc: 11, stack_peak: 0, clobber: {rax, eflags}, ct_clean: true
}
```

* **Unguarded C11 Mode**: If `jo .L_cold_ovf` is omitted and caller intervals are unbounded, `Pi0Condenser` bubbles `C11_SIGNED_OVERFLOW_UB: must prove not sadd_ovf32(V0, Delta)` straight up to the `dekker cc` typechecker.  
* **Bounded Proof-Elision Mode (`U5`)**: When caller interval facts (`V0 in [0, 10000]`, `Delta in [0, 100]`) hold, `sadd_ovf32` folds to `false` at Stratum 0—discharging the C11 UB obligation and marking `jo_cold_trap` **statically elidable**.  
* **Zero-Spill Caller Register Retention (`U2`)**: Because the condensed clobber mask is strictly `{rax, eflags}`, caller loops retain live values in `rcx`, `rdx`, `r8-r13`, and `ymm0-ymm15` across the call without defensive SysV/Win64 stack spills.

## **5\. 64-Byte C11 Binary Summary Capsule (`poc/pi0_thunk_summary.h`)**

Each `NativeThunk` cached in `DkStore` stores a single 64-byte cache-line-aligned `Pi0CondensedSummary` so upward hardware facts are computed once per function edit in `O(N)` linear time:

```
typedef struct Pi0CondensedSummary {
    _Alignas(64) uint64_t gp_clobber_mask;   /* 0x00: Exact modified GP registers (U2 RegCall) */
    uint64_t simd_clobber_mask;              /* 0x08: Exact modified YMM/ZMM/V registers */
    uint32_t nominal_wcet_cycles;            /* 0x10: Worst-case straight-line/body cycle sum */
    uint32_t fuel_checkpoint_max_delta;      /* 0x14: Must be <= 256 cycles for Menhir Pass 5 */
    uint32_t peak_stack_frame_bytes;         /* 0x18: Exact frame depth (feeds @isr MaxStack) */
    uint32_t assurance_flags;                /* 0x1C: CT_CLEAN | SECRET_WIPED | C11_UB_FREE ... */
    uint32_t undischarged_vc_count;          /* 0x20: 0 in --mode=release once SMT proves VCs */
    uint32_t elidable_guard_count;           /* 0x24: Number of `jo`/`jc` guards proven dead (U5) */
    uint64_t read_block_mask;                /* 0x28: Condensed Separation-Logic ReadMask */
    uint64_t write_block_mask;               /* 0x30: Condensed Separation-Logic WriteMask */
    uint64_t secret_taint_out_mask;          /* 0x38: Bitmask of return registers carrying `secret` */
} Pi0CondensedSummary;
```

## **6\. Verified Prototype Test Results (`dekker-pi0-psoup-prototype.zip`)**

All five automated verification suites in `tests/test_psoup_condense.py` pass alongside `gcc -std=c11 -Wall -Wextra -Werror`:

* **30-Rule Catalog & Pinned Register Guard**: Parses `isa/x86_64_core.psoup` and rejects writes to `r14`/`r15` with `E_PINNED_REG_CLOBBER`.  
* **C11 Signed Overflow Bubbling & `U5` Trap Deletion**: Surfaces `C11_SIGNED_OVERFLOW_UB` on unbounded C math and marks `jo_cold_trap` elidable under bounded intervals.  
* **Constant-Time `secret` & Volatile Wipe Gate**: Rejects `secret`\-indexed S-Box loads, `secret` branches (`cmp` \+ `jc`), and `secret` operands to variable-latency `idiv_r32` (`E_SECRET_ISA_LEAK`); rejects unwiped secret stack spills (`E_UNWIPED_SECRET_SLOT`); approves branchless `cmovcc` \+ `mov_zero_volatile_m32` \+ `xor eax, eax`.  
* **Spectre-Masked 256-Bit SoA FMA & Non-Temporal Streaming (`U1`)**: Verifies `and ecx, 127` coordinate masking before `vmovaps` \+ `vfmadd231ps` \+ `vmovntps`.  
* **ISO C11 64-Byte Cache-Line Header Verification**: Confirms `sizeof(Pi0CondensedSummary) == 64` and `_Alignof(Pi0CondensedSummary) == 64`.

