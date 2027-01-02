# 01 — Applying Binchkn `v3.0 Freeze 0.2` Superior Semantics into Dekker

← [Master Unification Hub](./README.md) · Next: [02 — Verid into Dekker Unification Plan →](./02-VERID-INTO-DEKKER-UNIFICATION-PLAN.md)

---

## 1. Reconciliation Audit: ADR 0002 (`v2.9`) vs. Binchkn `v3.0 Freeze 0.2`

[ADR 0002](../../decisions/0002-unify-binchkn-into-dekker.md) was authored against the archived Binchkn `Freeze 0.1` + `v2.9` monograph ([`docs/research/binchkn/`](../binchkn/README.md)). Subsequent engineering in [`trials/binchkn/`](../../../trials/binchkn/docs/00-STATUS-AND-FREEZE-RECONCILIATION.md) produced **Edition `v3.0` (`Freeze 0.2`)**, delivering two synchronized executable semantic checkers ([`trials/binchkn/checker/src/lib.rs`](../../../trials/binchkn/checker/src/lib.rs) and [`trials/binchkn/prototype/bck_sema.py`](../../../trials/binchkn/prototype/bck_sema.py)) plus the verified constitutional gate in [`backend/crates/primary-ir/src/verify.rs`](../../../backend/crates/primary-ir/src/verify.rs).

Before landing Phases `U1`–`U6`, Dekker must apply the following **`v2.9` $\to$ `v3.0` semantic upgrades and epistemic corrections** so no retracted `v2.8`/`v2.9` shortcut enters `compiler/` or `poc/`:

| ADR 0002 Item (`v2.9` Reference) | Binchkn `v3.0 Freeze 0.2` Upgrade / Epistemic Correction | Required Action in Dekker (`dekker0`, `poc/`, `std/`, `dekker1`) |
| :--- | :--- | :--- |
| **Item 1:** Dual `.dk` / `.bck` parsed frontends + `dekker view` / `fmt --convert` | **Ruling #1 & Ch. 08 ([`08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md`](../../../trials/binchkn/docs/08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md)):** Retired parsed `.bckc` (`Flavour C`) inside Binchkn because C-family `<T>`, prefix types (`u32 x`), bare `=`, and `;` destroy $k=1$ `LL(1)` parsing when mixed into the same grammar. | Keep **isolated, stateless per-dialect lexers/parsers** (`dekker-front` for `.dk`, `dekker-bck-front` for `.bck`, `dekker-verid-front` for `.vd`) lowering into **one shared SoA AST/`DIR`**. Never feed `<T>` or prefix-type tokens into `.bck`/`.vd`. Drive `view` and `fmt --convert` strictly from the checked AST. |
| **Item 2:** Close `DK-E328` (`E_LINK_FORGE`) + support `Id<R>` & `Link<T, @G>` | **`Freeze 0.2` Law IV ([`23-FREEZE-02-SEMANTIC-CHECKER-PASS.md`](../../../trials/binchkn/docs/23-FREEZE-02-SEMANTIC-CHECKER-PASS.md)):** Unforgeability alone does not stop cross-pool handle confusion or pool-outliving dangling handles! `v3.0` adds **Rank-2 Skolem `@G` Depth Confinement (`E_BRAND_ESCAPE`)**, **`E_BRAND_MISMATCH`**, **`E_DEAD_POOL_DEREF`**, and **Saturating Tombstone Retirement (`gen == MAX`)**. | Pair `DK-E328` (`E_LINK_FORGERY`) with `DK-E329` (`E_BRAND_ESCAPE`), `DK-E330` (`E_BRAND_MISMATCH`), and `DK-E337` (`E_DEAD_POOL_DEREF`) in `dekker-dir`, and add 64-bit `DkLink64` (`UINT32_MAX` saturation) + 32-bit `DkLink32` (`UINT16_MAX` saturation) alongside 10-bit `1023`-saturated `DkId` in `poc/dekker_region.h`. |
| **Item 2:** Second-class `in`/`inout` borrows (`E_MUT_ALIAS`) & slice non-escape (`E_REF_ESCAPE`) | **`Freeze 0.2` Law III & Tier-4 Epistemic Correction:** Renamed honestly to **Second-Class Disjoint Syntactic Access-Path Borrow Checker** with exact prefix-overlap rule over place paths $P = (r, \vec{s})$, split into `E_SECOND_CLASS_ESCAPE`, `E_ALIAS_OVERLAP`, and `E_IMMUT_MUTATION`, plus `RestrictProof` generation. | Generalize Dekker's whole-region `DK-E502` and `Span`-only `DK-E311` into full syntactic access-path checking (`DK-E331` / `DK-E332` / `DK-E306`) over structs, region columns, and slices, emitting certified `const` / `DK_RESTRICT` pointers in `dekker-c23`. |
| **Item 4 & 5:** `@profile(...)`, `@isr`, `using [...]`, `.bcki` via `dekker outline` | **Law V, VI & X (`3-Pass Modular Architecture`):** Pass 3 computes intra-module fixed-point capability propagation (accounting for `handle ... with` local discharge) and expands **all** inferred `using [...]` capabilities, `@G` brands, `restrict` proofs, and `@isr` stack bytes into `.bcki`/`.dki`. | Implement `dekker0 outline` (`.dki`/`.bcki`/`.vdi`), `--hole-json` (`??`), and `--agent-diag` (JSONL); enforce `[Isr(Vector, MaxStackBytes)]` (`DK-E338`) via fixed-point call-graph stack budgets + `@tail` ISR-safe capability whitelists. |
| **Item 7:** 3-Layer `secret<T>` (`E_SECRET_BRANCH`, `E_SECRET_INDEX`, `E_SECRET_LEAK`) + `--ct-isa` | **Law IX ([`22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md`](../../../trials/binchkn/docs/22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md)):** Source taint without C11 optimizer barriers is unsound because `-O2`/`-O3` C compilers synthesize branches from branchless masks! `primary-c11` adds C11 `volatile` barriers (`pkr_ct_barrier_u64`) and DSE-proof `pkr_secure_zeroize`. | Enforce source taint (`DK-E333`..`DK-E335`) in `dekker-dir`, wire strict-C11-clean `dk_ct_barrier_u64` and `dk_secure_zero` from `poc/dekker_hardening.h` into `dekker-c23` **immediately**, and gate ISA constant-time claims on Tier-1 `dekker0 verify --ct-isa`. |
| **Item 9 & 10:** 3-Tier Verification (`synth --fork`), `morph` (`drop_to_residual`), 5-Ring `Std` | **Laws VII, VIII, X, XI:** `dekker check` must stay strictly local and polynomial (keeping Tarjan/Lyapunov flow & CEGIS `synth --fork` in separate opt-in subcommands); Rings 0–2 must return fallible `T ! AllocErr` / `T ! PoolFull` over caller memory; `@Volatile -> @Flushed -> @Anchored` requires real OS `fsync` + parent-dir `fsync`. | Keep `dekker0 check` polynomial; add `drop_to_residual` column preservation to `migrate region` (`DK-E323`); refactor/extend `std/` into 5 explicit Rings with fallible slab constructors and real OS `fsync` durability transitions. |

---

## 2. Upgrade (a): Unforgeable Handle & Branded Pool Completeness

### 2.1 Audit of Current Gaps in `dekker-dir` and `poc/dekker_region.h`

1. **`Ty::is_integerish()` Forgery Hole (`compiler/crates/dekker-dir/src/check.rs`):**
   At lines `365`–`370` of [`compiler/crates/dekker-dir/src/check.rs`](../../../compiler/crates/dekker-dir/src/check.rs), `Ty::is_integerish()` currently evaluates to `true` for `Self::Id { .. } | Self::ProvenId { .. }`, allowing handle types to participate in integer-typed classifications unless intercepted everywhere.
2. **Cross-Instance & Outliving Pool Confusion:**
   `Ty::Id { region: String }` in `check.rs` tracks only the *schema/region declaration name* (`"Nodes"`), **not** the *live runtime instance brand* `@G`. If a function creates two local regions `using var a = Nodes.Init(); using var b = Nodes.Init();`, or accepts `void F(Nodes a, Nodes b)`, Dekker today permits minting `Id<Nodes>` from `a` and passing it to `b.Get(id)` or `b.Destroy(id)`, or stashing a handle from an inner `using var inner = Nodes.Init();` into an outer variable!
3. **Runtime Epoch Saturation vs. Quiescent Reset (`poc/dekker_region.h`):**
   - In [`poc/dekker_region.h`](../../../poc/dekker_region.h) (`dk_region_destroy`, lines `2016`–`2043`), 32-bit `DkId` (`22`-bit slot + `10`-bit `1023` `DK_EPOCH_MASK`, `0` = `DK_ID_NONE`) **already saturates at epoch `1023`**: when `p->generations[slot] == DK_EPOCH_MASK`, `dk_region_destroy` sets `p->retired[w] |= (1ULL << b0)`, increments `p->retired_count`, and leaves `summary_l1`/`summary_l2` free bits clear so the slot is permanently retired (zero wrap-around ABA!).
   - **Subtlety uncovered by audit:** `dk_region_frame_reset` (line `1396`) and `dk_region_compact` (line `2324`) clear `p->retired` and reset `p->generations[s] = 1u`. That reset is sound **if and only if** static quiescence (`DK-E503` / `DK-E319`) and Rank-2 `@G` brand scoping (`DK-E329`) guarantee zero unremapped handles survive across reset/compaction or across distinct `DkRegion` instances. Furthermore, `poc/dekker_region.h` lacks 64-bit `Link<T, @G>` (`UINT32_MAX` saturation) for high-churn long-lived pools where 1,023 cycles per slot are insufficient, as well as OS/MMU-free `Link32<T, @G>` and `SealedPool<T, Cap2K>`.

### 2.2 Formal Static Judgments to Implement in `dekker-dir`

Extend `Ty` in [`compiler/crates/dekker-dir/src/check.rs`](../../../compiler/crates/dekker-dir/src/check.rs) so every region/pool value and every handle carries an optional instance brand `brand: Option<BrandId>`:

1. **`DK-E328` (`E_LINK_FORGERY`) — Total Handle Opacity:**
   - Remove `Self::Id { .. } | Self::ProvenId { .. }` from `Ty::is_integerish()`.
   - Reject any assignment, return, argument pass, `==`/`!=` comparison, cast (`as`, `.ProvenTo<u32>()`, `.as_link()`), arithmetic/bitwise op, or direct constructor call (`Id(...)`, `Link(...)`) mixing numeric types/literals with `Id<R>`, `ProvenId<R>`, `OwnedId<R, ...>`, `Link<T, @G>`, or `Link32<T, @G>` (including `T?` and `T ! E` wrappers).
2. **`DK-E329` (`E_BRAND_ESCAPE`) — Rank-2 Skolem `@G` Depth Confinement:**
   - Opening a scoped region (`using var r = R.Init();`) or Binchkn topology block (`topology pool of T { ... }`) at lexical scope depth $d_{\text{pool}} \ge 1$ introduces a fresh existential skolem brand $\widehat{G}_{\text{pool}}$ recorded in `FnCtx::existential_brands` with creation depth $\Delta(\widehat{G}_{\text{pool}}) = d_{\text{pool}}$.
   - **Confinement Invariant:** Every assignment, outer-variable mutation, struct/column store, closure capture, or `return` writing a value of type $\tau$ into a target binding at scope depth $d_{\text{target}}$ (where function `return` and static/global targets have $d_{\text{target}} = 0$) must satisfy:
     $$
     \forall \widehat{G} \in \mathsf{brands}(\tau),\quad d_{\text{target}} \ge \Delta(\widehat{G})
     $$
   - Whenever $d_{\text{target}} < \Delta(\widehat{G}_{\text{pool}})$, fail closed with **`DK-E329` (`E_BRAND_ESCAPE`)**.
3. **`DK-E330` (`E_BRAND_MISMATCH`) — Pool Identity & Linear Brand Pass-Through:**
   - Every region/pool parameter `p_i` without an explicit shared brand parameter `[ @G ]` / `<@G>` receives a distinct rigid parameter brand `@param#i`.
   - Every pool operation (`r.Get(h)`, `r.TryGet(h, ...)`, `r.Destroy(h)`, `r[h].Col`, `h ~> field`, `ha ~> next <- some(hb)`, `r.Release(move h)`) unifies the pool's brand `@G_pool` against the handle's brand `@G_handle`. Inequality triggers **`DK-E330` (`E_BRAND_MISMATCH`)**.
   - **Linear Brand Pass-Through (`Freeze 0.2` Pass 1 rule):** When a function takes a single pool parameter `r: Nodes` (or branded schema `Escrow`) without explicit `@G` syntax and returns `Id<Nodes>` / `Link<Node>`, lift `r`'s `@param` brand onto the return handle automatically and print it explicitly in `dekker0 outline`.
4. **`DK-E337` (`E_DEAD_POOL_DEREF`) — Live Pool Witness Requirement:**
   - Maintain `FnCtx::live_pools: BTreeMap<BrandId, LivePoolState>` (invalidated when a region transitions to `PhaseState::Reclaimed` via `Reclaim()`, is consumed via `Drop()` / `move`, or exits its lexical `topology`/`using var` block).
   - Any dereference (`h ~> field`, `r[h].Col`, `r.Get(h)`) whose `@G` brand has no live entry in `live_pools` fails closed with **`DK-E337` (`E_DEAD_POOL_DEREF`)**.

### 2.3 Unified Runtime Handle Lattice & Saturating Tombstone ABI (`poc/dekker_region.h`)

| Handle Type | Width & Bit Layout | `Option::None` Niche | Active Epoch Range | Saturating Tombstone (`gen == MAX`) | Backing Storage Substrate |
| :--- | :--- | :---: | :---: | :--- | :--- |
| **`Id<R, @G>` (`DkId`)** | 32-bit: `[31:22]=epoch (10b)`, `[21:0]=slot (22b)` | `0x0000_0000` (`DK_ID_NONE`) | `1 ..= 1022` (plus final live cycle at `1023`) | **`epoch == 1023` (`DK_EPOCH_MASK`)**: `destroy` sets `retired[w] \|= 1ULL << b0`; slot never reallocates. | `[GuardPaged]` or `[Static]` SoA `DkRegion` (`<= 4,194,304` slots). |
| **`Link<T, @G>` (`DkLink64`)** | 64-bit: `[63:32]=gen (32b)`, `[31:0]=slot (32b)` | `0x0000_0000_0000_0000` (`DK_LINK64_NONE`) | `1 ..= UINT32_MAX - 1` | **`gen == UINT32_MAX` (`DK_GEN64_RETIRED`)**: `destroy` increments up to `UINT32_MAX`; `mint` skips `gens[i] == UINT32_MAX`; `~>` traps (`E_STALE_LINK_DEREF`). | Guard-paged or caller-backed freestanding `DkPool64` / `[Epoch64] region`. |
| **`Link32<T, @G>` (`DkLink32`)** | 32-bit: `[31:16]=gen (16b)`, `[15:0]=slot (16b)` | `0x0000_0000` (`DK_LINK32_NONE`) | `1 ..= UINT16_MAX - 1` | **`gen == UINT16_MAX` (`DK_GEN32_RETIRED`)**: permanently retired at `65,535`. | Caller-backed freestanding `DkPool32` (`@profile(freestanding)`, `<= 65,535` slots). |
| **`Coord32<T, @G>` (`DkCoord32`)** | 32-bit: `0x8000_0000 \| slot` | `0x0000_0000` (`DK_COORD32_NONE`) | Append-only (`destroy` forbidden at type level) | N/A (`destroy` does not exist on `SealedPool`) | Power-of-two `SealedPool<T, Cap2K>` with Spectre-v1 arithmetic index mask `idx & mask & -(idx < count)`. |

---

## 3. Upgrade (b): Second-Class `in` / `inout` Disjoint Syntactic Access-Path Borrow Checker

### 3.1 Second-Class Confinement (`DK-E331` / `E_SECOND_CLASS_ESCAPE`)

Unify Dekker's `ParamMode::{Default, In, Ref, Out, Move}` with Binchkn's `PassMode::{Val, In, InOut, Iso, Secret}`:
- Parameters of composite types (`struct`, `schema`, `region`, `Slice<T>`, `Span<T>`) default to shared non-escaping **`in`** read borrows; exclusive non-escaping place mutation uses **`inout`** (aliased to `ref` / `mut` in `.dk`/`.vd`); affine ownership transfer uses **`move`** / **`iso`**.
- **Storage Confinement Rule (`DK-E331`):** No type marked `in`, `inout`/`ref`, `Span<T>`, `ReadOnlySpan<T>`, or `Arena.Scratch` may appear in a `struct`/`schema` field, `region`/`columns` column, `variant` payload, `const` declaration, generic container argument (`Option<inout T>`, `Result<in T, E>`), closure capture outliving the statement, or function return type (unless explicitly slice-origin-tied in a dedicated pure projection helper).

### 3.2 Exact Prefix-Overlap Judgment (`DK-E332` / `E_ALIAS_OVERLAP`)

Add [`compiler/crates/dekker-dir/src/borrow_paths.rs`](../../../compiler/crates/dekker-dir/src/) modeling every place expression as a canonical syntactic access path:

$$
P = (r, \langle s_0, s_1, \dots, s_{k-1} \rangle), \quad s_i \in \{ \mathsf{Field}(f),\; \mathsf{Col}(c),\; * \}
$$

where $r$ is the root local/parameter binding identifier, $\mathsf{Field}(f)$ is a `struct`/`schema` field projection (`v.x`), $\mathsf{Col}(c)$ is a region column projection (`r[id].PosX` decomposes into $(r, \langle \mathsf{Col}(\text{PosX}), * \rangle)$ because SoA columns occupy disjoint guard-paged memory banks!), and $*$ is a dynamic slot/array index (`arr[i]` $\mapsto (arr, \langle * \rangle)$).

Two paths $P_1 = (r_1, \vec{u})$ and $P_2 = (r_2, \vec{v})$ **overlap** iff:

$$
\mathsf{overlaps}(P_1, P_2) \iff (r_1 = r_2) \;\land\; \forall i < \min(|\vec{u}|, |\vec{v}|),\; \big(u_i = v_i \;\lor\; u_i = * \;\lor\; v_i = *\big)
$$

At every function/method call $f(a_0, \dots, a_{n-1})$ (treating an instance method receiver `recv.m(...)` as slot $0$) and across concurrent `parallel { ... }` / `nursery` branches:
1. For every pair $0 \le i < j < n$, if $\mathsf{exclusive}(\text{mode}_i) \lor \mathsf{exclusive}(\text{mode}_j)$ (where $\mathsf{exclusive}(m) \iff m \in \{\text{inout}, \text{ref}, \text{out}, \text{move}, \text{iso}\}$):
   - If $\mathsf{overlaps}(P(a_i), P(a_j))$, emit **`DK-E332` (`E_ALIAS_OVERLAP`)**.
   - **Consequences:** `swap_axes(inout v.x, inout v.y)` passes ($\mathsf{Field}(x) \neq \mathsf{Field}(y)$); `dot_axis(in v.x, in v.x)` passes (both shared `in`); `step_cols(inout r.PosX, in r.VelX)` passes ($\mathsf{Col}(\text{PosX}) \neq \mathsf{Col}(\text{VelX})$); `collide(inout v, in v.x)` and `Transfer(items, items)` reject with **`DK-E332`**.
2. **`DK-E306` (`E_IMMUT_MUTATION`):** Mutating (`=`, `<-`, `+=`) any `val`/`let`/`const`/`in` root binding, mutating through `h ~> field` when the `@G` pool is borrowed `in`, or passing a non-place temporary or immutable root to an `inout`/`ref` parameter fails closed with **`DK-E306`**.

### 3.3 Certified `restrict` Emission in `dekker-c23`

Port `RestrictProof` from [`backend/crates/primary-ir/src/verify.rs`](../../../backend/crates/primary-ir/src/verify.rs) into `DirFn`:
- Every by-pointer `in` struct/region/slice parameter emits `const T * DK_RESTRICT param`.
- Every by-pointer `inout`/`ref` struct/region/slice parameter emits `T * DK_RESTRICT param`.
- At the entry of every `DirFn` or `foreach` kernel touching a `DkRegion`, bind certified local column pointers (`const double * DK_RESTRICT dk_col_r_VelX = ...;` for `Read`-only columns and `double * DK_RESTRICT dk_col_r_PosX = ...;` for `Write` columns) so Clang, GCC, and MSVC vectorize loops without pointer-aliasing reload penalties.

---

## 4. Upgrade (c): Single-Parser vs. Multi-Frontend Discipline (`v3.0` Ruling #1)

### 4.1 The Syntactic Tension Between ADR 0002 Item 1 and Binchkn `v3.0` Ch. 08

ADR 0002 Item 1 commits Dekker to supporting both `.dk` (classic C-family syntax) and `.bck` (Clean C-Brace syntax) over one shared SoA AST and `DIR`. Meanwhile, Binchkn `v3.0` Ruling #1 ([`08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md`](../../../trials/binchkn/docs/08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md)) proved why Binchkn standalone retired a second parsed C-style `.bckc` flavour:
- In C-family `.dk`, `A < B > (C)` requires arbitrary lookahead (`peek_at(k)`) to disambiguate generic `<T>` from comparison `<` and `>`, and `Ident Ident` at statement start requires backtracking/lookahead to separate prefix-typed variable declarations (`u32 count = 0;`) from expression statements (`Foo(x);`).
- In Clean C-Brace `.bck` (and Verid `.vd`), `[T]` brackets carry all type/unit/brand arguments (`Link[Node @G]`, `f64[m / s]`), keywords (`fn`, `let`, `var`/`mut`, `schema`/`type`, `return`) anchor every statement/declaration in $O(1)$ at `k = 1`, bare `=` is banned in `.bck` (`E_BARE_EQ`), and `;` is banned.

**If `.dk` and `.bck` shared a single combined lexer or recursive-descent parser, `.dk`'s `<T>` and prefix-type productions would immediately reintroduce $k > 1$ ambiguity into `.bck`, violating Constitutional Law I!**

### 4.2 Architectural Resolution: Isolated Stateless Frontends $\to$ Single Canonical SoA `DIR`

```mermaid
flowchart LR
    DK[".dk Source<br/>(Classic C-Family)"] --> F_DK["dekker-front<br/>(Multi-token lookahead .dk parser)"]
    BCK[".bck Source<br/>(Clean C-Brace)"] --> F_BCK["dekker-bck-front<br/>(Strict k=1 LL(1) .bck parser, 0 '<T>' rules)"]
    VD[".vd Source<br/>(Verid Notation)"] --> F_VD["dekker-verid-front<br/>(Strict k=1 LL(1) .vd parser, 0 conflicts)"]

    F_DK --> AST["Canonical Shared SoA AST & DIR<br/>(SourceDialect provenance + unified types/spans)"]
    F_BCK --> AST
    F_VD --> AST

    AST --> FMT["Per-Dialect Authoritative Formatter<br/>(dekker fmt file.dk | file.bck | file.vd)"]
    AST --> VIEW["Checked-AST Dialect Projector<br/>(dekker view --style=classic|clean|verid<br/>dekker fmt --convert=dk|bck|vd)"]
```

1. **Zero Parser Cross-Contamination:** Create [`compiler/crates/dekker-bck-front/`](../../../compiler/crates/) as a standalone zero-dep `#![forbid(unsafe_code)]` crate implementing `Freeze 0.1/0.2` Clean C-Brace lexing and strict $k=1$ `LL(1)` recursive-descent parsing (porting [`trials/binchkn/prototype/bck_ll1.py`](../../../trials/binchkn/prototype/bck_ll1.py)). `dekker-bck-front` has **zero** `peek_at(k > 0)` calls, rejects bare `=` (`DK-E146` / `E_BARE_EQ`), rejects unparenthesized mixed `and`/`or` (`DK-E145` / `E_AMBIGUOUS_BOOL`), and rejects chained comparisons `a < b < c` (`DK-E147` / `E_CHAINED_CMP`).
2. **Dispatch Strictly by File Extension:** `load_target` in `dekker-cli` and `load_package_with_loader` in `dekker-dir::manifest` dispatch `.dk` $\to$ `dekker_front::parse_module`, `.bck` $\to$ `dekker_bck_front::parse_bck_module`, and `.vd` $\to$ `dekker_verid_front::parse_verid_module`. Each produces a canonical `dekker_front::ast::Module` tagged with `SourceDialect`.
3. **AST-Only `view` and `fmt --convert`:**
   - `dekker0 fmt <file>` formats each file **in its native dialect** (`fmt_dk`, `fmt_bck`, `fmt_vd`), satisfying idempotence `fmt(fmt(s)) == fmt(s)`.
   - `dekker0 view --style=classic|clean|verid <file>` and `dekker0 fmt --convert=dk|bck|vd` run **after** parsing and `lower_to_dir` type resolution so `.dk` prefix types, `<T>` generics, and `Id<R>` operations render losslessly to `.bck` `[T]` brackets and `:=`/`<-` bindings without heuristic text rewriting. Semantic preservation is verified by asserting identical lowered `PrimaryModule` / `BcastModule` SHA-256 digests before and after conversion.

---

## 5. Upgrade (d): Three-Layer `secret<T>` Constant-Time Taint & C11 `volatile` Lowering

### 5.1 Layer 1 — Static Source Taint Lattice in `dekker-dir`

Add `KwSecret` (`secret`) to `dekker-front` (and `dekker-bck-front` / `dekker-verid-front`) and wrap secret-qualified types in `Ty::Secret(Box<Ty>)`:
- **Infectiousness:** Any unary/binary arithmetic or bitwise expression (`+%`, `-%`, `*%`, `&`, `|`, `^`, `<<`, `>>`) with at least one `Ty::Secret` operand yields `Ty::Secret`. Note: checked trapping arithmetic (`+`, `-`, `*`) on `secret<T>` is **rejected unless proven trap-free by `dekker-smt` or explicitly wrapping/saturating** (`+%`, `+|`), because data-dependent overflow traps leak secret ranges!
- **`DK-E333` (`E_SECRET_BRANCH`):** Reject `Ty::Secret` in `if`, `while`, `for` condition, `switch`/`match`/`when` scrutinee, short-circuit `&&`/`||`, `??`, `?` early-return, or `must` guard.
- **`DK-E334` (`E_SECRET_INDEX`):** Reject `Ty::Secret` as a slice/array/span index (`buf[s]`), `DkRegion` lookup handle (`r[s]`, `r.Get(s)`), or operand to variable-latency hardware division/remainder (`/`, `%`, `/=`). Constant-time table scans must call `Std.Crypto.CtLookup(table, secretIdx)` (backed by `dk_ct_lookup_u64`).
- **`DK-E335` (`E_SECRET_LEAK`):** Reject implicit coercion from `secret<T>` to public `T`, passing `secret<T>` to `Print*`, `$"{...}"` string interpolation, `[Persistent]`/`[SharedMem]` non-encrypted columns, or `extern` FFI functions unless explicitly unwrapped via `Std.Crypto.Declassify(secretVal)` inside a `[Capability(CryptoDeclassify)]`-gated audit boundary.
- **Constant-Time Builtins:** Expose `CtEq(a, b) -> secret<bool>`, `CtLt(a, b) -> secret<bool>`, and `CtSelect(cond: secret<bool>, ifTrue, ifFalse) -> secret<T>`.

### 5.2 Layer 2 — Strict-C11 `volatile` Value Barriers & Scope-Exit Scrubbing (`dekker-c23` + `poc/dekker_hardening.h`)

Audit of [`poc/dekker_hardening.h`](../../../poc/dekker_hardening.h) vs. [`backend/crates/primary-c11/src/runtime_hdr.rs`](../../../backend/crates/primary-c11/src/runtime_hdr.rs) reveals an important strict-C11 portability detail:
- `poc/dekker_hardening.h` uses GNU empty inline assembly `__asm__ __volatile__("" : "+r"(v) : : );` on Clang/GCC and `volatile uint64_t tmp = v; return tmp;` elsewhere, while `primary_runtime.h` uses pure C11 `volatile uint64_t shield = x; return shield;` (`pkr_ct_barrier_u64`) and `volatile uint8_t*` byte loop (`pkr_secure_zeroize`).
- **Required Hardening Unification:**
  1. Update `poc/dekker_hardening.h` so `dk_ct_barrier_u64` / `dk_ct_barrier_u32` uses `volatile` value laundering under strict `__STRICT_ANSI__` / `-Wpedantic` when GNU extensions are disabled (or keeps `__asm__ __volatile__` which GCC/Clang permit under `-std=c11 -Wpedantic`, verified by a new CI compile test `clang -std=c11 -Wall -Wextra -Wpedantic -Werror poc/test_hardening.c`), and expose compatibility aliases `pkr_ct_barrier_u64` / `pkr_ct_eq_u64` / `pkr_ct_select_u64` / `pkr_secure_zeroize` so `primary-c11` and `dekker-c23` share identical semantics.
  2. Wire [`compiler/crates/dekker-c23/src/lib.rs`](../../../compiler/crates/dekker-c23/src/lib.rs) to emit `#include "dekker_hardening.h"` whenever a module uses `secret<T>`, `[Secret]` columns, `[NoSpeculate]`, or `ConstantTime = true`.
  3. Lower every `CtEq`, `CtLt`, `CtSelect`, and `secret<T>` bitwise mask through `dk_ct_eq_u64` / `dk_ct_lt_u64` / `dk_ct_select_u64` (never C ternary `cond ? a : b`!).
  4. **Automatic Volatile Drop Zeroization:** Emit `dk_secure_zero(&local_secret, sizeof(local_secret));` along **every** lexical exit path (`return`, `?` propagation, `break`, `continue`, normal block close) in `dekker-c23`, and zeroize `[Secret]` region columns inside `dk_region_destroy` and `dk_region_free` before `VirtualFree`/`munmap`.

### 5.3 Layer 3 — Post-Codegen ISA Constant-Time Verifier (`dekker0 verify --ct-isa`)

Before any module with `[ModulePolicy(ConstantTime = true)]` passes Tier-1 native certification (`Phase 5`), `dekker0 verify --ct-isa` disassembles all reachable `[SealLogic]` / `secret`-touching machine functions and fails closed (`DK-P002`) if any instruction is outside the constant-time ISA whitelist (forbidding `DIV`/`IDIV`, `FDIV`, data-dependent `Jcc` on secret flags, and variable-index memory addressing `[base + secret_reg * scale]`).

---

## 6. Upgrade (e): Agent Ergonomics Triad, `@profile` & `@isr`, and 5-Ring `Std`

### 6.1 Agent Ergonomics Triad (`dekker-cli` + `dekker-dir` + `primary-ir`)

1. **`dekker0 outline <file|dekker.toml> [-o out.dki|.bcki|.vdi]`:**
   - Replaces shallow `dekker0 context` skeleton printing with full Pass-3 expanded contract outlines (porting [`backend/crates/primary-ir/src/outline.rs`](../../../backend/crates/primary-ir/src/outline.rs) and `Freeze02SemanticChecker.render_expanded_outline` from [`bck_sema.py`](../../../trials/binchkn/prototype/bck_sema.py)).
   - Always prints: `@profile(...)`, module capability ceiling, `schema`/`struct`/`region` field layouts, **complete transitively inferred `using [...]` / `[Capability(...)]` sets**, inferred `@G` brand parameters, `reads`/`writes` column footprints, `[const restrict]` / `[restrict]` parameter & column proofs, and `@isr(max_stack_bytes, verified_stack_bytes)`.
2. **`dekker0 check --hole-json <file|dekker.toml>`:**
   - Parse `??` (in `.bck`, and in `.dk` primary position when not binary coalesce `lhs ?? rhs` — i.e., prefix/standalone `??` or `todo`) into `Expr::Hole { label: Option<String> }`.
   - Type-checking records expected type $\tau_{\text{expected}}$, enclosing function name, active capabilities, `requires`/`must` dominating predicates, and in-scope locals `(name, type, mode)`, emitting a deterministic JSON report without cascading parse failures.
3. **`dekker0 check --agent-diag <file|dekker.toml>`:**
   - Emits 1-line-per-diagnostic JSONL (`{"code":"DK-E329","alias":"E_BRAND_ESCAPE","dialect":"binchkn","loc":"pool.bck:14:12","msg":"...","fix":"..."}`), minimizing LLM retry context tokens compared to multi-line `rustc`-style snippets.

### 6.2 `@profile` Stratification & `@isr(@vector, @max_stack)` Bare-Metal Enforcement

| `@profile(...)` / `[ModulePolicy(Environment = ...)]` | Allowed Storage & Allocation | Allowed Authority & Concurrency | Error & Entry Contract |
| :--- | :--- | :--- | :--- |
| **`freestanding`** (`Std.Env.Freestanding`) | Caller-provided `[Static]` / `[PowerOfTwo]` slabs & fixed stack only (`NoDynamicGrowth = true` forced; `Arena.Scratch` VM reserve & `[Resizable]` banned). | `@tail` vtable capabilities + `[Capability(Mmio \| UnsafeHw)]`; OS `Fs`/`Net`/threads banned. | Fallible `T ! PoolFull` / `T ! AllocErr`; supports `[Isr(Vector, MaxStackBytes)]`. |
| **`systems`** (`Std.Env.Sys` — default) | Guard-paged `DkRegion`, caller-provided slabs, bounded `Arena.Scratch`, `Link<T, @G>`. | Explicit `[Capability(Fs, Net, Clock, ...)]` / `using [...]`; deterministic column-parallel `parallel` & `pipeline`. | Explicit `T ! E` (`E_UNUSED_RESULT` / `DK-E340` on ignored `T ! E` or `T?`). |
| **`app`** (`Std.Env.App`) | Auto-`[Resizable]` VA-bounded regions + turn-scoped scratch arenas. | Structured concurrency + `Std.Env.App` capability root attenuation in `Main(AppEnv env)`. | Ergonomic `T ! AppErr` propagation. |
| **`script`** (`Std.Env.Script`) | Optional `namespace`/`module` header; script-lifetime arena. | `Main` parameters derive CLI `--flags` and attenuated `ReadFile`/`WriteDir` handles. | Direct `dekker0 run script.dk` execution. |

- **`DK-E338` (`E_ISR_VIOLATION`):** Functions annotated `[Isr(Vector = V, MaxStackBytes = B)]` (or `@isr(@vector V, @max_stack B)`) fail closed if:
  1. Static call-graph stack frame sum (`dekker_smt::budget::analyze` / `primary_ir` fixed-point stack estimator) exceeds `B` bytes, or recursion exists in the ISR call cone;
  2. Body or transitive callee allocates `Arena.Scratch`, touches a `[Resizable]` region, enters `parallel`/`pipeline`, or runs an unbounded `while` loop without a static bound;
  3. Body or transitive callee invokes any capability not marked both `@tail` (tail-resumptive zero-frame vtable) and `isr_safe = true` (e.g. `Mmio` and `Clock.now_cyc` allowed; `Fs`, `Net`, `Telemetry` rejected).

### 6.3 Five-Ring Zero-Ambient `Std` & Hardware-Backed Durability Typestates

Reorganize and extend [`std/`](../../../std/) into five concentric capability rings enforcing Constitutional Laws V, VII, and VIII:

| Ring | Package Path(s) | Authority Ceiling | Key Types & `v3.0` Upgrades |
| :---: | :--- | :--- | :--- |
| **Ring 0** | [`std/core/`](../../../std/core/dekker.toml) | `ForbidCapabilities = [Fs, Net, Clock, Rng]` (`Mmio`/`Ffi` isolated in `std/core/hw`) | Fixed scalars, SI/IEC/currency `unit` defs, `Option`, `T ! E`, `Span`/`Slice`, 23-byte inline SSO `SmallStr`, endian wire readers (`ReadBeU32`, `ReadLeU64`), lock-free `SpscRing<T, Cap2K>`, nullable `CPtr<T>?` FFI boundary guards. |
| **Ring 1** | [`std/math_dekker/`](../../../std/math_dekker/dekker.toml) + new `std/crypto/` | `using []` (100% pure & deterministic) | Strict IEEE-754 `dekker_math.dk`, `@Frame`-branded affine geometry (`Point3<@F>`, `Rotor3<@F>`), remainder-exact `Conserved<u64[Unit]>` (`split_conserved`), constant-time `secret<T>` BLAKE3, ChaCha20-Poly1305, Ed25519. |
| **Ring 2** | [`std/collections/`](../../../std/collections/dekker.toml) + [`std/formats/`](../../../std/formats/dekker.toml) | `using []`; caller-provided slabs/arenas only; **zero OS/MMU** | Fallible constructors (`WithSlab(...) -> Collection ! AllocErr`, `TryMint(...) -> Link<T, @G> ! PoolFull`), `Pool64`, `SealedPool`, `SwissMap`, linear-time Thompson `Regex`, zero-copy `json.dk`/`toml.dk`/`cli.dk`. |
| **Ring 3** | New `std/sys/` + `poc/dekker_fs_durable.h` | Explicit OCap handle values (`ReadFile`, `WriteDir`, `MonoClock`, `NetEndpoint`) | Branded clocks (`Instant<@Mono \| @Tai \| @Utc>`), Sans-I/O state machines, bounded `Channel`, and **`DurableFile` protocol (`@Volatile -> @Flushed -> @Anchored`)** where transitions exist *only* on `FsyncFile(move f)` (`fsync` / `FlushFileBuffers`) and `AtomicRenameAndFsyncDir(move f, name)` (`rename` + parent directory `fsync`)! |
| **Ring 4** | [`std/autodiff/`](../../../std/autodiff/dekker.toml) + [`std/crdt/`](../../../std/crdt/dekker.toml) + new `std/dst/` | Pure / simulated replay (`simulate`) | Reverse-mode `[Diff]` autodiff, verified join-semilattice CRDTs, deterministic simulation testing (`Dst`), `DmaTicket<@Pinned>`, and lossless `migrate region` `drop_to_residual` preservation (`DK-E323`). |

---

## 7. Exact File-by-File Implementation Matrix & Acceptance Tests

| Subsystem | Exact Target Files | New / Updated Diagnostic Codes | Required Acceptance Tests |
| :--- | :--- | :--- | :--- |
| **Handle Forgery & `@G` Branded Pools** | [`compiler/crates/dekker-dir/src/check.rs`](../../../compiler/crates/dekker-dir/src/check.rs)<br>[`compiler/crates/dekker-front/src/diag.rs`](../../../compiler/crates/dekker-front/src/diag.rs)<br>[`poc/dekker_region.h`](../../../poc/dekker_region.h)<br>[`dekker1/src/dir.dk`](../../../dekker1/src/dir.dk) | `DK-E328` (`E_LINK_FORGERY`)<br>`DK-E329` (`E_BRAND_ESCAPE`)<br>`DK-E330` (`E_BRAND_MISMATCH`)<br>`DK-E337` (`E_DEAD_POOL_DEREF`) | `tests/conformance/compile_fail/{e328_id_from_int.dk, e329_brand_escape_return.dk, e329_brand_escape_outer_var.dk, e330_cross_pool_get.dk, e337_dead_pool_deref.dk}` + C unit test in `poc/` driving `DkId` past `1023` destroys and `DkLink64`/`DkLink32` at `MAX - 1 -> MAX` tombstone retirement. |
| **Second-Class `in`/`inout` Borrow Paths & `restrict`** | New `compiler/crates/dekker-dir/src/borrow_paths.rs`<br>[`compiler/crates/dekker-dir/src/lib.rs`](../../../compiler/crates/dekker-dir/src/lib.rs)<br>[`compiler/crates/dekker-c23/src/lib.rs`](../../../compiler/crates/dekker-c23/src/lib.rs) | `DK-E331` (`E_SECOND_CLASS_ESCAPE`)<br>`DK-E332` (`E_ALIAS_OVERLAP`)<br>`DK-E306` (`E_IMMUT_MUTATION`) | `compile_fail/{e331_struct_stores_inout.dk, e332_overlap_whole_and_field.dk, e306_inout_immut_local.dk}` + `pass/disjoint_struct_fields_and_soa_cols.dk` verifying emitted `const ... * DK_RESTRICT` pointers compile clean under `-std=c11 -Werror`. |
| **Isolated `.bck` `k=1` `LL(1)` Frontend & Views** | New `compiler/crates/dekker-bck-front/src/{lib.rs,lexer.rs,parser.rs,fmt_bck.rs}`<br>[`compiler/crates/dekker-dir/src/fmt.rs`](../../../compiler/crates/dekker-dir/src/fmt.rs)<br>[`compiler/crates/dekker-cli/src/main.rs`](../../../compiler/crates/dekker-cli/src/main.rs) | `DK-E146` (`E_BARE_EQ`)<br>`DK-E147` (`E_CHAINED_CMP`)<br>`DK-E145` (`E_AMBIGUOUS_BOOL`) | 100% of `trials/binchkn/rosetta/01..07.bck` + 16 `test_bck_sema.py` traps ported to `tests/conformance/binchkn/`; round-trip test `dekker0 fmt --convert=bck` $\leftrightarrow$ `--convert=dk` asserting identical `PrimaryModule` SHA-256. |
| **3-Layer `secret<T>` & C11 Volatile Lowering** | [`compiler/crates/dekker-front/src/lexer.rs`](../../../compiler/crates/dekker-front/src/lexer.rs)<br>[`compiler/crates/dekker-dir/src/check.rs`](../../../compiler/crates/dekker-dir/src/check.rs)<br>[`compiler/crates/dekker-c23/src/lib.rs`](../../../compiler/crates/dekker-c23/src/lib.rs)<br>[`poc/dekker_hardening.h`](../../../poc/dekker_hardening.h) | `DK-E333` (`E_SECRET_BRANCH`)<br>`DK-E334` (`E_SECRET_INDEX`)<br>`DK-E335` (`E_SECRET_LEAK`)<br>`DK-P002` (`E_CT_ISA_VIOLATION`) | `compile_fail/{e333_secret_if.dk, e334_secret_slice_idx.dk, e335_secret_print.dk}` + `run_output/secret_mac_zeroize.dk` inspecting generated C for `#include "dekker_hardening.h"`, `dk_ct_select_u64`, and `dk_secure_zero` on both `ok` and `?`-error returns. |
| **Agent Triad, `@profile`/`@isr`, & 5-Ring `Std`** | [`compiler/crates/dekker-cli/src/main.rs`](../../../compiler/crates/dekker-cli/src/main.rs)<br>[`compiler/crates/dekker-smt/src/budget.rs`](../../../compiler/crates/dekker-smt/src/budget.rs)<br>New `poc/dekker_fs_durable.h` & `std/{crypto,sys,dst}/`<br>[`dekker1/src/main.dk`](../../../dekker1/src/main.dk) | `DK-E338` (`E_ISR_VIOLATION`)<br>`DK-E340` (`E_UNUSED_RESULT`)<br>`DK-E323` (`drop_to_residual` migration check) | CLI integration tests in `dekker-cli` verifying `dekker0 outline` (`.dki`/`.bcki`), `--hole-json`, `--agent-diag` JSONL, `[Isr(Vector=3, MaxStackBytes=64)]` overflow rejection (`DK-E338`), `SwissMap` fallible `AllocErr` handling, and `@Volatile -> @Flushed -> @Anchored` typestate failure when `FsyncFile` is skipped (`DK-E317`). |
