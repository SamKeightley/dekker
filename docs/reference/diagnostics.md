# Diagnostic Code Index (`DK-T*`, `DK-E*`, `DK-W*` & `DK-P*`)

Every compiler diagnostic carries a stable code, category, source span, and machine-readable repair hints. Human output uses the `rustc` layout: severity and code, message, source location, the offending line with a caret underline, then `= help:` and `= repair:` lines. `--json` keeps the same object shape (`code`, `severity`, `category`, `message`, `span`, `hint`, `repair_options`, `ebnf_hint`), while `--agent-diag` emits compact single-line JSONL records carrying both Dekker `code` (`DK-E*`) and Binchkn Freeze 0.1 `bck_code` (`E_*`) aliases (`BCK_DIAG_ALIASES` in `compiler/crates/dekker-front/src/diag.rs`).

```text
error[DK-E303]: cannot initialize `x` of type `u64` with value of type `str`
  --> ledger.dk:12:14
   |
12 |     u64 x = "hello";
   |             ^^^^^^^
   |
   = help: change the initializer to a `u64`, or change the declared type
   = repair: u64 x = 0;
```

When a span covers more than one line, the renderer shows the first and last lines (and `...` when the range is long). Caret width comes from the source span. If the source file cannot be read, the compiler still prints the code, message, and `--> file:line:col` location.

`dekker0 check` reports type errors as well as lex, parse, `DIR`, effect, and policy errors. Current type-checking codes include `DK-E301` unknown type, `DK-E302` unknown name, `DK-E303` type mismatch, `DK-E304` arity, `DK-E305` missing return, `DK-E306` write through `in`, `DK-E307` `implement` mismatch, `DK-E308` unknown field/method, and `DK-E309` `break`/`continue` outside a loop. Type errors name the identifier and both types, and they include a concrete repair.

`dekker0 prove` failures use the same layout: function or claim name, the obligation, and a counterexample when the solver produced one.

Package checks that start from `dekker.toml` still render. Manifest errors highlight the manifest; a span that belongs to a known `.dk` or `.bck` module is shown against that module source.

## Foreign-Idiom Interceptors (`DK-T*`)

Codes match the Stage 0 lexer (`compiler/crates/dekker-front/src/lexer.rs`):

| Code | Trigger | Canonical Dekker Fix |
|---|---|---|
| `DK-T001` | `malloc`, `calloc`, `realloc` | Allocate in a typed `region` (`using var r = R.Init();`) or `Arena.Scratch(N)` |
| `DK-T002` | `free` | Reclaim with `region.Destroy(id)` or lexical `Arena` / `using var` scope exit |
| `DK-T003` | `class` | Use `region` (SoA data), `struct` (value type), `columns`/`include`, or `interface`/`implement` |
| `DK-T004` | `null`, `NULL`, `nullptr` | Use `T?` optional types (`is some var x`, `??`) |
| `DK-T005` | `try`, `catch`, `throw` | Return `T ! E`, propagate with `?`, match with `is ok`/`is err` |
| `DK-T006` | `unsafe` | Declare explicit `[Capability(Ffi\|Mmio\|Asm)]` gated by `[ModulePolicy]` |
| `DK-T007` | `dyn` | Use static `where T : Interface` bounds or a `variant region` |
| `DK-T008` | `#include`, `#define`, `#ifdef` | Use `using Qual.Name;`, `const`, or `comptime if` |
| `DK-T009` | `trait` | Use `interface Name { ... }` |
| `DK-T010` | `impl` | Use `implement Name for Target { ... }` |

## Lexical, Anatomy & Style Errors (`DK-E001`–`DK-E012`)

### `DK-E001` — Unterminated Block Comment or String
Triggered when a `/* ... */` block comment or `"..."` string literal reaches EOF/newline unclosed.

### `DK-E010` — File Anatomy Violation
Top-level items appeared out of canonical order (`[ModulePolicy]` -> `namespace` -> `using` -> domain types -> functions/pipelines -> `claim`).

### `DK-E012` — Non-`camelCase` Parameter or Local Variable
Parameters, local variables, `out var` cursors, loop variables, and query lambda parameters must use `camelCase` (no underscores, lowercase first character).

```dekker
// BAD (DK-E012):
void Step(u32 BadParam) {
    var supply_before = BadParam;
}

// GOOD:
void Step(u32 goodParam) {
    var supplyBefore = goodParam;
}
```

Human output includes `= help: rename the local or parameter to camelCase` and a `= repair:` with the suggested identifier.

## Parser & Precedence Errors (`DK-E100`–`DK-E145`)

### `DK-E100` (`E_PARSE`) / `DK-E101` / `DK-E102` / `DK-E103` / `DK-E108` / `DK-E140`
Syntax errors for missing delimiters, unexpected tokens (`E_PARSE` in `.bck`), non-`ModulePolicy` attributes before `namespace`, missing `namespace` header, invalid enum discriminants, or missing expressions.

### `DK-E131` — Missing Braces on Control Flow
Single-statement unbraced `if`, `else`, `while`, `for`, or `foreach` bodies are forbidden.

```dekker
// BAD (DK-E131):
if (x > 0) return x;

// GOOD:
if (x > 0) {
    return x;
}
```

### `DK-E145` (`E_MIXED_BOOL`) — Ambiguous Mixed Precedence
Mixing bitwise operators (`&`, `|`, `^`) with arithmetic/comparisons, or mixing `&&` with `||` (or `and` with `or` in `.bck`), requires explicit parentheses.

```dekker
// BAD (DK-E145):
if (a && b || c) { return; }

// GOOD:
if ((a && b) || c) {
    return;
}
```

## Clean C-Brace (`.bck`) Syntax & Shadowing Errors (`DK-E150`–`DK-E157`)

Phase U1 ([ADR 0002](../decisions/0002-unify-binchkn-into-dekker.md)) enforces strict `k=1` `LL(1)` lexical, bracket, and local-shadowing rules on `.bck` compilation units:

| Code | Binchkn Alias | Meaning | Fix |
|---|---|---|---|
| `DK-E150` | `E_BARE_EQ` | Bare `=` token in Clean C-Brace (`.bck`) syntax | Use `:=` to bind (`let x := 1`), `<-` to mutate (`x <- 2`), and `==` to compare |
| `DK-E151` | `E_SEMICOLON` | Semicolon `;` statement terminator in `.bck` syntax | Omit `;` (statements and declarations are newline-terminated) |
| `DK-E152` | `E_ANGLE_GENERIC` | Angle-bracket generic `T<Arg>` in `.bck` syntax | Use square brackets `T[Arg]` (`Slice[u8]`, `Columnar[Particle, 64]`) |
| `DK-E153` | `E_CHAINED_CMP` | Non-associative chained comparison (`a < b < c`) | Split into grouped boolean terms: `(a < b) and (b < c)` |
| `DK-E154` | `E_PREFIX_TYPE` | C-style prefix type declaration in `.bck` syntax | Use postfix colon types (`let x : u64 := 0`, `fn f(x : u64) -> u64`) |
| `DK-E155` | `E_MUST_ELSE` | `must <cond>` guard missing its diverging `else` branch | Add `else fail ...`, `else return ...`, or `else { ... }` |
| `DK-E156` | `E_UNKNOWN_ATTR` | Unrecognized `@attr` on a file, declaration, or parameter | Use a known attribute (`@profile`, `@hot`, `@isr`, `@max_scratch`, `@since`, `@tail`, `@Brand`, `@label`) |
| `DK-E157` | `E_SHADOW` | Local `let` binding shadows an outer local or parameter in the same function | Rename the inner local binding so names within a function stay distinct |

## Type, Schema, Phase, Silicon-Layout, Contract, Handle & Freeze 0.2 Errors (`DK-E211`–`DK-E341`)

| Code | Meaning | Fix |
|---|---|---|
| `DK-E211` | Duplicate `enum`, `struct`, `interface`, `region`, function, or `pipeline` name | Rename or remove duplicate declaration |
| `DK-E212` | Duplicate `columns` schema name | Use unique schema names |
| `DK-E213` | `include UnknownSchema;` in a `region` | Declare `columns UnknownSchema { ... }` or import its module |
| `DK-E214` | Duplicate column name in a `region` (including via `include`) | Rename the conflicting column (zero silent shadowing) |
| `DK-E215` | Conflicting column type across `variant region` cases | Use identical types for shared column names (Law 3) |
| `DK-E216` / `DK-E217` | Empty `variant region` or duplicate `case` name | Declare at least one unique `case` block |
| `DK-E220` | `implement` references an undeclared `interface` | Declare or import the target `interface` |
| `DK-E230` | Unresolved `using` / `import` module dependency | Add the missing module to the package or remove the import |
| `DK-E231` | Circular `using` / `import` dependency across modules (`E_IMPORT_CYCLE`) | Break the import cycle so package modules form a DAG |
| `DK-E301` | Unknown type or region name | Use a declared type, or import the defining module |
| `DK-E302` | Unknown local, parameter, or function (`E_NAME`) | Declare the name before use, or accept the suggested spelling |
| `DK-E303` | Type mismatch (`E_TYPE`) | Change the value or the declared type so both sides agree |
| `DK-E304` | Wrong number of arguments | Pass the declared argument list |
| `DK-E305` | Missing return value | Return the declared type on every path |
| `DK-E306` | Write through an `in` / `val` / non-`mut` read-only binding, `[Interned]` column, or `derived` virtual column (`E_IMMUTABLE`) | Remove the write, mark the `.bck` local/param `mut`, or take a mutable non-`[Interned]` region |
| `DK-E307` | `implement` does not match the `interface` | Implement every method with the declared signature |
| `DK-E308` | Unknown field, column, or method | Use a member that exists on the receiver |
| `DK-E309` | `break` / `continue` outside a loop | Move the jump inside `while` / `for` / `foreach` |
| `DK-E311` | `Span<T>`, `ReadOnlySpan<T>`, `Slice[T]`, or shared/`mut` borrow escapes its owner's lexical scope or is used after owner invalidation (`E_REF_ESCAPE`, Law 4) | Keep spans, local-origin slices, and borrows within the owner's scope (return slices only when backed by a caller parameter or moved owner) |
| `DK-E312` | Physical unit mismatch, unknown unit, or cyclic unit definition (`E_UNIT_MISMATCH`, including `f32[m / s]` and `einsum` contractions) | Match physical unit dimensions or declare the missing `unit` |
| `DK-E313` | Private cross-module symbol access or ambiguous module qualifier (`E_PRIVATE`) | Mark exports `pub` (or list in `module ... exports [...]`) or qualify with `Mod.Symbol` |
| `DK-E314` | Invalid `wire struct` layout, endian attribute, padding, or field type | Add `[Endian(Big \| Little)]`, eliminate padding (or add `[Packed]`), and use fixed-width pointer-free fields |
| `DK-E315` | Use-after-move on an affine `OwnedId<R>`, `OwnedRegion<Schema, Cap>`, `[PageFlip]` slab, or `.bck` `iso` binding (`E_USE_AFTER_MOVE`) | Remove uses after `move`, `Release`, `Drop`, `PageFlip`, or `iso` transfer, or acquire a fresh owner |
| `DK-E316` | Affine `OwnedId<R>` or `OwnedRegion<Schema, Cap>` leaked on scope exit without consumption | Consume `OwnedId<R>` via `r.Release(move id)` or `move`, and consume `OwnedRegion` via `Drop()`, `move`, or `using var` |
| `DK-E317` | Invalid `protocol` FSM, illegal state transition, non-terminal handle leak, or invalid `.bck` `T@State` / `e@State(...)` typestate morph (`E_TYPESTATE`) | Follow declared `protocol` edges or `state` sets, morph only `iso` owners into declared states, and drive affine handles to terminal states |
| `DK-E318` | Direct `r[id].Col` indexing on an unproven `Id<R>` handle or after an `S-(R)` (`Destroy`) invalidation | Validate with `with (var e = r.Get(id)) { ... }`, `r.Get(id)?.Col ?? fallback`, or `TryGet(id, out var e)` in an `S-`-free scope, accept `ProvenId<R>`, or mark the region `[Monotonic]` |
| `DK-E319` | Cross-frame `[Frame]` handle leak (using a `[Frame]` handle after `FlipFrame()`, returning it, or storing it in a `struct` field or `region` column) | Consume `[Frame]` handles strictly before `FlipFrame()`, or copy scalar values out instead of persisting `Id<R>` |
| `DK-E320` | Non-exhaustive `switch` or `.bck` `match` over an `enum`, `variant` ADT, `variant region` tag, `T?`, or `bool` (`E_NONEXHAUSTIVE`) | Add the missing `case` / `match` arm(s) or an explicit `default: { ... }` / `_ => ...` |
| `DK-E321` | Temporal `phase` ordering violation, write or mutable call on a region after `Freeze()`/`AdvancePhase()`, or any access after `Reclaim()` (`M6`) | Declare valid `phase` stages in order, finish writes and mutable calls before `Freeze()`/`AdvancePhase()`, and remove all accesses after `Reclaim()` |
| `DK-E322` | Invalid column layout, bit-packing, compression, or bit-fusion attribute (`[BitPacked]` on non-`bool`, `[PackedBits(W)]` outside `1..=64` or column type width, `[Compressed]` on non-integer or with `Compact()`, `[FuseBits(Group)]` summing to `> 64` bits, `[AppendDelta]` combined with packed/compressed/fused/AoSoA columns, or invalid `[AoSoA(W)]`) (`M9`/`M16`/`M24`) | Use valid `[PackedBits(1..64)]` within backing type width, `[Compressed]` integer columns without `Compact()`, `[FuseBits]` groups totaling `<= 64` bits, and compatible layout attributes |
| `DK-E323` | Invalid `migrate region Old -> New` schema evolution declaration (non-`[Persistent]` endpoint, missing/duplicate source or target physical column coverage, or incompatible clause types) (`F17`) | Migrate only `[Persistent]` regions and cover every source and target physical column exactly once with type-compatible `keep`/`rename`/`drop`/`add`/`transform` clauses |
| `DK-E324` | Silicon, storage, or isolation policy conflict (`[HardenedGuard]` with `Deterministic = true` or `[DeterministicAddr]`, pointer-bearing columns like `str` in `[Persistent]`/`[SharedMem]`/`[SharedCap]`, missing `[Capability(Fs)]`, or `[Tcm]` without `[Static]`) (`M7`/`M10`/`M20`/`M22`/`M23`) | Use `[DeterministicAddr]` under `Deterministic = true`, keep `[Persistent]`/`[SharedMem]`/`[SharedCap]` columns strictly pointer-free, grant required capabilities, and pair `[Tcm]` with `[Static]` |
| `DK-E325` | Invalid `[Diff]` AutoDiff column/function/call, `[Shape]` / `einsum` tensor rank, dimension, or aliasing violation, multi-region `query |>` stage/predicate error, or `[Replicated]` CRDT / `lattice` contract violation (`lattice(...)` outside `[Replicated]`, unmerged or pointer-bearing column inside `[Replicated]`, impure or non-scalar `lattice` join function, or `Merge` on a non-`[Replicated]` region) (`F7`/`F14`/`F19`/`F22`) | Restrict `lattice(...)` to `[Replicated]` pointer-free regions, match `[Shape]` product capacity and `einsum` dimensions, use valid `query |>` stages (`where`, `map`, `join`, `semi_join`, `group_by`, `count`, `sum`, `min`, `max`), and keep `[Diff]` on physical `f32`/`f64` columns and differentiable kernels |
| `DK-E326` | Typed contract (`requires`/`ensures`/`invariant`/`decreases`) type, scoping, or purity violation, or `ghost` bidirectional non-interference violation (`R038`/`R039`/`R046`) | Keep `requires`/`ensures`/`invariant` boolean and pure, `decreases` integer-valued, restrict `result`/`old(...)`/`ok` to `ensures`, and obey `ghost` non-interference (never observe `ghost` from runtime code or mutate/escape into runtime state from `ghost` code) |
| `DK-E328` | Unforgeable handle violation (`E_LINK_FORGE`): `Id<R>`, `ProvenId<R>`, `OwnedId<R>`, and `Link[T @G]` are unforgeable and cannot be forged from or coerced to integers/pointers or used in integer arithmetic | Obtain handles exclusively from region or pool operations (`Spawn`, `TrySpawn`, `SpawnOwned`, `pool.alloc`, `foreach`, `Get`/`TryGet`) without integer casts or arithmetic |
| `DK-E329` | Recursive value or self-referential `Link` cycle in an ordinary `schema` (`E_CYCLE_SCHEMA`) | Break recursive data cycles with a branded `topology[T] @G` pool and `Link[T @G]?` coordinates |
| `DK-E330` | Generational pool/link brand mismatch (`E_BRAND`): `Link[T @G1]` used against `topology[T] @G2` | Match `@G` brand parameters so links only index the branded pool that minted them |
| `DK-E331` | Unproven or stale/vacant `Link[T @G]` dereferenced via `link ~> field` (`E_STALE_LINK`) | Check liveness via `pool.get(link)` or establish a dominating liveness guard before `~>` |
| `DK-E332` | Symbol listed in `module ... exports [...]` is not declared in the module (`E_EXPORT_MISSING`) | Declare every exported type, constant, or function inside the module, or remove the stale export |
| `DK-E333` | Direct cross-module field access on an imported `schema` (`E_OPAQUE_FIELD`) | Project public fields through an exported `schema View := Base pick [f1, f2]` DTO lens |
| `DK-E334` | Unfilled typed synthesis hole `??` remains in source (`E_HOLE`) | Inspect hole context with `dekker0 check --hole-json` and replace `??` with an expression of the expected type |
| `DK-E335` | Unhandled `T ! E` fallible result (`E_UNUSED_RESULT`) | Propagate (`?`, `?>`), `match`, bind, or `return` every `T ! E` result |
| `DK-E336` | Unused non-`unit` expression value in statement position (`E_UNUSED_VALUE`) | Bind the value with `let` or return/consume it explicitly |
| `DK-E337` | Propagated or `fail` error type does not match enclosing `-> T ! E` (`E_ERROR_MISMATCH`) | Make `fail`, `?`, and `?>` error types match the enclosing function's declared `! E` type |
| `DK-E338` | Construct forbidden by the active `@profile(freestanding\|systems\|app\|script)` (`E_PROFILE`) | Remove growable allocations or hosted OS capabilities in `freestanding`, or select an appropriate `@profile` |
| `DK-E339` | Growable slab allocation or hosted OS capability inside an `@isr(...)` handler (`E_ISR_ALLOC`) | Use caller-provided fixed-capacity pools/slabs and `UnsafeHw` only inside interrupt handlers |
| `DK-E340` | Missing `@max_stack` or `@isr` call-tree stack usage exceeds `@max_stack` bytes (`E_ISR_STACK`) | Shrink local frame / callee stack usage or raise the declared `@max_stack` byte budget |
| `DK-E341` | Static Tier-0 local `QF_LIA` / Octagon / dominator-coalesced `must`, slice, or wire-bounds violation in `dekker0 check` (`P3.2` / `Binchkn U2`), or proven scoped scratch peak exceeding `@max_scratch` bytes (`E_SCRATCH_BUDGET`) | Establish a dominating length/index guard (`if (buf.Len < N) { return ...; }` or `must buf.len >= N else ...`) covering the maximum accessed offset + width, or reduce scratch usage / raise `@max_scratch` |

### `DK-E341` (`E_SCRATCH_BUDGET`) — Static Tier-0 Bounds or `@max_scratch` Budget Violation

During `dekker0 check`, `dekker-smt::tier0_bounds` runs a polynomial-time Tier-0 local `QF_LIA`/Octagon and dominator-coalesced `must`/slice/wire-bounds pass across `.dk` and `.bck` functions (`P3.2` / `Binchkn U2`) alongside Freeze 0.2 `@max_scratch` byte-budget verification:

- **Static Tier-0 bounds failure:** Triggered when `dekker0 check` statically refutes a `Span`/`Slice`, sub-slice, or `wire` offset+width access (or a statically contradictory local bound) under the dominating `if` / `must` guards at that program point. Establish a dominating length check (`if (buf.Len < 8) { return; }` in `.dk` or `must buf.len >= 8 else fail ...` in `.bck`) so subsequent accesses within `0..8` coalesce under one verified bound.
- **Scoped scratch budget overrun (`@max_scratch`):** Triggered when proven transient scratch allocations across a function and its callees exceed `@max_scratch(Bytes)`. Shrink temporary scratch buffers or raise the declared `@max_scratch` ceiling.

## Concurrency, Effect Contracts & Compaction Errors (`DK-E501`–`DK-E504`)

### `DK-E501` — Data Race in `parallel` Block
Two branches of a `parallel { ... }` block have conflicting column effects (`W`/`W`, `W`/`R`, or `S`/`*`) on the same region column (including effects propagated through polymorphic `where T : Interface` method contracts). Split writes onto disjoint columns or run the dependent step sequentially in a `pipeline`.

### `DK-E502` (`E_MUT_ALIAS`) — Mutable Region or Disjoint-Access-Path Borrow Aliasing
Triggered when the same region variable or `.bck` owner place is passed more than once to a function or method call (including when an implicit `self` receiver aliases an explicit argument) and at least one aliased parameter is mutable (`mut` in `.bck`, or not marked `in` in `.dk`). Overlapping exclusive borrows violate Law 2's non-aliasing guarantees. Pass distinct variables/disjoint places, or use shared read-only parameters (`in` in `.dk`, unannotated non-copy parameter in `.bck`).

```dekker
// BAD (DK-E502):
void Transfer(Accounts src, Accounts dst) { ... }
Transfer(accounts, accounts);

// GOOD:
void ReadBoth(in Accounts a, in Accounts b) { ... }
ReadBoth(accounts, accounts);
```

### `DK-E503` — Quiescent Compaction Violation
Triggered when `r.Compact(ref deps...)` violates static quiescence or relational foreign-key completeness: an `Id<R>` / `ProvenId<R>` handle or cursor survives `Compact()`, `Compact()` is invoked inside `foreach` / `parallel` / `parallel foreach`, a dependent region containing `Id<R>` / `Id<R>?` columns is omitted from the `ref` argument list, or a dependent region is passed more than once. Finish using all handles and cursors before compacting, move `Compact()` outside loops and `parallel` blocks, and pass every dependent region holding `Id<R>` columns uniquely by `ref`.

### `DK-E504` — Declared Effect Contract, `reduce`, or `[Ring]` / `Channel` Constraint Violation
Triggered when a function or `implement Interface for Target` method performs a `Read`, `Write`, `Spawn`, or `Destroy` column effect exceeding its declared `reads(...)`, `writes(...)`, or `mutates_layout(...)` ceiling or violating its `interface` method's declared effect / `in` parameter contract (`R033`); when `reduce(...)` is used on a sequential `foreach`, with invalid/duplicate/shadowed/read-only accumulators, non-canonical updates, or `break`/`return`/`snapshot`/`defer` (`R026`); or when `Channel<OwnedId<R>, Cap>` / `[Ring]` invariants are violated (capacity not a power of two `>= 2`, `[Frame]` region, missing `move` on `Send`/`TrySend`, or `[Ring]` on a non-`Channel` declaration / with arguments) (`R030`). Remove the undeclared column/layout mutation, widen the declared effect contract, or fix the `reduce` / `Channel` / `[Ring]` usage.

```dekker
// BAD (DK-E504):
interface Reader {
    void Inspect() reads(self.Val);
}

implement Reader for Items {
    void Inspect() {
        foreach (var e in self) {
            e.Val = 1; // Write exceeds interface `reads(self.Val)`
        }
    }
}
```

## Non-Blocking Performance Lints (`dekker0 check --perf`: `DK-W801`–`DK-W804`)

`dekker0 check --perf` runs static performance lints (`U8`) after error-free `DIR` lowering and emits `Severity::Warning` (`category: "perf"`) diagnostics. Performance lints are strictly non-blocking: `dekker0 check --perf` exits `0` (and reports `"status": "OK"` under `--json`) whenever no errors are present.

| Code | Trigger | Recommended Fix |
|---|---|---|
| `DK-W801` | SIMD auto-vectorization blocked on a `parallel foreach` loop, or on a `foreach` inside a `[Vectorize]` or `[Hot]` function (due to layout mutations, control jumps, nested loops/`query`, indirect lookups, opaque calls, bit-packed/compressed layouts, or branches) | Hoist calls and divergent control flow out of the hot loop, or split structural mutations into a separate pass |
| `DK-W802` | Adjacent single-step `pipeline` waves operating on the same region parameter were not fused (`F2`/`U3`) due to structural mutation, a post-wave `[CascadeFrom]` sweep, cross-slot lookups, reductions, or non-single-pass bodies | Keep adjacent same-region stages as pure single-pass elementwise `foreach` loops free of `Spawn`/`Destroy` and cross-slot lookups |
| `DK-W803` | Redundant `r.Get(...)` or `r.TryGet(...)` epoch/liveness check inside a loop in a `Destroy`-free (`S-`-free) function or on a `[Monotonic]` region | Prove handles once into `ProvenId<R>` and use direct `r[id].Col` indexing, or rewrite with `query(r) |> join(...)` |
| `DK-W804` | Non-`[Cold]` `str` metadata column inside a large region (`capacity >= 1024`, or `[Resizable]` max capacity `>= 1024`) alongside hot numeric columns | Annotate rarely accessed string/label columns with `[Cold]` (`M21`) to keep hot numeric pages dense |

## Policy, Capability & Package Manifest Errors (`DK-E701`–`DK-E715`)

| Code | Meaning |
|---|---|
| `DK-E701` | Function requests `[Capability(X)]` forbidden by `[ModulePolicy]` |
| `DK-E702` | Dependency package uses a capability not listed in its `dekker.toml` `allow = [...]` ceiling |
| `DK-E703` | Module or dependency does not satisfy a `require = [...]` / package `[policy]` ceiling in `dekker.toml` (including a module `[ModulePolicy(MaxSolverMs = N)]` exceeding `[policy].max_solver_ms`) |
| `DK-E704` | Dependency weakens root `deterministic`, `no_dynamic_growth`, or `constant_time` policy |
| `DK-E705` | Dependency exceeds root `max_stack_bytes` ceiling or fails pinned `sha256` digest verification |
| `DK-E706` | Ambient authority violation: calling `FsReadFile`/`FsWriteFile`/`FsWriteArena`, `R.OpenPersistent`, or `R.OpenShared` without `[Capability(Fs)]` |
| `DK-E707` | `[Resizable]` region declared in a module with `[ModulePolicy(NoDynamicGrowth = true)]` |
| `DK-E708` | Missing capability declaration (`E_MISSING_CAP`): calling an effectful operation without naming the required capability in `using [...]` or receiving a capability handle |
| `DK-E709`–`DK-E710` | Unreadable/escaped manifest or module path, unknown `[policy]` key, or invalid integer for `[policy].max_stack_bytes` / `[policy].max_solver_ms` (`DK-E709`), or missing `[package].name` (`DK-E710`) |
| `DK-E711` | Malformed `dekker.toml` section or key/value entry |
| `DK-E712` | Prohibited `[build-dependencies]` or `build` script in `dekker.toml` |
| `DK-E713`–`DK-E714` | Library dependency defines `Main` (`DK-E713`), or package contains no `.dk`/`.bck` source modules (`DK-E714`) |
| `DK-E715` | Ambient OS authority in `@profile(script)` (`E_AMBIENT_IO`): naming `Fs`, `Net`, or `Clock` in `using [...]` instead of accepting attenuated capability handle parameters (`ReadFile`, `WriteDir`) |

## Proof Failures (`DK-P001`), Solver Fuel & `[MaxUlp]` Attributes

`dekker0 prove` reports any failed or unimplemented formal obligation (under `--mode=release`, default) as `DK-P001`. Human output names the function or claim, states the obligation kind (`underflow_guard`, `overflow_guard`, `div_by_zero`, `shift_bounds`, `slice_bounds`, `bit_bounds`, `wire_bounds`, `numeric_conversion_range`, `call_requires`, `ensures`, `loop_invariant_entry`, `loop_invariant_step`, `refinement_*`, `max_ulp`, `crdt_*`, or `static_proof_claim`), highlights the source span when resolvable, and prints `= note: counterexample:` when a falsifying witness or failure reason is produced:

- **SSA WP & compositional summary failures (`P3.2`–`P3.4`):** Includes unguarded unsigned/signed `+`, `-`, `*`, unary `-`, signed `INT_MIN / -1` and `INT_MIN % -1` overflow, division/remainder by zero, shift widths `>= bit_width`, out-of-range slice/bit/wire indexing, unmet callee `requires(...)` (`call_requires`, checked compositionally without inlining callee bodies or retaining facts across `WriteMask`-havocked columns), and violated Liquid-Type refinement predicates (`F6`).
- **Floating-point ULP certification & Dekker `f64x2` attributes (`[MaxUlp]` / `[AutoF64x2]`, `F20`):**
  - `[MaxUlp(N)]` on an `f32`- or `f64`-returning function certifies via interval + rounding-error propagation that worst-case return drift stays within `N` ULPs. Float inputs and region float columns must carry finite `requires(...)` intervals (for example `requires(x >= 1.0 && x <= 2.0)`), and loops must have constant trip counts (`<= 256`); unbounded inputs, possible division by zero, recursion, or drift `> N` ULPs emit `DK-P001` (`max_ulp`) in `--mode=release` (or `CHECKED_TRAP` in `--mode=dev`).
  - `[MaxUlp(N, AutoF64x2 = true)]` and `[AutoF64x2]` enable Theodorus Dekker error-free `TwoSum` / `TwoProd` double-double (`f64x2`) promotion in `dekker-c23` and `max_ulp.rs` so ill-conditioned `f64` kernels satisfy tight ULP bounds.
- **Solver fuel exhaustion (`MaxSolverMs` / `[policy].max_solver_ms`, `C4`):** Setting `[ModulePolicy(MaxSolverMs = <u32>)]` on a module or `max_solver_ms = <u32>` under `[policy]` in `dekker.toml` bounds per-query solver runtime in milliseconds for both builtin CDCL(T) and `--solver=z3`. Queries that exceed the budget fail closed in `--mode=release` with `DK-P001` and `counterexample: solver fuel exhausted (MaxSolverMs = <N>)`.
- **Cached proof replay (`C5`):** `dekker0 prove` caches per-function and module-pass obligation lists by content hash (see [Toolchain CLI Reference](../toolchain/cli-reference.md)); cached `FAILED` entries replay identical `DK-P001` diagnostics and counterexamples until the function, module proof interface, verify mode, or solver changes.

## Anti-Abuse, IP Protection & Constant-Time Secrecy Errors (`DK-E910`–`DK-E922`)

| Code | Binchkn Alias | Meaning |
|---|---|---|
| `DK-E910` | — | `[SealLogic]` forbidden on functions holding I/O capabilities (`Fs`, `Net`, `Io`, `Process`, `Ffi`) |
| `DK-E911` | — | `[SealLogic]` cannot be combined with `[Hot]` or `[Vectorize]` |
| `DK-E920` | `E_SECRET_BRANCH` | Secret-dependent control flow (`when`, `must`, `match`, `if`, `while` branching on `secret` data); use constant-time selection or `secret_eq(a, b)` |
| `DK-E921` | `E_SECRET_INDEX` | Secret-dependent memory, array, or slice indexing; scan linearly in constant time instead |
| `DK-E922` | `E_SECRET_LEAK` | Implicit conversion or leak of `secret T` data to a non-`secret` type or public sink without explicit declassification |

## Binchkn Freeze 0.1 Alias Cross-Reference (`BCK_DIAG_ALIASES`)

`compiler/crates/dekker-front/src/diag.rs` defines the 40 bijective mappings emitted in `--agent-diag` (`bck_code`):

| Dekker Code | Binchkn `E_*` Alias | Dekker Code | Binchkn `E_*` Alias |
|---|---|---|---|
| `DK-E100` | `E_PARSE` | `DK-E328` | `E_LINK_FORGE` |
| `DK-E145` | `E_MIXED_BOOL` | `DK-E329` | `E_CYCLE_SCHEMA` |
| `DK-E150` | `E_BARE_EQ` | `DK-E330` | `E_BRAND` |
| `DK-E151` | `E_SEMICOLON` | `DK-E331` | `E_STALE_LINK` |
| `DK-E152` | `E_ANGLE_GENERIC` | `DK-E332` | `E_EXPORT_MISSING` |
| `DK-E153` | `E_CHAINED_CMP` | `DK-E333` | `E_OPAQUE_FIELD` |
| `DK-E154` | `E_PREFIX_TYPE` | `DK-E334` | `E_HOLE` |
| `DK-E155` | `E_MUST_ELSE` | `DK-E335` | `E_UNUSED_RESULT` |
| `DK-E156` | `E_UNKNOWN_ATTR` | `DK-E336` | `E_UNUSED_VALUE` |
| `DK-E157` | `E_SHADOW` | `DK-E337` | `E_ERROR_MISMATCH` |
| `DK-E231` | `E_IMPORT_CYCLE` | `DK-E338` | `E_PROFILE` |
| `DK-E302` | `E_NAME` | `DK-E339` | `E_ISR_ALLOC` |
| `DK-E303` | `E_TYPE` | `DK-E340` | `E_ISR_STACK` |
| `DK-E306` | `E_IMMUTABLE` | `DK-E341` | `E_SCRATCH_BUDGET` |
| `DK-E311` | `E_REF_ESCAPE` | `DK-E502` | `E_MUT_ALIAS` |
| `DK-E312` | `E_UNIT_MISMATCH` | `DK-E708` | `E_MISSING_CAP` |
| `DK-E313` | `E_PRIVATE` | `DK-E715` | `E_AMBIENT_IO` |
| `DK-E315` | `E_USE_AFTER_MOVE` | `DK-E920` | `E_SECRET_BRANCH` |
| `DK-E317` | `E_TYPESTATE` | `DK-E921` | `E_SECRET_INDEX` |
| `DK-E320` | `E_NONEXHAUSTIVE` | `DK-E922` | `E_SECRET_LEAK` |
