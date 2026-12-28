# **03 \- Isomorphic Multi-Skin Prototype & Core Graph Lowering**

## **1\. Benchmark Scenario: A Real Bare-Metal Systems Function**

Toy examples like `fibonacci` hide all the places where multi-syntax architectures usually break. To prove **Syntactic Isomorphism** under real systems pressure, our prototype function (IngestPacketBatch) exercises five frontier Core primitives simultaneously:

* **Scoped Scratch Region (`Region`):** Temporary decompression/parsing workspace freed in O(1) at scope exit without heap malloc/free churn.
* **Reference Capabilities (`val`, `mut`, `iso`):**
  * `rawStream: val Slice<u8>` (deeply immutable input buffer, SIMD/alias-free).
  * `telemetry: mut TelemetrySink` (exclusive mutable state update).
  * Returns `iso PacketBatch` (isolated ownership subgraph ready to hand off to another worker thread with zero copying).
* **Refinement Contract (`where` / `requires`):** Proves non-empty aligned frame bounds at compile time so inner-loop bounds checks are elided.
* **Algebraic Effect (`! ParseAbort`):** Deterministic zero-unwinding short-circuit error effect.
* **Anchored Trivia:** Doc-comments and inline notes that must survive 100% lossless transcoding across all three skins.

## **2\. The Three Isomorphic Surface Skins**

Every token in the three skins below maps 1-to-1 to the exact same Semantic Core AST nodes. Nothing is emulated at runtime; only punctuation, block delimitation, keyword flavour, and casing conventions adapt to the programmer's muscle memory.

### **Skin A: Flagship C#-Ergonomic / Brace Skin (.dek)**

Designed for C#, C++, and Java systems veterans—clean PascalCase types/functions, inline opening braces, familiar method/block flow, zero lifetime-tick noise.

```
/// Decodes raw network frames into an isolated batch ready for worker handoff.
pub Iso<PacketBatch> IngestPacketBatch(
    Val<Slice<u8>> rawStream,
    Mut<TelemetrySink> telemetry,
    usize maxFrames
) where rawStream.Len > 0 && maxFrames <= 4096
  effects ParseAbort
{
    // Scratch region frees all temporary headers in O(1) at block exit
    region Scratch(64.KiB) {
        var batch = PacketBatch.CreateIso(capacity: maxFrames);
        var cursor: usize = 0;

        while cursor < rawStream.Len && batch.Count < maxFrames {
            val header = DecodeHeader(rawStream.SliceFrom(cursor), in: Scratch)!;
            cursor += header.FrameBytes;

            if header.IsChecksumValid {
                batch.Push(header.ExtractPayloadIso());
                telemetry.RecordAccepted(header.FrameBytes);
            } else {
                telemetry.RecordDropped();
                abort ParseAbort.CorruptChecksum(offset: cursor);
            }
        }

        return consume batch;
    }
}
```

### **Skin B: Pythonic Indentation Skin (`.pyk`)**

Designed for Python, Nim, and Mojo developers—significant whitespace, snake\_case identifiers (automatically mapped to canonical symbol slots via casing lens), `with region`, and zero braces or semicolons, while retaining 100% of bare-metal capabilities and provability.

```py
# Decodes raw network frames into an isolated batch ready for worker handoff.
pub def ingest_packet_batch(
    raw_stream: val[Slice[u8]],
    telemetry: mut[TelemetrySink],
    max_frames: usize,
) -> iso[PacketBatch]
    where raw_stream.len > 0 and max_frames <= 4096
    effects ParseAbort:

    # Scratch region frees all temporary headers in O(1) at block exit
    with region Scratch(64.KiB):
        batch = PacketBatch.create_iso(capacity=max_frames)
        cursor: usize = 0

        while cursor < raw_stream.len and batch.count < max_frames:
            header: val = try decode_header(raw_stream.slice_from(cursor), region=Scratch)
            cursor += header.frame_bytes

            if header.is_checksum_valid:
                batch.push(header.extract_payload_iso())
                telemetry.record_accepted(header.frame_bytes)
            else:
                telemetry.record_dropped()
                abort ParseAbort.corrupt_checksum(offset=cursor)

        return consume batch
```

### **Skin C: Rust / ML Expression Skin (`.rsk`)**

Designed for Rust, OCaml, Zig, and functional systems engineers—compact `fn` headers, postfix capability sigils or type constructors, `?` effect propagation, and expression-oriented blocks.

```
/// Decodes raw network frames into an isolated batch ready for worker handoff.
pub fn ingest_packet_batch(
    raw_stream: val &[u8],
    telemetry: mut &TelemetrySink,
    max_frames: usize,
) -> iso PacketBatch
where
    raw_stream.len() > 0,
    max_frames <= 4096,
effects [ParseAbort] {
    // Scratch region frees all temporary headers in O(1) at block exit
    region Scratch(64 * KiB) {
        let mut batch = PacketBatch::create_iso(max_frames);
        let mut cursor: usize = 0;

        while cursor < raw_stream.len() && batch.count() < max_frames {
            let header: val = decode_header(&raw_stream[cursor..], @Scratch)?;
            cursor += header.frame_bytes;

            match header.is_checksum_valid {
                true => {
                    batch.push(header.extract_payload_iso());
                    telemetry.record_accepted(header.frame_bytes);
                }
                false => {
                    telemetry.record_dropped();
                    raise!(ParseAbort::CorruptChecksum { offset: cursor });
                }
            }
        }

        consume(batch)
    }
}
```

## **3\. Canonical Semantic Core Lowering (The Unified Node Graph)**

Regardless of whether the author typed Skin A, Skin B, or Skin C, the bidirectional parser produces the **exact same Canonical Semantic Core RVSDG module** (shown below in human-inspectable S-expression dump format):

```
(CoreFnDef
  (SymbolId #0x8F2A :canonical-words ["ingest" "packet" "batch"] :vis Public)
  (TriviaDoc "Decodes raw network frames into an isolated batch ready for worker handoff.")

  (Params
    (Param %p0 :words ["raw" "stream"]   :type (CapRef Val (Slice Scalar.U8)))
    (Param %p1 :words ["telemetry"]      :type (CapRef Mut (Nominal #TelemetrySink)))
    (Param %p2 :words ["max" "frames"]   :type Scalar.USize))

  (Return (CapRef Iso (Nominal #PacketBatch)))

  (RefinementRequires
    (And
      (Gt (Intrinsic.SliceLen %p0) (Const.USize 0))
      (Le %p2 (Const.USize 4096))))

  (EffectRow [#Effect.ParseAbort])

  (Body
    (RegionScope %reg_scratch :Arena :StaticQuotaBytes 65536
      (TriviaPre "Scratch region frees all temporary headers in O(1) at block exit")
      (Seq
        (BindLinear %batch (Call #PacketBatch.CreateIso :named [(#capacity %p2)]))
        (BindState  %cursor Scalar.USize (Const.USize 0))

        (StructuredLoop
          :state [(%batch_s %batch) (%cursor_s %cursor)]
          :cond  (And
                   (Lt %cursor_s (Intrinsic.SliceLen %p0))
                   (Lt (Call #PacketBatch.Count %batch_s) %p2))
          :step
            (Seq
              (BindVal %hdr
                (PerformTry #Effect.ParseAbort
                  (Call #DecodeHeader
                    (Intrinsic.SliceFrom %p0 %cursor_s)
                    :region %reg_scratch)))
              (BindVal %next_cursor (Add.Checked %cursor_s (Field %hdr #frame_bytes)))
              (Branch (Field %hdr #is_checksum_valid)
                :true
                  (Seq
                    (BindLinear %batch_next
                      (Call #PacketBatch.Push %batch_s
                        (Call #Header.ExtractPayloadIso %hdr)))
                    (CallMut #TelemetrySink.RecordAccepted %p1 (Field %hdr #frame_bytes))
                    (LoopContinue [%batch_next %next_cursor]))
                :false
                  (Seq
                    (CallMut #TelemetrySink.RecordDropped %p1)
                    (PerformAbort #Effect.ParseAbort
                      (Variant #CorruptChecksum [(#offset %next_cursor)]))))))

        (ReturnConsume %batch_final)))))
```

## **4\. Three Breakthrough Details in This Prototype**

### **1\. Identifier Word-Vector Canonicalization (`:canonical-words ["ingest" "packet" "batch"]`)**

Notice one subtle killer feature in the Core dump above: identifiers aren't stored merely as raw strings like `"IngestPacketBatch"` or `"ingest_packet_batch"`. By storing identifiers as segmented **word tuples** (`["ingest", "packet", "batch"]`) alongside an optional verbatim override flag (for acronyms like `SIMD` or `MMU`), a C# developer automatically sees `IngestPacketBatch` in PascalCase while a Python/Rust developer automatically sees `ingest_packet_batch` in snake\_case—and **cross-skin calls resolve to the exact same symbol ID with zero casing friction.**

### **2\. Region Escape Catching With Skin-Native Diagnostics**

Suppose the developer accidentally tried `batch.Push(header)` (storing a reference allocated inside `Scratch` into `batch`, which escapes the function as `iso`). The Core verifier flags `Error::RegionEscape { value: %hdr, region: %reg_scratch, outlives: Return }`:

* In **Skin A (`.dek`)**, the editor highlights `batch.Push(header)` and suggests: *"Cannot store `Scratch`\-allocated `header` into escaping `Iso<PacketBatch>`. Fix: call `header.ExtractPayloadIso()` to copy/promote out of `region Scratch`."*
* In **Skin B (`.pyk`)**, the editor highlights `batch.push(header)` and suggests: *"Cannot store `Scratch`\-allocated `header` into escaping `iso[PacketBatch]`. Fix: call `header.extract_payload_iso()` before `with region Scratch` exits."*

### **3\. Zero-Cost Lowering to Machine Code**

When lowered to x86-64 / ARM64:

* `RegionScope(64.KiB)` becomes a single thread-local bump pointer save/restore (`mov rbx, [tls_scratch_top]` on entry, `mov [tls_scratch_top], rbx` on exit—2 instructions total).
* `Val<Slice<u8>>` emits strict `noalias` metadata so SIMD checksum/header loops vectorize aggressively.
* `effects ParseAbort` compiles to a return-register tag check (`test eax, eax; jnz .abort_exit`), completely avoiding stack-unwinding tables (`.eh_frame` bloat \= 0 bytes).
* `where rawStream.Len > 0` discharges the initial slice check via the Tier-1 interval verifier.

