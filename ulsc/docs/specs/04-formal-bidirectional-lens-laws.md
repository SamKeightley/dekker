# **04 \- Formal Bidirectional Lens & Isomorphism Laws**

## **1\. Architectural Goal: Declarative Skins Instead of N Separate Compilers**

If adding a new surface syntax required writing a full standalone compiler frontend—complete with custom name resolution, type inference, borrow/region checking, and error reporting—a multi-skin language ecosystem would collapse under O(N) maintenance complexity.

Instead, every surface language skin is formalized as a **Symmetric Bidirectional Lens** (`Lens<Skin, Core>`) operating strictly between UTF-8 Surface Text and the Canonical Semantic Core (CSC) AST \+ Anchored Trivia Graph. Name resolution, type inference, capability checking, region verification, optimization, and machine-code generation exist exclusively once inside the Core.

## **2\. The Three Mathematical Lens Laws**

Let S be the set of canonically formatted surface programs in a given skin (e.g., `.dek`, `.pyk`, `.rsk`), and let `C` be the set of valid Canonical Semantic Core AST modules enriched with Anchored Trivia (CoreAST \+ TriviaSidecar).

A valid Skin Lens defines two total deterministic projections:

* `parse_S : Text_S -> Result<C, SyntaxError_S>` (Surface to Core, also called `Get`)
* `render_S : C -> Text_S` (Core to Surface, also called `Put`)

Every official skin must satisfy three algebraic invariants verified continuously via property-based fuzzing:

### **Law 1: Put-Get Identity (Semantic Preservation)**

For every valid Core module c in C:t
parse\_S(render\_S(c)) \== Ok(c)

````

Rendering a Core graph into any skin `S` and parsing it back yields the exact same Core graph node-for-node, including all capability annotations, region scopes, effect rows, and anchored doc/inline comments. No semantic information is ever lost or silently defaulted by a skin.

### Law 2: Normalized Get-Put Identity (Canonical Formatting Idempotence)
For every parseable surface file `t` in `Text_S`, let `norm_S(t) = render_S(unwrap(parse_S(t)))`. Then:

```text
render_S(unwrap(parse_S(norm_S(t)))) == norm_S(t)
````

Once formatted by the skin's canonical layout rules (indentation width, trailing commas, brace placement), saving and re-opening a buffer produces zero byte churn (`0-byte diff`).

## **Law 3: Cross-Skin Commutativity (Isomorphic Transcoding)**

For any two valid skins `A` and `B` (for example `.dek` and `.pyk`) and any Core graph `c` in `C`:t
parse\_B(render\_B(unwrap(parse\_A(render\_A(c))))) \== Ok(c)

````

Transcoding a module from C#-style `.dek` to Pythonic `.pyk` to Rust-style `.rsk` and back to `.dek` is mathematically lossless—zero drift in semantics, symbol identity, or comment placement.

### 3. Word-Vector Identifier Algebra (Solving the Cross-Language Casing War)

One of the deepest sources of visual friction across programming tribes is identifier casing (`IngestPacketBatch` vs `ingest_packet_batch`, `rawStream` vs `raw_stream`). Traditional polyglot runtimes (like CLR or JVM/Python bridges) leak foreign casing across language boundaries, making cross-language code look alien and awkward.

The Core eliminates casing friction via **Segmented Word-Vector Canonicalization**:

#### 3.1 Canonical Representation
Every user-defined identifier in the Core symbol table is stored not as a flat string, but as a normalized tuple:

```text
Identifier := {
    words: Tuple<LowercaseASCII>,      // e.g., ("ingest", "packet", "batch")
    acronyms: BitMask,                 // marks segments like ("simd", "io", "mmu", "kib")
    verbatim_lock: Optional<String>    // escape hatch for FFI symbols like "__Win32_CreateFileW"
}
````

### **3.2 Deterministic Segmentation Rules (split\_words)**

* **Verbatim Escape (`r#...` or `@extern`):** Any FFI symbol or backtick/raw-escaped identifier sets `verbatim_lock = raw`, bypassing casing projection across all skins.
* **Delimiter Split:** If `_` is present (`ingest_packet_batch`), split on `_` and lowercase segments, matching known acronym dictionary entries (`simd`, `mmu`, `tls`, `abi`, `cpu`, `gpu`, `io`, `id`, `kib`, `mib`, `gib`) into the `acronyms` bitmask.
* **Transition Split:** For Camel/Pascal tokens (`ExtractPayloadISO` or `IngestPacketBatch`), split at:
  * Lowercase/digit followed by Uppercase (`aB -> a | B`, `u8Slice -> u8 | Slice`)
    \|---\|

### **3.3 Bijective Skin Casing Projections**

Each skin defines a deterministic table mapping **Syntactic Role \-\> Casing Projection**:

| Syntactic Symbol Role | Skin A (.dek C#-Style) | Skin B (.pyk Pythonic) | Skin C (.rsk Rust/ML) |
| :---- | :---- | :---- | :---- |
| Nominal Types / Traits / Variants | PascalCase | PascalCase (snake\_case variants optional) | PascalCase |
| Functions & Methods | PascalCase | snake\_case | snake\_case |
| Parameters & Local Bindings | camelCase | snake\_case | snake\_case |
| Struct / Record Fields | PascalCase | snake\_case | snake\_case |
| Region Names | PascalCase | PascalCase | PascalCase |
| Compile-Time Constants | PascalCase | UPPER\_SNAKE\_CASE | UPPER\_SNAKE\_CASE |

**Collision Guard:** If a file attempts to define both `raw_stream` and `rawStream` in the same lexical scope, the parser immediately emits a `CSC-E003 CanonicalSymbolCollision` diagnostic because both normalize to `("raw", "stream")`. This enforces clean naming hygiene automatically.

## **4\. Anchored Trivia Grammar (Lossless Comments & Visual Paragraphs)**

Most AST formatters lose or misplace comments because lexers discard whitespace and comments into a flat side-stream guessed by line numbers. In a multi-skin architecture where `{ }` lines vanish in `.pyk` and reappear in `.dek`, line-number comment attachment fails catastrophically.

Instead, Trivia attaches structurally to **Semantic Graph Slots**:

* **`Trivia.Doc` (Documentation Slot):** `/// ...` in `.dek`/`.rsk` maps 1-to-1 with leading `# ...` or docstring header blocks on `CoreFnDef`, `CoreRecordDef`, `CoreVariantDef`, and `CoreFieldDef` in `.pyk`.
* **`Trivia.Pre` (Leading Statement Commentary):** Comments preceding any RVSDG statement node (`RegionScope`, `Bind`, `Loop`, `Branch`, `Abort`, `Return`) bind directly to that statement's `NodeId`. When `.dek` converts `region Scratch(64.KiB) {` into `.pyk`'s `with region Scratch(64.KiB):`, the attached `Trivia.Pre` moves cleanly with the `RegionScope` node.
* **`Trivia.Inline` (End-of-Line Pin):** Trailing comments on the same line as a value binding or branch arm bind to `Trivia.Inline` of that exact statement.
* **`Trivia.BlankBefore` (Intentional Paragraph Grouping):** Single intentional blank lines separating logical phases inside a block are recorded as a boolean flag `paragraph_break: bool` on the following statement node, preserving human visual chunking across every skin.

## **5\. Declarative Skin Specification Architecture (Adding Skin N in \< 500 Lines)**

To prevent hand-coding fragile recursive-descent parsers for every new skin, a Skin Definition consists of four declarative tables driving a shared Pratt \+ Indentation/Delimiter Earley-PEG engine:

* **Block Topology Mode:** `BraceDelimited { open: "{", close: "}", stmt_term: ";" }` vs `IndentationDelimited { open: ":", indent_spaces: 4 }` vs `KeywordDelimited { open: "do", close: "end" }` (for Lua/Ruby/Ada skins).
* **Type & Capability Constructor Templates:**
  * `.dek`: `Cap<Base<Args>>` (`Iso<PacketBatch>`, `Val<Slice<u8>>`)
  * `.pyk`: `cap[Base[Args]]` (`iso[PacketBatch]`, `val[Slice[u8]]`)
  * `.rsk`: `cap Base<Args>` / `cap &[T]` (`iso PacketBatch`, `val &[u8]`)
* **RVSDG Node Surface Templates:** Bijective pattern templates mapping `RegionScope`, `TryEffectExpr` (`expr!` vs `try expr` vs `expr?`), `ConsumeExpr`, `AbortStmt`, and `BindStmt` between surface tokens and Core nodes.
* **Skin-Parameterized Diagnostic Dictionary:** Every Core verifier error is emitted as a typed algebraic payload (never raw English text):

```
DiagnosticPayload :=
  | RegionEscape { subject: NodeId, region: RegionId, escaping_into: TargetSlot, fix_method: Optional<SymbolId> }
  | CapabilityMismatch { expr: NodeId, expected: Cap, found: Cap }
  | UnhandledEffect { call_site: NodeId, effect: SymbolId }
  | RefinementUnproved { clause: ExprId, counterexample: Map<VarId, Value> }
```

Each skin provides message templates that interpolate `render_S(node)` and `format_ident_S(symbol, role)`, guaranteeing that a Python-skinned user never sees C# or Rust syntax in an error message or IDE quick-fix!

## **6\. Hard Boundaries: What a Skin Is Forbidden From Doing**

To preserve bare-metal efficiency and provable correctness, the Lens Architecture enforces three non-negotiable boundaries:

* **No Implicit Semantic Injection:** A skin cannot silently insert hidden heap allocations, implicit reference-counting clones, or hidden exception catch-all handlers. Every operation visible in the Core must correspond to an honest, visible construct (or modularly inferred local capability) in the skin.
* **No Skin-Exclusive Core Primitives:** If a new domain feature (e.g., SIMD swizzling or structured concurrency nurseries) is added, it is added to the **Canonical Semantic Core** first and exposed across all official skins simultaneously.
* **Total Coverage Requirement:** Every official skin must pass the `CoreCompleteness` test suite proving `render_S` covers 100% of `CoreAST` variants without fallback panics.

