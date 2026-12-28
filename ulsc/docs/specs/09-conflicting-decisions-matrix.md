# **09 \- Conflicting Decisions Matrix: Dual Implementations, Commonality & Switchable Substrates**

## **1\. The Architectural Breakthrough: Y-Junction Algebraic Convergence**

Across the multi-year evolution of Dekker, Binchkn (v2.2 through v2.8 Dual-Flavour vs. v2.9 Freeze 0.1/0.2), Silex, AxiomOS/Menhir, and external reference studies (such as Blood), seven major architectural conflicts emerged where each side had strong empirical or mathematical arguments.

Traditionally, language designers treat these conflicts as mutually exclusive forks—forcing a painful global sacrifice (e.g., either forfeit strict k=1 LL(1) parsing or alienate 30-year C#/C++/Python muscle memory; either pay 64-bit generational checks on every graph edge or forfeit dynamic slot recycling; either duplicate monomorphized effect code or pay indirect vtable hops).

When built atop the **16-Byte Plane-0 Canonical Semantic Core (BCAST RVSDG)**, a deeper structural truth appears: **in every one of the seven conflicts, both sides share the exact same underlying semantic invariant in Plane 0\.** By implementing **both sides** explicitly as orthogonal PolicySwitches (crates/csc-core/src/switches.rs) and `csc_dual_decisions_suite.py`, teams, profiles (`@profile`), or build stages (`--mode=dev` vs `--mode=release`) can switch freely between Side A and Side B while always returning to 100% compatible underlying Plane-0 logic!

```
    [ Side A Surface / Lowering ]          [ Side B Surface / Lowering ]
                 \                                        /
                  \--- PolicySwitch (Lens / Backend) ----/
                                     |
                                     v
             +-----------------------------------------------+

             |  INVARIANT PLANE-0 CANONICAL SEMANTIC CORE    |
|---|
             +-----------------------------------------------+
```

## **2\. Exhaustive Audit of All Seven Conflicting Decisions**

### **Conflict D1: Surface Grammar Philosophy (Strict Single-Surface LL(1) vs. Multi-Skin Muscle-Memory Lenses)**

* **Side A (`GrammarPolicy::StrictLl1CleanBrace` — `.bck` Freeze 0.1 / v2.9):** Enforces one canonical stateless O(N) k=1 LL(1) Clean C-Brace grammar: square-bracket generics `Foo[T]`, postfix types `x : T`, distinct `:=` / `<-` / `==` operators, prefix `@label` arguments, and zero `;` or `<T>` lookahead ambiguity.
* **Side B (`GrammarPolicy::MultiSkinIsomorphicLens` — `.dek`, `.pyk`, `.rsk`):** Preserves 30–40 years of developer muscle memory via bijective bidirectional lenses: `.dek` (C#/C++ prefix types, `<T>` generics, `;`, `{}`), `.pyk` (Pythonic significant indentation, `snake_case`, `with region`), and `.rsk` (Rust/ML `fn`, `&[u8]`, `?`, `::`).
* **Underlying Compatible Plane-0 Logic:** Both sides parse directly into `TypeInterner` (`TypeId(u16)`), `WordInterner` (`WordVec` tuples), and `CallArg` slot indices. `<T>` vs `[T]` and `PascalCase` vs `snake_case` evaporate completely before Plane-0 hashing.
* **Measured Evidence (`csc_dual_decisions_suite.py`):** All 48 surface permutations converge to the exact same 256-bit Plane-0 digest (`609d63f5316a3513be62a43edbb0072a...`), with `.bck` saving 5.2% raw lexical tokens over `.dek` (`235` vs `248` tokens) while `.dek`/`.pyk`/`.rsk` eliminate onboarding friction.
* **Means of Switching:** Per-developer editor projection (`csc lens --to=bck|dek|pyk|rsk`), repository Git clean/smudge canonicalization (`.bck` or `.dek` on disk), or per-package `--grammar-gate=strict-ll1`.

### **Conflict D2: Cyclic Pool & Graph Handle Law (64-Bit Generational Recycle vs. 32-Bit Masked Power-of-Two)**

* **Side A (`HandlePolicy::Generational64Recycle` — `Link[T @G]` / `Id<R>`):** 64-bit `(slot: u32, gen: u32)` handle with saturating `u32::MAX` slot retirement, deterministic `~>` trap on stale/out-of-bounds access, and recoverable `pool.get(h) -> Option` (never silent default). Required when slots are dynamically allocated and freed (`destroy()`) at arbitrary times.
* **Side B (`HandlePolicy::MaskedPow2Coord32` — `Coord[T @G]` / `SWCG` / Menhir Spectre-Safe):** 32-bit coordinate into a `2^k`\-sized slab lowered via `base + ((coord & MASK) << SHIFT)`. Physically incapable of out-of-bounds addressing or Spectre-PHT speculative side-channel leakage, packs 2x denser in cache / SIMD vectors (16 handles per AVX-512 register), and eliminates generation checks. Valid whenever slot recycling is absent (`SealedPool`, append-only phase arenas, or Dekker Quiescent Epoch `r.Compact()` slabs).
* **Underlying Compatible Plane-0 Logic:** Both sides emit `Opcode::HandleTrapDeref` (`0x11`) and `Opcode::HandleOptGet` (`0x12`) typed with `LayoutKind::PoolHandle { schema, brand: @G }`. Rank-2 existential `@G` brand confinement prevents cross-pool handle mixups identically under both policies.
* **Measured GCC `-O3` x86-64 Disassembly (`sum_graph_hops`):**
  * `gen64`: **31 instructions / 103 bytes** (3 conditional safety branches per hop).
  * `mask32`: **18 instructions / 54 bytes** (**\-41.9% instructions, \-47.6% code bytes, 0 safety branches per hop**—just `and $0x3ff, %esi` \+ `mov (%rdi,%rsi,8), %r8d`!).
* **Means of Switching:** Declared on the pool container policy (`Topology<T, @G>` defaults to `Generational64Recycle`; `SealedPool<T, 1024, @G>` or `pool.seal()` transitions typestate automatically to `MaskedPow2Coord32`!).

### **Conflict D3: Aliasing & Borrow Surface (Second-Class `in`/`inout` Projections vs. Explicit `val`/`mut`/`iso` Capabilities)**

* **Side A (`AliasSurfacePolicy::SecondClassProjections`):** Mutable Value Semantics (`in`, `inout`, `iso`). Borrows are strictly parameter passing modes, never first-class storable types—eliminating `'a` lifetime annotations and borrow-checker control-flow graphs in favor of O(1) Disjoint Syntactic Access-Path checks (`Integrate(inout e.pos, e.vel)`).
* **Side B (`AliasSurfacePolicy::ExplicitCapabilityTypes` & `WholeFunctionInferred`):** Pony-derived reference capability lattice (`tag < val < mut < iso`) supporting explicit capability polymorphism and Spec-07 zero-ceremony whole-function inference (`Origin::Inferred`).
* **Underlying Compatible Plane-0 Logic:** In Plane 0, an `in T` projection IS `NodeFlags(Cap::Val)` restricted from escaping `FnRegion`, and `inout T` IS `NodeFlags(Cap::Mut)` verified by `csc_verify::check_call_disjointness`. Both lower to C23 `const T* restrict` and `T* restrict` (`LLVM noalias`).
* **Means of Switching:** `--alias-surface=inferred | projections | explicit-caps` in `csc-lens` (`LogicClean` hides inferred flags; `AuditOverlay` displays whichever notation the user prefers).

### **Conflict D4: Value Error Return ABI (`T ! E`: Portable Tagged Struct vs. Register \+ Status-Flag Split)**

* **Side A (`ErrorAbiPolicy::PortableTaggedStruct` — Stage-A C23 Oracle):** Lowers `T ! E` to a standard C value union `struct { ErrTag err; T val; }`. 100% portable across every C/Rust/Wasm ABI and sanitizer (`ASan`/`UBSan`) with zero inline assembly.
* **Side B (`ErrorAbiPolicy::FastRegisterFlagSplit` — Stage-B Native / Carry-Flag `CF=1`):** Keeps the hot return payload and error status split across registers/flags (`RAX` payload \+ `CF=1` / `RDX` error tag, or direct register out-slot in C23), avoiding struct packing/unpacking overhead on the happy path.
* **Underlying Compatible Plane-0 Logic:** Both lower from `Opcode::EffTry` (`0x1F`) and `Opcode::AbortRet` (`0x1B`) with zero `.eh_frame` DWARF stack-unwinding tables.
* **Measured GCC `-O3` x86-64 Disassembly (`extract_and_account` with `static_mono`):**
  * `tagged_struct`: **32 instructions / 105 bytes**.
  * `reg_flag`: **24 instructions / 86 bytes** (**\-25.0% instructions, \-18.1% code bytes**).
* **Means of Switching:** Internal crate calls use `FastRegisterFlagSplit` (or native `CF=1` in Stage-B); `--emit=c-lib` / FFI exports automatically emit `PortableTaggedStruct` wrappers at ABI boundaries.

### **Conflict D5: Algebraic Effect & Service DI Dispatch (Compile-Time `provide` Monomorphization vs. `@tail` VTable Evidence)**

* **Side A (`EffectDispatchPolicy::StaticLayerMonomorph` — Dekker/Blood `LayerEnv`):** Resolves `provide (Fs.Mem())` statically down the call graph so `Telemetry.record_frame` inlines directly into 2 `addq` instructions—zero indirect jumps, zero vtable pointers.
* **Side B (`EffectDispatchPolicy::TailEvidenceVTable` — Koka/Binchkn `@tail`):** Passes a single `const ServiceVTable*` evidence pointer (`R14`), preventing monomorphization code-size explosion when 20 tests override services and allowing instant hot-reloaded plugins across dynamic boundaries.
* **Underlying Compatible Plane-0 Logic:** Both lower from `Opcode::EffCall` (`0x1E`) and `Opcode::EffHandle` (`0x20`) governed by `FourTierDigests.effect_hash`.
* **Measured GCC `-O3` Trade-Off:** `static_mono + reg_flag` achieves the fastest hot path (**24 insns / 86 B**, inlining `st->frames_ok += 1`), while `tail_vtable + tagged_struct` compiles once for arbitrary runtime handlers in **31 insns / 89 B**.
* **Means of Switching:** `EffectDispatchPolicy::ProfileAdaptiveHybrid` monomorphizes `@hot` functions and freestanding kernels while using `TailEvidenceVTable` across test harnesses (avoiding test-binary recompilation) and dynamic plugins.

### **Conflict D6: Module Header & Agent Context Geometry (Line-1 `exports/using` Spine vs. Zero-Import Qualified Paths)**

* **Side A (`HeaderGeometryPolicy::Line1ContractSpine`):** `module net.wire_graph exports [...] using [Telemetry]` sits on line 1, giving human security reviewers a 2-second F-pattern blast-radius summary.
* **Side B (`HeaderGeometryPolicy::ZeroImportSelfQualified`):** Blood-style `@prelude` \+ self-qualified paths (`std.telemetry.Telemetry.record_frame`), eliminating top-of-file `import`/`use` merge conflicts when 10 AI agents edit different functions in the same file concurrently.
* **Underlying Compatible Plane-0 Logic:** Plane-0 `SymRef` nodes bind directly to content-addressed `SemanticRootHash` / canonical `(ModuleId, SymId)` pairs—neither `import` statements nor line-1 headers exist in Plane 0! Furthermore, `csc cone <fn>` (`MinEntropyConeSlice`) synthesizes `.csci` Markov Contract Blankets from either representation (**measured \-61.7% to \-66.1% token reduction** while pruning 2 unused cold schema fields).
* **Means of Switching:** Lossless lens flag `--header-mode=line1 | zero-import`.

### **Conflict D7: Contract Verification & Scratch Memory Policy (Dev Runtime Traps vs. QF\_LIA Proof Elision \+ S0 Loop Rewind)**

* **Side A (`VerifyAndScratchPolicy::DevRuntimeGuards`):** Sub-millisecond dev builds emit every `must` / slice check as a runtime trap and use straightforward scoped bump arenas.
* **Side B (`VerifyAndScratchPolicy::ReleaseProofElidedAndS0Rewind`):** Runs `QfLiaSliceBoundsCtx` difference-bound verification (`must buf.len >= 8` proves `u32_le(0)` and `u16_le(4)` cannot overflow, eliding 2 inner bounds checks!) and inserts automatic 1-instruction `S0LoopScratch` watermarks at every `ThetaLoop` back-edge.
* **Measured Memory Benchmark (100,000 loop iterations x 64 B temporary frame):**
  * Scoped Arena without loop-backedge rewind: **6,400,000 bytes (6.4 MB)** peak RAM.
  * `S0LoopScratch` automatic iteration rewind: **64 bytes** peak RAM (**100,000x lower peak memory**, identical `Sum = 5000050000`).
* **Means of Switching:** `--mode=dev` uses `DevRuntimeGuards` \+ `S0LoopScratch`; `--mode=release` activates `QF_LIA` \+ CDCL(T) `ProofCertificate` elision cached by `contract_hash`.

## **3\. Master Summary Table of the 7 Bifurcated Switches**

| Switch ID | Side A Implementation | Side B Implementation | Shared Plane-0 Substrate | Recommended Default Switch |
| :---- | :---- | :---- | :---- | :---- |
| **D1: Grammar** | `.bck` Strict `k=1 LL(1)` | `.dek` / `.pyk` / `.rsk` Lenses | `CscArena` \+ `WordVec` | `.bck` or `.dek` canonical \+ local editor lens |
| **D2: Handles** | `Generational64Recycle` | `MaskedPow2Coord32` | `Opcode::HandleTrapDeref` \+ `@G` | `Gen64` on mutable `Topology`, `Mask32` on `SealedPool` |
| **D3: Borrows** | `in` / `inout` / `iso` | `val` / `mut` / `iso` | `NodeFlags(Cap)` \+ `AccessPath` | `WholeFunctionInferred` (`in`/`inout` at API) |
| **D4: Error ABI** | `PortableTaggedStruct` | `FastRegisterFlagSplit` (`CF=1`) | `EffTry` \+ `AbortRet` | `FastRegisterFlagSplit` internal, `TaggedStruct` FFI |
| **D5: Effects** | `StaticLayerMonomorph` | `TailEvidenceVTable` | `EffCall` \+ `effect_hash` | `ProfileAdaptiveHybrid` (`mono` `@hot`, `vtable` tests) |
| **D6: Headers** | `Line1ContractSpine` | `ZeroImportSelfQualified` | Hash-bound `SymRef` \+ `.csci` | `Line1ContractSpine` human, `.csci` cone for agents |
| **D7: Proofs/Mem** | `DevRuntimeGuards` | `QF_LIA` Elision \+ `S0Rewind` | `MustGuard` \+ `Stratum` bits | `S0Rewind` always on; `QF_LIA` elision in release |

