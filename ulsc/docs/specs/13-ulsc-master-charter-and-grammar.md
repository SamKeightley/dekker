# **13 \- ULSC Master Charter, Recursive Fixed-Point Algebra & .ulsc Grammar**

## **1\. The Four Simultaneous Meanings of ULSC**

**ULSC** replaces the working placeholders (`CSC` / `Pi_0` / `.psoup`) with one permanent, collision-free four-letter systems identifier engineered to hold four exact technical meanings simultaneously—so every discipline interacting with the toolchain reads its own domain law directly out of the acronym:

| Reading Layer | Formal Expansion | Domain Governed | Concrete Artifact in ulsc-workspace v1.0 |
| :---- | :---- | :---- | :---- |
| **1\. Architectural Spine** | **U**nified **L**ogic **S**eparation **C**ore | Multi-skin semantic core separating human muscle-memory syntax from canonical meaning | `crates/ulsc-core` (`UlscNode`, `UlscArena`, 3-plane `BCAST`) |
| **2\. Recursive Fixed-Point Law** | **U**LSC **L**ocally **S**eparates & **C**ondenses | Compositional proof induction (`ULSC = Condense(ULSC &* ULSC)`) from 1 opcode up to whole modules | `UlscCapsule::compose(lhs, rhs)` associative monoid |
| **3\. Primordial Silicon Calculus** | **U**pward-**L**ifted **S**ilicon **C**alculus | Stratum-0 ISA bit-vector & status-wire droplets bubbling upward into Assembly ("Skin `-1`") and Core ops | `isa/x86_64_core.ulsc` & `crates/ulsc-condense` |
| **4\. Memory Topology** | **U**nboxed **L**aminar **S**trata **C**ore | Zero-GC, zero-lifetime-annotation (`'a`) deterministic memory strata (`S0..S3`) & masked coordinates | `crates/ulsc-infer` (`S0LoopScratch` .. `S3ColumnarPool`) |

## **2\. Why the Recursion in ULSC Is Mathematical, Not Just a Pun**

In classic Unix recursive acronyms (`GNU`, `YAML`, `WINE`), the self-reference is purely linguistic. In ULSC (ULSC Locally Separates & Condenses), the recursion states the exact structural fixed-point equation that allows verification to scale linearly (`O(N)`) to multi-million-line codebases without global SMT state explosion:

```
  Atomic ISA Instruction (.ulsc rule)  --->  64-Byte UlscCapsule
  Basic Block (A ; B)                  --->  UlscCapsule::compose(A, B)         -> 64-Byte UlscCapsule
  Branch / Loop (Gamma / Theta)        --->  UlscCapsule::join_loop(Body, Inv)  -> 64-Byte UlscCapsule
  Whole Function / NativeThunk         --->  UlscCapsule::compose(Pro, Body)    -> 64-Byte UlscCapsule
```

### **The Associative Condensation Monoid (`UlscCapsule::compose`)**

Every level of granularity condenses down to the **exact same 64-byte (`1 cache line`) algebraic object (`UlscCapsule`)** governed by dual bit-lattice laws:

* **Universal Safety Invariants (Bitwise `AND` Intersection):**
  * `ULSC_PROP_CONSTANT_TIME_CLEAN` (`1 << 0`)
  * `ULSC_PROP_SECRET_SLOTS_WIPED` (`1 << 1`)
  * `ULSC_PROP_C11_UB_FREE` (`1 << 2`)
  * `ULSC_PROP_STACK_BALANCED` (`1 << 3`)
  * `ULSC_PROP_PINNED_REGS_INTACT` (`1 << 4`)
    If **any** single hardware droplet inside a 10,000-instruction call tree touches a variable-time `idiv` on `secret` data or clobbers pinned `r14`/`r15`, bitwise `AND` strips that safety bit deterministically all the way up to the root `UlscCapsule`!
* **Resource & Footprint Envelopes (Bitwise `OR` Union / Additive / Max Semiring):**
  * `gp_clobber_mask = lhs.gp_clobber_mask | rhs.gp_clobber_mask` (drives zero-spill interprocedural register allocation).
  * `read_block_mask` / `write_block_mask` unioned across Separation-Logic (`&*`) block IDs.
  * `nominal_wcet_cycles = lhs.nominal_wcet_cycles + rhs.nominal_wcet_cycles`.
  * `peak_stack_frame_bytes = max(lhs.peak_stack_frame_bytes, rhs.peak_stack_frame_bytes)`.

Because `(A . B) . C == A . (B . C)` holds identically (verified in ulsc\_verifier\_suite.py Law 2 across left-folds, right-folds, and parallel balanced tree-folds), the compiler can condense basic blocks and functions in parallel across all CPU cores!

## **3\. Formal k=1 LL(1) EBNF Grammar for .ulsc Silicon Axiom Files**

Stratum-0 hardware semantics are never hidden inside opaque C++ compiler back-ends; they live in auditable, human-readable `.ulsc` catalog files (`isa/x86_64_core.ulsc`, `isa/aarch64_core.ulsc`) parsed in single-pass `O(N)` time with `k = 1` token lookahead:

```
UlscCatalog   ::= ArchDecl PinnedDecl FlagsDecl RuleDecl* EOF ;
ArchDecl      ::= "arch" IDENT NL ;
PinnedDecl    ::= "pinned" "[" IdentList "]" NL ;
FlagsDecl     ::= "flags"  "[" IdentList "]" NL ;

RuleDecl      ::= "rule" QualifiedId "(" IdentList? ")" "{" NL
                    ConsumeClause
                    ProduceClause
                    PhysicsClause
                  "}" NL ;

ConsumeClause ::= "consume:" DropletConj NL ;
ProduceClause ::= "produce:" DropletConj NL ;
PhysicsClause ::= "physics:" KeyVal+ NL ;

DropletConj   ::= DropletAtom ( "&*" DropletAtom )* ;
DropletAtom   ::= IDENT "(" DropletArgs ")" ;
KeyVal        ::= IDENT "=" ( INT | BOOL | IDENT ) ;
IdentList     ::= IDENT ( "," IDENT )* ;
QualifiedId   ::= IDENT ( "." IDENT )* ;
```

### **Reference Excerpt (`isa/x86_64_core.ulsc`)**

```
arch x86_64
pinned [r14, r15]
flags  [CF, OF, ZF, SF]

rule x64.and_mask_pow2(reg_idx, mask_imm) {
    consume: reg(reg_idx : bv32) &* flag(CF) &* flag(OF)
    produce: reg(reg_idx : bv32_masked) &* flag(CF == 0) &* flag(OF == 0)
    physics: cyc=1 uops=1 stack=0 ct_safe=true spectre_mask=true
}

rule x64.mov_load_sib_masked(dst, base, idx, scale) {
    consume: reg(base : ptr) &* reg(idx : bv32_masked) &* taint(base : Public) &* taint(idx : Public) &* mem(base, R)
    produce: reg(dst : bv32) &* mem(base, R)
    physics: cyc=4 uops=1 stack=0 ct_safe=true
}
```

## **4. Complete `ulsc-workspace` v1.0 Architecture & Multi-Language Docking Map**

```text
  [.bck LL(1)]   [.dek / .dk C#]   [.pyk Pythonic]   [.rsk Rust/ML]   [.c ISO C11/C23]
        \               \                 |                 /                /
        +---------------+-----------------+-----------------+----------------+
                                          |
                           Bidirectional Lenses (`ulsc-lens`)
                           + `.ulsci` Markov Contract Cones
                                          |
                                          v
        +--------------------------------------------------------------------+
        |  PLANE-0 UNIFIED LOGIC SEPARATION CORE (`ulsc-core`)               |
        |  - 16B `UlscNode` Structured RVSDG (4 nodes / 64B cache line)      |
        |  - `WordVec` Casing-Neutral Symbols & Abelian `UnitVec` Types      |
        |  - 5-Pass Capability & S0..S3 Stratum Inference (`ulsc-infer`)     |
        |  - Disjoint Access-Path & QF_LIA Dominator (`ulsc-verify`)         |
        |  - 7 Orthogonal PolicySwitches (`portable` <-> `roofline`)         |
        +--------------------------------------------------------------------+
                                          |
                    +---------------------+---------------------+
                    v                                           v
        `ulsc-codegen-c23` (Oracle)                 `ulsc-codegen-native` + `ulsc-condense`
        Freestanding ISO C11/C23                    Direct x86-64 Bytes + 64B `UlscCapsule`
        ASan / UBSan Parity Baseline                Skin `-1` Assembly Lens + 480B `ELF64`
```

### CLI Ergonomics (`ulsc`)

* `ulsc check <file.dek | file.pyk | file.bck | file.rsk>`: Runs lens parsing, 5-pass capability/stratum inference, disjoint access-path verification, and `QF_LIA` bounds analysis.
* `ulsc lens --to=dek|pyk|rsk|bck <file>`: Losslessly transcodes between human muscle-memory skins with byte-exact comment preservation (`TriviaSidecar`) and identical Plane-0 BCAST hash.
* `ulsc cone <symbol>` (`-> .ulsci`): Emits the minimal Markov Contract Blanket (pruning cold schema fields and expanding inferred `using [...]` effects).
* `ulsc view --skin=ulsc <symbol>`: Opens the "Glass-Elevator" Skin `-1` view showing raw machine bytes, Intel mnemonics, and the 64-byte `UlscCapsule` hardware physics proof.
* `ulsc condense --verify isa/x86_64_core.ulsc`: Validates `.ulsc` silicon droplet rules and associative `UlscCapsule` fixed-point laws.

## **5. Nomenclature Evolution & Collision Audit (Turns 8–12)**

During Milestone 3, Stratum-0 condensation used temporary working identifiers (`CSC`, `Pi_0`, `.psoup`). Before locking in a permanent 4-letter systems identifier in the lineage of `LLVM`, `RISC`, `MLIR`, and `SSA`, candidate names were audited against package registries, compiler literature, and formal algebraic fit:

* **Figurative / Domain Metaphor Candidates Retired (`BinJuice`, `Protolith`, `Gilgai`, `Chyma -> Prill`):** Rejected in favor of a self-documenting systems acronym suitable for file extensions (`.ulsc`, `.ulsci`), crate namespaces (`ulsc-*`), and CLI tooling (`ulsc`).
* **Non-Recursive Acronym Candidates Retired (`SLCA`, `USLA`, `SLPC`, `USPC`, `BVSC`):** Captured individual facets (Separation Logic, Upward Silicon, Bit-Vector) but missed the structural fixed-point recursion by which two condensed capsules compose into an identical 64-byte capsule.
* **Selected Fixed-Point Identifier — `ULSC`:** Uniquely encodes all four layers of the architecture simultaneously—**U**nified **L**ogic **S**eparation **C**ore (multi-skin spine), **U**LSC **L**ocally **S**eparates & **C**ondenses (`ULSC = Condense(ULSC &* ULSC)` associative 64-byte `UlscCapsule` monoid), **U**pward-**L**ifted **S**ilicon **C**alculus (Stratum-0 `.ulsc` rules), and **U**nboxed **L**aminar **S**trata **C**ore (`S0..S3` memory topology).
