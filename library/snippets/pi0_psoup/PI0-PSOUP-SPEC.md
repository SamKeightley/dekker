# Pi0 (`.psoup`) — Primordial Silicon Proof-Soup Grammar & Upward Condensation Spec

**Status:** Executable Prototype & Formal Kernel Specification  
**Role in Stack:** Stratum 0 (CPU ISA) -> Stratum 1 (`NativeThunk` Block Molecules) -> Stratum 2 (`DIR` / `BCAST`) -> Stratum 3 (ISO C11/C23 `dekker cc` & Dekker `.dk`)

---

## 1. Core Design Premise

Instead of assuming high-level compiler IR passes preserve memory bounds, constant-time `secret` discipline, stack depth, and C Undefined Behavior (UB) semantics down to machine code, `Pi0` (`.psoup`) defines ground-truth hardware transitions at the ISA level as a **Chemical Abstract Machine (CHAM) over Bit-Vector Separation Logic**.

Machine state at any instruction boundary is a commuting multiset ("soup") of disjoint silicon resource droplets joined by the separating conjunction `&*`:

```text
Soup ::= Droplet ( "&*" Droplet )*


Because droplets joined by &* occupy physically disjoint resources (distinct registers, status flags, or non-overlapping CompCert (BlockId, Offset, Width) slices), instructions react locally on their consumed droplets while leaving all untouched caller state invariant by construction (the Separation Logic Frame Rule).

2. Formal k=1 LL(1) .psoup Grammar (EBNF)
EBNF
PsoupFile    ::= ( IsaHeader | RuleDecl )* EOF
IsaHeader    ::= "isa" IDENT "{" ( "pinned" ":" "[" IdentList "]" | "flags" ":" "[" IdentList "]" )* "}"

RuleDecl     ::= "rule" IDENT "(" ParamList? ")" "{"
                   "opcode_class" ":" IDENT
                   "consume"      ":" DropletList
                   "guards"       ":" GuardList
                   "produce"      ":" DropletList
                   "physics"      ":" PhysicsSpec
                 "}"

DropletList  ::= "empty" | Droplet ( "&*" Droplet )*
Droplet      ::= "reg"  "(" Operand ":" Width "==" SymId ")"
               | "ptr"  "(" Operand ":" "block" "(" SymId "," OffsetExpr ")" ")"
               | "flag" "(" FlagName "==" Expr ")"
               | "mem"  "(" SymId "," OffsetExpr "," Width "," Perm "==" SymId ")"
               | "fuel" "(" Operand ">=" Expr ")"

GuardList    ::= "none" | Guard ( "," Guard )*
Guard        ::= "ct_public" "(" Operand ")"
               | "no_pinned_write" "(" Operand ")"
               | "pow2_mask" "(" Operand ")"
               | "non_zero" "(" Expr ")"
               | "no_sdiv_overflow" "(" Expr "," Expr ")"
               | "no_sadd_overflow" "(" Expr "," Expr ")"
               | "no_ssub_overflow" "(" Expr "," Expr ")"
               | "no_smul_overflow" "(" Expr "," Expr ")"

PhysicsSpec  ::= "{"
                   "cyc"      ":" INT ","
                   "stack"    ":" SIGNED_INT ","
                   "ct_safe"  ":" BOOL ","
                   "rfo_free" ":" BOOL
                 "}"

3. Upward Condensation Laws (Stratum 0 -> Stratum 3)

Sequential Cancellation (I1 ; I2): If I1 produces reg(eax : bv32 == V1) and I2 consumes reg(eax : bv32 == X), X unifies symbolically with V1 and the intermediate register state vanishes from the external block summary.

Taint Join & Hardware Sink Rejection: Every symbolic value carries a lattice label in {Public, Secret}. Pure bitwise/arithmetic ops propagate join(L_a, L_b). Any rule with ct_safe: false (such as variable-time idiv_r32) or ct_public(operand) (branch conditions and memory index registers) rejects Secret inputs at Stratum 0 (E_SECRET_ISA_LEAK).

Trap Discharge vs. C11 UB Proof Bubbling:

Arithmetic rules (add_r32_r32, sub_r32_r32, imul_r32_r32) record signed overflow predicates in flag(OF == sadd_ovf32(X, Y)).

If followed immediately by jo_cold_trap, runtime UB is converted into a deterministic cold trap, and if caller QF_LIA / interval bounds prove sadd_ovf32(X, Y) == false, the engine marks jo_cold_trap Elidable (U5).

Under dekker cc (ISO C11 mode), if signed arithmetic produces an overflow expression that reaches return or memory store without either an interval proof or a jo_cold_trap guard, condensation surfaces an explicit Undischarged C11 UB Obligation (C11_SIGNED_OVERFLOW_UB).

Volatile Secret Wipe Accounting: Stack or scratch slots stained with Secret taint add a secret_dirty(blk, off) debt to the soup; only vzero_volatile_m256 (or mov_zero_volatile_m32) clears that debt before ret (E_UNWIPED_SECRET_SLOT).

Physics Envelope Accumulation: Nominal cycles sum along straight-line paths (cyc), stack deltas track frame depth and require stack_delta == 0 at ret, modified destination registers union into a 64-bit clobber_mask (driving U2 zero-spill calls), and write-only columns flag U1 vmovntps eligibility.
