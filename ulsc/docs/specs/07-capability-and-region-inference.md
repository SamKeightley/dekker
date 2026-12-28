# **07 \- Whole-Function Capability & Region Inference Engine**

Deterministic Resource Safety via Zero-Ceremony Modular Synthesis in Plane 0

## **1\. Solving the 30-Year Muscle-Memory Paradox**

The central promise of the Canonical Semantic Core (CSC) is that an experienced C#, Python, C++, Go, or Rust engineer can write idiomatic code using decades of ingrained muscle memory without learning lifetime sigils (`'a: 'b`), borrow-checker gymnastics, or verbose capability boilerplate—while obtaining deterministic O(1) memory reclamation, data-race freedom, and formal provability underneath.

In Specs 03 and 06, we proved syntactic isomorphism across .dek, .pyk, and .rsk when capabilities (Iso, Mut, Val) and regions (region Scratch) are written explicitly. **Spec 07 removes the annotation tax:** the `csc-infer` engine synthesizes reference capabilities, graded usage multiplicities, four laminar memory escape strata (S0..S3), automatic consume moves, and algebraic effect rows directly from clean, unannotated imperative or functional code in linear/polynomial modular time.

By lifting resource lifetime reconstruction into a whole-function constraint-solving phase over the Regionalized Value State Dependence Graph (RVSDG), developers write pristine code indistinguishable from high-level garbage-collected languages, while the backend generates deterministic, allocation-free, and branchless zero-cost systems code.

## **2\. Before vs. After: Zero-Ceremony Surface to Fully Resolved Core**

### **What the Programmer Writes (Zero Capability or Region Ceremony)**

**In Pythonic Skin (`.pyk`):**

```py
# Clean imperative code: zero region blocks, zero val/mut/iso noise, zero consume keywords
pub def ingest_packet_batch(raw_stream: Slice[u8], telemetry: TelemetrySink, max_frames: usize) -> PacketBatch
    where raw_stream.len > 0 and max_frames <= 4096:

    batch = PacketBatch.with_capacity(max_frames)
    cursor = 0

    while cursor < raw_stream.len and batch.count < max_frames:
        header = decode_header(raw_stream.slice_from(cursor))
        cursor += header.frame_bytes

        if header.is_checksum_valid:
            batch.push(header.extract_payload())
            telemetry.record_accepted(header.frame_bytes)
        else:
            telemetry.record_dropped()
            abort ParseAbort.corrupt_checksum(offset=cursor)

    return batch
```

**In C#-Ergonomic Brace Skin (`.dek`):**

```
/// Clean imperative code: zero region blocks, zero Val/Mut/Iso noise, zero consume keywords
pub PacketBatch IngestPacketBatch(Slice<u8> rawStream, TelemetrySink telemetry, usize maxFrames)
    where rawStream.Len > 0 && maxFrames <= 4096
{
    var batch = PacketBatch.WithCapacity(maxFrames);
    var cursor = 0;

    while cursor < rawStream.Len && batch.Count < maxFrames {
        var header = DecodeHeader(rawStream.SliceFrom(cursor));
        cursor += header.FrameBytes;

        if header.IsChecksumValid {
            batch.Push(header.ExtractPayload());
            telemetry.RecordAccepted(header.FrameBytes);
        } else {
            telemetry.RecordDropped();
            abort ParseAbort.CorruptChecksum(offset: cursor);
        }
    }

    return batch;
}
```

### **What `csc-infer` Synthesizes Automatically in Plane 0 (BCAST)**

Without changing a single character of the developer's saved file, `csc-infer` resolves:

* **`rawStream` \-\> `Cap::Val`:** Second-class `in` projection; emitted as a `noalias`, read-only slice ABI parameter passed via pointer and length in scalar registers (`RSI`, `RDX`).
* **`telemetry` \-\> `Cap::Mut`:** Second-class `inout` exclusive projection; guaranteed non-escaping, verified pairwise disjoint from other mutable access paths at call sites.
* **`batch` \-\> `Cap::Iso` \+ `Stratum::S1CallerDps` \+ automatic last-use `Consume`:** Constructed directly into caller's destination slot via the DPS pointer (`RDI`/`X0`) with zero intermediate heap allocations and zero return copies.
* **`header` \-\> `Cap::Val` \+ `Stratum::S0LoopScratch`:** Allocated inside the thread-local scratch bump register (`R13`), rewound in a single instruction (`mov r13, r12`) at every `while` loop back-edge. Peak RAM remains fixed at 64 bytes over millions of loop iterations.
* **`EffectRow` \-\> `! {ParseAbort}`:** Inferred bottom-up from the `abort` statement; compiles down to a zero-unwind conditional flag return in the target calling convention.

## **3\. The Five-Pass Modular Inference Pipeline (`csc-infer`)**

To keep incremental compilation above 500,000 to 1,000,000+ LOC/sec, whole-program pointer alias analysis is strictly forbidden. Inference runs modularly per function (and bottom-up across intra-module Tarjan Strongly Connected Components for private helper cliques) in five deterministic passes over the structured RVSDG.

### **Pass 1: Graded Multiplicity & Reverse Liveness Walk (`0`, `1`, `omega`)**

Drawing on Quantitative Type Theory (QTT) and the Perceus reuse calculus, Pass 1 walks each RVSDG region bottom-up (`FnRegion`, `GammaBranch`, `ThetaLoop`):

* **`Multiplicity::Zero (0)`:** The binding is never read at runtime. It is marked for dead-code elimination, or classified as a ghost proof witness compiling to 0 bytes in the output binary.
* **`Multiplicity::One (1)`:** The binding is read along at most one execution path and is never carried across a `ThetaLoop` loop back-edge.
* **`Multiplicity::Omega (omega)`:** The binding is read multiple times or carried across loop iterations.

**Automatic `Consume` Synthesis:** Whenever a uniquely owned binding (`Cap::Iso` or linear typestate `T@State`) hits its **dominating last live use** (e.g., `return batch`, `port.send(batch)`, or state transition `escrow.fund()`), Pass 1 marks that RVSDG edge with `Opcode::Consume` and `Origin::Inferred`. If the developer mistakenly attempts to read `batch` after that synthesized move, or consumes an outer `iso` binding inside a loop body, `csc-verify` flags the operation with a skin-native `CSC-E021 UseAfterMove` error.

### **Pass 2: Join-Semilattice Reference Capability Inference (`Tag < Val < Mut < Iso`)**

Every unannotated parameter and local binding receives an algebraic capability variable cap(v) initialized to Cap::Tag over the bounded join-semilattice:

```
          Iso (3)
             |
          Mut (2)
             |
          Val (1)
             |
          Tag (0)
```

1. **Read Demand (`Val`):** Any field projection, slice indexing, or argument passage into an `in`/`Val` parameter raises `cap(v) = join(cap(v), Val)`.
2. **Mutation Demand (`Mut`):** Any field mutation (`x.f = y`), in-place update, or passage into a `Mut`/`inout` method call raises `cap(v) = join(cap(v), Mut)`.
3. **Uniqueness Promotion Theorem (`Iso`):** A local binding `v` promotes automatically from `Mut` or `Val` to `Cap::Iso` when all three conditions hold:
   * **Fresh Provenance:** `v` originates from an allocation, constructor, or a consumed `Iso` function return value (`allocated_fresh == true`), rather than from borrowing an external parameter.
   * **Zero External Aliasing:** No reference to `v` or its interior subfields is stored into an external `Mut` parameter, surviving global structure, or persistent heap graph.
   * **Isolation Demand or Return Handoff:** `v` escapes via `ReturnVal`, enters an asynchronous concurrency channel / `ParNursery`, or freezes permanently via `Region::seal`.
4. **Second-Class Parameter Projection Safety:** Inferred `Val` (`in`) and `Mut` (`inout`) parameters are strictly **second-class**—they cannot be stored into struct fields or returned as raw references (`CSC-E028 SecondClassEscape`). At every call site `f(a, b)`, `csc-verify` checks pairwise **Disjoint Syntactic Access Paths** (`step(entity.pos, entity.vel)` passes in O(1); `step(entity, entity.pos)` is rejected with `CSC-E031 AliasOverlap`)—achieving complete alias safety without a single Rust-style `'a` lifetime parameter.

### **Pass 3: Four-Stratum Laminar Region & Escape Synthesis (`S0..S3`)**

Unifying Dekker's `M13`/`M19` micro-region stack/frame promotion with Binchkn's `LS-UCA` Laminar Escape Strata, Pass 3 classifies every allocation site into one of four deterministic memory strata without tracing garbage collection:

| Inferred Stratum | Escape Condition on RVSDG Node v | Synthesized Machine Lowering | Runtime Cost |
| :---- | :---- | :---- | :---- |
| **`S0LoopScratch`** | Allocated at `loop_depth >= 1`, not carried across loop back-edge, does not escape loop (`header`) | Thread-local bump register (`R13`/`X26`) rewound via 1 `mov r13, r12` at `ThetaLoop` back-edge | **1 cycle / iter, O(1) peak RAM** |
| **`S0FrameLocal`** | Does not escape `FnRegion` (`return` or outer `Mut` store) | Promoted to CPU stack/SIMD registers if static bound `<= 256B` (M13), else function-exit bump reset | **0–2 cycles, 0 heap traffic** |
| **`S1CallerDps`** | Escapes strictly via `ReturnVal` (`batch`) | Hidden Destination-Passing Style cursor (`RDI`/`X0`): constructed directly inside caller's target stratum | **0 allocs, 0 return memcpy** |
| **`S2PerceusReuse`** | `Iso` value of size-class `K` consumed immediately prior to allocating size-class `K` | Reuses exact memory slot address in place (Perceus functional-in-place mutation) | **0 cycles, 0 fragmentation** |
| **`S3ColumnarPool`** | Linked into cyclic graph, dynamic ECS/UI tree, or explicit `Topology`/`Region` slab | 64-bit `(Index32, Gen32)` or masked `2^k` `Handle<T, @G>` into SoA columnar slab | **Cache-packed SoA, 0 raw ptrs** |

#### **Crucial Safety Catch Even Without Explicit `region` Blocks**

Suppose the programmer wrote `batch.Push(header)` (storing the loop-temporary `header` directly into returning `batch` instead of `header.ExtractPayload()`).

Even though the programmer never wrote `region Scratch`, Pass 3 detects that `header` was allocated inside `ThetaLoop` (`S0LoopScratch`) and flows into `S1CallerDps` container `batch` without deep promotion. The compiler immediately rejects the assignment:

```
error[CSC-E014]: InferredRegionEscape
  --> ingest_packet_batch.dek:12:13
   |
12 |             batch.Push(header);
   |             ^^^^^^^^^^^^^^^^^^
   | Stratum mismatch: cannot move an S0LoopScratch allocation into an S1CallerDps container.
   | Value 'header' is reclaimed at loop back-edge (ThetaLoop exit).
   |
   = help: Clone or extract an owned value: 'batch.Push(header.ExtractPayload())'
   = help: Or mark container local to loop scope.
```

### **Pass 4: Bottom-Up Algebraic Effect & Security Taint Row Inference**

Across the intra-module call graph:

* Direct `AbortStmt`, `EffCall`, and unhandled `EffTry` nodes seed each function's local effect set, reaching a fixed-point across Tarjan SCCs in linear time.
* Tail-resumptive effects (`@tail` services like `Clock`, `Fs`, `Log`, `ParseAbort`) specialize statically via compile-time layer monomorphization or a single register vtable pointer (`R14`) with zero coroutine frame allocation.
* `secret` / constant-time taint propagates forward along dataflow edges, automatically rejecting any `GammaBranch` condition or slice index derived from a secret value (`CSC-E920 SecretBranchOrIndex`).

### **Pass 5: `Origin::Inferred` Tagging & Dual-Mode Lens Projection**

Every inferred capability, stratum, effect clause, and `consume` edge sets bit 6 (`Origin::Inferred`) in `CscNode.flags`:

* **Plane-0 Hash Canonicalization:** When computing `BcastArtifact`'s `semantic_root_hash` and `abi_hash`, `Origin` bit 6 is masked to `0`. Consequently, whether an annotation was inferred by the compiler or explicitly materialized by the user, **the compiled binary and BLAKE3 semantic hash are 100% identical!**
* **Logic View (Default Human Buffer):** `render_S(ViewMode::LogicClean)` suppresses `Origin::Inferred` wrappers, keeping `.dek`, `.pyk`, and `.rsk` files completely clean and ceremony-free on disk.
* **Audit / Physics View (`csc view --audit` / IDE Inlay Mode):** `render_S(ViewMode::AuditOverlay)` projects every inferred `Val`/`Mut`/`Iso` capability, `[S0:LoopScratch]`, `[S1:CallerDPS]`, `auto-consume`, and inferred `effects` row directly in the developer's active skin.
* **Progressive API Locking (`csc lens --materialize-exports`):** For public library boundaries (`pub`), one CLI/LSP command flips `Origin::Inferred -> Origin::Explicit` on exported signatures to freeze public semver/ABI contracts without touching Plane-0 hashes.

