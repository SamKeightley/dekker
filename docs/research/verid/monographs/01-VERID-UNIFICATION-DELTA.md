# 01 — Verid Unification Delta onto the Dekker + Binchkn Backbone

← [Verid Unification Baseline](../README.md) · Governance: [ADR 0002](../../../decisions/0002-unify-binchkn-into-dekker.md) · Companion Baseline: [Binchkn Baseline](../../binchkn/README.md)

> **Scope:** Separates the invariants that **Verid** ([`SPEC.md`](../SPEC.md), [`grammar/verid.ebnf`](../grammar/verid.ebnf)) already shares with **Dekker + Binchkn Freeze 0.2** from the **five net-new architectural contributions** that Verid adds to unified Dekker and the shared primary backend ([`backend/`](../../../../backend/)).

---

## 1. Architectural Role of Verid in Unification

ADR 0002 ([`docs/decisions/0002-unify-binchkn-into-dekker.md`](../../../decisions/0002-unify-binchkn-into-dekker.md)) unifies Dekker's guard-paged Structure-of-Arrays (`region`) and column-effect concurrency substrate with Binchkn's strict $k = 1$ `LL(1)` Clean surface, unforgeable `@G`-branded generational handles, second-class access-path borrows, 5-Ring freestanding `Std`, and `BCAST` RVSDG middle-end.

**Verid** was incubated as a zero-C-bias clean-slate synthesis to test whether a strict $k = 1$ `LL(1)` systems notation (`114` terminals, `186` non-terminals, `401` productions, `0` conflicts) could simultaneously achieve **Cowan $\le 3$ working-memory chunk density** and **6/6 static safety guarantees** (`verid0` in [`trials/verid/compiler/`](../../../../trials/verid/compiler/)). Reconciling Verid against ADR 0002 avoids duplicating already-unified machinery while folding five uniquely high-leverage Verid mechanisms directly into unified Dekker.

---

## 2. Shared Invariants Already Covered by Dekker + Binchkn Freeze 0.2

The following Verid design laws map $1:1$ onto existing ADR 0002 / Freeze 0.2 constructs in `dekker-dir` and `primary-ir` ([`backend/README.md`](../../../../backend/README.md)), requiring **zero new core IR types**:

| Invariant Axis | Verid Surface (`.vd`) | Binchkn Freeze 0.2 Surface (`.bck`) | Unified Dekker / `primary-ir` Law |
| :--- | :--- | :--- | :--- |
| **Binding vs. Mutation Beacons** | `let x := e`, `mut x := e`, `set p <- e` | `let x := e`, `var x := e`, `p <- e` | Eliminates bare-`=` assignment/equality confusion in Clean surfaces while lowering to identical SSA/place stores. |
| **`[...]` Meta & Unit Brackets** | `Slice[u8]`, `Id[Escrows @ Funded]`, `f32[kg * m / s^2]` | `Slice[u8]`, `Link[Node @G]`, `f32[m / s]` | Frees `<` and `>` 100% for comparisons at $k = 1$ lookahead; lowers to zero-byte `UnitVec(BTreeMap<String, i32>)` (`E_UNIT_MISMATCH`). |
| **Keyword Logic & Partial Precedence** | `and`, `or`, `not` (`bit_and`, `bit_or`, `shl`); mixing banned in CFG (`E_AMBIGUOUS_PRECEDENCE`) | `and`, `or`, `not`; unparenthesized mixing rejected (`E_MIXED_BOOL`) | Enforces Dekker's partial-precedence safety rule (`DK-E145`) directly inside the $k = 1$ grammar. |
| **Unforgeable `@G` Generational Handles** | `Id[Table]`, `Table.scoped()`, `.mint()` / `.try_spawn()` (`E_LINK_FORGERY`, `E_BRAND_ESCAPE`, `E_BRAND_MISMATCH`) | `Link[T @G]`, `topology pool of T`, `pool.mint()` (`E_LINK_FORGE`, `@G` confinement) | Closes `DK-E328`: opaque `(slot, gen)` handles with rank-2 lexical `@G` brand depth check and saturating tombstone retirement. |
| **Second-Class Disjoint Borrows & Linearity** | `T` (shared) vs. `mut T` (exclusive), `linear Id[T @ S]` (`E_SECOND_CLASS_ESCAPE`, `E_ALIAS_OVERLAP`, `E_IMMUT_MUTATION`, `E_USE_AFTER_MOVE`) | `in T` vs. `inout T`, `iso T` (`E_REF_ESCAPE`, `E_MUT_ALIAS`, `E_USE_AFTER_MOVE`) | Confines borrows out of structs/returns (zero `'a` lifetimes), checks pairwise disjoint syntactic `AccessPath`s (certifying C11 `restrict`), and tracks affine moves. |
| **Constant-Time `secret` Discipline** | `Secret[T]` / `secret T` (`E_SECRET_BRANCH` on branch/index) | `secret T` (`E_SECRET_BRANCH`, `E_SECRET_INDEX`) | Source control-flow/index taint gate + volatile C11 value/zeroization barriers + Tier-1 `--ct-isa` audit. |
| **Agent Ergonomics Triad** | `verid0 outline` (`.vdi`), `?` / `todo` (`--hole-json`), `--agent-diag` JSONL | `bck outline` (`.bcki`), `??` (`--hole-json`), `--agent-diag` JSONL | Unified under `dekker outline` (backed by `.dmeta`), `--hole-json` Hole Sequents, and `--agent-diag` single-line JSONL. |

---

## 3. Verid's Five Net-New Contributions Folded into Unified Dekker

Beyond the shared Freeze 0.2 baseline above, Verid contributes **five net-new syntactic, verification, and security mechanisms** that resolve open ergonomic and assurance gaps in both Dekker (`.dk`) and Binchkn (`.bck`):

### 3.1 `Type.{ field := val }` Postfix Dot-Brace Records & `.arg := val` Named Call Arguments ($k = 1$ Disambiguation)

- **Problem in C/Rust/Go/Freeze 0.1:** Bare `Type { field: val }` record literals collide at $k = 1$ with block bodies inside control-flow headers (`if x == Point { ... }`), forcing Rust and Go to maintain context-sensitive expression parser flags (`allow_struct_literal = false`) and awkward parenthesization workarounds. Similarly, `@field val` positional/named call constructors introduce sigil friction on multi-parameter calls.
- **Verid Resolution:**
  1. **Postfix Dot-Brace Record Construction (`Type.{ field := val }`):** Dispatching record initialization through `.` (`PostfixOp ::= "." ("IDENT" | "{" FieldInitListOpt "}")`) keeps `FOLLOW(Expr)` strictly closed at 14 tokens with **zero `if`/`match`/`for` header ambiguity at $k = 1$**.
  2. **Leading-Dot Keyword Call Arguments (`.arg := val`):** `Arg ::= "." "IDENT" ":=" Expr | Expr` parses unambiguously at $k = 1$ (`"." ∉ FIRST(Expr)`), making multi-knob configuration sites (`nursery(.timeout := budget, .max_tasks := 2)`, `simulate(.seed := 0x5EED, .steps := 256)`, `policy [.deterministic := true, .max_stack := 4_096]`) self-documenting without builder-struct boilerplate.
- **Unification Target:** Adopt `Type.{ field := val }` and `.arg := val` in Dekker's Clean `LL(1)` frontend (Phase U1) and lower named arguments canonically to parameter-order slots during name resolution.

### 3.2 Inline `law Name { forall ... where ... { ... } }` Dual SMT + Shrinking-PBT Verification Blocks

- **Problem in Current Dekker & Binchkn:** Dekker's `claim "..." { verify policy(...); }` verifies static module policy flags, while round-trip codec laws (`decode(encode(x)) == ok(x)`), strict-prefix fail-closed laws, and algebraic conservation laws (`EscrowConservationMetamorphic` in `rosetta/05_verification_specs.vd`) must be written out-of-band as external test loops or Rust harnesses. Binchkn Freeze 0.1 deferred `law` blocks (`DEFERRED.md`).
- **Verid Resolution:** First-class `law` declarations (`LawClause ::= "forall" QuantParam+ ("where" Expr)? Block`) carry **dual semantics over one AST**:
  1. **Deductive Mode (`dekker prove`):** Bounded fixed-width bitvector/linear `forall` clauses lower directly into quantifier-free `QF_BV + QF_LIA` verification conditions (proving properties across $2^w$ inputs without ambient E-matching quantifier loops).
  2. **Falsification Mode (`dekker test`):** Stateful or multi-step metamorphic `forall` clauses exceeding the per-function SMT fuel budget compile automatically into zero-allocation, deterministic, type- and `[unit]`-aware shrinking property-based test runners.
- **Unification Target:** Graduate `forall (...) where ...` clauses into Dekker `claim` / `law` blocks across Phases U2 (`QF_LIA`/`QF_BV` wire laws) and P6/P8 (counterexample lifting & mutant synthesis).

### 3.3 `simulate(.seed := ...) with { on Eff.op(...) -> ... }` Deterministic Fault-Injection & Static Effect Discharge

- **Problem in Systems Testing:** Static capability ceilings (`[Capability(Net, Clock)]` / `using [Net, Clock]`) block ambient authority, but exercising distributed/storage timeouts, torn writes, and packet drops deterministically still forces manual dependency-injection interfaces in `.dk` or unimplemented Ring-4 harnesses in `.bck`.
- **Verid Resolution:**
  1. **Evidence-Passed Tail-Resumptive Interception:** `simulate(.seed := 0x5EED) with { on Clock.now_ms() -> ... on Net.poll_packet() -> ... } { body }` installs a lexical stack-allocated handler vector (`const EffectVTable*` in Stage-A C11; monomorphized inline in release builds when unhandled) with **zero continuation heap allocation** (at-most-once / tail-resumptive discipline).
  2. **Static Transitive Effect Discharge (Pass 3 Subtraction):** In `verid-sema` Pass 3 (`CallEdge { callee, handled_effects }`), any effect handled by an enclosing `simulate` block is **subtracted** from the caller's transitive capability requirements (`replay_gateway_deterministic` calls `run_gateway_epoch` requiring `[Net, Store, Clock, Write(IngressQueue)]`, yet requires **only** `with [Write(IngressQueue)]` externally and passes inside `policy [.forbid := [Net]]`!).
- **Unification Target:** Lower `simulate ... with` onto ADR 0002's zero-cost `handle ... with` `@tail` evidence-passing mechanism (Phase U4/P6) and Ring-4 `Std.Sim` deterministic simulation testing.

### 3.4 `untrusted Slice[u8]` $\to$ `.as_checked_slice()` Integrity Taint Alongside `secret<T>` Confidentiality

- **Problem in Asymmetric Taint Tracking:** Freeze 0.2 tracks **confidentiality** (`secret<T>`, preventing high-secret data from leaking *outward* into branches, loop bounds, or memory indices via `E_SECRET_BRANCH`), but leaves **integrity** implicit—allowing raw network/file/FFI ingress slices (`Slice[u8]`) to be indexed or copied directly into domain tables if a developer forgets a header check.
- **Verid Resolution:** Introduces the dual information-flow qualifier **`untrusted T`** (`QualType::is_untrusted`):
  - **Dual Lattice Rule:** Whereas `secret` is *covariant taint upward* (cannot branch/index), `untrusted` is *contravariant quarantine inward*: indexing `pkt[i]`, iterating `for b in pkt`, or assigning/passing `untrusted Slice[u8]` to a trusted `Slice[u8]` parameter fails closed with **`E_UNTRUSTED_DEREF`**.
  - **Zero-Copy Sanitization Gate:** Sub-slicing `cursor[a..b]` preserves `untrusted` taint; ingress bytes cross into checked parser frames exclusively via explicit `.as_checked_slice()` paired with dominating envelope/magic/length/CRC guards (`rosetta/04_wire_parser.vd`, `positive/w2_untrusted_wire.vd`).
- **Unification Target:** Pair `untrusted` integrity taint with `secret` confidentiality taint in Tier-0 `dekker check` and Tier-0 `QF_LIA` dominator-coalesced wire bounds (Phase U2 / P3.2).

### 3.5 Unified `with [Read(R.col), Write(R.col), Cap]` Signature Effect & Column-Footprint Headers

- **Problem Across Separate `.dk` and `.bck` Designs:** Dekker tracks fine-grained SoA column footprints (`R(Actors.Mass)`, `W(Actors.PosX)`) to schedule data-parallel `pipeline` waves and prove `noalias` SIMD safety, but infers them implicitly from function bodies (meaning a private helper reading one extra column can silently serialize an upstream `pipeline` wave). Conversely, Binchkn's `using [Fs, Clock]` declares coarse OCap authority on signatures without SoA column projections.
- **Verid Resolution:** Unifies **both** memory-column footprints and OCap algebraic effects inside a single signature clause:
  ```verid
  pub fn step_kinematics(bodies: mut SensorBodies, dt: f32[s])
      with [
          Read(SensorBodies.force_x, SensorBodies.force_y, SensorBodies.mass),
          Write(SensorBodies.vel_x, SensorBodies.vel_y, SensorBodies.pos_x, SensorBodies.pos_y),
      ]
  ```
  - Pass 2 records column-granular `(Table, Option<Column>)` reads and writes across direct indexing, `parallel for` cursors, and transitive callees; Pass 3 rejects any undeclared column mutation, undeclared column read on footprint-annotated tables, ungranted `Effect`, or `policy [.forbid := [...]]` violation under **`E_CAP_ESCALATION`**.
  - `verid0 outline` (`.vdi`) emits the complete expanded `with [...]` union on every public function and `pipeline`, turning Kahn wave disjointness into a modular, SemVer-auditable interface contract.
- **Unification Target:** Surface explicit `Read(R.Col)` / `Write(R.Col)` (`.dk` `reads`/`writes`) alongside capability tokens inside `.dmeta` and `dekker outline` (Phases U1–U3).

---

## 4. Boundary Discipline & Epistemic Ledger

In accordance with the **Four-Tier Epistemic Candor Ledger** and ADR 0002:

1. **Tier 1 (Implemented & Verified Today):** `0`-conflict `LL(1)` grammar ([`grammar/verid.ebnf`](../grammar/verid.ebnf)), `verid0` Stage-0 Rust frontend & 3-pass Freeze 0.2 checker ([`trials/verid/compiler/`](../../../../trials/verid/compiler/)), shared `primary-ir` / `primary-c11` / `primary-bcast` / `tri-bridge` workspace ([`backend/`](../../../../backend/)), and the 22-file Verid conformance corpus ([`tests/conformance/verid/INDEX.md`](../../../../tests/conformance/verid/INDEX.md): 5 `rosetta/`, 5 `positive/`, 12 `negative/`).
2. **Tier 2 (Scheduled Unification Integration):** Folding the 5 net-new contributions above into `dekker0` across Phases U1–U6 without breaking existing `.dk` packages or the 3-stage `dekker2.c == dekker3.c` bootstrap fixpoint.
3. **Deliberate Non-Disruption of Classic `.dk` Surface:** Classic `.dk` retains C-family `=` assignment, `==` equality, `&&`/`||` operators (with `DK-E145` partial precedence), `;` statement terminators, and `<T>` generics so Stage 1 (`dekker1`), `std/`, and `showcase/` incur zero churn and preserve C#/C23 LLM pretraining priors.
