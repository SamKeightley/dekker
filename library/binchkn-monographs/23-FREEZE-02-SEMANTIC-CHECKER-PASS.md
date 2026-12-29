# 23 — `Freeze 0.2` Modular Semantic Checker Pass (Executable Python & Rust Reference)

← [22 — Architectural Cohesion & Twelve Constitutional Laws](./22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md) · `Documentation Index` (`./INDEX.md`)

---

## 1. Advancing Beyond `Freeze 0.1` Syntax & Shallow Local Gates

In the `Freeze 0.1` baseline (`prototype/bck_ll1.py`), verification covered single-surface Clean C-Brace $k=1$ `LL(1)` parsing and six local syntax/taint traps (`E_BARE_EQ`, `E_AMBIGUOUS_BOOL`, `E_CHAINED_CMP`, `E_ISR_ALLOC`, `E_SECRET_BRANCH`, and `E_LOOP_CTRL`). Chapter 16 identified **Job 1** as turning the `Freeze 0.2` memory, handle, borrow, unit, and capability laws into an executable modular semantic checker before building backends.

Edition `v3.0` delivers that `Freeze 0.2` checker pass in two synchronized implementations:
- **Live Python 3 Reference Verifier (`prototype/bck_sema.py` + `bck_ll1.py sema`):** Executes directly against all 7 `rosetta/*.bck` programs and 16 adversarial positive/negative semantic unit tests in `tests/test_bck_sema.py` (`23 / 23` total tests passing).
- **Zero-Dependency `#![forbid(unsafe_code)]` Rust Crate (`checker/Cargo.toml` & `checker/src/lib.rs`):** Implements the identical typed `ModuleIr` verification pass (`verify_module_freeze02`) and unit tests ready for Stage-0 native integration.

---

## 2. Three-Pass Modular Verification Architecture

To preserve sub-millisecond modular checking (Constitutional Law X), `Freeze02SemanticChecker` avoids whole-program solver loops and verifies each `.bck` module in three fast passes:

1. **Pass 1 — Top-Level Signatures & Second-Class Storage Audit:**
   - Collects `@profile(...)`, `module ... exports [...] using [...]` capability ceilings, `type` aliases, `const` bindings, `state` sets, `schema` definitions (including `pick` lenses and `[@Brand]` parameters), `variant` constructors, `effect` interfaces, and `fn` headers.
   - Enforces **Second-Class Borrow Storage Confinement (`E_SECOND_CLASS_ESCAPE`)**: rejects `in T`, `inout T`, or `mut T` inside `schema` fields, `variant` payloads, generic container type arguments (`Vec[inout T]`), or function return types.
   - Applies **Linear Brand Pass-Through**: when an input parameter references a branded schema (`Escrow`) without repeating `[@Tenant]`, lifts `@Tenant` onto the function's inferred brand parameters and matching return schema automatically.
2. **Pass 2 — Function Body Verification (Handles, Rank-2 `@G` Scope, Disjoint Paths, `iso` & Units):**
   - Checks every statement and expression against the ten diagnostic rules below.
3. **Pass 3 — Fixed-Point Intra-Module Capability Propagation & `.bcki` Expansion:**
   - Propagates `Effect.op(...)` calls across intra-module callees (excluding effects discharged locally by `handle { ... } with { ... }`), verifies every function against its explicit `using [...]` clause or module ceiling (`E_CAP_ESCALATION`), and renders expanded `.bcki` outlines (`bck_ll1.py sema --outline`) showing all inferred capabilities and brand parameters explicitly.

---

## 3. Complete `Freeze 0.2` Diagnostic Taxonomy

| Diagnostic Code | Constitutional Law | Static Trigger Condition |
| :--- | :--- | :--- |
| **`E_LINK_FORGERY`** | Law IV (`Link[T @G]`) | Assigning/returning an integer literal or numeric variable (`u32`/`u64`/`usize`) to `Link[T @G]` or `Link[T @G]?`, calling `Link(...)` directly, invoking `.as_link()`, or comparing `Link == int`. |
| **`E_BRAND_ESCAPE`** | Law IV (Pool Scope) | Returning any type mentioning existential pool brand `@G#pool` out of `topology pool of T { ... }`, or mutating (`<-`) an outer variable declared above `pool`'s lexical depth (`d_target < d_pool`). |
| **`E_BRAND_MISMATCH`** | Law IV (Pool Identity) | Mixing handles across distinct pools (`pool_a` vs. `pool_b`) in `pool.get`, `pool.destroy`, `ha ~> next <- Some(hb)`, or generic `fn[@G]` brand unification. |
| **`E_DEAD_POOL_DEREF`** | Law IV (Live Pool) | Dereferencing or mutating `h ~> field` when no live `topology[T] @G` matching `h`'s brand `@G` is in scope. |
| **`E_SECOND_CLASS_ESCAPE`** | Law III (`in`/`inout`) | Storing `in`, `inout`, or `mut` borrows in `schema` fields, `variant` payloads, type arguments, or return types. |
| **`E_ALIAS_OVERLAP`** | Law III (Exclusivity) | Passing overlapping syntactic access paths (`v` and `v.x`, or `v.x` and `v.x`) to a call where either slot requires exclusive access (`inout`, `mut`, or `iso`). |
| **`E_IMMUT_MUTATION`** | Law II & III | Mutating (`<-`, `+=`) a `let`/`val`/`in` binding, passing an immutable place as `inout`, or mutating `h ~> field <- v` when the `@G` pool is borrowed read-only. |
| **`E_USE_AFTER_MOVE`** | Affine `iso` Law | Accessing an `iso` binding after move/typestate transition, after consumption in *any* branch arm, or consuming an outer `iso` binding inside a `for`/`repeat` loop. |
| **`E_UNIT_MISMATCH`** | Abelian `[Units]` | Adding, subtracting, comparing, or assigning scalars with unequal unit exponent vectors (`f32[m] + f32[s]`). |
| **`E_CAP_ESCALATION`** | Law V & VI (OCap) | Direct or transitive invocation of an `Effect` not granted by the function's `using [...]` list or module ceiling. |

---

## 4. Key Formal Judgments Verified in `tests/test_bck_sema.py`

1. **Rank-2 Existential `@G` Depth Rule:** Opening `topology pool of Node { ... }` at block depth $d_{\text{pool}}$ binds fresh skolem brand $\widehat{G}_{\text{pool}}$ with $\Delta(\widehat{G}_{\text{pool}}) = d_{\text{pool}}$. Any write to target depth $d_{\text{target}} < \Delta(\widehat{G}_{\text{pool}})$ (`return` has $d_{\text{target}} = 0$; outer `var stashed` has $d_{\text{target}} < d_{\text{pool}}$) fails closed with `E_BRAND_ESCAPE`, while cross-pool writes check brand equality first (`E_BRAND_MISMATCH`).
2. **Disjoint Syntactic Access-Path Prefix Rule:** Place paths $P_1 = (r_1, \vec{u})$ and $P_2 = (r_2, \vec{v})$ overlap iff $r_1 = r_2$ and every shared step index $i < \min(|\vec{u}|, |\vec{v}|)$ satisfies $u_i = v_i \lor u_i = * \lor v_i = *$. `swap_axes(inout v.x, inout v.y)` and `dot_axis(v.x, v.x)` pass; `collide(inout v, v.x)` rejects with `E_ALIAS_OVERLAP`.
3. **In-Place Typestate Read-Before-Consume Rule:** In `acct@Settled(@balance acct.balance - f)`, argument sub-expressions (`acct.balance - f`) typecheck as shared reads *before* `acct` transitions to consumed, while any subsequent use of `acct` raises `E_USE_AFTER_MOVE`.

---

## 5. CLI Usage

```bash
# Run full Freeze 0.1 LL(1) + Freeze 0.2 Semantic self-check across Rosetta & traps
python prototype/bck_ll1.py

# Run Freeze 0.2 semantic checker on a file or directory (with optional expanded .bcki outline)
python prototype/bck_ll1.py sema rosetta/
python prototype/bck_ll1.py sema --outline rosetta/03_escrow_typestate.bck

# Execute all 23 Python unit tests (LL(1) + Freeze 0.2 Sema)
python -m unittest discover -s tests -v

# On machines with Cargo installed, run the Rust Freeze 0.2 reference crate tests
cargo test --manifest-path checker/Cargo.toml
```
