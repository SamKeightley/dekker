# Verification, Security & Policy

> **Status:** Core (Implemented in `dekker-dir`, `dekker-smt`, and `dekker1/src/smt.dk`).

## 1. `[ModulePolicy(...)]` Attributes

| Key | Type | Effect |
|---|---|---|
| `Environment` | `Std.Env.*` | Declares target execution profile (`Sys`, `Rt`, `Bare`, `Gpu`, `Npu`) |
| `ForbidCapabilities` | `[Capability.*]` | Rejects any function requesting a listed capability (`DK-E701`) |
| `Deterministic` | `bool` | Requires deterministic execution; verified by `verify policy(..., Deterministic)` |
| `NoDynamicGrowth` | `bool` | Forbids unbounded heap growth; verified by `verify policy(..., NoDynamicGrowth)` |
| `ConstantTime` | `bool` | Enables constant-time verification policies for cryptographic modules |
| `MaxStackBytes` | `u32` | Static upper bound on per-frame stack allocation |

## 2. Capability Enforcement (Law 7)

Privileged builtins require explicit `[Capability(...)]` annotations on the enclosing function:

| Builtin | Required Capability | Diagnostic if Missing |
|---|---|---|
| `FsReadFile(path, arena)` | `[Capability(Fs)]` | `DK-E706` |
| `FsWriteFile(path, str)` | `[Capability(Fs)]` | `DK-E706` |
| `FsWriteArena(path, arena)` | `[Capability(Fs)]` | `DK-E706` |

When linking packages via `dekker.toml`, dependencies cannot exceed the capabilities granted in `allow = [...]` (`DK-E702`) or weaken the root package's `deterministic` / `no_dynamic_growth` / `constant_time` / `max_stack_bytes` policies (`DK-E704`, `DK-E705`).

## 3. Anti-Abuse Invariants (Section 11.2)

- **`DK-E910`:** `[SealLogic]` is strictly prohibited on any function holding `Fs`, `Net`, `Io`, `Process`, or `Ffi` capabilities (preventing obfuscated I/O or malware concealment).
- **`DK-E911`:** `[SealLogic]` cannot be combined with `[Hot]` or `[Vectorize]`.

## 4. Typed AST Contracts & Loop Specifications (`R038`, `R039`, `DK-E326`)

Contract clauses parse directly into typed AST `ExprId`s (not raw token text) and are type-checked and purity-checked by `dekker0 check` before SMT verification (`DK-E326` on any violation):

| Clause | Allowed Sites | Required Type | Semantics |
|---|---|---|---|
| `requires(P)` | Functions, `interface` / `implement` methods, `migrate region` | `bool` | Precondition assumed inside the callee body and checked at call sites |
| `ensures(Q)` | Functions, `interface` / `implement` methods, `migrate region` | `bool` | Postcondition verified on every exit/return path |
| `invariant(I)` | `while`, `for`, `for (var i in a..b)`, `foreach` / `parallel foreach` | `bool` | Inductive loop invariant verified on entry and preserved across each iteration |
| `decreases(m1, ...)` | Functions, `interface` / `implement` methods, loops (`while`/`for`/`for-in`/`foreach`) | Integer (`i*`/`u*`) tuple | Non-negative lexicographic termination measure checked for strict decrease on loop back-edges and recursive calls |

- **Loop contract placement:** `invariant(...)` and `decreases(...)` appear immediately after the loop header (and after any `reduce(...)` clause on `parallel foreach`) and before `{ ... }`. Placing `requires(...)` or `ensures(...)` on a loop fails with **`DK-E326`**.
- **Contract-only operators & scoping (`DK-E326`):**
  - `lhs => rhs` is a right-associative logical implication (`bool => bool -> bool`) allowed only inside specification contracts.
  - `result` (return value of non-`void` functions), `old(expr)` (entry snapshot; nested `old(old(...))` is forbidden), and bare `ok` (boolean success predicate on `T ! E` Result-returning functions) are valid **only** inside `ensures(...)`. Neither `result` nor bare `ok` may appear inside `old(...)`.
- **Contract purity (`DK-E326`):** Contract expressions forbid mutating region/`Arena`/`Text` methods (`Spawn`, `Destroy`, `Compact`, `Append`, etc.), `TryGet`/`TryGetAt`/`ColumnSpan`, impure or `[Capability(...)]` functions/methods/builtins, `pipeline` calls, functions taking `ref`/`out`/`move` parameters, `ref`/`move`/`out var` expressions, `?` error propagation, and closures.

## 5. Zero-Cost `ghost` Verification Layer (`R046`, `DK-E326`)

Dekker supports verification-only `ghost` state and helpers that participate in typechecking and SMT proofs while erasing completely at runtime:

- **Declaration forms:**
  - **Ghost columns:** `ghost <Type> <Name>;` inside `region` or `columns` schemas (`physical_index: None`; cannot combine with `derived` or `lattice(...)`).
  - **Ghost functions:** `ghost <Ret> Name(...) { ... }` (cannot declare `[Capability(...)]`, `[Transition(...)]`, or `[Diff]`).
  - **Ghost statements & blocks:** `ghost <simple_stmt>;` (for example `ghost u64 count = 0;` or `ghost count += 1;`) and `ghost { ... }` blocks inside functions.
- **Strict bidirectional non-interference (`DK-E326`):**
  - **Ghost cannot affect runtime state or control flow:** Inside `ghost` functions, `ghost` statements, or `ghost { ... }` blocks, code cannot mutate non-ghost locals/parameters or physical columns, cannot `move` non-ghost variables, cannot call impure, mutating, or `[Capability(...)]` functions/methods/builtins or `pipeline`s, cannot invoke non-ghost closures, cannot use `parallel`, `snapshot`, or `defer`, and cannot escape a `ghost { ... }` block of a non-ghost function via `return`, `break`, or `continue`.
  - **Runtime cannot observe ghost state:** Non-ghost runtime code cannot read or write `ghost` variables or `ghost` columns, cannot call `ghost` functions, and cannot invoke `ghost` closures. Specification contracts (`requires`/`ensures`/`invariant`/`decreases`) may freely read `ghost` variables/columns and call `ghost` helper functions.
- **100% runtime & budget erasure:** `ghost` columns, `ghost` functions, `ghost` statements, and `ghost { ... }` blocks emit zero C23 code, allocate 0 physical bytes in SoA region slabs, and contribute 0 bytes to `MaxStackBytes` and `MaxMemoryBytes` budgets.

## 6. SMT Proof Engine & `dekker.proofs.json`

`dekker0 prove` and `dekker1 prove` verify:
1. **Unsigned underflow & overflow safety:** Tracks dominating early-return guards (`if (src.Balance < amt) { return ...; }`, `if (dst.Balance > u64.MaxValue - amt) { return ...; }`) before `-=` / `+=` updates on unsigned columns.
2. **Dependent refinement predicates (`F6`):** Lowers `type Alias = T where <pred>;` and inline `T where <pred>` annotations into `QF_LIA` obligations across parameter assumptions, call arguments, local initializers/assignments, and return values, failing closed on unguarded or stale facts.
3. **Typed contracts, loop invariants, termination & `ghost` helpers (`R038`, `R039`, `R046`):**
   - Assumes typed `requires(P)` premises inside the function body and verifies `requires` at call sites; checks typed `ensures(Q)` (including `=>`, `result`, `old(...)`, bare `ok`, and `ok => a.Sum(Col) == old(a.Sum(Col))` conservation) across exit paths via `QF_BV` / `QF_LIA` (discharged by the built-in solver or optional external `z3`).
   - Verifies loop `invariant(I)` inductively via entry (`loop_invariant_entry`) and preservation (`loop_invariant_step`) obligations, assuming invariants and the negated loop guard (when `break`-free) after loop exit.
   - Verifies loop and recursive `decreases(m1, ...)` tuples for non-negativity (`loop_decreases_nonneg`, `fn_decreases`) and strict lexicographic decrease (`loop_decreases_step`, `fn_decreases`).
   - Inlines pure `ghost` helper functions up to bounded depth (`4`) during `QF_LIA` lowering and tracks `ghost` local updates alongside SSA state, failing closed (`DK-P001`) on any unlowerable or falsifiable obligation.
4. **Policy claims:** Verifies every `claim "..." { verify policy(...); verify static_proof(...); }` block and emits a deterministic `dekker.proofs.json` certificate bound to `canonical_ast_sha256`.
5. **CRDT join-semilattice laws (`F22`):** For every top-level `lattice T Join(T a, T b)` function and every built-in `lattice(Max | Min | GCounter | BitOr | BitAnd | ORSet | LWW)` column on a `[Replicated]` region, `dekker0 prove` emits and discharges three universally quantified `QF_BV` / `QF_LIA` algebraic convergence obligations—**idempotence** (`crdt_idempotence`: $\text{join}(a, a) = a$), **commutativity** (`crdt_commutativity`: $\text{join}(a, b) = \text{join}(b, a)$), and **associativity** (`crdt_associativity`: $\text{join}(\text{join}(a, b), c) = \text{join}(a, \text{join}(b, c))$)—failing closed (`DK-P001`) with a concrete counterexample whenever any law can be violated.

Affine typestate protocols (`protocol` + `OwnedId<Region, Proto.State>` + `[Transition(Proto.Event)]`, `F5`) are checked statically during `DIR` lowering (`DK-E317`) before codegen and proof emission.
