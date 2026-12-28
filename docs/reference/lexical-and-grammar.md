# Lexical Structure, Grammar & Canonical Formatting

> **Status:** Core (`dekker0` dual `.dk` + `.bck` frontend per [ADR 0002](../decisions/0002-unify-binchkn-into-dekker.md)). Classic `.dk` grammar is normative in [`docs/dekker-v0.1-spec.md`](../dekker-v0.1-spec.md) Section 2.2; Clean C-Brace (`.bck`) `k=1` `LL(1)` rules are summarized in Section 6 below.

## 1. Source Encoding & Comments

- **Encoding:** UTF-8 without BOM, LF (`\n`) line endings.
- **Line comments:** `// ...` until `\n`.
- **Module doc comments:** `//! ...` at the top of a `.dk` file; parsed by `dekker doc` as Markdown describing the namespace.
- **Outer item doc comments:** `/// ...` immediately preceding a declaration (or its `[Attributes]`); parsed by `dekker doc` as Markdown attached to that item. Comment dividers starting with four or more slashes (`////`) are ordinary comments, not doc comments.
- **Nestable block comments:** `/* ... /* nested */ ... */`. Unterminated block comments emit `DK-E001`.
- **Zero preprocessor:** `#include`, `#define`, `#ifdef`, and `#pragma` are forbidden (`DK-T008`).

## 2. Identifiers & Naming Laws

- **Types, columns, enum variants, functions, pipelines, interfaces:** `PascalCase`.
- **Parameters, local variables, `out var` cursors, loop variables, query lambda parameters:** canonical `camelCase` (or single underscore `_`). Non-compliant names emit **`DK-E012`**.
- **Numeric literals:** Decimal (`4_096`), hexadecimal (`0xFF_00`), float (`1.5f`, `0.0f<m>`). Underscore digit separators are permitted; `dekker fmt` groups 4+ digit region capacities in groups of three (`4_096`).

## 3. Foreign-Idiom Interceptors

Keywords from C, C++, C#, and Rust that violate Dekker's laws trigger dedicated diagnostics immediately during lexing/parsing:

| Intercepted Token | Code | Dekker Replacement |
|---|---|---|
| `malloc`, `calloc`, `realloc`, `new` | `DK-T001` | `region` slabs, `using var`, `Arena.Scratch(...)` |
| `free` | `DK-T002` | `region.Destroy`, lexical cleanup |
| `class` | `DK-T003` | `region`, `struct`, `columns`/`include`, `interface`/`implement` |
| `null`, `NULL`, `nullptr` | `DK-T004` | `T?` (`none`, `is some var x`, `??`) |
| `try`, `catch`, `throw` | `DK-T005` | `T ! E`, postfix `?`, `is ok`/`is err` |
| `unsafe` | `DK-T006` | `[Capability(Ffi\|Mmio\|Asm)]` + `[ModulePolicy]` |
| `dyn` | `DK-T007` | static `interface` or `variant region` |
| `#include`, `#define`, `#ifdef` | `DK-T008` | `using Qual.Name;`, `const`, `comptime if` |
| `trait` | `DK-T009` | `interface` |
| `impl` | `DK-T010` | `implement` |

## 4. Operator Precedence (BODMAS + Partial Precedence)

Dekker enforces standard BODMAS arithmetic precedence while **requiring explicit parentheses** when mixing bitwise operators with arithmetic/comparisons or mixing `&&` with `||` (**`DK-E145`**):

| Level | Operators | Associativity | Notes |
|---|---|---|---|
| 1 (Highest) | `expr.Field`, `expr?.Field`, `expr(args)`, `expr[idx]`, `expr[hi..lo]`, `expr?` | Left | Postfix chain (`?.` optional member access, `r[id].Col` direct region index) |
| 2 | `-expr`, `!expr` | Right | Unary prefix |
| 3 | `*`, `/`, `%`, `*%`, `*\|` | Left | Multiplicative (`*%` wrap, `*\|` saturate) |
| 4 | `+`, `-`, `+%`, `-%`, `+\|`, `-\|` | Left | Additive |
| 5 | `&`, `^`, `\|` | Left | Bitwise (must parenthesize if mixed with arithmetic or comparisons) |
| 6 | `==`, `!=`, `<`, `<=`, `>`, `>=` | Non-assoc | Comparisons |
| 7 | `&&` | Left | Logical AND (must parenthesize when mixed with `\|\|`) |
| 8 | `\|\|` | Left | Logical OR (must parenthesize when mixed with `&&`) |
| 9 | `expr is ok\|err\|some [var x]` | Left | Result / optional pattern test |
| 10 | `query(r) \|> stage(...)` | Left | Fused relational pipeline |
| 11 | `lhs ?? rhs` | Right | Coalesce / default fallback |
| 12 (Lowest) | `lhs => rhs` | Right | Logical implication (specification contracts only; `DK-E326` outside contracts) |

## 5. Core Grammar (EBNF)

The complete Core grammar, including types, statements, and expressions, is normative in [`docs/dekker-v0.1-spec.md`](../dekker-v0.1-spec.md) Section 2.2. Control-flow bodies (`if`, `else`, `with`, `snapshot`, `while`, `for`, `for (var i in start..end)`, `foreach`, `defer`, and statement `switch` arms) **always require `{ ... }`** (`DK-E131`). Expression `switch` arms use `case <pattern>: <expr>;` / `default: <expr>;` and enforce exhaustiveness (`DK-E320`) across `T?` (`case some var v:` / `case none:`), `T ! E` (`case ok var v:` / `case err var e:`), `bool`, `enum`, and `variant region` tags. Struct literals support zero-default rest (`Point { X = 1, .. }`, `Point { .. }`) and target-typed shorthand (`{ X = 1, .. }`) when an expected struct type is known.

- **Generics & `const` generics:** `struct Pair<T, U>`, `region Ring<T, const N>[N]`, and generic functions `T Fold<T>(...)` declare type and `const` value parameters in `<...>` lists; call sites infer type and `const` arguments when omitted.
- **Non-escaping closures:** Callable parameter/local types use `fn(P1, P2) -> R`. Inline closures use `x => expr`, `(a, b) => expr`, or `(u32 a, u32 b) => { ... }` with bi-directional parameter inference from the expected `fn(...)` target type.
- **Interpolated strings:** `$"User {id}: {balance}"` supports `{expr}` holes and `{{` / `}}` literal brace escapes; dynamic interpolation lowers directly to `Print($"...")`, `arena.Append($"...")`, or `arena.Format($"...")` with zero hidden heap allocation.
- **Module visibility & qualified paths:** Top-level declarations (`unit`, `type`, `const`, `enum`, `struct`, `wire struct`, `columns`, `interface`, `protocol`, `region`, `variant region`, `lattice`, functions, `pipeline`) are module-private by default; prefix with `pub` to export across modules (`DK-E313` on private cross-module access or ambiguous unqualified imports). Imported items can be qualified via short module name (`Math.Add`), full namespace (`Demo.Math.Add`), or import alias (`using Demo.Math as M; M.Add`).
- **Physical units & `wire struct`:** Derived dimensional units (`unit mps = m / s;`, `unit mps2 = m / s^2;`) support inline float suffixes (`9.8f<m/s^2>`) checked statically (`DK-E312`). `wire struct` declarations require `[Endian(Big | Little)]`, optional `[Packed]`, and strictly fixed-width pointer-free fields (`DK-E314`).
- **Refinement types & typestate `protocol`s:** `type Name = BaseType [where <pred>];` declares a refinement type alias, and `BaseType where <pred>` refines a parameter, local, or return type inline. `protocol Name { [Initial] state S { on Event -> Target; } [Terminal] state End; }` declares a typestate state machine enforced over `OwnedId<Region, Proto.State>` handles and `[Transition(Proto.Event)]` functions (`DK-E317`).
- **Direct region indexing & fallible access sugar:** `r[id].Col` reads, writes, or updates a column directly when `id` is a `ProvenId<R>`, is proven-live in an `S-`-free scope, or targets a `[Monotonic]` region (`DK-E318` otherwise). Fallible lookups use optional-member chaining `r.Get(id)?.Col ?? fallback` (`?.` at postfix precedence level 1) or the contextual `with (var e = r.Get(id)) { ... } [else { ... }]` statement binding a live row cursor `e`.
- **`derived` virtual columns & `snapshot` scopes:** Inside `region` or `columns` declarations, the contextual `derived` modifier declares a zero-storage algebraic virtual column: `derived <Type> <Name> = <Expr>;` (read-only, `DK-E306` on writes, `DK-E303` on dependency cycles). In statement position, the contextual `snapshot (<regionExpr>) { <Stmt*> }` block opens a `WriteMask`-tracked columnar Copy-on-Write transaction on a `[Snapshot]` region (committing on normal exit, rolling back on `r.Rollback()` or early `?` / `return err`, and rejecting same-region nesting with `DK-E303`).
- **Temporal `phase` declarations & phased regions (`M6`):** In the domain section, the contextual `phase` declaration defines an ordered stage graph: `phase Name { Stage1 -> Stage2 -> Stage3; }`. Any `region` may bind to a stage via `in Phase.Stage`: `region Ast[64] in Compile.Parse { ... }` (violating phase order, writing after `Freeze()`/`AdvancePhase()`, or accessing after `Reclaim()` fails closed with `DK-E321`).
- **Schema evolution `migrate region` declarations (`F17`):** In the executable section, the contextual `migrate region Old -> New [ContractClause*] { ... }` block declares an SMT-verifiable columnar migration between `[Persistent]` regions using `keep Col;`, `rename A -> B;`, `drop C;`, `add D = expr;`, `transform X -> Y = expr;`, and optional `requires(...)` / `ensures(...)` clauses (enforced by `DK-E323` and invoked via `oldR.MigrateTo(newR)`).
- **Parallel reductions (`R026`), `[Ring]` channels (`R030`) & effect clauses (`R033`):** `parallel foreach (var e in r) reduce(acc1 : op1, ...) { ... }` accepts associative operators `+`, `*`, `min`, `max`, `&`, `|` (`DK-E140` on unknown operator; `DK-E504` on sequential `foreach` or invalid updates). `Channel<OwnedId<R>, Cap>` (optionally annotated `[Ring]` on channel type aliases, fields, or return declarations) requires a compile-time power-of-two `Cap >= 2` (`DK-E504`). Functions, `implement` methods, and `interface` method signatures accept trailing `reads(...)`, `writes(...)`, and `mutates_layout(...)` effect clauses (`DK-E504`).
- **Multi-region `query |>` (`F7`), AutoDiff `[Diff]` (`F14`), tensor `[Shape]`/`einsum` (`F19`) & CRDT `lattice` (`F22`):** `query(lhs)` chains `join(rhs, (a, b) => pred)`, `semi_join(rhs, (a, b) => pred)`, 1- or 2-parameter `where`, `map`, `group_by`, `sum`, `min`, `max`, and zero-arg `count()`. `[Diff]` annotates physical `f32`/`f64` columns and differentiable functions (`Grad`, `GradBackward`, `r.ZeroGrads()`); `[Shape(D0, ...)]` binds rank 1..4 shapes checked by `einsum("lhs->rhs", ...)`. Pure binary join functions use top-level `lattice T Name(T a, T b) { ... }` (legal in domain or executable section), and `[Replicated]` region columns use `lattice(Kind [, key = val ...]) Type Name;` (`DK-E325`).
- **Typed contracts, loop clauses & `ghost` syntax (`R038`, `R039`, `R046`):** Functions, `interface` methods, and `implement` methods accept trailing `requires(expr)`, `ensures(expr)`, `invariant(expr)`, and contextual `decreases(expr [, expr...])` clauses parsed as typed AST expressions; inside contract expressions, `=>` parses as right-associative logical implication and bare `ok` parses as the `T ! E` success predicate in `ensures(...)` (`DK-E326`). Loop headers (`while (...)`, `for (...; ...; ...)`, `for (var i in start..end)`, and `foreach`/`parallel foreach (...) [reduce(...)]`) accept trailing `invariant(expr)` and `decreases(expr [, expr...])` clauses immediately before `{ ... }`. Verification-only `ghost` declarations use `ghost <Type> <Name>;` columns inside `region` / `columns` (mutually exclusive with `derived` and `lattice(...)`), `ghost <Ret> Name(...)` helper functions, `ghost <simple_stmt>;` statements, and `ghost { <Stmt*> }` blocks (`DK-E326`).

Optional trailing commas are accepted in `[ModulePolicy]`, `enum`, parameter lists, call argument lists, and struct literals.

## 6. Clean C-Brace (`.bck`) `k=1` `LL(1)` Dialect & Cross-Dialect Interop

Stage 0 (`dekker0`) compiles two surface dialects into the same SoA `Module` AST and `DIR`: Classic C-family `.dk` (`SyntaxStyle::Classic`) and Clean C-Brace `.bck` (`SyntaxStyle::Clean`). `.bck` parses with one token of lookahead (`k=1` `LL(1)`) and zero symbol-table feedback.

### Lexical, Bracket & Operator Partitioning

| Rule | Classic `.dk` | Clean C-Brace `.bck` | Diagnostic on Violation |
|---|---|---|---|
| Statement termination | Explicit `;` | Significant `NEWLINE` (suppressed inside `(...)`/`[...]` and after continuation tokens; optional `#!...` shebang on line 1) | `DK-E151` (`E_SEMICOLON`) |
| Bind / mutate / compare | `var x = e;` / `x = e;` / `a == b` | `let x := e` (`let x : mut T := e`) / `x <- e` (`+=`, `-=`, `*=`) / `a == b` | `DK-E150` (`E_BARE_EQ`), `DK-E157` (`E_SHADOW`) |
| Boolean & comparisons | `&&`, `\|\|`, `!` (parenthesize mixed `&&`/`\|\|`) | `and`, `or`, `not` (parenthesize mixed `and`/`or`; non-associative comparisons) | `DK-E145` (`E_MIXED_BOOL`), `DK-E153` (`E_CHAINED_CMP`) |
| Disjoint 3-bracket roles | `<T>` generics/units, `[Attr]` attributes, `{...}` blocks, `(...)` calls | `{...}` scopes/bodies/arms; `[...]` generics, units, capabilities, `exports`, `pick`; `(...)` runtime values/params/grouping | `DK-E152` (`E_ANGLE_GENERIC`) |
| Type & unit placement | Prefix (`f32<m/s> Speed(f32<m> d)`) | Postfix colon (`fn speed(d : f32[m]) -> f32[m / s]`, literal `0.0[s]`) | `DK-E154` (`E_PREFIX_TYPE`), `DK-E312` (`E_UNIT_MISMATCH`) |

### Ownership Modes, Attributes, Brands, Links & Control Flow

- **Ownership & secrecy modes:** `iso T` (unique movable owner; `DK-E315` / `E_USE_AFTER_MOVE`), `mut T` (second-class exclusive borrow; `DK-E502` / `E_MUT_ALIAS`), `val T` (deeply immutable value; `DK-E306` / `E_IMMUTABLE`), unannotated `T` (copy or call-scoped shared read; non-escape `DK-E311` / `E_REF_ESCAPE`), and `secret T` (constant-time taint + volatile zeroize on scope exit or `fail`/`?`; `DK-E920`–`DK-E922`).
- **Unified `@` sigil:**
  - **Attributes & `@profile(...)` placement (`DK-E156` / `E_UNKNOWN_ATTR`):** `@profile(freestanding|systems|app|script)` (`DK-E338`) appears at the top of a `.bck` file immediately preceding the `module <name> exports [...]` header (or preceding a headerless `@profile(script)` `fn main(...)` entry point / script body); declaration attributes include `@hot`, `@isr(@vector N, @max_stack B)` (`DK-E339`–`DK-E340`), `@max_scratch B` (`DK-E341`), `@since(N)`, and `@tail`.
  - **Pool brands & `~>` link dereference:** `topology[T] @Brand` (or fixed-capacity `topology[T, Cap] @Brand`) pairs with unforgeable `Link[T @Brand]` over branded `schema Node[@Brand]` and `fn splice[@Brand](pool : mut topology[Node] @Brand, id : Link[Node @Brand])` (`DK-E328` / `E_LINK_FORGE`, `DK-E330` / `E_BRAND`); `link ~> field` masks the slot coordinate and verifies generation liveness (`DK-E331` / `E_STALE_LINK`, or recoverable `pool.get(link)`). Ordinary `schema` value cycles are rejected (`DK-E329` / `E_CYCLE_SCHEMA`).
  - **Nominal typestates & morphing:** `state EscrowState { Created | Funded | Released }` tags types (`iso Escrow@Created`) and transitions in place via `e@Funded(@balance deposit - fee, @fee)` (`DK-E317` / `E_TYPESTATE`).
  - **Argument punning & `@profile(script)` CLI flags:** `@fee` puns local `fee`; `@min_bytes : usize := 4096` on `fn main` synthesizes `--min-bytes` and `--help` alongside attenuated OCap handles (`ReadFile`, `WriteDir`; `DK-E715` / `E_AMBIENT_IO`).
- **Guards, branching, pipelines & holes:**
  - `must cond else fail Err(...)` (or `else return ...` / `else { ... }`, `DK-E155` / `E_MUST_ELSE`) promotes `cond` as a block fact; `when cond => stmt` is a one-armed conditional.
  - `match expr { Variant(x) => ... | _ => ... }` checks exhaustiveness across value `variant` ADTs, `T?` (`some(v)` / `none`), and `bool` (`DK-E320` / `E_NONEXHAUSTIVE`).
  - `xs |> f(...)` passes `xs` as the first call argument; `xs ?> f(...)` unwraps `T ! E` and propagates `E` like postfix `expr?` and `fail Err(...)` (`DK-E335`–`DK-E337`).
  - `??` marks a typed synthesis hole reported by `dekker0 check --hole-json` and rejected at compile time with `DK-E334` (`E_HOLE`).
  - `schema View := Base pick [f1, f2]` exports cross-module field projection lenses (`DK-E333` / `E_OPAQUE_FIELD`); `using [Cap]` declares required effects (`DK-E708` / `E_MISSING_CAP`); `handle expr with H { ... }` and `verify name { check cond }` structure effect handlers and inline verification tests.

```dekker
@profile(systems)
module ledger.escrow exports [EscrowState, Escrow, fund]

state EscrowState { Created | Funded | Released }

schema Escrow {
    balance : i64[aud_cents]
    fee : i64[aud_cents]
}

fn fund(e : iso Escrow@Created, deposit : i64[aud_cents], fee : i64[aud_cents]) -> iso Escrow@Funded ! str {
    must deposit >= fee else fail "insufficient deposit"
    return e@Funded(@balance deposit - fee, @fee)
}
```

### Cross-Dialect Package Interoperability

A `dekker.toml` package can list `.dk` and `.bck` files together in `modules = [...]` (or discover both inside `src/`). `.bck` `module pkg.mod exports [...]` (`DK-E332` / `E_EXPORT_MISSING`) and `import pkg.mod` link directly with `.dk` `namespace Pkg.Mod;`, `pub` declarations, and `using Pkg.Mod;` inside one merged `Module` / `DirModule`, sharing dimensional units, capability ceilings (`DK-E702`–`DK-E705`), and SMT verification. Use [`dekker0 view --style=classic|clean`](../toolchain/cli-reference.md) or `dekker0 fmt --convert=classic|clean` to project or convert between dialects.

## 7. Canonical Formatting & Dialect Conversion (`dekker fmt` & `dekker view`)

`dekker fmt` is strictly **zero-configuration** (Law 10: One Canonical Form) across both `.dk` and `.bck` files and guarantees strict idempotency (`fmt(fmt(s)) == fmt(s)`). Passing `--heal` repairs common C/Rust/TypeScript muscle-memory slips in `.bck` files (`;`, `let x =`, `&&`/`||`, `T<U>`) before formatting, and `--convert=classic|clean` converts a single file into canonical `.dk` or `.bck` syntax (`stdout` by default, or in place with `--write`). For `.dk` files, `dekker fmt` adopts `rustfmt` whitespace defaults:

1. **Encoding & line endings:** UTF-8 without BOM. CRLF input is rewritten to LF (`\n`). The file ends with exactly one trailing newline.
2. **Indentation:** 4 spaces. Hard tabs are rewritten to spaces. Formatted output contains no tab characters.
3. **Trailing whitespace:** Spaces and tabs at end of line are stripped.
4. **Blank lines:** At most one consecutive blank line. Inside `{ ... }`, at most one intentional blank line is preserved between statements; consecutive blank lines collapse to one, and leading/trailing blank lines adjacent to `{` or `}` are removed.
5. **Operators & delimiters:**
   - Spaces around binary operators (`a + b`, `x == y`, `p && q`).
   - Unary operators tight to their operand (`!x`, `-x`).
   - Tight `.` and `..` (`Mode.Alpha`, `x[1..3]`).
   - No space between a callee and `(` (`Clamp(x, lo, hi)`).
   - No space before `,` or `;`.
   - Space after `,` and `:` (`f(a, b)`, `enum Mode : u8`, `case Tag.Lit: {`).
6. **Line width (`MAX_WIDTH = 100`):** Lines exceeding 100 characters are automatically wrapped using block indentation (+4 spaces, closing delimiter aligned to the opener):
   - Function, pipeline, and interface parameter lists wrap one parameter per line with trailing commas.
   - Multi-argument calls (`>= 2` args) and struct literals wrap one entry per line with trailing commas.
   - Long `&&` / `||` conditions inside `if` / `while` wrap with leading `&&` / `||` operators indented +4 spaces.
   - Single string literals (e.g., `claim "..."` descriptions) are exempt from forced line splitting.
7. **Trailing commas:** Always emitted on multi-line lists (`[ModulePolicy(...)]`, `enum`, wrapped params, wrapped call arguments, multi-line struct literals) to minimize git diff noise.
8. **Braces:** Same-line opening `{` (1TBS) everywhere.
9. **Grouped `using` imports:** Deduplicated, alphabetically sorted, and partitioned by blank lines into three groups: `Std.*`, external namespaces, and local package namespaces.
10. **Doc comments:** `//!` blocks stay at the top of the file separated by one blank line from `[ModulePolicy]`/`namespace`; `///` blocks stay glued directly above their target declaration with normalized single-space prefixing (`/// Text`). `dekker doc` treats those comments as Markdown with the `rustdoc` section model: `# Examples`, `# Errors`, `# Returns`, `# Panics` / `# Traps`, and `# Safety` become distinct HTML sections with stable anchors. Intra-doc links such as `[Transfer]` and `[Ledger.Transfer]` resolve to the documented item.
