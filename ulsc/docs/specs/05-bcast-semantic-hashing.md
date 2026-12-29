# **05 \- Binary Core Format (BCAST) & BLAKE3 Semantic Hashing**

## **1\. Why a Canonical Binary Semantic Format Changes Everything**

In traditional toolchains, text files are re-lexed, re-parsed, re-resolved, and re-verified from scratch whenever whitespace shifts, comments are edited, or a local variable is renamed. Worse, build caches (ccache, sccache) key off raw post-preprocessor text hashes—meaning changing a single doc comment or switching surface skins invalidates downstream compilation and formal verification caches.

BCAST (Binary Canonical Abstract Semantic Tree) decouples meaning from presentation at the binary wire level by splitting every module into three orthogonal, content-addressed planes:

* **Plane 0 — Pure Semantic RVSDG Stream (`SemanticHash`):** De Bruijn alpha-normalized Core instructions, types, capabilities, regions, effects, and refinement predicates. **Zero variable names, zero comments, zero skin artefacts.**
* **Plane 1 — Human Naming & Symbol Ledger (`SymbolHash`):** Maps internal De Bruijn slot indices and `SymbolId` handles to segmented Word-Vectors (`["ingest", "packet", "batch"]`) and FFI export strings.
* **Plane 2 — Anchored Trivia & Source Provenance Sidecar (`TriviaHash`):** Maps `NodeId` indices to docstrings, inline comments, paragraph breaks, and optional debug line-map deltas.

### **Immediate Engineering Payoffs**

* **Zero-Rebuild Renames & Comment Edits:** Editing docstrings, translating comments, renaming local variables (`cursor` \-\> `readOffset`), or viewing code in `.pyk` vs `.dek` leaves **Plane 0 (`SemanticHash`) 100% unchanged**—skipping codegen AND skipping SMT formal proof re-verification completely!
* **Sub-Millisecond Loading:** Arena-friendly flat-array binary layout loads directly via `mmap` with zero pointer chasing and zero text lexing.
* **Hallucination-Free AI / MCP Graph Mutations:** AI agents read and mutate typed BCAST subgraphs transactionally rather than splicing fragile regexes across text lines.

## **2\. Wire Container Layout (64-Byte Aligned Zero-Copy Header)**

Every `.csc` / `.bcast` artifact begins with a fixed 64-byte little-endian header aligned for direct SIMD/mmap ingestion:

```
Offset  Size  Field                  Description
------  ----  ---------------------  --------------------------------------------------------
0x00    8     Magic & Version        ASCII "BCAST\x00" + u16 Major.Minor (0x0001)
0x08    32    SemanticRootHash       BLAKE3-256 hash of Plane 0 (Alpha-Normalized Core DAG)
0x28    4     Plane0_Offset          64-byte aligned byte offset to Semantic Node Table
0x2C    4     Plane0_ByteLen         Exact byte length of Plane 0
0x30    4     Plane1_Offset          Byte offset to Word-Vector Naming Ledger
0x34    4     Plane1_ByteLen         Exact byte length of Plane 1
0x38    4     Plane2_Offset          Byte offset to Anchored Trivia & Provenance Table
0x3C    4     Plane2_ByteLen         Exact byte length of Plane 2
```

### **Flat Index-Addressed Node Arena (No Pointer Chasing)**

Inside Plane 0, AST/RVSDG nodes are stored in topological bottom-up postorder inside a contiguous array of compact 16-byte fixed cells (with variable-length operand lists stored in an adjacent `u32` operand tape):

```
struct BcastNodeCell {       // 16 bytes exact (4 cells per 64-byte CPU cache line)
    opcode:      u8,         // RVSDG / Type / Capability / Effect opcode (0x01..0xFE)
    cap_flags:   u8,         // Bitpacked Cap (Iso/Mut/Val/Tag) + Purity/Linearity flags
    type_idx:    u16,        // Interned canonical TypeTable index
    operand_0:   u32,        // Direct child NodeId, De Bruijn slot, or OperandTape start
    operand_1:   u32,        // Second child NodeId, arity count, or immediate u32 scalar
    dep_hash_lo: u32,        // Fast 32-bit Merkle tag for O(1) structural equality short-circuit
}
```

Because children always precede parents in postorder (`child_id < parent_id`), verification and codegen execute in a single forward linear memory sweep with maximum L1d hardware prefetch efficiency and zero recursive stack overflow risk.

## **3\. Merkle-DAG BLAKE3 Hashing Modulo Alpha-Equivalence**

Inspired by Unison's content-addressed definitions and extended for bare-metal systems types (Regions, Capabilities, Layouts), every top-level definition (Type, Trait Signature, Function, Constant) is identified by a **256-bit BLAKE3 Semantic Hash** computed deterministically as follows:

### **3.1 De Bruijn Alpha-Normalization Rules**

* **Parameters & Lexical Locals:** Replaced by canonical `(scope_depth: u16, binding_index: u16)` De Bruijn coordinates assigned strictly in deterministic evaluation order. For instance, `fn add(a: i32, b: i32) -> i32 { a + b }` and `def add(x: i32, y: i32) -> i32: return x + y` both encode to `(Param #0 Scalar.I32) (Param #1 Scalar.I32) -> (Add.Checked (Var #0) (Var #1))`.
* **Region Variables:** Scoped region names (`region Scratch` vs `region TempArena`) normalize to lexical region depth indices (`%reg_0`, `%reg_1`).
* **Effect Rows & Commutative Sets:** Effect rows (`effects ParseAbort, IoRead` vs `effects IoRead, ParseAbort`) and structural refinement conjunctions are sorted lexicographically by their dependencies' BLAKE3 hashes before hashing.
* **External Callees & Nominal Types:** Referenced NOT by fragile human module path strings, but by the **32-byte BLAKE3 SemanticRootHash** of the target definition! (Mutual recursion components are hashed canonically via Tarjan Strongly Connected Component canonical indexing.)
* **Literal Unit Normalization:** Surface syntactic sugar literals (`64.KiB`, `64 * KiB`, `65536`, `0x10000`) normalize to canonical typed bitvectors (`Const.USize(65536)`) in Plane 0, while preserving a display-hint nibble (`UnitHint::KiB`, `RadixHint::Hex`) in Plane 2 so human skins re-render `64.KiB` faithfully!

### **3.2 What Invalidates vs. Preserves Cache Proofs**

| Developer Edit Action | Plane 0 (SemanticHash) | Plane 1 (SymbolHash) | Plane 2 (TriviaHash) | Recompile / Re-Prove Needed? |
| :---- | :---- | :---- | :---- | :---- |
| Switch skin `.dek` \<-\> `.pyk` \<-\> `.rsk` | **UNCHANGED** | **UNCHANGED** | **UNCHANGED** | **NO (0 ms)** |
| Edit docstrings or inline comments | **UNCHANGED** | **UNCHANGED** | Updated | **NO (0 ms)** |
| Rename local variable or region label | **UNCHANGED** | Updated | **UNCHANGED** | **NO (0 ms)** |
| Rename public function (`Foo` \-\> `Bar`) | **UNCHANGED** | Updated | **UNCHANGED** | **NO (only debug symbol / FFI export table relinks!)** |
| Tighten `where` contract or change `mut` \-\> `iso` | Updated | **UNCHANGED** | **UNCHANGED** | **YES (only affected SCC subgraph)** |

## **4\. Formal Proof Ledger & Incremental Verification Cache**

Because Tier-2 SMT refinement verification (proving `where` pre/post-conditions and complex array index invariants) can take 5–50 ms per function on cold builds, BCAST pairs directly with an append-only **Proof Certificate Ledger (`.core/proofs.ledger`)**:

```
ProofEntry := {
    semantic_hash:   BLAKE3_256,       // Exact Plane 0 hash of the verified CoreFnDef
    verifier_ver:    u32,              // Core abstract-interpreter / SMT solver version
    obligations_cnt: u16,              // Number of refinement / bounds / generation checks
    discharged_mask: BitVec,           // Proof status per obligation (Proved / Elided)
    elidable_checks: List<NodeId>,     // Exact slice/handle operations proven safe to emit unchecked!
}
```

When a teammate pulls a repository or switches branches—regardless of which surface skin they use—every function whose `SemanticRootHash` already exists in `.core/proofs.ledger` immediately unlocks **proven bounds-check and generation-check elision** in 0 microseconds without re-running the SMT solver.

## **5\. Native AI / MCP Transactional Graph Protocol**

Current AI coding agents waste enormous token budgets reading raw text files, counting indentation spaces, hallucinating mismatched braces, and running slow text-patch retries. With BCAST exposed over a lightweight Model Context Protocol (MCP) Server (core-mcp), agents interact directly with semantic truth:

### **Core MCP Tool Primitives**

* **`csc.query_subgraph(symbol_or_hash, skin_view="compact")`:** Returns a token-minimal S-expression or preferred skin projection of a target function plus the exact signatures/contracts of its 1-hop dependencies.
* **`csc.apply_graph_tx(target_hash, patch_ops)`:** Applies atomic AST transformations (`ReplaceNode`, `WrapInRegion`, `PromoteCapability`, `RenameSymbolWordVec`).
  * Every transaction runs the Core Type, Region, Capability, and Tier-1 Refinement Verifier **in memory (\< 1 ms)** before committing.
  * If invalid, `core-mcp` immediately returns the structured `DiagnosticPayload` \+ deterministic AST `FixIt` candidates—making syntax errors structurally impossible!
* **`csc.sync_working_tree()`:** Projects committed BCAST transactions atomically out to disk in the repository's configured canonical text skin (or active local workspace skin) while updating the `.core/` / `.stria/` semantic ledger.

