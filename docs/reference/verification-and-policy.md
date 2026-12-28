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

## 4. SMT Proof Engine & `dekker.proofs.json`

`dekker0 prove` and `dekker1 prove` verify:
1. **Unsigned underflow & overflow safety:** Tracks dominating early-return guards (`if (src.Balance < amt) { return ...; }`, `if (dst.Balance > u64.MaxValue - amt) { return ...; }`) before `-=` / `+=` updates on unsigned columns.
2. **Dependent refinement predicates (`F6`):** Lowers `type Alias = T where <pred>;` and inline `T where <pred>` annotations into `QF_LIA` obligations across parameter assumptions, call arguments, local initializers/assignments, and return values, failing closed on unguarded or stale facts.
3. **Contract & conservation invariants:** Proves `requires(...)` and `ensures(ok => a.Sum(Col) == old(a.Sum(Col)))` via `QF_BV` / `QF_LIA` SMT-LIB2 obligations (discharged by the built-in solver or optional external `z3`).
4. **Policy claims:** Verifies every `claim "..." { verify policy(...); verify static_proof(...); }` block and emits a deterministic `dekker.proofs.json` certificate bound to `canonical_ast_sha256`.
5. **CRDT join-semilattice laws (`F22`):** For every top-level `lattice T Join(T a, T b)` function and every built-in `lattice(Max | Min | GCounter | BitOr | BitAnd | ORSet | LWW)` column on a `[Replicated]` region, `dekker0 prove` emits and discharges three universally quantified `QF_BV` / `QF_LIA` algebraic convergence obligations—**idempotence** (`crdt_idempotence`: $\text{join}(a, a) = a$), **commutativity** (`crdt_commutativity`: $\text{join}(a, b) = \text{join}(b, a)$), and **associativity** (`crdt_associativity`: $\text{join}(\text{join}(a, b), c) = \text{join}(a, \text{join}(b, c))$)—failing closed (`DK-P001`) with a concrete counterexample whenever any law can be violated.

Affine typestate protocols (`protocol` + `OwnedId<Region, Proto.State>` + `[Transition(Proto.Event)]`, `F5`) are checked statically during `DIR` lowering (`DK-E317`) before codegen and proof emission.
