# Dekker Language Specification — Version 0.1

| Field | Value |
|---|---|
| **Language** | Dekker (honoring Theodorus Dekker) |
| **Version / Edition** | `0.2.0` / Edition `2027` |
| **Source Extension** | `.dk` |
| **Manifest / Proof Ledger / Metadata** | `dekker.toml` / `dekker.proofs.json` / `*.dmeta` |
| **Proprietary Binary Artifact** | `*.dlib` (paired with verifiable `*.dmeta`) |
| **Core Intermediate Representation** | `DIR` (Dekker Region IR) |
| **Standard Toolchain CLI** | `dekker` (`dev`, `build`, `prove`, `check`, `fuzz`, `context`, `spec`, `packet`, `inspect`, `lift`, `refine`, `import-c`, `mcp`, `migrate`) |

> **Document status:** This specification is being completed. **Dekker Core** rules in Sections 2–5, 9, and Appendix C are normative for `dekker0` / `dekker1`. Sections 6–8, 11, 12, and Appendix B describe Domain Extension Profiles and remain architectural sketches until those profiles are specified at the same depth. Appendix D lists remaining spec work. Implementation status lives in [`docs/ROADMAP.md`](ROADMAP.md); this document defines the language, not the current compiler bar.

> **Implementation Scope Split:** To prevent scope creep prior to self-hosting, this specification separates **Dekker Core** (`v0.1.x`–`v1.0`, the self-hosting bar for `dekker1`) from **Domain Extension Profiles** (`v1.x+`: GPU/NPU/AutoDiff, bare-metal WCET/HDL, frontier IP sealing, and binary lifting). See [`docs/ROADMAP.md`](ROADMAP.md) for exact milestone boundaries.

> **Normative Summary:** Dekker is a statically compiled systems programming language operating between Assembly and C. Built on one unified Struct-of-Arrays **Memory Region** substrate, zero-cost **`columns`/`interface`** abstractions, compiler-inferred **column effects**, developer-tailored **Environments**, hardware-enforced **zero-trust security**, an embedded **SMT proof engine**, verifiable **proprietary IP protection**, and **proof-carrying binary lifting**, Dekker delivers faster-than-C deterministic execution, invisible memory safety without garbage collection or borrow-checker friction, universal hardware reach, and zero-shot legibility for both human engineers and AI coding agents.

---

## 1. Design Philosophy, Pioneer Lineage & Foundational Laws

Dekker follows the industrial lineage of **Pascal** (structured typing), **Ada** (mission-critical contracts), and **Haskell** (pure effect systems). Its namesake, **Theodorus Dekker**, authored both *Dekker's algorithm* (the first provably correct mutual exclusion algorithm) and *Dekker's arithmetic* (exact, error-free floating-point splitting)—anchoring the language simultaneously in formal concurrency proofs and silicon-level numerical precision.

Dekker replaces the 1970s assumption of a flat, untyped global heap with one unified, cache-aligned container primitive: the **Memory Region**. Higher-level domain building blocks (`Text`, `Tasks<N>`, `Signal`, `Image`, `Tensor`, or user-defined structures) are ordinary `region` declarations authored in `Std` or user code, separated cleanly from orthogonal hardware-backing attributes (`[Static]`, `[GuardPaged]`, `[Resizable]`, `[Persistent]`, `[Gpu]`, `[Npu]`, `[Dma(...)]`, `[Ring]`, `[Tiled(...)]`, `[Tmr]`, `[Scrambled]`, `[Legacy]`).

### 1.1 The 10 Inviolable Laws of Dekker
1. **No Global Heap:** Ad-hoc `malloc`/`free` does not exist. All dynamic data resides in typed `region` slabs (including domain-named `std` regions) or lexically scoped `Arena` buffers.
2. **Column Disjointness (`noalias`):** Distinct columns of a Region—including flattened `include`d schemas—occupy physically separate arrays and are statically guaranteed never to alias.
3. **Type-Stable Memory:** Virtual pages backing a Region column can never be reinterpreted as another type until the entire Region is destroyed.
4. **Lexical Scope Non-Escape:** `Arena` allocations and contiguous view types (`Span<T>`, `ReadOnlySpan<T>`) carry static lexical scope depths and cannot outlive their defining owner or survive owner invalidation (`DK-E311`).
5. **Affine Ownership Only at Transfer Boundaries:** Copyable 32-bit `Id<P>` handles allow unrestricted cyclic graphs within a Region; move-once `OwnedId<P>` enforces single ownership across threads, channels, and nonces.
6. **Zero Null & Zero Exceptions:** Null pointers and stack-unwinding exceptions do not exist. Absence uses niche-packed `T?`; failure uses register-packed `T ! E`.
7. **Zero Ambient Authority:** Code has no implicit access to I/O, networking, clocks, FFI, MMIO, or inline assembly without explicit capability tokens permitted by `[ModulePolicy]` and `dekker.toml`.
8. **Zero Silent Overflow or Narrowing:** Standard arithmetic requires an SMT overflow proof or deterministic trap; wrap-around (`+%`) and saturation (`+|`) are explicit. Lossy conversions require `.ClampTo<T>()`, `.TryTo<T>()`, or `.ProvenTo<T>()`.
9. **Information-Flow Integrity:** `untrusted<T>`, `user<T>`, `secret<T>`, `phi<T>`, and `clearance<L, T>` enforce compile-time taint sanitization, single-copy kernel ingress, constant-time execution, and non-interference.
10. **One Canonical Form:** No preprocessor macros, no OOP class inheritance, no dynamic vtables (`dyn` / runtime vtable interfaces), no hidden allocations, and no syntactic synonyms—maximizing clarity for both humans and coding agents.

### 1.2 Architectural Compression Laws
* **One Universal Substrate, Composable Domain Blocks:** Hardware backing is expressed solely via attributes; domain containers (`Text`, `Tasks`, `Signal`, `Image`, `Tensor`) are standard `region` definitions rather than bespoke compiler keywords.
* **Zero-Cost Abstraction Without Inheritance:** Structural sharing uses flat `columns` + `include` + `where P : has Schema`; behavioral polymorphism uses 100% statically monomorphized `interface` + `implement`; runtime heterogeneity uses cache-dense `variant region`.
* **One Effect Engine, Four Payoffs:** Interprocedural column-effect inference (`R`/`W`/`S`) simultaneously drives zero-alias SIMD optimization, lock-free `parallel`/`pipeline` scheduling, information-flow security, and compact `dekker context` agent skeletons.
* **Heavy Theory Inside, C/C# Outside:** Region Calculus, Affine Logic, Hoare Logic, Kahn Process Networks, Denning Lattices, Codd Relational Algebra, and Reverse-Mode AutoDiff operate inside the compiler; source code remains clean C/C#-familiar syntax.

---

## 2. Lexical Structure, File Anatomy & Canonical Grammar

### 2.1 Lexical Rules
* **Encoding:** Strictly valid UTF-8 source files.
* **Comments:** `//` line comments and `/* ... */` nestable block comments. `//!` documents the module. `///` attaches structured documentation to the following declaration. Doc comments are Markdown and follow the `rustdoc` section model: `# Examples`, `# Errors`, `# Returns`, and intra-doc links such as `[Transfer]` or `[Ledger.Transfer]`.
* **Numeric & Unit Literals:** Underscore separators (`65_536`, `0x504C_4E31`, `0b1010_0101`), explicit type/unit suffixes (`1.5f<m>`, `50.ms`, `48_000.Hz`, `64.KB`, `19.99m`). No implicit integer-to-float or narrowing conversions.
* **Uniform Statement Terminators (C# Discipline):** Every statement and single-line declaration ends with `;` (including `return`, `break`, `continue`, `namespace`, `using`, and fields). Brace-delimited blocks `{ ... }` (`if`, `for`, `foreach`, `while`, `struct`, `enum`, `interface`, `implement`, `region`, functions, `pipeline`, `claim`) never take a trailing `;`.
* **Zero-Config Canonical Formatting & Naming Truth (`dekker fmt`):** Dekker ships a single, non-configurable canonical formatter (zero style flags, verified in CI via `dekker fmt --check`) that adopts `rustfmt` whitespace defaults: UTF-8 (no BOM), `LF` line endings, 4-space indentation, no hard tabs, no trailing whitespace, one trailing newline, 100-character target width, spaces around binary operators, no space between a callee and `(`, no space before `,` or `;`, space after `,` and `:`, no spaces around `.` or `..`, unary operators tight to their operand (`!x`, `-x`), **same-line opening `{` everywhere** (Java / 1TBS style), **mandatory `{ ... }` braces** on all `if`/`else`/`for`/`while`/`foreach` bodies (`DK-E131`), at most one blank line between items, alphabetically sorted deduplicated `using` imports, `PascalCase` for types/namespaces/columns/fields/functions/interfaces/pipelines, and **`camelCase`** for local variables and parameters (`DK-E012`).
* **No Preprocessor:** `#include`, `#define`, and text macros are prohibited. Conditional compilation uses `comptime if (...)`.
* **Mandatory File Anatomy:** Every `.dk` file must follow this exact top-to-bottom section order (enforced by `dekker check`):
  1. Optional `[ModulePolicy(...)]` header (package-wide defaults live in `dekker.toml`; Modules only declare overrides)
  2. `namespace <QualIdent>;` and explicit `using <QualIdent>;` imports (no wildcard `using *`)
  3. Domain declarations. Core: `unit`, `enum`, `struct`, `wire struct`, `columns`, `interface`, `region`, `variant region`. Profile-only: `space`, `lattice`, `environment`, `mmio`
  4. Executable declarations. Core: `implement`, functions, `pipeline`. Profile-only: `delegate`, `protocol`, `schedule`, `extern "C"`
  5. Verification declarations (`claim` blocks)

### 2.2 Complete Core Grammar (EBNF)

Profile-only productions (`space`, `lattice`, `mmio`, `protocol`, `schedule`, `extern`, `delegate`) are listed in Appendix B. They are not Core.

```ebnf
Module           ::= PolicyAttr? "namespace" QualIdent ";" UsingDecl* TopDecl* ;
PolicyAttr       ::= "[" "ModulePolicy" "(" PolicyItem ("," PolicyItem)* ","? ")" "]" ;
PolicyItem       ::= Ident "=" Expr ;
UsingDecl        ::= "using" QualIdent ("as" Ident)? ";" ;

TopDecl          ::= UnitDecl | EnumDecl | StructDecl | WireStructDecl
                   | ColumnsDecl | InterfaceDecl | PhaseDecl | RegionDecl | VariantRegionDecl
                   | LatticeFnDecl | ImplementDecl | FnDecl | PipelineDecl | MigrateDecl | ClaimDecl ;

UnitDecl         ::= "unit" Ident ("=" UnitExpr)? ";" ;
EnumDecl         ::= AttrList? "enum" Ident (":" PrimInt)? "{" EnumVar ("," EnumVar)* ","? "}" ;
EnumVar          ::= Ident ("=" Expr)? ;
StructDecl       ::= AttrList? "struct" Ident TypeParams? "{" FieldDecl+ "}" ;
WireStructDecl   ::= AttrList? "wire" "struct" Ident "{" FieldDecl+ "}" ;
FieldDecl        ::= AttrList? Type Ident ";" ;

ColumnsDecl      ::= AttrList? "columns" Ident TypeParams? "{" ColumnDecl+ "}" ;
InterfaceDecl    ::= AttrList? "interface" Ident TypeParams? "{" InterfaceMethod+ "}" ;
InterfaceMethod  ::= AttrList? ReturnType Ident TypeParams? "(" ParamList? ")"
                     EffectClause* ContractClause* ";" ;
ImplementDecl    ::= AttrList? "implement" QualIdent TypeArgs? "for" Type WhereClause? "{" FnDecl+ "}" ;

PhaseDecl        ::= AttrList? "phase" Ident "{" Ident ("->" Ident)* ";"? "}" ;
RegionDecl        ::= AttrList? "region" Ident TypeParams? ("[" Expr "]")? ("in" Ident "." Ident)? "{" RegionMember+ "}" ;
VariantRegionDecl ::= AttrList? "variant" "region" Ident TypeParams? "[" Expr "]" ("in" Ident "." Ident)?
                     "{" RegionMember* CaseDecl+ "}" ;
RegionMember      ::= IncludeDecl | ColumnDecl ;
IncludeDecl       ::= "include" QualIdent TypeArgs? ";" ;
ColumnDecl        ::= AttrList? ("derived" | LatticeColSpec)? Type Ident ("=" Expr)? ";" ;
LatticeColSpec    ::= "lattice" "(" QualIdent ("," LatticeArg)* ")" ;
LatticeArg        ::= (Ident "=")? Expr ;
LatticeFnDecl     ::= AttrList? "pub"? "lattice" ReturnType Ident "(" ParamList? ")" Block ;
CaseDecl          ::= "case" Ident "{" RegionMember+ "}" ;

FnDecl           ::= AttrList? ReturnType Ident TypeParams?
                     "(" ParamList? ")" WhereClause? EffectClause* ContractClause*
                     (Block | "todo" ";") ;
WhereClause      ::= "where" WherePred ("," WherePred)* ;
WherePred        ::= Ident ":" ("has" QualIdent TypeArgs? | QualIdent TypeArgs?) ;
ParamList        ::= Param ("," Param)* ","? ;
Param            ::= ("in" | "ref" | "out" | "move")? Type Ident ;
ReturnType       ::= Type ("!" Type)? ;

EffectClause     ::= ("reads" | "writes" | "mutates_layout") "(" ColumnRefList ")" ;
ContractClause   ::= ("requires" | "ensures" | "invariant") "(" Expr ")" ;

PipelineDecl     ::= AttrList? "pipeline" Ident "(" ParamList? ")" "{" Stmt+ "}" ;
MigrateDecl      ::= AttrList? "migrate" "region" Ident "->" Ident ContractClause*
                     "{" (MigrateClause | ContractClause ";"?)+ "}" ;
MigrateClause    ::= "keep" Ident ";"
                   | "rename" Ident "->" Ident ";"
                   | "drop" Ident ";"
                   | "add" Ident "=" Expr ";"
                   | "transform" Ident "->" Ident "=" Expr ";" ;
ClaimDecl        ::= "claim" StringLit "{" VerifyStmt+ "}" ;
VerifyStmt       ::= "verify" ("static_proof" | "policy") "(" ArgList ")" ";" ;

Type             ::= BaseType TypeArgs? UnitSuffix? "?"? ("!" Type)? ;
BaseType         ::= PrimType | "str" | "Text" | "Arena" | "TextId"
                   | "Id" | "OwnedId" | "ProvenId" | "SliceRange"
                   | "ChunkPool" | "ChunkRange" | "SliceBuilder"
                   | "Span" | "ReadOnlySpan" | "OwnedRegion" | "Channel" | QualIdent ;
PrimType         ::= "void" | "bool" | "byte"
                   | "u8" | "u16" | "u32" | "u64"
                   | "i8" | "i16" | "i32" | "i64"
                   | "f32" | "f64" ;
TypeArgs         ::= "<" TypeArg ("," TypeArg)* ">" ;
TypeArg          ::= Type | Ident ;
UnitSuffix       ::= "<" Ident ">" ;

Block            ::= "{" Stmt* "}" ;
Stmt             ::= VarDecl ";"
                   | "using" VarDecl ";"
                   | AssignStmt ";"
                   | Expr ";"
                   | IfStmt | SwitchStmt | WhileStmt | ForStmt | ForeachStmt
                   | ParallelStmt | SnapshotStmt
                   | "break" ";" | "continue" ";"
                   | "return" Expr? ";" ;
VarDecl          ::= "var" Ident "=" Expr
                   | Type Ident "=" Expr ;
AssignStmt       ::= Expr AssignOp Expr ;
AssignOp         ::= "=" | "+=" | "-=" | "*=" | "/=" ;
IfStmt           ::= "if" "(" Expr ")" Block ("else" (IfStmt | Block))? ;
SwitchStmt       ::= "switch" "(" Expr ")" "{" SwitchArm+ "}" ;
SwitchArm        ::= ("case" Expr | "default") ":" Block ;
WhileStmt        ::= "while" "(" Expr ")" Block ;
ForStmt          ::= "for" "(" ForInit? ";" Expr? ";" ForStep? ")" Block ;
ForInit          ::= VarDecl | AssignStmt ;
ForStep          ::= AssignStmt | Expr ;
ForeachStmt      ::= "foreach" "(" "var" Ident "in" Expr ")" Block ;
ParallelStmt     ::= "parallel" Block
                   | "parallel" "foreach" "(" "var" Ident "in" Expr ")" ReduceClause? Block ;
ReduceClause     ::= "reduce" "(" ReduceItem ("," ReduceItem)* ","? ")" ;
ReduceItem       ::= Ident ":" ("+" | "*" | "min" | "max" | "&" | "|") ;
SnapshotStmt     ::= "snapshot" "(" Expr ")" Block ;

Expr             ::= CoalesceExpr ;
CoalesceExpr     ::= QueryExpr ("??" CoalesceExpr)? ;
QueryExpr        ::= OrExpr | "query" "(" Expr ")" ("|>" QueryStage)+ ;
QueryStage       ::= ("join" | "semi_join") "(" Expr "," "(" Ident "," Ident ")" "=>" Expr ")"
                   | ("where" | "map" | "group_by" | "sum" | "min" | "max")
                     "(" (Ident | "(" Ident "," Ident ")") "=>" Expr ")"
                   | "count" "(" ")" ;
OrExpr           ::= AndExpr ("||" AndExpr)* ;
AndExpr          ::= BitOrExpr ("&&" BitOrExpr)* ;
BitOrExpr        ::= BitXorExpr ("|" BitXorExpr)* ;
BitXorExpr       ::= BitAndExpr ("^" BitAndExpr)* ;
BitAndExpr       ::= CmpExpr ("&" CmpExpr)* ;
CmpExpr          ::= AddExpr (CmpOp AddExpr)? ;
CmpOp            ::= "==" | "!=" | "<" | "<=" | ">" | ">=" ;
AddExpr          ::= MulExpr (AddOp MulExpr)* ;
AddOp            ::= "+" | "-" | "+%" | "-%" | "+|" | "-|" ;
MulExpr          ::= UnaryExpr (MulOp UnaryExpr)* ;
MulOp            ::= "*" | "/" | "%" | "*%" | "*|" ;
UnaryExpr        ::= ("-" | "!") UnaryExpr | PostfixExpr ;
PostfixExpr      ::= PrimaryExpr Postfix* ;
Postfix          ::= "." Ident
                   | "[" Expr "]"
                   | "[" Expr ".." Expr "]"
                   | "(" ArgList? ")"
                   | "?"
                   | "is" ("ok" | "err" | "some") ("var" Ident)? ;
PrimaryExpr      ::= IntLit | FloatLit | StringLit
                   | "true" | "false" | "none"
                   | "ok" Expr? | "err" Expr
                   | QualIdent
                   | "(" Expr ")"
                   | StructLit ;
StructLit        ::= QualIdent "{" (Ident "=" Expr ("," Ident "=" Expr)* ","?)? "}" ;
ArgList          ::= Expr ("," Expr)* ","? ;
```

Control-flow bodies (`if`, `else`, `while`, `for`, `foreach`, `switch` arms) always require `{ ... }` (`DK-E131`). Mixing bitwise operators with arithmetic/comparisons, or mixing `&&` with `||`, requires parentheses (`DK-E145`).


### 2.3 Code Organization & Standard Taxonomy
Dekker uses plain, self-describing engineering terminology across the entire toolchain (avoiding ecosystem-specific slang such as *crates* or *gems*):

| Level | Dekker Term | Role & Boundary | Representation |
|---|---|---|---|
| **1. File** | **Module** | Atomic unit of compilation, `[ModulePolicy]`, and verification (one file = one Module) | `*.dk` |
| **2. Grouping** | **Namespace** | Logical dot-separated naming hierarchy preventing symbol collisions | `namespace A.B;` / `using A.B;` |
| **3. Reusable Code** | **Library** | Reusable collection of Modules with no `Main()` entry point (open source or sealed binary) | Source Modules or `*.dlib` + `*.dmeta` |
| **4. Runnable Binary** | **Application** | Target defining a `Main()` entry point compiled to a native binary, firmware image, or shader bundle | Native executable / firmware |
| **5. Distribution Unit** | **Package** | Unit of versioning, SHA-256 pinning, and capability ceilings (provides a Library, Applications, or both) | `dekker.toml` (`[package]`) |
| **6. Multi-Package Repo** | **Workspace** | Repository coordinating multiple local Packages under shared `environment` rules and proof manifests | Root `dekker.toml` (`[workspace]`) |
| **7. Runtime Extension** | **Plugin** | Dynamically loaded, zero-capability, `[MaxCycles]`-bounded native extension in a guard-paged sandbox | `dekker build --plugin` |
| **8. Core Packages** | **Standard Library (`Std`)** | Compiler-shipped core Packages (`Std.Math`, `Std.Dsp`, `Std.Vision`, `Std.Ai`, `Std.Crypto`) | `using Std.Math;` |

### 2.4 Core Keywords

`namespace`, `using`, `as`, `unit`, `lattice`, `enum`, `struct`, `wire`, `columns`, `interface`, `implement`, `for`, `region`, `variant`, `case`, `include`, `where`, `has`, `reads`, `writes`, `mutates_layout`, `requires`, `ensures`, `invariant`, `pipeline`, `parallel`, `foreach`, `in`, `ref`, `out`, `move`, `var`, `if`, `else`, `switch`, `default`, `while`, `break`, `continue`, `is`, `some`, `return`, `ok`, `err`, `todo`, `query`, `claim`, `verify`, `true`, `false`, `none`.

`const`, `ghost`, `comptime`, `async`, and `extern` are reserved. Core does not yet specify their semantics.

### 2.5 Names, Entry Point & Builtins

* **Naming:** types, columns, fields, functions, interfaces, and pipelines are `PascalCase`. Locals, parameters, loop variables, `out var` cursors, and query lambda parameters are `camelCase` (`DK-E012`).
* **`Main`:** an application defines `i32 Main()`. The return value is the process exit code. Command-line arguments are read with `CliArgCount()` and `CliArgAt(i)`.
* **Core builtins** (no capability unless noted):

| Builtin | Signature | Notes |
|---|---|---|
| `PrintStr` | `void PrintStr(str s)` | Writes `s` and a newline |
| `PrintU64` | `void PrintU64(str label, u64 v)` | Also accepts integer-like values |
| `PrintI64` | `void PrintI64(str label, i64 v)` | |
| `PrintF32` | `void PrintF32(str label, f32 v)` | |
| `Assert` | `void Assert(bool cond)` | Traps if `cond` is false |
| `StrLen` | `u32 StrLen(str s)` | Byte length |
| `StrByteAt` | `u8 StrByteAt(str s, u32 i)` | Traps if `i >= StrLen(s)` |
| `StrEq` | `bool StrEq(str a, str b)` | |
| `CliArgCount` | `u32 CliArgCount()` | Includes the executable name |
| `CliArgAt` | `str CliArgAt(u32 i)` | |
| `FsReadFile` | `bool FsReadFile(str path, Arena buf)` | Requires `[Capability(Fs)]` (`DK-E706`) |
| `FsWriteFile` | `bool FsWriteFile(str path, str data)` | Requires `[Capability(Fs)]` |
| `FsWriteArena` | `bool FsWriteArena(str path, Arena buf)` | Requires `[Capability(Fs)]` |

Integer types expose `T.MaxValue`. Byte-size suffixes `KB` and `MB` scale an integer literal (`64.KB`).

---

## 3. Type System, Data Algebra & Zero-Cost Abstractions

### 3.1 Primitive & Hardware-Direct Types

| Category | Types | Representation & Guarantee |
|---|---|---|
| **Fixed Integers (Core)** | `i8, i16, i32, i64`, `u8, u16, u32, u64`, `bool`, `byte` | Exact two's-complement widths. `byte` is an alias of `u8` |
| **Floating Point (Core)** | `f32`, `f64` | IEEE-754 binary32 / binary64 |
| **Text views (Core)** | `str`, `Text`, `TextId` | `str` is a lexical UTF-8 view. `Text` is the Core intern pool. `TextId` is a 32-bit intern handle (`0` = empty) |
| **Handles (Core)** | `Id<R>`, `OwnedId<R>`, `SliceRange<R>` | See Section 4 |
| **Profile scalars** | `i24`/`u24`/`i128`/`u128`, `f16`/`bf16`/`fp8_*`/`f64x2`, `q15`/`q31`/`q63`, `c32`/`c64`, `decimal128`, `u256`/`u512`, SIMD tiles | Specified with their Domain Profiles; not Core |

### 3.2 Algebraic Aggregates, Optionals & Error Unions
* **`struct`:** Stack- or column-resident product type with deterministic alignment and zero inheritance or vtables.
* **`wire struct`:** Explicitly endian-tagged (`[Endian(Little | Big)]`), `[Packed]`, zero-padding, pointer-free layout for network protocols, file formats, and DMA descriptors. Exposes `WireType.TryDecode(untrusted<ReadOnlySpan<byte>>, out var val)`.
* **`T?` (Zero-Null Optional):** Represents absence without null pointers. The absent value is `none`. `none` requires an expected optional type; `var x = none;` is ill-typed. A value of type `T` converts to `T?`. A value of type `T?` does **not** convert to `T`. Unwrap with `opt ?? fallback`, `if (opt is some var x)`, or `switch`. `Id<P>?` uses handle `0` (`DK_ID_NONE`) as its niche and has the same width as `Id<P>`. Other Core scalar optionals use a tagged representation. `??` requires an optional left-hand side. `is some` requires an optional scrutinee.
* **`T ! E` (Register-Packed Result):** Fallible return union. Success is `ok` or `ok expr`; failure is `err expr`. Propagate with postfix `?` only inside a function whose return type is `U ! E` with a compatible error type. Match with `if (expr is ok var v)` / `if (expr is err var e)` / `switch`. A `T ! E` value is not silently usable as `T`.

### 3.3 Refinement Types: Units, Ranges, Time & 3D Spaces
All refinement wrappers erase completely to raw scalar or SIMD registers in compiled binaries (zero runtime overhead):

* **Physical Units of Measure:** Declared with `unit m; unit s; unit mps = m / s;` and attached as `f32<m>`, `f64<mps>`. Dimensional algebra is checked statically (`f32<mps> * f32<s> == f32<m>`).
* **Bounded Numeric Ranges:** `f32<mL_hr>[0.0 .. 120.0]` or `u32[1 .. 64]`. Assignments outside proven bounds require explicit `Math.Clamp` or checked conversion.
* **Physical Time Domains:** `time<Tai>`, `time<Utc>`, `time<Gps>`, `time<Met>` paired with `duration<ns | us | ms | s>`. Mixing epochs without an explicit conversion table is a compile error.
* **3D Coordinate Spaces:** `space World : RightHanded, ZUp;` parameterizes `vec3<Space, Unit>` and `Transform<From, To>`, preventing frame and handedness mix-ups across robotics and 3D engines.

### 3.4 Zero-Cost Abstraction: Shared Column Schemas (`columns`) & Static Interfaces (`interface` + `implement`)
Dekker separates **structural reuse** from **behavioral polymorphism** so shared characteristics across types never require OOP inheritance, hidden object headers, or runtime vtables:

1. **Shared Column Schemas (`columns` + `include` + `has`):**
   * `columns Kinematics { [Align(64)] vec3<World, m> Pos; [Align(64)] vec3<World, mps> Vel; }` declares a pure, method-free bundle of SoA columns.
   * `include Kinematics;` inside any `region` or `variant region` case flattens those columns directly into the Region as independent `noalias` arrays. Duplicate column names are a compile error (`DK-E214`)—zero silent shadowing.
   * Functions constrain generic Region parameters via `where P : has Kinematics`. Monomorphization specializes directly to each concrete Region's column base pointers while preserving exact per-column `R`/`W` effect inference so unrelated columns continue to run in `parallel`.
2. **Contract-Aware Static Traits (`interface` + `implement`):**
   * `interface` declares a shared static behavioral contract (e.g., `Queryable`, `Scrubbable`, `WindowedDsp`, `WireCodec`, `Numeric`).
   * Interface methods may specify `requires`/`ensures` SMT contracts and effect bounds (`[Pure]`, `reads(...)`); every `implement Interface for Type` is verified against the interface's contracts at compile time.
   * **Strictly Static Dispatch:** Every generic call `where T : Interface` is monomorphized at `comptime`. Dynamic dispatch (`dyn`), heap-boxed interface objects, and vtables are prohibited; runtime heterogeneity is modeled explicitly with cache-dense `variant region`.

```csharp
columns Kinematics { [Align(64)] vec3<World, m> Pos; [Align(64)] vec3<World, mps> Vel; }
interface Scrubbable { u32 ScrubStep() ensures(result >= 0); }

[Static, Tmr, Scrub(50.ms)]
region Drones[4_096] { include Kinematics; f32<m> Ceiling; }

[Gpu]
region Debris[65_536] { include Kinematics; f32 MassKg; }

[Vectorize]
void StepMotion<P>(P entities, f32<s> dt) where P : has Kinematics {
    parallel foreach (var e in entities) {
        e.Pos += e.Vel * dt;
    }
}
```

### 3.5 Operator & Conversion Semantics
* **BODMAS & Partial Precedence (`DK-E145`):** Standard arithmetic follows BODMAS (`*`/`/`/`%` bind tighter than `+`/`-`) with `(...)` grouping, and control-flow conditions use explicit `(...)`. Mixing unrelated operator families without explicit parentheses—specifically bitwise (`&`, `|`, `^`) with comparison/arithmetic (`flags & 1 == 0`) or mixed `&&` and `||` (`a && b || c`)—is a compile error (`DK-E145`).
* **Arithmetic:** `+`, `-`, `*`, `/` require static SMT overflow proof or emit a deterministic trap. Explicit alternatives: wrapping (`+%`, `-%`, `*%`) and saturating (`+|`, `-|`, `*|`).
* **Bit-Slicing:** `word[15..8]` extracts an 8-bit unsigned value (width checked at compile time; lowers to `BEXTR`/`UBFX`); `word[12]` reads or writes a single bit.
* **Pipe Composition:** `a |> F(b)` desugars deterministically to `F(a, b)`, powering zero-allocation relational `query` chains and DSP filter stages.
* **Explicit Conversions Only:** Narrowing or float-to-integer casts use `.ClampTo<T>()` (saturating), `.TryTo<T>()` (returning `T?`), or `.ProvenTo<T>()` (requiring an SMT range proof). Core currently requires those conversions to be written explicitly; implicit narrowing is illegal.
* **Literal typing:** an unsuffixed integer literal is context-typed. It may initialize or be passed where an integer, enum, `TextId`, or `Id<R>` is expected. An unsuffixed float literal is context-typed as `f32` or `f64`. There is no implicit integer-to-float conversion.
* **No implicit optional unwrap:** using `T?` where `T` is required is a type error.

### 3.6 Core Typing Rules

`dekker check` rejects a Core module unless all of the following hold:

1. Every referenced type, function, region, schema, and local is declared (`DK-E301`, `DK-E302`).
2. Initializers, assignments, arguments, and returns match the expected type (`DK-E303`).
3. Calls pass the declared number of arguments (`DK-E304`).
4. A non-`void` function returns a value on every reachable path (`DK-E305`).
5. `in` parameters and cursors obtained from an `in` region are not written (`DK-E306`).
6. `implement I for T` provides every method of `I` with a matching signature (`DK-E307`).
7. Field, column, and method names exist on the receiver type (`DK-E308`).
8. `break` / `continue` appear only inside a loop (`DK-E309`).
9. `if` / `while` conditions have type `bool`.
10. Duplicate type, function, region, or pipeline names are rejected (`DK-E211`).

---

## 4. The Memory Region Model, Composable Backing & Runtime Layout

### 4.1 Orthogonal Separation: Hardware Backing vs. Domain Building Blocks
Every persistent container in Dekker is declared with the single `region` (or `variant region`) primitive. Complexity is decomposed cleanly along two independent axes:

#### Axis A — Composable Backing & Hardware Attributes (Applicable to Any `region`)

| Attribute | Backing & Semantics |
|---|---|
| `[GuardPaged]` | Default in `Std.Env.Sys`: virtual-reserved slab with `PROT_NONE` guard gaps isolating columns |
| `[Static]` | Fixed SRAM/linker section (`[Section(".sram")]`) + hardware MPU descriptors (no MMU required) |
| `[Resizable]` | Reserves large contiguous virtual window and commits pages in place with zero copy/invalidation (when `NoDynamicGrowth = false`) |
| `[Persistent]` | NVMe/mmap storage backed by double-buffered Write-Ahead Log and atomic `CommitEpoch()` |
| `[Gpu]` / `[Shared]` | Maps columns 1:1 to GPU SSBOs (SPIR-V/PTX/Metal/DXIL) with warp-coalesced alignment |
| `[Npu]` | Places quantized tile columns into accelerator/NPU SRAM |
| `[Dma(Mode)]` | Pointer-free, secret-free, IOMMU-mapped (`DeviceReadOnly`, `DeviceWriteOnly`, `Bidirectional`) |
| `[Ring]` | Core (`R030`): zero-arg attribute valid only on `Channel<OwnedId<R>, Cap>` declarations (`DK-E504` on non-`Channel` targets); Domain Profile: circular power-of-two DSP addressing |
| `[Tiled(N)]` | Hardware `N x N` block tiling for 2D/3D spatial locality |
| `[Tmr]` & `[Scrub(T)]` | 3 spatially separated copies per column with branchless majority voting & periodic SEU scrub |
| `[Scrambled]` | Per-build and per-boot randomized column base addresses and guard-gap strides |
| `[Snapshot]` | Enables transactional `snapshot (r) { ... }` blocks with `DIR` `WriteMask`-only columnar CoW (`M4`) |
| `[Interned]` | Content-addressed hash-consed immutable SoA slab (`Intern`/`TryIntern`/`Find`, `M14`) |
| `[AppendDelta]` / `[AppendDelta(Cap)]` | Hardware-`PROT_READ` frozen base slab + bounded multi-column write-delta overlay (`M18`) |
| `[CascadeFrom(Parent)]` *(Column)* | Declares parent-child foreign-key cascade ownership for `SweepOrphans` and automatic `pipeline` sweeps (`M3`) |
| `[Mpk]` / `[Mte]` | Intel MPK/PKU `WRPKRU` column write-gating and ARM MTE hardware epoch tagging (`M7`) |
| `[Scratch]` *(Column)* | Marks transient pipeline columns eligible for SMT-verified disjoint-wave physical page overlay (`M8`) |
| `[BitPacked]` / `[PackedBits(W)]` / `[AoSoA(16)]` *(Column/Region)* | 1-bit `bool` bitsets, SMT-range-checked `W`-bit integer packing, and 16-lane AoSoA SIMD tiling (`M9`) |
| `[Compressed]` / `[Compressed(FoR\|Delta)]` *(Column)* | In-RAM 64-element SIMD frame-of-reference / delta columnar compression (`M16`) |
| `[FuseBits(Group)]` *(Column)* | Packs co-accessed sub-word columns ($\le 64$ bits total) into a shared 64-bit word column (`M24`) |
| `[CacheColor]` / `[PinL2]` / `[Tcm]` | Prime cache-line column staggering, L2 residency hint, and `[Static]` SRAM/TCM placement (`M20`) |
| `[Cold]` *(Column)* | Lazy demand residency with `r.AdviseCold(Col)` paging hints (`M21`) |
| `[SharedMem]` / `[SharedCap]` | Pointer-free cross-process shared-memory regions and column-mask capability delegation (`M10`/`M22`) |
| `[HardenedGuard]` / `[DeterministicAddr]` | Randomized inter-column VA guard gaps vs deterministic fixed offsets (`M23`) |
| `[HugePages]` / `[StreamWrite]` *(Region/Fn)* | 2 MiB transparent huge pages (`U7`) and non-temporal `MOVNT`/`STNP` write-only loops (`U1`) |
| `[Diff]` *(Column/Fn)* | Synthesizes zero-`malloc` physical shadow adjoint columns (`Grad<Col>`, `r.ZeroGrads()`) and forward/reverse AutoDiff helpers (`Grad`, `GradBackward`, `F14`, `DK-E325`) |
| `[Shape(D0, ...)]` *(Region)* | Binds static rank-1..4 tensor dimensions whose product equals `Cap` for unit-checked `einsum` contractions (`F19`, `DK-E325`, `DK-E312`) |
| `[Replicated]` *(Region)* | Pointer-free CRDT region requiring `lattice(...)` merge specs on every non-companion physical column and exposing `dst.Merge(src)` (`F22`, `DK-E325`) |
| `[Legacy]` | Quarantined flat byte slab (`LegacyRam`) for proof-carrying binary lifting |

#### Axis B — Standard Library Domain Building Blocks (Authored as `region` in `Std`)

| Domain Type (`Std`) | Underlying `region` Realization | Typical Composed Usage |
|---|---|---|
| `Text` | Core intern pool; architectural target is a `Std` `region` | `using var text = Text.Init();` / `Text.Init(cap)` |
| `Tasks<N>` | Fixed-capacity slab of stackless coroutine state frames | `Tasks<1_024> IoLoop;` |
| `Signal<Rate, Ch, Fmt>` | Sample-rate & unit-typed multi-channel DSP slab | `[Ring, Dma(DeviceWriteOnly)] Signal<48_000.Hz, 64, q31<Pa>> Hydrophones[1_024];` |
| `Image<W, H, Fmt, Color>` | Color-space & format-typed pixel slab | `[Gpu, Dma(DeviceWriteOnly), Tiled(64)] Image<640, 480, Rgb8, Srgb> Cam;` |
| `Tensor<D0, ..., Elem>` | Symbolic shape-checked multi-dimensional tensor slab | `[Gpu] Tensor<1, 3, 224, 224, bf16> PolicyInput;` |
| `Arena` *(Lexical)* | Stack/bump scratchpad (`using var s = Arena.Scratch(64.KB);`) | Non-escaping `Span<T>` temporary buffers |
| `SliceRange<R>` *(Value)* | Packed `(Offset: u32, Len: u32)` slice into contiguous `region` slots (`TryGetAt`) | Zero-heap variable-length child lists (ASTs, graphs, ECS) |

Because domain building blocks are ordinary `region` definitions rather than compiler-hardcoded keywords, any user-defined building block (`Octree`, `OrderBook`, `VoxelGrid`) composes identically with `[Static]`, `[Tmr]`, `[Gpu]`, `[Persistent]`, `columns`, and `interface`.

### 4.2 Virtual Memory Map & Guard-Page Isolation (`[GuardPaged]` / 64-bit)
A `[GuardPaged]` Region reserves a contiguous virtual address window up front (`mmap(PROT_NONE)` / `VirtualAlloc(MEM_RESERVE)`) and commits physical pages lazily in 64 KB or 2 MB huge-page increments. Unmapped `PROT_NONE` guard gaps (at least 64 KB) isolate metadata and every individual column so out-of-bounds access faults in the CPU's MMU at zero instruction cost:

```text
[ Header (64B) ][ 2-Level Summary Mask ][ Liveness Bitset (N/8 B) ][ Gen Table (2N B) ]
                                  |--- PROT_NONE Guard Gap (>= 64 KB) ---|
[ Column 0 (Align 64B / 2MB Huge Page, Lazy RW)                                        ]
                                  |--- PROT_NONE Guard Gap (>= 64 KB) ---|
[ Column 1 (Align 64B / 2MB Huge Page, Lazy RW)                                        ]
```

### 4.3 Handle Bit-Packing & Affine Transfer
* **Standard 32-Bit `Id<P>`:** Bits `0..21` = Slot Index (up to 4,194,304 slots); Bits `22..31` = 10-bit Generation Epoch (`0` reserved for null/empty `DK_ID_NONE`).
  * `[StrictEpoch]` enforces strict 10-bit generation-epoch tracking (opting out of automatic `[Monotonic]` inference; mutually exclusive with `[Monotonic]` (`DK-E303`) and `[Frame]` (`DK-E319`)) and permanently retires exhausted slots at epoch `1023` (tracked via `r.RetiredCount`) until quiescent compaction (`Compact`) resets epochs.
  * `[LargeRegion]` widens slot indices to 40+ bits.
  * Custom 8/16-bit Environments (`Target.HandleBits = 8 | 16`) pack indices directly into `u8`/`u16` with static SMT safety.
* **Liveness Verification (`TryGet`):** `p.TryGet(id, out var cursor)` validates index bounds, liveness bit, and epoch tag once (~1–2 cycles) and exposes a register-resident verified cursor inside the block with zero subsequent checks.
* **Zero-`S(R)` Static Epoch Elision:** Whenever the interprocedural column-effect analyzer proves a function or scope performs no structural mutations (`S(R)` — no `Spawn`/`Destroy`) on Region `R`, redundant `TryGet` bounds/epoch checks on already-validated handles are elided automatically at compile time.
* **Affine `OwnedId<P>`:** Acquired via `pool.AcquireOwned()` or `pool.TryAcquireOwned() -> OwnedId<P>?`. Can be transferred via `move slot` across functions, bindings, or `channel<OwnedId<P>>`, or returned via `pool.Release(move slot)`. Post-move use fails closed (`DK-E315`) and dropping without `Release` or `move` fails closed (`DK-E316`).
* **Epoch wrap (`[StrictEpoch]`):** a 10-bit epoch has 1,023 live generations (`1..=1023`) after reserving `0`. Core requires `TryGet` to reject a handle whose epoch does not match the slot; destroying a slot at epoch `1023` permanently retires that slot (incrementing `r.RetiredCount`) rather than wrapping back to `1`, so stale handles can never silently alias a recycled slot until quiescent compaction (`Compact`) resets epochs.

### 4.5 Core Region, Text, Arena & SliceRange APIs

**Region `R`:**

| Operation | Result | Rule |
|---|---|---|
| `R.Init()` | `R` | Creates a live region. Prefer `using var r = R.Init();` |
| `r.Spawn()` | `Id<R>` | Allocates a live slot. Traps deterministically if the region is full or exhausted |
| `r.SpawnDefault()` | `Id<R>` | Allocates a zero-initialized live slot. Traps if full or exhausted |
| `r.Spawn(RTag.Case)` | `Id<R>` | `variant region` only; sets `Tag`. Traps if full or exhausted |
| `r.TrySpawn()` | `Id<R>?` | Fallible allocation; returns `none` (`DK_ID_NONE` niche) if full or exhausted |
| `r.TrySpawnDefault()` | `Id<R>?` | Fallible zero-initialized allocation; returns `none` if full or exhausted |
| `r.TrySpawn(RTag.Case)` | `Id<R>?` | `variant region` only; sets `Tag`, returns `none` if full or exhausted |
| `r.TryGet(id, out var e)` | `bool` | True iff `id` is live and the epoch matches; binds cursor `e` |
| `r.TryGetAt(slot, out var e)` | `bool` | True iff `slot` is live; binds cursor `e` |
| `r.Destroy(id)` | `void` | Ends the slot and increments its epoch (retiring the slot at epoch `1023`). Requires a mutable region |
| `r.AcquireOwned()` | `OwnedId<R>` | Allocates a uniquely owned affine handle. Traps deterministically if full or exhausted |
| `r.TryAcquireOwned()` | `OwnedId<R>?` | Fallible affine allocation; returns `none` (`DK_ID_NONE` niche) if full or exhausted |
| `r.Release(move id)` | `void` | Consumes and destroys an affine `OwnedId<R>`. Post-release use fails with `DK-E315` |
| `r.ColumnSpan(Col)` | `Span<T>` / `ReadOnlySpan<T>` | Non-escaping lexical view over live contiguous column `Col` (`ReadOnlySpan<T>` on `in R`) |
| `dst.PageFlip(move src)` | `void` | `[PageFlip]` regions only; transfers `src`'s backing slab into `dst` in $O(1)$ without copying (`DK-E315` on post-move use of `src`) |
| `a.PageFlipSwap(ref b)` | `void` | `[PageFlip]` regions only; swaps backing slabs of `a` and `b` in $O(1)$ without copying |
| `r.Compact(ref dep1, ...)` | `void` | Quiescently packs live slots densely, resets all live slot epochs to `1` (`r.RetiredCount == 0`), and remaps self-FK and dependent-region `Id<R>` / `Id<R>?` columns in place (nullifying dangling FKs). Requires static quiescence (`DK-E503`) and mutable non-`[Monotonic]` / non-`[Frame]` regions (`DK-E306` / `DK-E319`) |
| `r.LiveCount` | `u32` | Number of live slots |
| `r.RetiredCount` | `u32` | Number of permanently retired slots whose 10-bit epoch reached `1023` |
| `r.Sum(Col)` | column type | Sum of `Col` over live slots; used by conservation contracts |

A region parameter without `in` is mutable. An `in R` parameter is read-only: `Spawn`, `SpawnDefault`, `TrySpawn`, `TrySpawnDefault`, `Destroy`, `Compact`, and cursor writes are illegal (`DK-E306`). `foreach (var e in r)` walks live slots and binds a cursor. A cursor from an `in` region is read-only.

`using var r = R.Init();` destroys the region on every exit from the declaring scope, including `return`, `break`, and `continue`. Cleanup runs in reverse declaration order.

**`Text`:**

| Operation | Result |
|---|---|
| `Text.Init()` / `Text.Init(cap)` | `Text` |
| `text.Intern(s)` | `TextId` |
| `text.InternSlice(s, off, len)` | `TextId` |
| `text.Get(id)` | `str` |
| `text.Len(id)` | `u32` |
| `text.Count` | `u32` |

**`Arena`:**

| Operation | Result |
|---|---|
| `Arena.Scratch(n)` | `Arena` |
| `a.PushU64(v)` / `a.AllocBytes(n)` | `u32` offset |
| `a.GetU64(off)` | `u64` |
| `a.ByteAt(off)` | `u8` |
| `a.SetByte(off, b)` / `a.AppendByte(b)` / `a.AppendStr(s)` / `a.AppendU64(v)` | `void` |
| `a.AsStr()` | `str` |
| `a.AsBytes()` | `Span<u8>` |
| `a.Reset()` | `void` |
| `a.UsedBytes` | `u32` |

Arena operations trap on capacity or bounds failure. `using var a = Arena.Scratch(n);` releases the arena on scope exit.

**`SliceRange<R>`:** `SliceRange.New(offset, len)` returns `{ Offset, Len }`. `TryGetAt` walks `Offset .. Offset+Len`.

### 4.6 `Span<T>` Views, Affine `OwnedRegion` Islands (`M11`) & `[PageFlip]` Transfer (`M17`)

**`Span<T>` / `ReadOnlySpan<T>` (Law 4):**

| Operation | Result | Rule |
|---|---|---|
| `arena.AsBytes()` | `Span<u8>` | Mutable lexical byte view over `arena`'s active bytes |
| `s.AsBytes()` (`str`) | `ReadOnlySpan<u8>` | Read-only lexical UTF-8 byte view over `s` |
| `r.ColumnSpan(Col)` | `Span<T>` / `ReadOnlySpan<T>` | Non-escaping lexical view over column `Col` (`ReadOnlySpan<T>` for `in R`) |
| `sp.Len` | `u32` | Element count |
| `sp[i]` / `sp[i] = v` | `T` / `void` | Bounds-checked element read/write (`sp[i] = v` rejected on `ReadOnlySpan<T>` with `DK-E306`) |
| `sp.Slice(off, len)` | `Span<T>` / `ReadOnlySpan<T>` | Bounds-checked sub-span inheriting the parent span's lexical scope depth |

`Span<T>` implicitly coerces to `ReadOnlySpan<T>`. Returning a span, storing it in a `struct` field / `region` column / `const`, assigning a deeper-scoped span into an outer variable, capturing it in a closure, or using it after owner invalidation (`Reset`, `Restore`, `FlipFrame`, `Compact`, `move`, `Drop`, `PageFlip`) fails closed with **`DK-E311`**.

**`OwnedRegion<Schema, Cap>` (`M11` Cyclic Sub-Graph Islands):**

| Operation | Result | Rule |
|---|---|---|
| `OwnedRegion<Schema, Cap>.Init()` | `OwnedRegion<Schema, Cap>` | Initializes a move-only SoA island backed by `columns Schema` (supporting cyclic `Id<Self>` / `Id<Self>?` links) |
| `island.Spawn()` / `island.TrySpawn()` | `Id<Self>` / `Id<Self>?` | Allocates a slot inside the island; supports `island[id].Col`, `foreach`, and `island.LiveCount` |
| `move island` | `OwnedRegion<Schema, Cap>` | Transfers whole-island ownership across bindings, `move` parameters, and return values (`DK-E315` on post-move use) |
| `island.Drop()` / `using var island = ...;` | `void` | Reclaims the entire island in $O(1)$ (`DK-E316` if dropped without `Drop()`, `move`, or `using var`) |

**`[PageFlip]` (`M17` Zero-Copy Ownership Transfer):**

Regions annotated with `[PageFlip]` support $O(1)$ zero-copy backing handoff without `memcpy`: `dst.PageFlip(move src)` transfers `src`'s backing slab into `dst` and invalidates `src` (`DK-E315` on any post-move use), while `a.PageFlipSwap(ref b)` exchanges the backing allocations of `a` and `b` in place.

### 4.7 Relational Memory Primitives (`M3`–`M5`, `M14`, `M15`, `M18`)

| Feature | Core API & Semantics |
|---|---|
| **`[CascadeFrom(Parent)]` (`M3`)** | Foreign-key column annotation (`Id<Parent>` / `Id<Parent>?`, `DK-E303` on type mismatch). `child.SweepOrphans(parent) -> u32` reclaims orphaned child rows (supporting both epoch-checked and `[Monotonic]` parents); `pipeline` waves that destroy `Parent` automatically run topological post-wave orphan sweeps. |
| **`[Snapshot]` (`M4`)** | `snapshot (r) { ... }` shadows exclusively the physical columns in the body's `DIR`-inferred `WriteMask` (sharing read-only columns zero-copy). Commits on normal exit; rolls back atomically on `r.Rollback()` or early `?` / `return err`. Same-region nesting fails closed with `DK-E303`. |
| **`ChunkPool<R>` / `ChunkRange<R>` / `SliceBuilder<R>` (`M5`)** | Zero-`malloc` cache-line chunked lists (`ChunkPool<R>.Init(n)`, `ChunkRange<R>.Empty()`, `pool.Push(ref range, id)`, `pool.Get(range, idx)`, `pool.Clear(ref range)`, `range.Len`, `foreach (var id in pool.Iter(range))`) and VM-backed contiguous slice staging (`SliceBuilder<R>.Init(cap)`, `sb.Push(id)`, `sb.Get(idx)`, `sb.Reset()`, `sb.AsSliceRange(off)`, `sb.Len`, `foreach (var id in sb)`). |
| **`[Interned]` (`M14`)** | Content-addressed hash-consed immutable region: `r.Intern(c0, ...) -> Id<R>`, `r.TryIntern(c0, ...) -> Id<R>?`, and `r.Find(c0, ...) -> Id<R>?`. Identical rows deduplicate to the same handle; mutating any column after creation fails closed with `DK-E306`. |
| **`derived` Columns (`M15`)** | `derived <Type> <Name> = <Expr>;` declares a read-only zero-storage virtual column (0 bytes in RAM and stack/memory budgets) usable in `e.Col`, `r[id].Col`, `foreach`, `query`, and `r.Sum(Col)`. Writes fail with `DK-E306`; dependency cycles fail with `DK-E303`. |
| **`[AppendDelta]` (`M18`)** | `[AppendDelta]` / `[AppendDelta(Cap)]` pairs a `PROT_READ` frozen base (`r.FreezeBase()`) with a bounded multi-column write overlay (`r.DeltaCount`, `r.DiscardDeltas()`, `r.FlushDeltas() -> u32`). |

### 4.8 Silicon & Layout Memory Engine (`M6`–`M10`, `M16`, `M20`–`M24`, `U1`, `U7`, `F17`)

| Feature | Core API, Verification & Diagnostics |
|---|---|
| **Temporal Phases (`M6`)** | `phase Name { S1 -> S2 -> ...; }` + `region R[Cap] in Name.S1 { ... }`. `r.Freeze()` / `r.AdvancePhase()` hardware write-protects the slab (`PROT_READ`); `r.Reclaim()` releases it in $O(1)$. Post-freeze writes, post-reclaim accesses, and illegal cross-phase references fail closed with **`DK-E321`**. |
| **Hardware Isolation (`M7`, `M23`)** | `[Mpk]` (Intel MPK/PKU `WRPKRU` domain gating) and `[Mte]` (ARM MTE epoch tag hooks) enforce column `WriteMask` and temporal safety in silicon. `[HardenedGuard]` randomizes guard-gap VA layout; `[DeterministicAddr]` fixes offsets (`[HardenedGuard]` under `Deterministic = true` fails with **`DK-E324`**). |
| **Pipeline Overlay (`M8`)** | `[Scratch]` columns with non-overlapping Kahn `pipeline` wave lifetimes share physical backing pages via `DIR` `overlay_groups` (inspectable via `dekker0 inspect --layout`). |
| **Packing, Tiling, Compression & Bit-Fusion (`M9`, `M16`, `M24`)** | `[BitPacked]` `bool` bitsets, SMT-checked `[PackedBits(1..64)]` integer widths, `[AoSoA(16)]` tiles, `[Compressed]`/`[Compressed(FoR\|Delta)]` 64-element blocks, and `[FuseBits(Group)]` 64-bit word fusion. Layout violations fail closed with **`DK-E322`**; unguarded out-of-range `[PackedBits(W)]` writes fail `dekker0 prove`. |
| **Persistent / Shared Regions & Schema Migration (`M10`, `M22`, `F17`)** | Pointer-free `[Persistent]` (`R.OpenPersistent(path)`, `r.Sync()`, `r.Commit()`), `[SharedMem]` (`R.OpenShared(name)`), and `[SharedCap]` slabs carry a deterministic 64-bit `schema_hash_u64` (`DK-E324` on pointer columns or policy conflict). `migrate region Old -> New { keep; rename; drop; add; transform; ensures(...); }` runs via `oldR.MigrateTo(newR)` with exact column-coverage verification (**`DK-E323`**) and SMT conservation proofs. |
| **Cache Geometry, Cold Tiering & Streaming (`M20`, `M21`, `U1`, `U7`)** | `[CacheColor]` prime cache-line staggering, `[PinL2]` / `[Tcm]` (requires `[Static]`, **`DK-E324`**), `[Cold]` + `r.AdviseCold(Col)`, `[HugePages]` (2 MiB pages), and `[StreamWrite]` non-temporal streaming stores (`MOVNT`/`STNP`) on write-only (`WriteMask \ ReadMask`) dense `foreach` loops. |
| **Columnar AutoDiff & Static Tensor `einsum` (`F14`, `F19`)** | `[Diff]` physical `f32`/`f64` columns synthesize zero-`malloc` shadow adjoint columns (`Grad<Col>`, `r.ZeroGrads()`); `[Diff]` scalar functions differentiate via forward-mode `Grad(Fn, x, ...)`, and `[Diff]` `void` region kernels differentiate via zero-tape reverse-mode `GradBackward(Kernel, r, ...)`. `[Shape(D0, D1, ...)]` single-column numeric tensor regions contract via `einsum("ik,kj->ij", a, b, out)` (or scalar `einsum("i,i->", u, v)`) with compile-time rank/dimension checks (**`DK-E325`**) and physical `unit` exponent verification (**`DK-E312`**). |
| **Conflict-Free Replicated Regions (`F22`)** | `[Replicated] region R[Cap]` requires pointer-free columns and requires every non-companion physical column to carry `lattice(Max\|Min\|GCounter\|BitOr\|BitAnd\|ORSet\|LWW, ...)` (with `clock = Col` and optional `replica = Col` on `LWW`) or a pure custom `lattice T Join(T a, T b)` join function (**`DK-E325`**). `dst.Merge(src)` / `dst.MergeFrom(src)` / `Merge(dst, src)` converges deterministically, while `dekker0 prove` discharges idempotence, commutativity, and associativity SMT obligations fail-closed (**`DK-P001`**). |

### 4.4 O(1) Allocation & Dual-Path SIMD Iteration
* **Allocation:** Locates the lowest non-full 64-slot block via hardware `TZCNT` (x86-64) or `RBIT + CLZ` (ARM64) on the 2-level Summary Mask, then claims the lowest zero bit in the Liveness Bitset—naturally compacting active data toward index `0`.
* **Iteration (`foreach (var e in p)`):** Walks the liveness bitset 64 slots per step:
  * `word == 0`: skips 64 dead slots in 1 cycle.
  * `word == ~0ULL`: enters an **unmasked, branchless SIMD vector loop** over guaranteed-non-aliasing columns.
  * Sparse `word`: steps directly across set bits via `TZCNT` + `BLSR` (`word &= word - 1`).

---

## 5. Concurrency, Parallelism & Fault Isolation

### 5.1 Column-Effect Inference
The compiler performs interprocedural call-graph analysis to infer every function's exact **Column Footprint** (including columns accessed generically through `where P : has Schema`):
* `R(P.col)` — Read access (freely shareable across threads).
* `W(P.col)` — Exclusive write access (or proven disjoint 64-slot chunks).
* `S(P)` — Structural spawn/destroy access mutating `P`'s liveness bitset (mutually exclusive with all other accesses to `P`).

Explicit `reads(...)`, `writes(...)`, and `mutates_layout(...)` (`Spawn`/`Destroy` only) clauses may be attached to functions, `implement` methods, and `interface` method signatures (`R033`). Whenever declared effect clauses are present, the compiler verifies that transitive inferred effects never exceed the declared ceiling and that every `implement Interface for Target` method conforms to its `interface`'s effect contract (**`DK-E504`** on violation), propagating `interface` method contracts across polymorphic `where T : Interface` call sites into `parallel` race checking (**`DK-E501`**) and rejecting mutating contracts on `in` receivers (**`DK-E306`**).

### 5.2 Task Parallelism (`parallel` & `pipeline`)
* **`parallel { A(); B(); }`:** The language rule is concurrent execution joined by a memory fence at `}`. Compilation succeeds if and only if no column has a `W/W`, `R/W`, or `S/*` conflict (`DK-E501`). Passing the same region variable more than once to any function or method call (including `r.Method(r)`) when any aliased parameter is mutable is rejected statically with **`DK-E502`** (multiple `in` aliases remain legal). Nested `parallel` blocks are checked recursively. Until a thread runtime ships, a compiler may lower a race-free `parallel` block sequentially; that lowering must preserve the sequential meaning of each branch and must not weaken the race check.
* **`pipeline Name(...) { S1; S2; S3; }`:** Authors write systems in logical sequential order; the compiler computes a static dependency DAG via **Kahn's topological sort** over inferred column footprints. Independent steps in one wave run concurrently on the static zero-`malloc` worker pool (`P2.8`), while adjacent single-region waves of fusible `foreach` stages automatically collapse into a single L1-resident pass with hoisted `restrict` column pointers (`F2`/`U3`). When a wave destroys rows in a parent region `P`, the compiler automatically runs topological post-wave orphan sweeps for any `[CascadeFrom(P)]` child regions passed to the pipeline (`M3`).

### 5.3 Data Parallelism (`parallel foreach`)
Splits a Region across cores along **64-slot cache-line-aligned bitset boundaries**, eliminating false sharing by construction (and emitting portable compiler vectorization pragmas on proven alias-free loops, `R031`):
* Self-slot writes (`e.Pos = ...`) are always legal.
* Cross-slot reads (`p.TryGet(e.Target, out var o)`) are legal on read-only columns.
* Cross-slot writes are compile errors, resolved via three lock-free primitives:
  1. **`[Buffered]` Columns:** Maintains a shadow buffer exposing read-only `.Prev`; `p.Col.Swap()` flips pointers in O(1) after the parallel sweep for deterministic all-to-all updates.
  2. **`reduce(acc : op)` (`R026`):** Deterministic fixed-arity binary-tree parallel reductions over `+`, `*`, `min`, `max`, `&`, and `|` yielding bit-identical results across thread counts (including IEEE-754 floats). Using `reduce(...)` on a non-`parallel` `foreach` or reading a reduction accumulator mid-loop outside canonical updates is rejected statically.
  3. **`p.CommandBuffer()`:** Thread-local scratch arenas recording `Destroy`/`Spawn`/cross-writes with zero atomics, replayed deterministically in slot order upon scope exit.

### 5.4 Lock-Free Streaming, Colorless Async & ISRs
* **`[Ring]` `Channel<OwnedId<R>, Cap>` (`R030`):** Bounded, compile-time power-of-two capacity (`Cap >= 2`), cache-line-padded lock-free Vyukov ring buffers transferring affine `OwnedId<R>` slot ownership with zero heap allocation (`Init()`/`Create()`, `Send(move id) -> void`, `TrySend(move id) -> OwnedId<R>?` returning `none` on success or `some(id)` on full/closed, `TryRecv() -> OwnedId<R>?`, `TryRecv(out var id) -> bool`, `Close()`, `Drop()`, `Len`, `Capacity`, `IsClosed`). Invalid capacities, `[Frame]` regions, missing `move`, and misapplied `[Ring]` attributes fail closed with **`DK-E504`**.
* **Colorless Compute:** Pure computation, parsing, and Region transforms are never `async`. Only top-level edge loops holding `IoCap` suspend into a pre-allocated `Tasks<N>` region.
* **`[Interrupt]` Handlers:** Verified by the column-effect analyzer—must be non-blocking, zero-allocation, WCET-bounded, and touch only lock-free channels or disjoint `[Buffered]` columns.

### 5.5 Microsecond Region Supervision (`supervisor`)
Because subsystems own explicit, guard-paged Regions with zero hidden global heap, a `supervisor` isolates worker Regions and catches deterministic traps (overflow, guard-page fault, `[MaxCycles]` exhaustion), resetting or unmapping the faulted Regions in microseconds (`FaultPolicy.ResetRegionsAndLog`, `FaultPolicy.EnterSafeMode`) without corrupting sibling subsystems.

---

## 6. Domain-Specific Building Blocks & Core Primitives

### 6.1 Universal Sensors & DSP (`Std.Dsp.Signal`)
* `Signal<SampleRate, Channels, Format>` encodes physical sampling rate, channel count, and fixed/float unit type (e.g., `[Ring, Dma(DeviceWriteOnly)] Signal<48_000.Hz, 64, q31<Pa>>` for sonar or `[Static, Ring, Dma] Signal<200.Hz, 3, i24<m/s2>>` for seismic geophones).
* Composing `[Ring, Dma]` enables statically bounded windowed reads (`ring.ReadDelayed(ch, lag)`) lowering to DSP hardware circular addressing or single-cycle bitmasking, paired with `Dsp.MacSaturate`.

### 6.2 Medical & Life-Critical Systems
* **Physiological Envelopes:** Bounded range types (`f32<mL_hr>[0.0 .. 120.0]`) block out-of-envelope actuator commands at compile time.
* **`[MonotoneBudget]`:** Tracks cumulative rolling limits (drug dosage, radiation dose) in `[Static, Tmr, FaultHardened]` Regions backed by hardware watchdogs.
* **`[FailSafe(Trigger = Fault.Any)]`:** Statically verified, bounded-cycle passive shutdown hooks with direct `mmio` valve/emitter cutoff authority.
* **`phi<T>` Privacy Lattice:** Prevents Protected Health Information from flowing into telemetry, UART logs, or unencrypted radios without `[Capability(Anonymize)]`.

### 6.3 Spaceflight, Avionics & Time-Critical Systems
* **`[Tmr]` & `[Scrub(Period = ...)]`:** Allocates 3 spatially separated physical copies per Region column; reads emit branchless 3-cycle majority voting `(a & b) | (b & c) | (a & c)` to correct cosmic-ray SEUs; background scrub sweeps heal single-bit upsets deterministically.
* **`[StrictFloat]`:** Locks IEEE-754 evaluation order, disables non-deterministic FMA contraction, and canonicalizes `NaN` payloads so multi-computer lockstep voting never diverges.
* **Multi-String Voting:** Built-in `Vote.Majority`, `Vote.MidSelect`, and `Vote.Byzantine` resolve redundant IMU/star-tracker/flight-computer channels.
* **Time-Triggered Architecture (`schedule`):** Declares fixed periodic major/minor frames (`slot[0.us .. 100.us] Step();`). Compiler proves static Worst-Case Execution Time (WCET) against the target CPU's cycle model and binds a frozen `[SafeMode]` fallback.
* **Zero-Reboot Hot-Swap (`[SchemaVersion(N)]`):** Self-describing Region headers permit atomic frame-boundary binary swaps preserving live attitude/mission state.

### 6.4 Robotics, 3D Graphics, Computer Vision & AI
* **Unified CPU–GPU Execution:** `[Gpu]` and `[Shared]` map any `region` 1:1 to GPU SSBOs. Functions marked `[Vertex]`, `[Mesh]`, `[Fragment]`, `[RayGen]`, or `[Kernel(Workgroup = ...)]` compile directly to SPIR-V, PTX, Metal, or DXIL from the same `.dk` file.
* **Typed Computer Vision (`Std.Vision.Image<W, H, Format, ColorSpace>`):** Enforces pixel format and `Srgb` vs. `Linear` vs. `Yuv420` color spaces statically; composes directly with `[Gpu, Dma(DeviceWriteOnly), Tiled(64)]`.
* **Shape-Checked AI Tensors (`Std.Ai.Tensor<D0, D1, ..., Elem>`):** Verifies matrix-multiply inner dimensions and broadcasts at compile time; composes with `[Gpu]` or `[Npu]` to lower `bf16`/`fp8`/`int4x2` tiles to Tensor Cores, AMX, SME, and NPUs.
* **Compiler-Native AutoDiff (`[Diff]` & `grad`):** Synthesizes forward- or reverse-mode analytical derivatives directly on DIR, fusing forward/backward passes into zero-allocation SIMD/GPU kernels for neural training, MPC robotics, and differentiable rendering.
* **SMT-Proven Neural Safety Shields:** All neural inference engines return `untrusted<Action>`. Hardware `mmio` actuators reject `untrusted` types until passed through a deterministic, SMT-proven Control Barrier / limit-clamp filter.

### 6.5 Declarative Queries & Sandboxed `comptime`
* **Relational Region Queries (`F7`):** Single- and multi-region `query(lhs) |> join(rhs, (a, b) => ...) |> semi_join(...) |> where(...) |> map(...) |> group_by(...) |> sum/max/min/count()` plans compile into zero-allocation direct foreign-key lookups, stack/VM-backed hash equi-joins, or 64-slot liveness-word scans with full static column-effect inference (**`DK-E325`** on invalid stages or predicates).
* **Zero-Capability `comptime`:** Pure, sandboxed compile-time execution (zero filesystem, network, process, or clock access) replacing C macros, C++ templates, and Rust proc-macros.

---

## 7. Security-at-the-Core & Frontier Hardware Protections

### 7.1 Compile-Time Security Qualifiers & Capabilities

| Primitive | Enforcement Rule | Eradicated Vulnerability Class |
|---|---|---|
| `untrusted<T>` | Returned by all I/O, net, CLI, FFI, and AI inference; rejected by SQL/path/cmd/MMIO sinks until validated | Injection (SQL/Cmd/Path), Deserialization RCE |
| `user<T>` | Kernel-space wrapper forbidding direct dereference or double-read; requires single `Kernel.CopyFromUser` | OS Kernel Double-Fetch (TOCTOU) |
| `secret<T>` / `[ClearRegisters]` | Bans secret-dependent branches, array indices, variable-latency ops, and logging; emits non-elidable RAM & register scrubbing | Timing/Cache Side-Channels, Residual Credential Leaks |
| `lattice` / `clearance<L, T>` | Bell-LaPadula / Denning non-interference; prevents downward information flow without `[Capability(Declassify)]` | Cross-Domain & Multi-Level Security Leaks |
| `[Capability(...)]` | Explicit tokens: `Mmio`, `Asm`, `Ffi`, `Ring0`, `Io`, `Net`, `Fs`, `Process`, `Clock`, `Declassify`, `Anonymize`, `Inspect` | Ambient Authority & Supply-Chain Exfiltration |
| `[NoReentry]` | Statically forbids re-entering a Region's state transition graph via nested calls or callbacks | Reentrancy & State-Corruption Attacks |

### 7.2 Frontier Hardware-Level Protections
1. **Speculation-Aware Compilation (`[NoSpeculate]`):** Tracks transient taint from `untrusted<T>` branches into memory loads reaching `secret<T>` or `[SpeculationBoundary]`, automatically inserting minimal branchless index-clamping (`idx &= mask`) or surgical `LFENCE`/`CSDB` barriers to block Spectre v1/v4 with negligible overhead.
2. **Physical Glitch & Fault Hardening (`[FaultHardened]`):** Replaces single-bit boolean gates with high-Hamming-distance constants (`0x5A3C_96F0` / `0xA5C3_690F`), redundant inverted dual-checks, and a basic-block Control-Flow Integrity accumulator register to defeat voltage/laser fault injection and Rowhammer bit-flips.
3. **Cache-Domain & SMT Core Partitioning (`[CacheDomain("name")]`):** Page-colors physical Region allocations into isolated cache sets, disables cross-domain hardware prefetching, and emits scheduler constraints forbidding secret tasks from sharing an SMT core with untrusted parsers.
4. **Intra-Process Hardware Sandboxes (`Compartment`):** Isolates untrusted subsystems (browser codecs, extensions, plugins) using Intel PKU, ARM POE, or CHERI capabilities (~20-cycle domain transitions, zero-copy `OwnedId<P>` buffer handoff).
5. **Cryptographically Sealed Cross-Boundary Provenance (`sealed<T, Issuer>` / `[WireSealed]`):** Binds serialized types across IPC, network, or disk to a hardware-accelerated MAC or ARM PAC keyed to the struct schema hash, issuer identity, and epoch nonce.
6. **Algorithmic DoS Budgets (`[MaxWork(O(...))]` / `[MaxCycles(N)]`):** Statically bans non-linear iteration over untrusted lengths or injects deterministic work-budget traps.
7. **Moving-Target Binary Hardening (`[HardenedBuild]`):** Randomizes Region virtual base addresses, inter-column guard-gap strides, and epoch seeds at boot alongside Intel CET / ARM BTI+PAC shadow call stacks.

### 7.3 Zero-Trust Package Manifest (`dekker.toml`)
Build scripts are prohibited. Every direct and transitive dependency is locked to an explicit **Capability Ceiling**—leaf packages can never inherit capabilities from parents:

```toml
[package]
name        = "core.settlement"
version     = "0.1.0"
edition     = "2027"
environment = "Std.Env.Sys"

[policy]
deterministic   = true
constant_time   = true
max_stack_bytes = 4096

[dependencies]
"codec.lz4"     = { version = "1.4.0", sha256 = "8c1a...", allow = [] }
"crypto.blake3" = { version = "2.1.0", sha256 = "3f9b...", allow = ["Asm"], require = ["ConstantTime"] }
"net.framing"   = { version = "0.9.2", sha256 = "e410...", allow = ["Net"] }
```

---

## 8. Composable Developer Environments & 3-Tier Universal Hardware Codegen

### 8.1 Developer-Tailored `environment` System
Standard compilation profiles (`Std.Env.Bare`, `Std.Env.Rt`, `Std.Env.Gpu`, `Std.Env.Npu`, `Std.Env.Sys`) are composable `environment` declarations. Developers may inherit and customize any rule (word size, handle width, float policy, resizable Regions, compliance tags, standard-library surface) per module or workspace:

```csharp
environment Env.CustomAvionics : Std.Env.Rt {
    Target.WordBits        = 32;
    Target.HandleBits      = 16;
    Target.Descriptor      = "targets/cortex_r52.dtarget";
    Memory.RegionBacking    = Backing.StaticSramWithMpu;
    Memory.AllowResizable  = false;
    Numeric.StrictFloat    = true;
    Safety.BoundsMode      = Bounds.StaticSmtRequired;
    Safety.RequireWcet     = true;
    Audit.ComplianceTags   = ["DO-178C-A"];
}
```

### 8.2 Universal Hardware Scaling Matrix

| Hardware Tier | Representative Silicon | Region Backing | Handle Width | Safety Mechanism |
|---|---|---|---|---|
| **8/16-bit Legacy & Ultra-Low-Power** | 6502, Z80, 8051, AVR, PIC, MSP430 | Fixed static RAM / Zero-Page (`[Static]`) | `u8` / `u16` | 100% compile-time SMT proof (zero runtime cost) |
| **32-bit Embedded, Space & DSP** | Cortex-M/R, RV32, RAD750, TI C6000, SHARC | `[Static]` SRAM + MPU + `[Tmr]` banks | `u16` / `u32` | SMT proof + MPU traps + circular DSP addressing |
| **Reconfigurable Silicon (HDL)** | Xilinx / Altera FPGAs, Custom ASICs | Parallel BRAM bank per SoA column | Fixed bit-width | Synthesized directly to Verilog/VHDL (`dekker.hdl`) |
| **64-bit Systems & Mainframes** | x86-64, ARM64, RV64, POWER, IBM z | Virtual-reserved `[GuardPaged]` Regions | `u32` / `u64` | MMU guard pages + 1-cycle bitset/epoch + `Compartment` |
| **GPUs & AI Accelerators** | NVIDIA/AMD/Apple/Intel GPUs, TPUs, NPUs | `[Gpu]` / `[Npu]` SSBOs & tile SRAM | `u32` coalesced | Warp-bounds predicates + static tensor shape proof |

### 8.3 The 3-Tier Codegen Ladder & Direct Machine-Code Emission
Dekker's production CPU backends eliminate both C transpilation and textual Assembly (`.s`) from the compilation pipeline—lowering `DIR` directly to raw binary machine code in memory without introducing a runtime bytecode VM:

1. **Tier 1 (Direct In-Memory Machine-Code & Accelerator Backends):**
   * **Zero-Middleman CPU Emission:** Encodes native x86-64, ARM64, and RISC-V machine opcodes directly in memory and links them via an integrated object/executable writer (PE/COFF, ELF, Mach-O)—completely bypassing textual `.s` files and external assemblers (`as`/`NASM`). This delivers sub-second `dekker dev` builds, zero-SDK cross-compilation, true `[OpaqueAbi]` register layouts, and exact instruction-level authority over security primitives (`[NoSpeculate]` `LFENCE`/`CSDB`, `[ClearRegisters]`, constant-time `secret<T>`, and `[FaultHardened]` CFI) that external assemblers or C optimizers might otherwise reorder or elide.
   * **On-Demand Auditability:** Human-readable disassembly remains available at any time via `dekker build --emit=asm` for kernel, crypto, and WCET audits.
   * **Accelerators & Portable Targets:** Emits native accelerator binaries (SPIR-V, PTX, Metal, DXIL), direct FPGA RTL (`dekker.hdl` Verilog/VHDL), and WebAssembly only where target platforms require a portable binary format (GPUs, browsers)—never introducing a VM middleman on CPUs.
2. **Tier 2 (Universal Strict C Emitter — Bootstrap, Optimizing Release Bridge & C-Lib Wedge):** `--emit=c89`, `--emit=c99`, `--emit=c23`, and `--emit=c-lib` (emitting a clean public `.h` ABI header + linkable C23 static library + verified `dekker.proofs.json` for C/C++/Rust/C# callers) emit zero-dependency, `__restrict`-annotated C with `#line` source-debugging directives after all Dekker Region, taint, unit, and SMT checks succeed. Tier 2 serves both as the Stage 0/Stage 1 optimizing release backend (inheriting mature Clang/GCC SIMD vectorization while Tier 1 targets fast `dekker dev` builds first) and as the permanent universal fallback for legacy silicon.
3. **Tier 3 (Declarative `.dtarget` Machine Descriptors):** Lightweight target files specifying register files, word width, alignment, endianness, and per-instruction cycle costs (for WCET) without modifying the compiler.

* **Dual-Speed Builds:** `dekker dev` runs a fast non-optimizing backend + AST-hashed proof cache for sub-second iteration; `dekker build --release` executes full SIMD/custom-ABI optimization and full proof certification.
* **Sandboxed Native Plugins (`dekker build --plugin`):** Compiles zero-capability, `[MaxCycles]`-bounded modules into relocatable, guard-paged native plugins.
* **Built-In Tooling:** Out-of-the-box cross-compilation, `dekker fuzz` (grammar-aware fuzzing synthesized automatically from `wire struct` & `untrusted` entry points), `dekker fmt`, `dekker test`, `dekker bench`, `dekker lsp`, and `dekker migrate` (lossless, proof-verified AST upgrades across editions).

---

## 9. Compiler Pipeline, SMT Proof Engine & Verification Manifests

### 9.1 Eight-Stage Deterministic Compiler Pipeline
1. **Frontend & Policy Gate:** Canonical AST parsing (no macros) + immediate `[ModulePolicy]` and `dekker.toml` capability-ceiling enforcement.
2. **Schema, Interface, Type, Region, Unit, Taint & Secret Checker:** Flattens `columns` `include`s (rejecting duplicates), monomorphizes static `interface`s and `has` bounds, and validates lexical scope depths, affine moves, units/spaces/ranges, `untrusted`/`user` sinks, `secret` branch bans, and `lattice` flows.
3. **DIR (Dekker Region IR) Lowering:** Desugars Regions to SoA base columns, lowers `foreach` to dual-path `TZCNT`/SIMD loops, flattens `variant region`, lowers `query |>` fusions, and synthesizes `[Diff]` AutoDiff graphs.
4. **Interprocedural Column-Effect & DAG Pass:** Computes `(ReadMask, WriteMask, StructMask)` per symbol, verifies `parallel`/`[Interrupt]` safety, builds static `pipeline` wave DAGs, and attaches strict `noalias` metadata.
5. **Two-Speed VCGen & Embedded SMT Engine:** Separates **fast-path dev iteration** (`dekker dev` / `prove --mode=dev`: instant decidable local checks with deterministic 1-cycle runtime traps on unproved arithmetic) from **deep release proof certification** (`dekker prove` / `--release`: full `QF_BV` / `QF_LIA` SMT-LIB2 solver queries via built-in prover or `z3`, eliminating proven traps and certifying `claim` blocks into `dekker.proofs.json`). Produces deterministic JSON counterexamples on failure.

### 9.1.1 Core Proof Obligations

* Plain `+`, `-`, `*`, `/`, and `%` on integers, including `+=` / `-=` / `*=` / `/=`, require either an SMT proof or a deterministic trap. Division or remainder by zero traps.
* Wrapping (`+%`, `-%`, `*%`) and saturating (`+|`, `-|`, `*|`) operators do not trap.
* A dominating guard such as `if (x < amt) { return ...; }` may discharge a later `x -= amt` only while `x` has not been written since the guard.
* `requires(P)` is an entry assumption for isolated proofs. If the module contains call sites, every call must discharge `P`.
* `ensures(ok => r.Sum(Col) == old(r.Sum(Col)))` holds only when live-slot updates cancel and no plain assignment writes `Col`.
* Unknown `verify` kinds, unrecognized contracts, and unmatched obligations fail closed. They are never reported as `PROVEN`.
* `--solver=z3` fails if `z3` cannot be invoked. `--solver=auto` may fall back to the builtin checker.
6. **Hardware-Direct Optimizer:** Performs guaranteed-non-aliasing SIMD vectorization (hard-erroring on `[Vectorize]` failure), custom `[RegCall]` / `[OpaqueAbi]` register ABIs, `[NoSpeculate]` barrier placement, `[SealLogic]` SMT-verified MBA lowering (cold paths only), and `[FaultHardened]` dual-check lowering.
7. **Target Codegen Backend:** Encodes Tier 1 raw binary machine code directly in memory with integrated PE/ELF/Mach-O linking (bypassing textual Assembly; optional `--emit=asm` disassembly), or emits Tier 2 strict C / Tier 3 `.dtarget` output, along with virtual guard-page setup, `[ClearRegisters]` / volatile scrub epilogues, and static call-graph stack verification (`MaxStackBytes`).
8. **Proof & Metadata Emission:** Writes `.dmeta` (checkable SMT proof certificates + exported column effects + capability attestations for downstream Merkle chaining) and the signed application ledger `dekker.proofs.json`.

### 9.2 Authoritative `dekker.proofs.json` Schema
Every release build emits a deterministic, machine-auditable verification manifest binding source AST hashes to formal `claim` proofs and transitive dependency certificates:

```json
{
  "schema_version": "dekker.proofs/0.1",
  "compiler_version": "0.2.0",
  "package": "core.settlement",
  "environment": "Std.Env.Sys",
  "canonical_ast_sha256": "9f4c7a10...e21a",
  "binary_sha256": "4b810d3f...91c0",
  "legacy_lifted_modules": [],
  "policy": {
    "status": "VERIFIED",
    "deterministic": true,
    "constant_time": true,
    "no_dynamic_growth": true,
    "capabilities_used": [],
    "max_proven_stack_bytes": 640
  },
  "dependency_proof_roots": [
    { "package": "codec.lz4", "version": "1.4.0", "dmeta_sha256": "8c1a...", "capabilities": [] },
    { "package": "crypto.blake3", "version": "2.1.0", "dmeta_sha256": "3f9b...", "capabilities": ["Asm"] }
  ],
  "claims": [
    {
      "id": "SEC-01",
      "description": "Cryptographic authentication is strictly constant-time and SIMD-equivalent",
      "status": "PROVEN",
      "method": "static_proof",
      "solver": "qf_bv",
      "certificate_sha256": "71fe...44ab",
      "compliance_tags": ["FIPS-140-3"],
      "elapsed_ms": 42
    }
  ]
}
```

Valid `claim.status` values are strictly enumerated: `PROVEN`, `CHECKED_TRAP`, `BOUNDED_VERIFIED`, `UNIMPLEMENTED` (contains `todo;`), or `FAILED`. `CHECKED_TRAP` is legal only in `--mode=dev`. Release certification requires `policy.status == "VERIFIED"` and zero `FAILED` or `UNIMPLEMENTED` claims.

---

## 10. The Agentic Legibility Layer

Dekker treats AI coding agents as first-class compiler clients alongside human engineers, ensuring zero-shot syntactic accuracy and mathematically bounded autonomous synthesis.

### 10.1 Anti-Hallucination Foreign-Idiom Interceptors
When the parser encounters high-frequency C, C#, or Rust idioms, it emits dedicated translation diagnostics:

| Code | Trigger | Dekker replacement |
|---|---|---|
| `DK-T001` | `malloc`, `calloc`, `realloc`, `new` | `region`, `using var`, `Arena.Scratch` |
| `DK-T002` | `free` | `region.Destroy`, lexical cleanup |
| `DK-T003` | `class` | `region`, `struct`, `columns`/`include`, `interface`/`implement` |
| `DK-T004` | `null`, `NULL`, `nullptr` | `T?`, `none`, `??`, `is some` |
| `DK-T005` | `try`, `catch`, `throw` | `T ! E`, `?`, `is ok` / `is err` |
| `DK-T006` | `unsafe` | `[Capability(Ffi\|Mmio\|Asm)]` |
| `DK-T007` | `dyn` | static `interface` or `variant region` |
| `DK-T008` | `#include`, `#define`, `#ifdef` | `using`, `const`, `comptime if` |
| `DK-T009` | `trait` | `interface` |
| `DK-T010` | `impl` | `implement` |

`DK-T011` through `DK-T050` are reserved.

### 10.2 Version-Locked Bootstrap Primer (`dekker spec --agent`)
Every `dekker` binary embeds a deterministic, token-budgeted primer (strictly under **2,500 tokens**, published as `AGENTS.dekker.md`) generated directly from the active compiler's grammar tables:
1. Condensed Core EBNF (~30 lines).
2. The 10 Inviolable Laws.
3. Composable Backing Attributes & Top-20 C/C#/Rust to Dekker Trap Translation Table.
4. Three Canonical Reference Idioms.

### 10.3 Machine-Native Diagnostics & MCP Server (`dekker check --json` / `dekker mcp`)
Human diagnostics follow the `rustc` layout, and aim to be at least as helpful:

```text
error[DK-E303]: cannot initialize `u64` with value of type `str`
  --> ledger.dk:12:14
   |
12 |     u64 x = "hello";
   |             ^^^^^^^
   |
   = help: change the initializer to a `u64`, or change the declared type
   = repair: u64 x = 0;
```

All compiler errors and SMT proof failures are also available as strict JSON objects containing:
* Stable diagnostic code (`DK-E303`), exact file/line/column AST span, and category.
* The source line and caret span when the source text is available.
* A `help` line that says what to do next, not only what failed.
* Concrete SMT falsifying counterexample values whenever a contract, range, unit, or overflow proof fails.
* Legal repair strategies and the exact relevant EBNF production so an agent repairs defects in a single turn without guessing.

### 10.4 Zero-Grep Semantic Context Packing (`dekker context` & `dekker symbols`)
* **`dekker context <Module|Fn> --tokens <Budget>`:** Emits a token-compressed Semantic Skeleton stripping implementation bodies while retaining `[ModulePolicy]`, `columns`/`interface`/Region layouts (marking `Std` domain regions explicitly as Region-backed), inferred `reads`/`writes` footprints, contracts, and `claim` blocks.
* **`dekker symbols <Namespace>`:** Queries exact live standard-library and dependency signatures to prevent hallucinated API calls.

### 10.5 Contract-First Synthesis (`todo;` & `dekker packet`)
1. Architects (human or lead agent) define `[ModulePolicy]`, `columns`, `interface`, `region` schemas, function signatures, `requires`/`ensures`, `pipeline` DAGs, and `claim` blocks with unimplemented bodies marked `todo;`.
2. `dekker check --skeleton` validates architecture, concurrency disjointness, and capability policies before any implementation is written.
3. `dekker packet <Function>` exports a self-contained **Agent Work Packet** containing the Semantic Skeleton, locked contract/effect budget, and target `claim` IDs. The compiler enforces a **policy-lock hash** during worker compilation so an agent cannot weaken `[ModulePolicy]`, alter `claim` blocks, or strip preconditions to force a passing build.

---

## 11. Intellectual Property Protection, Verifiable Closed-Source Artifacts & Anti-Abuse Safeguards

Dekker recognizes that commercial studios, enterprise middleware vendors, and sovereign defence programs have the same right to protect proprietary implementations that open-source maintainers have to publish transparent source code. At the same time, Dekker refuses backdoors/escrow keys and enforces strict architectural transparency at OS capability boundaries so malicious software cannot hide behind IP tooling.

### 11.1 Four-Layer Proprietary Protection Architecture

| Layer | Attributes / Artifacts | Runtime Overhead | Mechanism & Guarantee |
|---|---|---|---|
| **Layer 1: Zero-Overhead Decompilation Destruction** | `[OpaqueAbi]`, `[Scrambled]`, `StripMetadata = true` | **0%** (often faster than C ABI) | Removes RTTI, vtables, and unwind tables; generates cryptographically seeded per-build register calling conventions; scatters SoA columns across randomized bases/strides; cross-inlines SIMD math. |
| **Layer 2: Hardware-Enforced Confidentiality** | `[ExecuteOnly]`, `[Enclave(Attest = true)]`, `[RemoteOnly]` | **0%** (XOM) / **~1–3%** (TEE) / Network RTT | Maps `.text` pages execute-only (`--x`) on ARM64/Intel EPT; executes inside AES-encrypted hardware RAM (AMD SEV-SNP, Intel TDX, ARM CCA); or auto-splits crown-jewel logic into typed server-enclave RPC boundaries. |
| **Layer 3: Surgical Cold-Path Sealing** | `[Hot]` vs. `[SealLogic(Mode = Seal.SmtVerifiedMba)]` + `[FaultHardened]` | **0% on `[Hot]` paths** | Prohibits obfuscation inside `[Hot]`/`[Vectorize]` loops. Applies Mixed Boolean-Arithmetic (MBA) and polymorphic lowering to cold control gates, then proves bit-for-bit equivalence via SMT so obfuscation cannot introduce bugs. Patching diverges the CFI accumulator deterministically. |
| **Layer 4: Verifiable Closed-Source Supply Chain** | `BuildVisibility = Visibility.Proprietary` (`.dlib` + `.dmeta`) | **0%** | Ships stripped proprietary machine code paired with a cryptographically checkable `.dmeta` proof certificate. Downstream buyers mathematically verify `allow = []`, `NoDynamicGrowth`, `ConstantTime`, and exported `claim` proofs without inspecting vendor source. |

### 11.2 Anti-Abuse Safeguards & Defensive Forensics
Dekker achieves **architectural asymmetry**—protecting *how* legitimate software computes while enforcing total transparency over *what* binaries are allowed to touch:

1. **No Backdoors or Master Escrow Keys:** The Dekker compiler contains zero decryption backdoors; sovereign and commercial security rests on standard cryptographic and hardware guarantees.
2. **Obfuscation Strictly Banned Across I/O & Capability Boundaries:** `[SealLogic]` and `[OpaqueAbi]` are pure-compute transforms only. Applying `[SealLogic]` to any function holding `Capability.Fs`, `Capability.Net`, `Capability.Io`, `Capability.Process`, or `Capability.Ffi` is a hard compile error (`DK-E910`).
3. **Verifiable `.dmeta` Trust Signal:** Legitimate proprietary binaries ship checkable `.dmeta` capability certificates. Binaries compiled by modified/rogue forks lacking valid proof chains or exhibiting unattested syscalls present an immediate high-signal anomaly to enterprise EDRs and OS loaders.
4. **Proof-Gated Critical Infrastructure Loaders:** High-assurance OSes and national-security environments enforce `RequireVerifiedProofManifest = true`, rejecting any binary whose `dekker.proofs.json` Merkle root does not satisfy authorized build identities and capability ceilings before instruction zero executes.
5. **Zero Offensive Evasion in `Std` & Blue-Team Forensics (`dekker inspect --forensics`):** `Std` excludes anti-VM timing probes, process-injection wrappers, and reflective loaders. The official toolchain ships `dekker inspect --forensics`, a hypervisor-instrumented analysis harness that forces enclave fallback, intercepts all OS ABI/RNG/crypto boundaries, reconstructs Region topology from page-fault access patterns, and validates `.dmeta` integrity.

---

## 12. Proof-Carrying Binary Lifting & Legacy Modernization

Dekker supports ingesting legacy compiled executables (PE, ELF, Mach-O) and legacy C codebases through a decoupled companion toolchain (`dekker-lift` and `dekker import-c`), keeping the core compiler's Trusted Computing Base minimal while providing a mathematically sound migration path off legacy C/C++.

### 12.1 Two-Stage Lifting Workflow (`dekker lift` -> `dekker refine`)
Because compiling C to machine code is lossy, Dekker separates **instant safe recompilation** from **idiomatic SoA reconstruction**:

1. **Stage 1 — Instant Safe Static Recompilation (`dekker lift app.exe`):**
   * Projects the binary's address space into a quarantined, guard-paged `[Legacy, GuardPaged]` byte slab (`LegacyRam`) with explicit `CpuRegs` state.
   * All lifted memory accesses are bounded inside `LegacyRam`; legacy buffer overflows trap safely without corrupting the host process.
   * Original Win32/POSIX imports are routed through explicit `[Capability]` stubs defaulting to `allow = []` (zero ambient authority).
   * Enables immediate cross-architecture compilation (e.g., 32-bit x86 Windows binary rebuilt natively for ARM64, RISC-V, or WebAssembly).
2. **Stage 2 — Proof-Carrying Refactoring (`dekker refine --prove`):**
   * Human engineers or coding agents progressively replace individual lifted subroutines (`Legacy.Imported.sub_00401A20`) with idiomatic, SIMD-vectorized SoA Dekker functions ("Strangler Fig" migration).
   * The embedded SMT bitvector prover checks `verify equivalence(...)`, mathematically proving bit-exact behavioral identity between the clean Dekker function and the original lifted machine code across all inputs.

```csharp
claim "LIFT-01: SumChecksums is bit-exact equivalent to legacy_calc.exe@0x00401A20" {
    verify equivalence(
        target:    App.Refined.SumChecksums,
        reference: Legacy.Imported.sub_00401A20,
        mapping:   (values) => (mem_view(values), values.Length)
    );
}
```

### 12.2 Mandatory Lifting Guardrails
* **Quarantine Policy Flag:** Every Stage 1 module carries `[ModulePolicy(LegacyLifted = true)]`, is explicitly itemized under `legacy_lifted_modules` in `dekker.proofs.json`, and is treated as `untrusted` at module boundaries until refined and proven.
* **C Source Import (`dekker import-c`):** When C source code is available, `dekker import-c` preserves symbol names and struct types while translating `malloc` regions to lexical `Arena` / `region` candidates.
* **No Contradiction with Layer 2 IP Protection:** Unhardened C binaries lift cleanly into Stage 1; proprietary Dekker binaries sealed inside hardware `[Enclave]` or `[RemoteOnly]` boundaries cannot be statically extracted.
* **Honest Dynamic-Code Handling:** Self-modifying code, JIT emitters, or unresolvable computed jumps either fail loudly or route explicitly to a deterministic bounded fallback dispatcher inside `LegacyRam`.

---

## Appendix B: Profile Grammar Sketches

These productions are **not Core**. They reserve syntax for Domain Extension Profiles and must not be treated as specified semantics.

```ebnf
SpaceDecl     ::= "space" Ident ":" Handedness "," UpAxis ";" ;
LatticeDecl   ::= "lattice" Ident "{" Ident ("<" Ident)+ "}" ;
EnvDecl       ::= "environment" QualIdent (":" QualIdent)? "{" EnvAssign* "}" ;
MmioDecl      ::= AttrList? "mmio" Ident "at" Expr "{" MmioField+ "}" ;
ScheduleDecl  ::= AttrList? "schedule" Ident "(" ArgList ")" "{" SlotStmt+ "}" ;
ProtocolDecl  ::= AttrList? "protocol" Ident "{" StateDecl+ "}" ;
ExternDecl    ::= AttrList? "extern" StringLit ReturnType Ident "(" ParamList? ")"
                  EffectClause* ";" ;
```

---

## Appendix C: Core Evaluation Rules

* Expressions evaluate left to right. `&&` and `||` short-circuit.
* `??` evaluates the left operand first. If it is present, the fallback is not evaluated.
* `switch` has no implicit fallthrough. A `switch` over an `enum` or `variant region` tag must be exhaustive or include `default` (`DK-E320`).
* `for` init declarations are scoped to the loop. `continue` in `for` executes the step, then the condition.
* Integer `/` and `%` truncate toward zero. Division by zero traps.
* Comparisons are non-associative: `a < b < c` is illegal.
* `query(r) |> ...` yields `u32` for terminal `count()` and `T?` (`none` on empty match) for terminal `sum` / `min` / `max`. `where` keeps rows whose predicate is true, `map` projects each row, `join` / `semi_join` correlate against a second region, and `group_by` aggregates per distinct key group before the terminal aggregate.

---

## Appendix D: Remaining Specification Work

Core is now specified tightly enough to implement against. The following remain open and must not be treated as finished:

* `const`, `comptime`, `ghost`, and `async`
* `.ClampTo<T>()` / `.TryTo<T>()` / `.ProvenTo<T>()` method semantics
* C ABI layout for `--emit=c-lib`
* Package visibility and cross-module name resolution beyond `using`
* Every Domain Extension Profile in Sections 6–8, 11, and 12

---

## Appendix A: Stage 0 -> 1 -> 2 Self-Hosting Bootstrap Specification

To establish a verifiable, memory-safe Trusted Computing Base from commit one, Dekker bootstraps through three strictly gated stages:

| Stage | Implementation | Compiler | Architectural Constraint & Exit Gate |
|---|---|---|---|
| **Stage 0 (`dekker0`)** | Idiomatic Rust (`#![forbid(unsafe_code)]`, zero/minimal external crates) | `rustc` | Stores tokens, AST nodes, DIR ops, and symbols in flat SoA `Vec` arenas indexed by `u32` handles (`NodeId`, `SymId`). Uses **Tier 2 (`--emit=c23`)** temporarily as a fast bootstrap scaffold linked against `poc/dekker_region.h`, plus SMT-LIB2 queries and JSON diagnostics. |
| **Stage 1 (`dekker1`)** | Native Dekker (`.dk`), dogfooding `region`, `variant region`, `Text`, `columns`, `interface`, and `pipeline` | `dekker0` -> C23 -> native | 1:1 structural translation of `dekker0`'s arenas into Dekker Regions; implements the Core language in this specification, and brings up **Tier 1 direct in-memory machine-code backends** (x86-64 / ARM64) + integrated linker. |
| **Stage 2/3 (`dekker2`, `dekker3`)** | Native Dekker (`.dk`) | `dekker1` -> `dekker2` -> `dekker3` | **Bit-exact fixpoint:** `sha256(dekker2) == sha256(dekker3)` emitted directly via Tier 1 native machine code with a verified `dekker.proofs.json`. Stage 0 Rust is archived as a frozen historical seed; all future releases are written exclusively in Dekker. |
