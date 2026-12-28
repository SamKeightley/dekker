# 02 — Unifying Verid (`.vd`) and Its Five Net-New Capabilities into Dekker

← [01 — Binchkn `v3.0` Superior Semantics into Dekker](./01-BINCHKN-V3-SUPERIOR-SEMANTICS-INTO-DEKKER.md) · [Master Unification Hub](./README.md) · Next: [03 — Primary Backend Integration Plan →](./03-PRIMARY-BACKEND-INTEGRATION-PLAN.md)

---

## 1. Audit of `trials/verid/` and Tri-Unification Rationale

[`trials/verid/`](../../../trials/verid/README.md) incubated a clean-slate systems notation (`Verid v0.1`) inside this repository to eliminate C-family syntactic traps while preserving Dekker's zero-`malloc` SoA `table`/`region` memory model and Binchkn `Freeze 0.2`'s unforgeable handle and borrow laws.

Auditing [`trials/verid/compiler/`](../../../trials/verid/compiler/Cargo.toml) confirms immediate structural compatibility with [`compiler/Cargo.toml`](../../../compiler/Cargo.toml):
- **100% Clean-Room Safe Rust 2021:** [`verid-front`](../../../trials/verid/compiler/crates/verid-front/src/lib.rs), [`verid-sema`](../../../trials/verid/compiler/crates/verid-sema/src/checker.rs), and [`verid-cli`](../../../trials/verid/compiler/crates/verid-cli/src/main.rs) already enforce `#![forbid(unsafe_code)]`, **zero external crates**, and `BTreeMap`/`BTreeSet` deterministic iteration.
- **Mechanically Verified `0`-Conflict `LL(1)` (`k = 1`) Grammar:** [`trials/verid/grammar/verid.ebnf`](../../../trials/verid/grammar/verid.ebnf) (`114` terminals, `186` non-terminals, `401` productions) parses in $O(N)$ with a stateless 1-lookahead continuation lexer ($S_{\text{start}} \cap S_{\text{cont}} = \emptyset$) and zero backtracking.
- **Five Net-New Capabilities Beyond Current Dekker & Binchkn:**
  1. **`law Name { forall x: T, ... where P { ... } }`** — inline universal property & metamorphic specification blocks uniting bounded shrinking QuickCheck with deductive `dekker-smt` proofs;
  2. **`simulate(.seed := S, .steps := N) with { on Effect.op(...) -> ... } { ... }`** — deterministic capability replay handlers that locally discharge `[Capability]`/`with [...]` effects during Pass-3 verification;
  3. **`untrusted Slice<u8>` $\to$ `.as_checked_slice()`** — static boundary **integrity taint** (`E_UNTRUSTED_DEREF` / `DK-E336`) orthogonal to `secret<T>` confidentiality taint;
  4. **`Type.{ field := val }` & `.arg := val`** — $k=1$ unambiguous record literals and named call arguments eliminating the C/Rust/Go `if x == Foo { ... }` block-vs-literal ambiguity;
  5. **Unified `with [Read(R.Col), Write(R.Col), Cap]`** — single algebraic effect + SoA column-footprint clause unifying Dekker's `[Capability]` + `reads`/`writes` and Binchkn's `using [...]`.

---

## 2. Step 1: Migrating `verid-front` into `compiler/crates/dekker-verid-front`

### 2.1 Isolated Crate Promotion & AST Lowering Bridge

1. **Move/Promote [`trials/verid/compiler/crates/verid-front`](../../../trials/verid/compiler/crates/verid-front/Cargo.toml) $\to$ `compiler/crates/dekker-verid-front`:**
   - Keep `lexer.rs` (`lex_verid`), `parser.rs` (`parse_module_str`), `ast.rs`, `holes.rs` (`collect_holes`), and `diag.rs` completely isolated from `dekker-front`'s C-family `<T>` / `;` / `=` productions (honoring the Multi-Frontend Isolation Law in [`01-BINCHKN-V3-SUPERIOR-SEMANTICS-INTO-DEKKER.md`](./01-BINCHKN-V3-SUPERIOR-SEMANTICS-INTO-DEKKER.md)).
2. **Add `lower_verid_ast_to_dekker(&verid_front::ast::Module, &mut DiagnosticBag) -> dekker_front::ast::Module`:**
   - Map every Verid top-level construct bijectively onto Dekker's shared SoA `Module` (`AstArena`) + `SourceDialect::Verid`:

| Verid `.vd` Construct ([`verid-front/src/ast.rs`](../../../trials/verid/compiler/crates/verid-front/src/ast.rs)) | Canonical Dekker SoA AST / `DIR` Target ([`dekker-front/src/ast.rs`](../../../compiler/crates/dekker-front/src/ast.rs)) |
| :--- | :--- |
| `module Qual.Name` + `policy [.deterministic := true, .dynamic_heap := false, .max_stack := N, .forbid := [...]]` | `Module.namespace` + `Module.policy` (`Deterministic`, `NoDynamicGrowth = !dynamic_heap`, `MaxStackBytes`, `ForbidCapabilities`). |
| `import Pkg.Mod`, `import Pkg.Mod as M`, `import Pkg.Mod.{a, b}` | `Module.usings` (+ selective symbol visibility filter in [`dekker-dir/src/visibility.rs`](../../../compiler/crates/dekker-dir/src/visibility.rs)). |
| `unit u := kg * m / s^2` + `f32[kg * m / s^2]` + `10_000[epoch_ms]` | `UnitDecl` + `TypeRef.unit` + typed unit literal attachment in `dekker-dir/src/check.rs` (`UnitDim`). |
| `type Name := Target` / `type Name record { ... }` / `type Name wire(big_endian, packed) { ... }` | `TypeAliasDecl` / `StructDecl { is_wire: false }` / `StructDecl { is_wire: true }` with `[Endian(Big), Packed]`. |
| `type Name sum { CaseA, CaseB(u8, u32) }` | Value `VariantDecl` (`enum` when payload-free; tagged union value ADT when carrying tuple/record payloads). |
| `table Name columns { ... }` / `table Name[256] with [Static] { include S; case Tag { ... } }` | `ColumnsDecl` / `RegionDecl` (`is_variant: !cases.is_empty()`, `[Static]` attribute, `RegionMember::Include`). |
| `effect Clock { fn now_ms() -> u64[epoch_ms] }` | `EffectDecl` (new shared AST table in `dekker-front::ast::Module`, lowering to `@tail` `PkrEffectVTable_Clock`). |
| `protocol Door { initial state Closed { on open -> Open } terminal state Open {} }` | `ProtocolDecl` (`[Initial]` / `[Terminal]` `ProtocolStateDecl` verified by [`dekker-dir/src/protocol.rs`](../../../compiler/crates/dekker-dir/src/protocol.rs)). |
| `let x := e` / `mut x := e` / `set target <- e` | `Stmt::VarDecl { is_const_bind: true }` (immutable local) / `Stmt::VarDecl { is_const_bind: false }` / `Stmt::Assign`. |
| `law Name { forall ... }` & `verify Name { simulate(...) with { ... } { ... } }` | `LawDecl` & `ClaimDecl` / `VerifyDecl` (see Section 3 below). |

### 2.2 Multi-Dialect Package Linking in `dekker.toml`

Update `collect_package_module_paths` and `load_package_with_loader` in [`compiler/crates/dekker-dir/src/manifest.rs`](../../../compiler/crates/dekker-dir/src/manifest.rs) (plus `load_target` and `load_diag_sources` in [`compiler/crates/dekker-cli/src/main.rs`](../../../compiler/crates/dekker-cli/src/main.rs)):
- Discover `.dk`, `.bck`, and `.vd` files inside `modules = [...]` (and accept legacy `verid.toml` / `bck.toml` aliases when invoked directly on trial directories).
- Dispatch each file to its dialect's isolated parser before running Kahn's `resolve_using_order` topological sort and `merge_modules`, enabling mixed packages where e.g. `src/wire.vd` defines a zero-copy `untrusted` parser imported via `using` into `src/engine.dk` and `src/crypto.bck`!
- Exempt `.bck` and `.vd` `snake_case` locals/functions (`decode_one_zero_copy`, `out_frames`) from `.dk`-specific `DK-E012` camelCase checks by gating `DK-E012` on `SourceDialect::Dekker`.

---

## 3. Step 2: Folding Verid's Five Net-New Capabilities into Dekker Core

Every capability below lowers into Dekker's shared AST/`DIR` and `primary-ir`, making it usable across `.vd`, `.bck`, and `.dk` modules.

### 3.1 Capability 1 — `law { forall ... }` Dual Deductive SMT & Shrinking QuickCheck Engine

As demonstrated in [`trials/verid/rosetta/05_verification_specs.vd`](../../../trials/verid/rosetta/05_verification_specs.vd) (`WireTelemetryRoundTrip`, `WireStrictPrefixFailsClosed`, `WireMetamorphicSingleBitFlipRejected`, `EscrowConservationMetamorphic`), `law` blocks unify property-based testing and formal proof in one artifact:

```text
law EscrowConservationMetamorphic {
    forall buyer_init: u64[usd_cents], seller_init: u64[usd_cents], amount: u64[usd_cents]
        where amount > 0[usd_cents] and amount <= buyer_init
    {
        assert run_fund_then_release(buyer_init, seller_init, amount)
             = run_fund_then_expire(buyer_init, seller_init, amount)
    }
}
```

**Implementation Architecture:**
1. **Shared AST & Typecheck (`dekker-front` + `dekker-dir`):**
   - Add `pub laws: Vec<LawDecl>` (`LawDecl { name, attrs, clauses: Vec<LawClause>, span }`) to [`dekker-front/src/ast.rs`](../../../compiler/crates/dekker-front/src/ast.rs).
   - In [`dekker-dir/src/check.rs`](../../../compiler/crates/dekker-dir/src/check.rs), type-check each `LawClause` in a pure function context (`ForbidCapabilities = ALL` unless wrapped in `simulate`), verifying `QuantParam` types/units, boolean non-`secret` `where` preconditions (`DK-E326` / `DK-E333`), and `assert` predicates.
2. **Path A — Fail-Closed Deductive SMT Lowering (`dekker0 prove` $\to$ `dekker-smt`):**
   - Add `compiler/crates/dekker-smt/src/law_vc.rs` invoked from `verify_module_with_external_solver` in [`compiler/crates/dekker-smt/src/lib.rs`](../../../compiler/crates/dekker-smt/src/lib.rs).
   - Skolemize each `forall x_i : T_i` into a fresh SMT-LIB2 `(_ BitVec W)` or `Int` constant, `(assert <type_refinements>)`, `(assert <where_clause>)`, inline pure/acyclic callees via SSA symbolic evaluation (bounded loop unrolling up to `const` bounds), and emit `(assert (not (and assert_1 ... assert_k))) (check-sat)`.
   - `unsat` $\implies$ `ProofStatus::Proven`; `sat` $\implies$ `ProofStatus::Failed` with concrete `forall` parameter counterexample rendered in source units (`amount = 500[usd_cents]`); solver `Unknown` fails closed in `--mode=release` unless the law carries `[BoundedPbtOnly]`.
3. **Path B — Zero-`malloc` Deterministic Shrinking QuickCheck (`dekker0 test --laws [--seed=0x5EED] [--trials=1000]`):**
   - In [`dekker-c23`](../../../compiler/crates/dekker-c23/src/lib.rs) (and `BcastEvaluator` in `primary-bcast`), emit a standalone C11 law runner using a deterministic SplitMix64 generator (`poc/dekker_replay.h`):
     - Generates biased corner cases (`0`, `1`, `MAX`, `MAX - 1`, powers of two) + pseudo-random `QuantParam` tuples filtered by `where` guards (failing closed if rejection rate $> 95\%$ as vacuous `DK-W806`);
     - On `assert` failure, runs deterministic coordinate-wise binary-search shrinking toward `0` and prints the minimal counterexample seed and bindings!

### 3.2 Capability 2 — `simulate(.seed) with { on Effect.op(...) -> ... }` Deterministic Effect Replay

In [`trials/verid/compiler/crates/verid-sema/src/checker.rs`](../../../trials/verid/compiler/crates/verid-sema/src/checker.rs) (lines `1350`–`1408` and `2198`–`2243`), `Stmt::Simulate` solves a fundamental problem in zero-ambient-authority systems languages: **how to test and prove effectful `Clock`/`Net`/`Store`/`Rng` state machines inside `Deterministic = true, ForbidCapabilities = [Net, Fs]` modules without ambient mocks or heap DI frameworks.**

**Implementation Architecture:**
1. **Shared AST & Algebra Unification (`Stmt::Simulate` / `handle ... with`):**
   - Represent both Verid's `simulate(.seed := S, .steps := N) with { on Eff.op(args) -> body } { block }` and Binchkn's `handle { block } with { Eff.op(args) => body }` as one canonical `Stmt::HandleEffects { seed: Option<ExprId>, max_steps: Option<ExprId>, arms: Vec<EffectHandlerArm>, body: Vec<StmtId> }` in `dekker-front::ast::Stmt`.
2. **Pass-3 Transitive Capability Discharge (`dekker-dir` & `primary-ir`):**
   - Upgrade `CallEdge` in [`dekker-dir/src/lib.rs`](../../../compiler/crates/dekker-dir/src/lib.rs) and [`primary-ir/src/verify.rs`](../../../backend/crates/primary-ir/src/verify.rs) to carry `handled_effects: BTreeSet<String>`.
   - During fixed-point capability propagation:
     $$
     \mathsf{Effects}(f) = \mathsf{DirectUnhandled}(f) \;\cup\; \bigcup_{e = (f \to g) \in E} \big(\mathsf{Effects}(g) \setminus e.\mathsf{handled\_effects}\big)
     $$
   - Consequently, calling `execute_escrow_wire_harness` (which requires `with [Clock, Net]`) inside a `simulate` block providing `on Clock.*` and `on Net.*` leaves $\mathsf{Effects}(\text{verify\_block}) = \emptyset$, satisfying `ForbidCapabilities = [Net, Fs, Clock]` cleanly!
   - Enforce **`@tail` Resumptive Linearity:** Every handler arm body returns directly to the effect call site (no multi-shot continuation cloning or heap fiber capture), guaranteeing zero heap allocation.
3. **Zero-Allocation Stack VTable Lowering (`dekker-c23` + `primary-c11` + `poc/dekker_replay.h`):**
   - Synthesize a stack-allocated capture struct `DkSimCtx_<id>` holding pointers to outer `mut` locals touched by handler arms (validated for disjointness by `borrow_paths.rs`!) plus a deterministic `DkReplayRng` seeded by `.seed` and a `steps_remaining` counter trapping (`E_SIM_STEP_BUDGET`) if `.steps` is exceeded.
   - Instantiate stack `const PkrEffectVTable_<Eff> eff_<Eff> = { .op = dk_sim_arm_<id>, .ctx = &sim_ctx };` and pass `&eff_<Eff>` down the call chain of every capability-parameterized callee.

### 3.3 Capability 3 — `untrusted Slice<u8>` $\to$ `.as_checked_slice()` Boundary Integrity Taint (`DK-E336`)

As proven in [`trials/verid/rosetta/04_wire_parser.vd`](../../../trials/verid/rosetta/04_wire_parser.vd), memory-safe bounds traps alone do not prevent logic bugs or Denial-of-Service traps when parsing adversarial network/file bytes. Verid introduces **static integrity taint (`untrusted`)** as the exact dual to `secret<T>`:

| Taint Dimension | Type Syntax (`.vd` / `.bck` / `.dk`) | Dual Lattice Direction | Forbidden Operations | Explicit Sanitization Gate |
| :--- | :--- | :--- | :--- | :--- |
| **Confidentiality (`secret`)** | `secret Slice[u8]` / `secret<Span<u8>>` | High $\not\to$ Public sink (`DK-E335`) | Branching (`DK-E333`), indexing/div (`DK-E334`), logging | `Std.Crypto.Declassify(x)` |
| **Integrity (`untrusted`)** | `untrusted Slice[u8]` / `untrusted<ReadOnlySpan<u8>>` | Tainted ingress $\not\to$ Trusted deref/sink (`DK-E336`) | Element indexing `raw[i]`, `for`/`foreach` iteration, unvalidated `wire` cast, coercion to trusted `Slice`/`Span` | `raw.as_checked_slice()` / `raw.AsCheckedSlice()` + dominating length/header guard |

**Exact Enforcement Rules in `dekker-dir/src/check.rs` & `primary-ir`:**
1. Add `is_untrusted: bool` to `TypeRef` (`dekker-front`), `Ty` (`dekker-dir`), and `PrimaryType` (`primary-ir`). Ring-3 `Net` and external `Fs` / `Ffi` ingress APIs return `untrusted ReadOnlySpan<u8>` / `untrusted Slice[u8]` by default under `[ModulePolicy(ZeroCveIngress = true)]`.
2. Sub-slicing `raw[a..b]` preserves `is_untrusted = true` (requiring non-`secret` bounds `a`, `b`) so cursor advancement `set cursor <- cursor[view.consumed..cursor.len]` in `decode_stream` works seamlessly without re-exposing unchecked element reads.
3. Any direct element index `raw[i]`, loop iteration `for b in raw`, `WireStruct.Overlay(raw)`, or assignment to a non-`untrusted` parameter/return/field fails closed with **`DK-E336` (`E_UNTRUSTED_DEREF`)**.
4. `.as_checked_slice()` (`AsCheckedSlice()`) produces a non-`untrusted` slice view inside a parser function; `dekker-dir`'s Tier-0 `QF_LIA` interval pass verifies that every subsequent `trusted[offset]` read in that function is dominated by a `trusted.len >= offset + 1` guard (`if` or `must`), failing closed in `dekker0 prove` (`ProofStatus::Failed`) if any byte offset can trap on truncated input!

### 3.4 Capability 4 — $k=1$ `Type.{ field := val }` Record Literals & `.arg := val` Named Arguments

1. **`Type.{ ... }` & `.{ ... }` Anonymous/Typed Record Literals:**
   - In Verid (`ZeroCopyFrame.{ sequence := seq, ... }`), the `.` before `{` makes record construction unambiguously $k=1$ `LL(1)` even inside `if` / `while` / `match` headers (`if frame = Header.{ magic := 1 } { ... }`).
   - Support `Type.{ field := val }` in `.vd` and `.bck`, and allow optional `Type.{ Field = val }` alongside `Type { Field = val }` in `.dk`, lowering both to `Expr::StructLit`.
2. **`.arg := val` Named Call Arguments (`DK-E339`):**
   - Extend `Expr::Call` in `dekker-front::ast` to support optional argument labels `Vec<(Option<SymId>, ExprId)>` (unifying Verid's `.seed := 0x5EED` and Binchkn's `@region work, @cap 1024`).
   - In `dekker-dir/src/check.rs`, validate named labels against declared `ParamDecl.name`, reject unknown/duplicate/out-of-order positional-after-named arguments with **`DK-E339` (`E_BAD_NAMED_ARG`)**, bind multi-argument non-trivial expressions to temporaries in **left-to-right call-site evaluation order**, and permute into formal parameter order before `PrimaryModule` / C23 lowering.

### 3.5 Capability 5 — Unified `with [Read(R.Col), Write(R.Col), MutatesLayout(R), Cap]` Signatures

Normalize all three surface effect syntaxes into one canonical `FnEffectContract` in `DirFn` and `PrimaryModule::FnDecl`:

| Dialect | Surface Signature Syntax | Lowered Canonical `FnEffectContract` |
| :--- | :--- | :--- |
| **Dekker (`.dk`)** | `[Capability(Clock, Telemetry)] u32 Step(Drones d) reads(Drones.VelX) writes(Drones.PosX)` | `caps: {Clock, Telemetry}`, `reads: {Drones.VelX}`, `writes: {Drones.PosX}`, `layout: {}` |
| **Binchkn (`.bck`)** | `fn step(d : inout Columnar[Drone, 64]) -> u32 using [Clock, Telemetry, Read(d.VelX), Write(d.PosX)]` | `caps: {Clock, Telemetry}`, `reads: {Drones.VelX}`, `writes: {Drones.PosX}`, `layout: {}` |
| **Verid (`.vd`)** | `fn step(d: mut Drones) -> u32 with [Clock, Telemetry, Read(Drones.VelX), Write(Drones.PosX)]` | `caps: {Clock, Telemetry}`, `reads: {Drones.VelX}`, `writes: {Drones.PosX}`, `layout: {}` |

- Whole-table shorthand `Read(Table)` / `Write(Table)` expands deterministically to all physical columns of `Table`.
- `dekker0 outline` emits `.dki` (for `.dk`), `.bcki` (for `.bck`), or `.vdi` (for `.vd`), rendering the complete transitive union of unhandled OCap effects and inferred column `Read`/`Write` footprints.

---

## 4. Step 3: Conformance Harness Integration (`scripts/conformance.py` + `tests/conformance/verid/`)

### 4.1 Upgrades to [`scripts/conformance.py`](../../../scripts/conformance.py)

1. **Multi-Extension Discovery:** Change `(CORPUS / category).glob("*.dk")` at line `193` of [`scripts/conformance.py`](../../../scripts/conformance.py) to discover `*.dk`, `*.bck`, and `*.vd` across both standard categories (`pass/`, `compile_fail/`, `prove_pass/`, `prove_fail/`, `run_output/`, `budgets/`) and dialect suites `tests/conformance/verid/{pass,compile_fail,prove_pass,prove_fail,run_output}/` + `tests/conformance/binchkn/{...}/`.
2. **Diagnostic Regex & Comment Metadata Parity:**
   - All three dialects use `//` line comments (`// EXPECT_ERROR: DK-E336`, `// EXPECT_EXIT: 0`, `// EXPECT_STDOUT: ...`), so `metadata(path)` in `scripts/conformance.py` works identically across `.dk`, `.bck`, and `.vd`!
   - Allow `EXPECT_ERROR` to match canonical `DK-E3xx` codes (and validate the dual `E_*` alias when `--agent-diag` is tested).
3. **Stage-0 vs. Stage-1 Routing:**
   - Run `dekker0` across 100% of `.dk`, `.bck`, and `.vd` fixtures (`check`, `prove --mode=release --solver=builtin`, `build` + `-std=c11 -O2` execution, and `test --laws` for `law_pass`/`law_fail` fixtures).
   - For `.bck` and `.vd` fixtures not yet parsed natively by `dekker1/src/parser.dk`, either skip Stage-1 via an explicit dialect filter `--dialects=dk,bck,vd` / Stage-1 capability table or track exact entries in [`tests/conformance/xfail_dekker1.txt`](../../../tests/conformance/xfail_dekker1.txt) until `dekker1` gains `.bck`/`.vd` frontends post-`M4`.

### 4.2 Required Verid Conformance Corpus (`tests/conformance/verid/`)

| Fixture Path | Exercised Capabilities & Expected Outcome |
| :--- | :--- |
| `tests/conformance/verid/pass/01_kinematics_dsp.vd` | Port of [`trials/verid/rosetta/01_kinematics_dsp.vd`](../../../trials/verid/rosetta/01_kinematics_dsp.vd): `[kg * m / s^2]` Abelian unit algebra, SoA `table` columns, `restrict` C11 compilation (`PASS`). |
| `tests/conformance/verid/pass/02_telemetry_gateway.vd` | Port of [`02_telemetry_gateway.vd`](../../../trials/verid/rosetta/02_telemetry_gateway.vd): `effect`, `with [...]` ceiling propagation, `SpscRing` / `split_spsc` disjoint borrows (`PASS`). |
| `tests/conformance/verid/pass/03_escrow_ledger.vd` | Port of [`03_escrow_ledger.vd`](../../../trials/verid/rosetta/03_escrow_ledger.vd): `protocol` linear typestate handles `Id[Escrows @ Funded]`, `.transition(...)`, currency units (`PASS`). |
| `tests/conformance/verid/prove_pass/04_wire_parser.vd` | Port of [`04_wire_parser.vd`](../../../trials/verid/rosetta/04_wire_parser.vd): `untrusted Slice[u8]` $\to$ `.as_checked_slice()`, `ZeroCopyFrame.{ ... }`, `ensures` `consumed <= raw.len` (`VERIFIED`). |
| `tests/conformance/verid/prove_pass/05_verification_specs.vd` | Port of [`05_verification_specs.vd`](../../../trials/verid/rosetta/05_verification_specs.vd): 4 `law { forall ... }` blocks + `simulate(.seed := 0x5EED, .steps := 256)` deterministic replay (`VERIFIED` + `1,000/1,000` PBT trials). |
| `tests/conformance/verid/compile_fail/e336_untrusted_raw_index.vd` | Indexing `raw[0]` on `untrusted Slice[u8]` without `.as_checked_slice()` $\to$ `EXPECT_ERROR: DK-E336`. |
| `tests/conformance/verid/compile_fail/e336_untrusted_escape_to_trusted.vd` | Returning `untrusted Slice[u8]` as trusted `Slice[u8]` $\to$ `EXPECT_ERROR: DK-E336`. |
| `tests/conformance/verid/compile_fail/e701_unsimulated_forbidden_effect.vd` | Calling `Net.next_wire_packet()` in `verify` under `.forbid := [Net]` outside `simulate` $\to$ `EXPECT_ERROR: DK-E701`. |
| `tests/conformance/verid/compile_fail/e339_duplicate_named_arg.vd` | Calling `simulate(.seed := 1, .seed := 2)` or unknown `.foo := 3` $\to$ `EXPECT_ERROR: DK-E339`. |
| `tests/conformance/verid/prove_fail/law_broken_conservation.vd` | Mutated `EscrowConservationMetamorphic` subtracting `1[usd_cents]` fee without accounting $\to$ `prove` & `test --laws` emit shrunk counterexample! |

---

## 5. Exact Target File Summary for Phase 3 (Verid Tri-Unification)

| Target Crate / Directory | Files Created or Modified | Responsibility |
| :--- | :--- | :--- |
| `compiler/crates/dekker-verid-front/` | Promote from [`trials/verid/compiler/crates/verid-front/`](../../../trials/verid/compiler/crates/verid-front/src/lib.rs) + new `src/lower_to_dk.rs` | Zero-conflict $k=1$ `LL(1)` `.vd` lexer/parser, `--hole-json`, `--agent-diag`, lowering to canonical SoA `Module`. |
| [`compiler/crates/dekker-front/`](../../../compiler/crates/dekker-front/src/ast.rs) | `src/ast.rs`, `src/diag.rs` | Add `SourceDialect`, `EffectDecl`, `LawDecl`/`LawClause`, `Stmt::HandleEffects`, `TypeRef.is_untrusted`, named call args, `DK-E336` & `DK-E339`. |
| [`compiler/crates/dekker-dir/`](../../../compiler/crates/dekker-dir/src/lib.rs) | `src/lib.rs`, `src/check.rs`, `src/manifest.rs`, `src/outline.rs` | `untrusted` taint & `.as_checked_slice()` checks, `simulate` Pass-3 effect discharge, named-arg permutation, multi-dialect `dekker.toml` linking, `.vdi` outlines. |
| [`compiler/crates/dekker-smt/`](../../../compiler/crates/dekker-smt/src/lib.rs) | `src/lib.rs`, new `src/law_vc.rs` | Universal `forall` skolemization & SMT-LIB2 `QF_BV`/`QF_LIA` VCGen for `law` blocks + counterexample formatting. |
| [`compiler/crates/dekker-c23/`](../../../compiler/crates/dekker-c23/src/lib.rs) & [`poc/`](../../../poc/dekker_replay.h) | `src/lib.rs`, new `src/sim_law_emit.rs`, `poc/dekker_replay.h` | Stack-allocated `PkrEffectVTable_*` lowering for `simulate` + SplitMix64 shrinking PBT harness for `dekker0 test --laws`. |
| [`compiler/crates/dekker-cli/`](../../../compiler/crates/dekker-cli/src/main.rs) & [`scripts/`](../../../scripts/conformance.py) | `src/main.rs`, `scripts/conformance.py`, `tests/conformance/verid/**` | `.vd` CLI routing, `dekker0 test --laws`, `dekker0 outline` `.vdi`, and full Verid Rosetta + trap conformance execution. |
