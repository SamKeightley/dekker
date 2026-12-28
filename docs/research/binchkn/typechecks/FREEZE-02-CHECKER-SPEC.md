# `Freeze 0.2` Modular Semantic Checker Reference Specification

← [Paper Typechecks Index](./README.md) · [`23 — Freeze 0.2 Semantic Checker Pass`](../monographs/23-FREEZE-02-SEMANTIC-CHECKER-PASS.md) · [Documentation Index](../INDEX.md)

This document records the formal verification contract implemented in Binchkn **Edition v3.0** across its two synchronized `Freeze 0.2` semantic checker implementations:
- **Python 3 Reference Verifier:** `prototype/bck_sema.py` (invoked standalone or via `prototype/bck_ll1.py sema [--outline]`), paired with `tests/test_bck_sema.py` and `tests/test_bck_ll1.py` (`23 / 23` unit tests + `7 / 7` Rosetta v3.0 modules + `6 / 6` LL(1)/taint traps).
- **Zero-Dependency Rust Reference Crate:** `checker/src/lib.rs` (`#![forbid(unsafe_code)]`, deterministic `BTreeMap`/`BTreeSet` state, `verify_module_freeze02(&ModuleIr) -> Result<BTreeMap<String, BTreeSet<String>>, SemaError>`).

---

## 1. Combined `Freeze 0.1` + `Freeze 0.2` Diagnostic Contract (`16` Codes)

### 1.1 `Freeze 0.1` Lexer, $k=1$ `LL(1)` Parser & Local Taint Gates (`bck_ll1.py`)

| Diagnostic Code | Enforced Rule | Adversarial Trap |
| :--- | :--- | :--- |
| **`E_BARE_EQ`** | Bare `=` is illegal; `:=` binds, `<-` mutates, `==` compares. | `let x = 1` / `x = 2` |
| **`E_AMBIGUOUS_BOOL`** | Mixing `and` and `or` without explicit parentheses is rejected. | `a and b or c` |
| **`E_CHAINED_CMP`** | Chained relational comparisons without grouping are rejected. | `0 < x < 10` |
| **`E_ISR_ALLOC`** | `@isr` interrupt handlers forbid `arena` allocation and `par` blocks. | `@isr fn h() { arena a {} }` |
| **`E_SECRET_BRANCH`** | Branching (`if`/`when`/`match`/`while`) or indexing on `secret`-tainted values is rejected. | `if secret_key == tag { ... }` |
| **`E_LOOP_CTRL`** | `break` and `continue` are rejected when `_loop_depth == 0`. | `fn f() { break }` |

### 1.2 `Freeze 0.2` Three-Pass Modular Semantic Checker (`bck_sema.py` & `checker/src/lib.rs`)

| `DiagCode` Variant | Code String | Pass | Formal Static Trigger Condition |
| :--- | :--- | :---: | :--- |
| `DiagCode::SecondClassEscape` | **`E_SECOND_CLASS_ESCAPE`** | Pass 1 | `in T`, `inout T`, or `mut T` appears in a `schema` field, `variant` payload, container type argument (`Vec[inout T]`), or `fn` return type. |
| `DiagCode::LinkForgery` | **`E_LINK_FORGERY`** | Pass 2 | Assigning/returning integer literals or numeric variables (`u32`/`u64`/`usize`) to `Link[T @G]`/`Link[T @G]?`, calling `Link(...)` directly, calling `.as_link()`, or comparing `Link == int`. |
| `DiagCode::BrandEscape` | **`E_BRAND_ESCAPE`** | Pass 2 | Returning any value whose type mentions existential skolem brand $\widehat{G}_{\text{pool}}$ (`d_target = 0 < d_pool`), or mutating (`<-`) an outer binding declared at lexical depth $d_{\text{target}} < d_{\text{pool}}$. |
| `DiagCode::BrandMismatch` | **`E_BRAND_MISMATCH`** | Pass 2 | Mixing handles across distinct pool instances (`@G#pool_a != @G#pool_b`) in `pool.get`, `pool.destroy`, field assignment `ha ~> next <- Some(hb)`, or generic `fn[@G]` call unification. |
| `DiagCode::DeadPoolDeref` | **`E_DEAD_POOL_DEREF`** | Pass 2 | Dereferencing or mutating `h ~> field` when no live `topology[T] @G` matching `h`'s brand `@G` is currently in scope. |
| `DiagCode::AliasOverlap` | **`E_ALIAS_OVERLAP`** | Pass 2 | Call arguments $P_1 = (r_1, \vec{u})$ and $P_2 = (r_2, \vec{v})$ satisfy $r_1 = r_2$ with prefix-compatible steps ($\forall i < \min(|\vec{u}|, |\vec{v}|),\; u_i = v_i \lor u_i = * \lor v_i = *$) while either parameter requires exclusive access (`inout`, `mut`, or `iso`). |
| `DiagCode::ImmutMutation` | **`E_IMMUT_MUTATION`** | Pass 2 | Mutating (`<-`, `+=`) a `let`/`val`/`in` place, passing an immutable place to an `inout` parameter, or mutating `h ~> field <- v` through a read-only pool borrow. |
| `DiagCode::UseAfterMove` | **`E_USE_AFTER_MOVE`** | Pass 2 | Reading, moving, or borrowing an affine `iso` binding after move/typestate transition, after consumption in *any* branch arm, or consuming an outer `iso` binding inside a `for`/`repeat`/`while` loop. |
| `DiagCode::UnitMismatch` | **`E_UNIT_MISMATCH`** | Pass 2 | Adding, subtracting, comparing, or binding numeric values with unequal Abelian unit exponent vectors (`UnitVec`: `BTreeMap<String, i32>`, e.g. `f32[m] + f32[s]`). |
| `DiagCode::CapEscalation` | **`E_CAP_ESCALATION`** | Pass 3 | Direct or transitive intra-module call invokes an `Effect` (not locally discharged by `handle { ... } with { ... }`) absent from the function's `using [...]` set and module capability ceiling. |

---

## 2. Core Judgement Rules

1. **Abelian Unit Algebra (`UnitVec`):**
   - Addition, subtraction, relational comparison, and assignment require `u1 == u2`.
   - Multiplication computes `u1.combine(u2, +1)` (canceling zero exponents); division computes `u1.combine(u2, -1)`.
2. **Rank-2 Existential `@G` Skolem Depth Law:**
   - Opening `topology pool of T { ... }` at block nesting depth $d_{\text{pool}} \ge 1$ introduces fresh skolem brand $\widehat{G}_{\text{pool}}$ with $\Delta(\widehat{G}_{\text{pool}}) = d_{\text{pool}}$.
   - Writing a value mentioning $\widehat{G}_{\text{pool}}$ to a target binding at depth $d_{\text{target}} < d_{\text{pool}}$ (where `return` has $d_{\text{target}} = 0$) fails closed with `E_BRAND_ESCAPE`.
3. **Second-Class Disjoint Access-Path Law:**
   - Disjoint projections `swap(inout v.x, inout v.y)` and shared reads `dot(in v.x, in v.x)` succeed.
   - Overlapping projections involving any `inout` or `iso` slot (`collide(inout v, in v.x)` or `alias(inout v.x, inout v.x)`) fail closed with `E_ALIAS_OVERLAP`.
4. **In-Place Typestate Read-Before-Consume Law:**
   - In `acct@Settled(@balance acct.balance - fee)`, field-update argument expressions evaluate as shared `in` reads of `acct` *prior* to marking `acct` consumed and returning `iso Escrow@Settled`.
5. **Fixed-Point Intra-Module Capability Inference & Mandatory `.bcki` Expansion:**
   - Pass 3 computes the least fixed point of `used_effects(fn)` over the intra-module call graph, subtracts `handled_effects` enclosed in `handle ... with`, checks `used_effects(fn) <= declared_ceiling(fn)`, and prints the full inferred `using [...]` and lifted `[@Brand]` parameters in `.bcki` contract outlines.
