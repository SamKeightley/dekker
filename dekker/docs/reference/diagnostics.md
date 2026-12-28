# Diagnostic Code Index (`DK-T*`, `DK-E*`, `DK-W*` & `DK-P*`)

Every compiler diagnostic carries a stable code, category, source span, and machine-readable repair hints. Human output uses the `rustc` layout: severity and code, message, source location, the offending line with a caret underline, then `= help:` and `= repair:` lines. `--json` keeps the same object shape (`code`, `severity`, `category`, `message`, `span`, `hint`, `repair_options`, `ebnf_hint`).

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

Package checks that start from `dekker.toml` still render. Manifest errors highlight the manifest; a span that belongs to a known `.dk` module is shown against that module source.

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

### `DK-E100` / `DK-E101` / `DK-E102` / `DK-E103` / `DK-E108` / `DK-E140`
Syntax errors for missing delimiters, unexpected tokens, non-`ModulePolicy` attributes before `namespace`, missing `namespace` header, invalid enum discriminants, or missing expressions.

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

### `DK-E145` — Ambiguous Mixed Precedence
Mixing bitwise operators (`&`, `|`, `^`) with arithmetic/comparisons, or mixing `&&` with `||`, requires explicit parentheses.

```dekker
// BAD (DK-E145):
if (a && b || c) { return; }

// GOOD:
if ((a && b) || c) {
    return;
}
```

## Type, Schema, Phase, Silicon-Layout, Tensor, CRDT, Contract, Ghost & Handle Errors (`DK-E211`–`DK-E328`)

| Code | Meaning | Fix |
|---|---|---|
| `DK-E211` | Duplicate `enum`, `struct`, `interface`, `region`, function, or `pipeline` name | Rename or remove duplicate declaration |
| `DK-E212` | Duplicate `columns` schema name | Use unique schema names |
| `DK-E213` | `include UnknownSchema;` in a `region` | Declare `columns UnknownSchema { ... }` or import its module |
| `DK-E214` | Duplicate column name in a `region` (including via `include`) | Rename the conflicting column (zero silent shadowing) |
| `DK-E215` | Conflicting column type across `variant region` cases | Use identical types for shared column names (Law 3) |
| `DK-E216` / `DK-E217` | Empty `variant region` or duplicate `case` name | Declare at least one unique `case` block |
| `DK-E220` | `implement` references an undeclared `interface` | Declare or import the target `interface` |
| `DK-E301` | Unknown type or region name | Use a declared type, or import the defining module |
| `DK-E302` | Unknown local, parameter, or function | Declare the name before use, or accept the suggested spelling |
| `DK-E303` | Type mismatch | Change the value or the declared type so both sides agree |
| `DK-E304` | Wrong number of arguments | Pass the declared argument list |
| `DK-E305` | Missing return value | Return the declared type on every path |
| `DK-E306` | Write through an `in` / read-only binding, `[Interned]` column, or `derived` virtual column | Remove the write, or take a mutable non-`[Interned]` region and write a physical column |
| `DK-E307` | `implement` does not match the `interface` | Implement every method with the declared signature |
| `DK-E308` | Unknown field, column, or method | Use a member that exists on the receiver |
| `DK-E309` | `break` / `continue` outside a loop | Move the jump inside `while` / `for` / `foreach` |
| `DK-E311` | `Span<T>` / `ReadOnlySpan<T>` escapes its owner's lexical scope or is used after owner invalidation (Law 4) | Keep spans strictly within the owner's lexical scope (do not return, store in structs/columns/consts, assign to outer scopes, or use after `Reset`/`Restore`/`FlipFrame`/`Compact`/`move`/`Drop`/`PageFlip`) |
| `DK-E312` | Physical unit mismatch, unknown unit, or cyclic unit definition (including `einsum` contraction unit mismatches) | Match physical unit dimensions or declare the missing `unit` |
| `DK-E313` | Private cross-module symbol access or ambiguous module qualifier | Mark cross-module exports `pub` or qualify with a full namespace / `using ... as Alias` |
| `DK-E314` | Invalid `wire struct` layout, endian attribute, padding, or field type | Add `[Endian(Big \| Little)]`, eliminate padding (or add `[Packed]`), and use fixed-width pointer-free fields |
| `DK-E315` | Use-after-move on an affine `OwnedId<R>`, `OwnedRegion<Schema, Cap>`, or `[PageFlip]` slab | Remove uses after `move`, `Release`, `Drop`, or `PageFlip`, or acquire a fresh handle/region |
| `DK-E316` | Affine `OwnedId<R>` or `OwnedRegion<Schema, Cap>` leaked on scope exit without consumption | Consume `OwnedId<R>` via `r.Release(move id)` or `move`, and consume `OwnedRegion` via `Drop()`, `move`, or `using var` |
| `DK-E317` | Invalid `protocol` FSM, illegal state transition, use-after-move, or non-terminal handle leak | Follow declared `[Transition(Proto.Event)]` edges and drive every `OwnedId<R, Proto.State>` to a terminal state |
| `DK-E318` | Direct `r[id].Col` indexing on an unproven `Id<R>` handle or after an `S-(R)` (`Destroy`) invalidation | Validate with `with (var e = r.Get(id)) { ... }`, `r.Get(id)?.Col ?? fallback`, or `TryGet(id, out var e)` in an `S-`-free scope, accept `ProvenId<R>`, or mark the region `[Monotonic]` |
| `DK-E319` | Cross-frame `[Frame]` handle leak (using a `[Frame]` handle after `FlipFrame()`, returning it, or storing it in a `struct` field or `region` column) | Consume `[Frame]` handles strictly before `FlipFrame()`, or copy scalar values out instead of persisting `Id<R>` |
| `DK-E320` | Non-exhaustive `switch` over an `enum` or `variant region` tag | Add the missing `case` arm(s) or an explicit `default: { ... }` |
| `DK-E321` | Temporal `phase` ordering violation, write or mutable call on a region after `Freeze()`/`AdvancePhase()`, or any access after `Reclaim()` (`M6`) | Declare valid `phase` stages in order, finish writes and mutable calls before `Freeze()`/`AdvancePhase()`, and remove all accesses after `Reclaim()` |
| `DK-E322` | Invalid column layout, bit-packing, compression, or bit-fusion attribute (`[BitPacked]` on non-`bool`, `[PackedBits(W)]` outside `1..=64` or column type width, `[Compressed]` on non-integer or with `Compact()`, `[FuseBits(Group)]` summing to `> 64` bits, `[AppendDelta]` combined with packed/compressed/fused/AoSoA columns, or invalid `[AoSoA(W)]`) (`M9`/`M16`/`M24`) | Use valid `[PackedBits(1..64)]` within backing type width, `[Compressed]` integer columns without `Compact()`, `[FuseBits]` groups totaling `<= 64` bits, and compatible layout attributes |
| `DK-E323` | Invalid `migrate region Old -> New` schema evolution declaration (non-`[Persistent]` endpoint, missing/duplicate source or target physical column coverage, or incompatible clause types) (`F17`) | Migrate only `[Persistent]` regions and cover every source and target physical column exactly once with type-compatible `keep`/`rename`/`drop`/`add`/`transform` clauses |
| `DK-E324` | Silicon, storage, or isolation policy conflict (`[HardenedGuard]` with `Deterministic = true` or `[DeterministicAddr]`, pointer-bearing columns like `str` in `[Persistent]`/`[SharedMem]`/`[SharedCap]`, missing `[Capability(Fs)]`, or `[Tcm]` without `[Static]`) (`M7`/`M10`/`M20`/`M22`/`M23`) | Use `[DeterministicAddr]` under `Deterministic = true`, keep `[Persistent]`/`[SharedMem]`/`[SharedCap]` columns strictly pointer-free, grant required capabilities, and pair `[Tcm]` with `[Static]` |
| `DK-E325` | Invalid `[Diff]` AutoDiff column/function/call, `[Shape]` / `einsum` tensor rank, dimension, or aliasing violation, multi-region `query |>` stage/predicate error, or `[Replicated]` CRDT / `lattice` contract violation (`lattice(...)` outside `[Replicated]`, unmerged or pointer-bearing column inside `[Replicated]`, impure or non-scalar `lattice` join function, or `Merge` on a non-`[Replicated]` region) (`F7`/`F14`/`F19`/`F22`) | Restrict `lattice(...)` to `[Replicated]` pointer-free regions, match `[Shape]` product capacity and `einsum` dimensions, use valid `query |>` stages (`where`, `map`, `join`, `semi_join`, `group_by`, `count`, `sum`, `min`, `max`), and keep `[Diff]` on physical `f32`/`f64` columns and differentiable kernels |
| `DK-E326` | Typed contract (`requires`/`ensures`/`invariant`/`decreases`) type, scoping, or purity violation, or `ghost` bidirectional non-interference violation (`R038`/`R039`/`R046`) | Keep `requires`/`ensures`/`invariant` boolean and pure, `decreases` integer-valued, restrict `result`/`old(...)`/`ok` to `ensures`, and obey `ghost` non-interference (never observe `ghost` from runtime code or mutate/escape into runtime state from `ghost` code) |
| `DK-E328` | Unforgeable handle violation (`E_LINK_FORGE`): `Id<R>`, `ProvenId<R>`, and `OwnedId<R>` are unforgeable and cannot be forged from or coerced to integers or used in integer arithmetic | Obtain handles exclusively from region operations (`Spawn`, `TrySpawn`, `SpawnOwned`, `foreach`, `Get`/`TryGet`) and keep them strictly typed as `Id<R>`, `ProvenId<R>`, or `OwnedId<R>` without integer casts or arithmetic |

## Concurrency, Effect Contracts & Compaction Errors (`DK-E501`–`DK-E504`)

### `DK-E501` — Data Race in `parallel` Block
Two branches of a `parallel { ... }` block have conflicting column effects (`W`/`W`, `W`/`R`, or `S`/`*`) on the same region column (including effects propagated through polymorphic `where T : Interface` method contracts). Split writes onto disjoint columns or run the dependent step sequentially in a `pipeline`.

### `DK-E502` — Mutable Region Argument Aliasing
Triggered when the same region variable is passed more than once to a function or method call (including when an implicit `self` receiver aliases an explicit argument) and at least one aliased parameter is mutable (not marked `in`). Mutable region aliasing violates Law 2's column-disjoint non-aliasing guarantees. Pass distinct region variables, or mark all aliased parameters `in` when only read-only access is required.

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

## Policy, Capability & Package Manifest Errors (`DK-E701`–`DK-E712`)

| Code | Meaning |
|---|---|
| `DK-E701` | Function requests `[Capability(X)]` forbidden by `[ModulePolicy]` |
| `DK-E702` | Dependency package uses a capability not listed in its `dekker.toml` `allow = [...]` ceiling |
| `DK-E703` | Dependency does not satisfy a `require = [...]` policy in `dekker.toml` |
| `DK-E704` | Dependency weakens root `deterministic`, `no_dynamic_growth`, or `constant_time` policy |
| `DK-E705` | Dependency exceeds root `max_stack_bytes` ceiling |
| `DK-E706` | Ambient authority violation: calling `FsReadFile`/`FsWriteFile`/`FsWriteArena`, `R.OpenPersistent`, or `R.OpenShared` without `[Capability(Fs)]` |
| `DK-E707` | `[Resizable]` region declared in a module with `[ModulePolicy(NoDynamicGrowth = true)]` |
| `DK-E711` | Malformed `dekker.toml` section or key/value entry |
| `DK-E712` | Prohibited `[build-dependencies]` or `build` script in `dekker.toml` |

## Proof Failures (`DK-P001`)

`dekker0 prove` reports a failed or unimplemented obligation as `DK-P001`. The human diagnostic names the function or claim, states the obligation, shows the source line when it can be located, and prints `= note: counterexample:` when a falsifying assignment is available.

## Anti-Abuse & IP Protection Errors (`DK-E910`–`DK-E911`)

| Code | Meaning |
|---|---|
| `DK-E910` | `[SealLogic]` forbidden on functions holding I/O capabilities (`Fs`, `Net`, `Io`, `Process`, `Ffi`) |
| `DK-E911` | `[SealLogic]` cannot be combined with `[Hot]` or `[Vectorize]` |
