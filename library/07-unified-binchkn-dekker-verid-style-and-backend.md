# Volume 7 — Unified Epistemic & Engineering Style, Cross-Language Memory/Capability Synthesis, Shared Primary Backend & Binchkn v3.0 Archive Ledger

> **PL Research & Dekker Baseline Suite:** [00 Master Atlas](./00-master-research-atlas-and-dekker-roadmap.md) · [01a Top 50 (#1–17)](./01a-top50-languages-01-to-17.md) · [01b Top 50 (#18–34)](./01b-top50-languages-18-to-34.md) · [01c Top 50 (#35–50)](./01c-top50-languages-35-to-50.md) · [02 Top 20 C-Like & Systems](./02-top20-clike-and-frontier-systems.md) · [03 Syntax Statistics (66 Langs)](./03-statistical-syntax-analysis-66-languages.md) · [04 Empirical & Cognitive Studies](./04-empirical-studies-cognition-and-theories.md) · [05 Clean Code & Next Paradigms](./05-clean-code-deconstructed-and-dekker-audit.md) · [06 Clean-Slate `Verid` Synthesis](./06-first-principles-clean-slate-language-verid.md) · **07 Unified Style & Primary Backend**

> *Volume 7 — Unified four-tier epistemic candor ledger, twelve constitutional laws, clean-room `#![forbid(unsafe_code)]` Rust Stage-0 engineering discipline, Binchkn `Freeze 0.2` + `Verid` handle/borrow/stdlib/agent cross-pollination into Dekker, specification of the shared 3-language middle-end & dual C11/`BCAST` backend ([`../backend/`](https://github.com/SamKeightley/dekker/tree/main/backend))), and the complete Binchkn v3.0 pre-archive manifest ([`../trials/binchkn/`](https://github.com/SamKeightley/dekker/tree/main/binchkn))).*

> [!IMPORTANT]
> **Architectural Convergence Charter:** Three sibling compiler efforts now inhabit this monorepo under strict modular boundaries: **Dekker (`.dk`)** in [`../compiler/`](https://github.com/SamKeightley/dekker/tree/main/dekker/compiler)) and [`../dekker1/`](https://github.com/SamKeightley/dekker/tree/main/dekker/dekker1)) (C#/C23-familiar systems language with guard-paged SoA `region`s, `(R, W, S)` column effects, capabilities, and fail-closed SMT proofs), **Binchkn v3.0 (`.bck`)** in [`../trials/binchkn/`](https://github.com/SamKeightley/dekker/tree/main/binchkn)) (single-surface Clean C-Brace $k=1$ `LL(1)` testbed proving unforgeable branded `Link[T @G]` pools, second-class `in`/`inout` access-path borrows, 5-Ring freestanding/OCap stdlib contracts, and `.bcki` outlines), and **Verid (`.vd`)** in [`../trials/verid/`](https://github.com/SamKeightley/dekker/tree/main/verid)) (zero-C-bias clean-slate $k=1$ `LL(1)` synthesis from [Volume 6](./06-first-principles-clean-slate-language-verid.md)). This volume codifies their **shared epistemic and Rust engineering style**, graduates Binchkn `Freeze 0.2` and `Verid` semantic laws to close open gaps in Dekker, defines the **shared 3-language Primary Backend ([`../backend/`](https://github.com/SamKeightley/dekker/tree/main/backend)))**, and records the **complete Binchkn v3.0 preservation manifest** prior to archiving the standalone `Binchkn` GitHub repository.

---

## 1. The Unified Engineering & Epistemic Style Across Dekker, Binchkn v3.0 & Verid

Rapid language design laboratories routinely fail from two coupled pathologies: **epistemic drift** (describing paper IRs, heuristic survey weights, or unbuilt machine ABIs in the indicative present tense as if already measured on running silicon) and **substrate entropy** (pulling external crates, `unsafe` shortcuts, or non-deterministic hash tables into bootstrap compilers). Across Dekker, Binchkn v3.0, Verid, and [`../backend/`](https://github.com/SamKeightley/dekker/tree/main/backend)), both failure modes are permanently barred by adopting Binchkn v3.0's **Four-Tier Epistemic Candor Ledger**, **Twelve Constitutional Laws**, and **Zero-Dependency Deterministic Rust Stage-0 Architecture**.

### 1.1 The Four-Tier Epistemic Candor Ledger

Every technical document, specification chapter, benchmark table, CLI diagnostic, and commit across [`../compiler/`](https://github.com/SamKeightley/dekker/tree/main/dekker/compiler)), [`../trials/binchkn/`](https://github.com/SamKeightley/dekker/tree/main/binchkn)), [`../trials/verid/`](https://github.com/SamKeightley/dekker/tree/main/verid)), and [`../backend/`](https://github.com/SamKeightley/dekker/tree/main/backend)) must classify claims strictly into four non-overlapping epistemic tiers (originating in ``../trials/binchkn/docs/00-STATUS-AND-FREEZE-RECONCILIATION.md`` (`./binchkn-monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md`)):

| Epistemic Tier | Normative Definition & Evidence Requirement | Dekker (`.dk`) Live Classification | Binchkn v3.0 (`.bck`) Live Classification | Verid (`.vd`) & Shared `../backend/` Classification |
| :--- | :--- | :--- | :--- | :--- |
| **Tier 1: Implemented & Tested** | Executable code present in the repository today and verified by automated positive conformance + negative trap tests in CI. | `dekker0` Stage-0 Rust frontend/checker/QF-SMT/Tier-2 C23 emitter (**M1 Partial**); `dekker1` native `.dk` self-host (**M2 Partial**, tracked parity gaps); Tier-1 x86-64 integer demo subset (**M3 Partial**); `poc/` guard-paged C11 runtime. | `Freeze 0.1` $k=1$ `LL(1)` parser (`prototype/bck_ll1.py`), `.bcki` outliner, `??` hole JSON, `--agent-diag`, plus **`Freeze 0.2` 3-pass semantic verifier** in Python (`prototype/bck_sema.py`) & `#![forbid(unsafe_code)]` Rust (`checker/`) passing `23 / 23` Rosetta + trap tests. | `Verid` `0`-conflict $k=1$ `LL(1)` grammar & parser (`../trials/verid/prototype/verid_ll1.py`, `5` Rosetta `.vd` programs) + `verid0` Stage-0 Rust compiler (`../trials/verid/compiler/`) + `../backend/` (`primary-ir`, `primary-c11`, `primary-bcast`, `tri-bridge`). |
| **Tier 2: Specified Paper Law** | Complete formal syntax, typing judgments, and operational semantics written and reconciled against baseline specs, ready for immediate implementation without open contradictions. | Closing integer-to-`Id<R>` handle forgery via `@G` brands; `.OkOr(Err)` `6 -> 3` WM chunk reduction; `secret<T>` volatile C lowering; `.dmeta` Contract Merkle SemVer (`Tier A1–A7` in [Volume 00](./00-master-research-atlas-and-dekker-roadmap.md)). | Saturating `u32::MAX` / `u16::MAX` C11 pool runtime; 5-Ring `bck.*` freestanding/OS library boundary (Rings `0`–`3` with fallible `T ! AllocErr` & real `fsync` typestates); quarantined `extern "C"` wrapper rules. | Unified 3-language lowering contracts across `.dk`, `.bck`, and `.vd` into `primary-ir`, certified `restrict` + `alignas(64)` C11 emission, and `Stage-A C11 == Stage-B BCAST` differential equivalence invariants. |
| **Tier 3: Long-Horizon Research Hypothesis** | Falsifiable architectural or algorithmic proposals kept strictly *decoupled* from fast core typechecking until benchmarked against the working Stage-A C11 baseline. | **M4 (`v1.0.0` native self-compile — currently Blocked)**; declarative cross-region `[References]` / `[UniqueIndex]` slabs; inline `metamorphic` + seeded capability DST handlers; graded `StackBytes`/`WorkGrade` coeffects. | Direct native x86-64/ARM64 emission from `16-byte BCAST` RVSDG (`H1` Carry-Flag `CF=1` ABI, `H2` loop fusion, `H3` clobber masks, `H4` Size-Class dedup, `H5` direct ELF/PE emission); backend CT ISA disassembly whitelist; Diachronic `morph` residuals; Tarjan/Lyapunov flow; 1-bit `fork` CEGIS; `Flavour C` read-only view. | Hardware SIMT/DMA `@schedule` lowering, link-time `.bck_abi` ELF/PE section verification, and multiparty choreographic deadlock projection. |
| **Tier 4: Retracted / Re-Scoped Overclaims** | Earlier draft claims, proxy measurements, or overbroad phrasing publicly corrected and barred from re-entering documentation or prompts. | Never describe Dekker M1–M3 as a finished `"production systems compiler"` or claim M4 native self-hosting works today; quarantine legacy `plane` C comments without imitating them in `.dk`. | Retracted `"beating hand-written assembly"`, unmeasured `500k–1.5M LOC/s` & `4–24 KiB` numbers, `"~91% agent token savings"`, `"memory safety without a borrow checker"` (renamed **Second-Class Access-Path Borrow Checker**), `"language-wide Spectre immunity"` (narrowed to per-load `AND`-mask on sealed $2^k$ `Coord32` slabs), and `"51/200 OCap languages"` (split OCap vs. domain DSLs). | Retracted any claim that a single surface grammar simultaneously optimizes zero-prior cognitive chunking (`Verid`) and C#/C familiarity (`Dekker`)—hence preserving distinct frontends lowering to one shared `../backend/`. |

---

### 1.2 The Twelve Constitutional Laws — Shared Tri-Language Governance

Originally formulated in ``../trials/binchkn/docs/22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md`` (`./binchkn-monographs/22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md`) to eliminate contradictions across syntax, memory, capabilities, and agent tooling, the **Twelve Constitutional Laws** now govern Dekker, Binchkn, Verid, and [`../backend/`](https://github.com/SamKeightley/dekker/tree/main/backend)) jointly:

| Law | Constitutional Principle | Shared Normative Rule | Enforcement Across Dekker (`.dk`), Binchkn (`.bck`), Verid (`.vd`) & `../backend/` |
| :-: | :--- | :--- | :--- |
| **I** | **Single Canonical $O(N)$ Decidable Surface per Language** | Each language parses **one** authoritative UTF-8 grammar in linear $O(N)$ time with zero symbol-table feedback loops (`typedef` hacks banned) and one zero-config formatter. Alternative skins exist strictly as non-parsed read-only views. | `.bck` Clean C-Brace $k=1$ `LL(1)` (`bck view --c-style` view-only); `.vd` `0`-conflict $k=1$ `LL(1)`; `.dk` deterministic `dekker fmt` surface with zero macros (`DK-T008`). |
| **II** | **No Undefined Behavior in Safe Code** | Every safe construct is mathematically total or deterministically checked at runtime unless statically discharged by proof. Signed/unsigned `+`, `-`, `*` check overflow (`+%`/`+|` explicit); slice accesses check bounds; loops use structured `break`/`continue` (`E_LOOP_CTRL`). | Enforced identically in `dekker-dir`/`dekker-smt`, `bck-freeze02-sema`, `verid0`, and `primary-c11` (`-fno-strict-aliasing -fwrapv`, explicit checked arithmetic helpers). |
| **III** | **Second-Class Borrow Exclusivity** | Non-escaping parameter borrows (`in`, `inout` / `ref`) are **second-class**—forbidden inside structs, sum variants, containers, or cross-frame returns (`E_SECOND_CLASS_ESCAPE`)—and checked for pairwise disjoint syntactic access paths at every call site (`E_ALIAS_OVERLAP`). | Eliminates viral `'a` lifetime annotations across `.dk`, `.bck`, and `.vd` while certifying `restrict` pointer emission in `primary-c11`. |
| **IV** | **Unforgeable Branded Generational Handles** | Pool/region handles (`Link[T @G]` / `Id<R @G>`) carry `(slot, gen)` + rank-2 existential pool brand `@G`, reject integer casts (`E_LINK_FORGERY`), reject pool outliving (`E_BRAND_ESCAPE`), retire slots permanently at `u32::MAX`/`u16::MAX`, **trap deterministically** on stale direct deref (`~>` / `r[id]`), and return `Option` on `get`. | Closes Dekker's open integer-to-handle forgery & cross-pool gap; enforced uniformly in `bck-freeze02-sema`, `verid0`, `primary-ir`, and `dekker-dir`. |
| **V** | **Zero Ambient Authority** | No safe runtime function, standard-library ring, third-party package, or `comptime`/`const` evaluator may touch files, sockets, clocks, entropy, environment variables, or MMIO without an explicit capability contract (`E_CAP_ESCALATION`). | Dekker `[ModulePolicy]` + `[Capability]` + `dekker.toml` ceilings; Binchkn `using [...]`; Verid `cap [...]`; verified in `primary-ir` call-graph fixed point. |
| **VI** | **Expanded Boundary Contract Sufficiency** | Even when module headers compress capability ceilings or linear brand pass-through inside source files, boundary outline tools must emit the **complete inferred capabilities, `@Brand`/`@G` parameters, physical `[units]`, typestates, and contracts** on every signature. | `bck outline` (`.bcki`), `verid0 outline` (`.vdi`), and `dekker context` allow humans and AI agents to verify callers without reading callee bodies. |
| **VII** | **Fallible & Freestanding-First Storage** | Core, math, and data-structure libraries (`Rings 0–2`) require **zero OS, zero MMU, and zero global heap**, operating over caller-provided slabs/regions with explicit fallible `T ! AllocErr` / `T ! PoolFull` returns. | Unifies bare-metal `@isr` firmware, guard-paged OS services, and deterministic test harnesses on the exact same collection primitives. |
| **VIII** | **Real Physical Barriers Behind Typestates** | Crash-consistency durability typestates (`@Volatile -> @Flushed -> @Anchored`) and async hardware DMA pins (`@Pinned`) may advance **only** across real OS/hardware synchronization barriers (`fsync` + parent-dir `fsync`, hardware completion rings). | Prevents "type-level theater" where phantom tags advance without physical persistence or DMA quiescence. |
| **IX** | **End-to-End `secret` Constant-Time Discipline** | `secret` values forbid source-level branching, loop bounds, or array indexing (`E_SECRET_BRANCH`), emit volatile value barriers and volatile scope-exit zeroization in C11, and require backend ISA disassembly verification before claiming machine-level constant-time execution. | Source taint gate live across frontends and `primary-ir`; volatile barrier lowering in `primary-c11`; native CT ISA whitelist tracked honestly under Tier 3. |
| **X** | **Fast Decidable Modular Core Checking** | Baseline `check` stays strictly function-local and polynomial (`QF_BV + QF_LIA + QF_UF` / linear intervals, Abelian `[units]`, access paths, call-graph capability propagation). Whole-program Tarjan/Lyapunov flow, *Mariposa* fuzzing, and CEGIS mutant synthesis stay in separate opt-in tools. | Prevents the Dafny/Verus quantifier-instantiation cliff and Swift/TypeScript exponential typechecker stalls. |
| **XI** | **Residual-Preserving Schema Evolution** | Any schema migration / `morph` pass must preserve unknown or dropped fields in explicit residual byte columns (`drop_to_residual`) so rolling back and forward (`v2 -> v1 -> v2`) never silently destroys persisted user data. | Governs wire codecs in Ring 2 (`Codec`) and long-horizon `DIACHRONIC` RVSDG research nodes in `primary-bcast`. |
| **XII** | **Epistemic Candor & Four-Gate Graduation** | Heuristic weights, regex subword proxies (`BPE_SUBWORD_RE`), and unbuilt Stage-B hypotheses must never be reported as measured compiler facts. Experimental features graduate into core Dekker only after passing all 4 Graduation Gates (+ Dekker's 8-Gate Change Rubric). | Enforced by the Four-Tier Ledger (Section 1.1), negative trap corpora, and differential `primary-c11` vs. `primary-bcast` tests. |

---

### 1.3 Unified Clean-Room Stage-0 Rust Engineering Architecture

All four Rust workspaces in the monorepo obey the exact same clean-room systems engineering discipline so bootstrap builds remain fast, auditable, supply-chain immune, and bit-for-bit reproducible on Windows, Linux, and macOS:

```mermaid
flowchart LR
    subgraph Frontends["Clean-Room Stage-0 Rust Frontends & Checkers"]
        DK0["../compiler/<br/>dekker0 (dekker-front, dekker-dir,<br/>dekker-smt, dekker-c23, dekker-cli)"]
        BCK0["../trials/binchkn/checker/<br/>bck-freeze02-sema<br/>(3-pass Freeze 0.2 verifier)"]
        VD0["../trials/verid/compiler/<br/>verid0<br/>(k=1 LL(1) + modular checker)"]
    end

    subgraph SharedBackend["../backend/ — Shared Primary Backend Workspace"]
        TB["tri-bridge<br/>(.dk / .bck / .vd normalizer)"]
        PIR["primary-ir<br/>(Typed ModuleIR + Constitutional Verifier)"]
        PC11["primary-c11<br/>(Stage-A Boring Freestanding C11)"]
        PBCAST["primary-bcast<br/>(Stage-B 16-Byte BCAST RVSDG)"]
    end

    DK0 --> TB
    BCK0 --> TB
    VD0 --> TB
    TB --> PIR
    PIR --> PC11
    PIR --> PBCAST
```

| Engineering Invariant | Concrete Enforcement Rule Across `../compiler/`, `../trials/binchkn/checker/`, `../trials/verid/compiler/` & `../backend/` | Architectural Payoff |
| :--- | :--- | :--- |
| **1. Zero External Crates** | `[dependencies]` is strictly **empty** in every Stage-0 `Cargo.toml` (standalone `../compiler/fuzz/` excluded). Hashing (SHA-256), lexing, `LL(1)`/RD parsing, unit unification, `QF_BV`/`QF_LIA` solving, JSONL serialization, C11 emission, and 16-byte `BCAST` encoding use `std` only. | Zero Cargo supply-chain attack surface (`build.rs` / `proc_macro` exploits impossible), sub-5-second clean workspace builds, permanent MSRV stability. |
| **2. `#![forbid(unsafe_code)]`** | Enforced at both crate root (`#![forbid(unsafe_code)]`) and workspace `[lints.rust] unsafe_code = "forbid"`. Arena/graph structures inside the compiler use typed `u32` newtype indices into `Vec` columns—mirroring Dekker/Binchkn SoA philosophy inside the host Rust code itself. | Eliminates host memory-corruption bugs in the bootstrap compiler and verifier passes. |
| **3. `clippy::pedantic` Cleanliness** | `[lints.clippy] all = "warn"`, `pedantic = "warn"`, gated with `-D warnings` in CI (`#[must_use]` on pure combinators, exhaustive `match` over AST/IR enums, zero silent integer truncations). | Catches unhandled diagnostic arms, accidental clones, and lossy numeric casts during IR lowering. |
| **4. Deterministic `BTreeMap` / `BTreeSet` Collections** | Randomized `HashMap` and `HashSet` iteration over symbol tables, capability sets (`using [...]`), unit exponent vectors (`UnitVec(BTreeMap<String, i32>)`), `.dmeta` hashes, or emitted C declarations is **forbidden**. Every map/set uses `BTreeMap` / `BTreeSet` or insertion-ordered `Vec` arenas. | Guarantees bit-exact deterministic output across OSes, threads, and bootstrap stages (`dekker2.c == dekker3.c`, deterministic `.bcki`/`.vdi`, deterministic `BCAST` byte streams). |
| **5. Strict LF (`\n`) Byte Discipline** | Emitted `.c`, `.h`, `.bcki`, `.vdi`, `AGENTS.dekker.md`, and diagnostic JSONL streams write `\n` (`0x0A`) unconditionally regardless of host OS (`\r\n` banned by `.gitattributes` and CI byte checks). | Prevents cross-platform SHA-256/Merkle hash drift on Windows vs. POSIX runners. |
| **6. Three-Pass Polynomial Modular Architecture** | Every semantic verifier separates **Pass 1** (top-level headers, brand lifting, `E_SECOND_CLASS_ESCAPE` storage audit), **Pass 2** (function-local body checking for handles, `@G` depth, disjoint paths, `iso` moves, `[units]`, `secret` taint), and **Pass 3** (intra-module fixed-point capability propagation & expanded outline rendering). | Linear-time modular checking per file with complete forward-reference visibility and zero whole-program solver loops. |

---

## 2. Cross-Pollination: Closing Dekker Gaps With Binchkn `Freeze 0.2` & `Verid` Laws

Quarantining Binchkn (`../trials/binchkn/`) and Verid (`../trials/verid/`) as small, clean-slate formal testbeds paid immediate dividends: both trials isolated subtle soundness and ergonomic holes in Dekker without destabilizing `dekker0` or `dekker1`. Four battle-tested mechanisms now graduate across the tri-language boundary.

### 2.1 Closing Dekker's Handle-Forgery & Pool-Outliving Gap (`Link[T @G]` / `Id<R @G>`)

#### The Open Vulnerability Identified in Binchkn v3.0 Chapter 10
Dekker replaces heap pointers with 32-bit generational handles (`Id<R>`) indexing guard-paged SoA `region` slabs. However, as candidly documented in ``../trials/binchkn/docs/10-DEKKER-BINCHKN-OMNI-AND-THE-MISSING-HORIZON.md`` (`./binchkn-monographs/10-DEKKER-BINCHKN-OMNI-AND-THE-MISSING-HORIZON.md`), three temporal/identity gaps remained open if handles are treated merely as wrapper structs or integer-convertible IDs:
1. **Integer-to-Handle Forgery:** Permitting `Id<Node>(42)` or `raw_u32 as Id<Node>` allows safe code to synthesize an arbitrary `(slot, epoch)` pair that happens to collide with a live row's current generation—bypassing capability isolation (`IDOR` inside a shared region).
2. **Cross-Pool & Outlived-Pool Confusion:** When a program instantiates two distinct instances of the same region schema (`regionA` and `regionB` of `TaskNode`), or stores an `Id<TaskNode>` in an outer variable after a scoped region tears down, an unbranded `Id<TaskNode>` type cannot statically distinguish `regionA` from `regionB` or reject escaping handles at compile time.
3. **Generation Counter Wrap-Around ABA:** If a narrow 10-bit or 16-bit generation counter wraps modulo $2^k$ back to `1` under sustained churn, a long-held stale handle aliases a newly minted row silently.

#### The Reconciled `Freeze 0.2` Solution: Unforgeable Branded Generational Handles

Adopting Binchkn's **Constitutional Law IV** (``../trials/binchkn/docs/02-MEMORY-AND-SECURITY-LS-UCA.md`` (`./binchkn-monographs/02-MEMORY-AND-SECURITY-LS-UCA.md`) and ``../trials/binchkn/docs/23-FREEZE-02-SEMANTIC-CHECKER-PASS.md`` (`./binchkn-monographs/23-FREEZE-02-SEMANTIC-CHECKER-PASS.md`)) closes all three holes permanently without adding tracing GC, reference counting, or first-class Rust lifetimes:

1. **Opaque Nominal Capability Layout (`Link[T @G]` / `Id<R @G>`):**
   - **Standard 64-Bit Handle (`Link[T @G]`):** Packs `(slot: u32, gen: u32)` where live generations satisfy `gen >= 1`. Generation `0` is permanently reserved as the invalid sentinel so optional handles (`Link[T @G]?` / `Option[Id<R @G>]`) enjoy a zero-byte niche representation (`sizeof(Link[T @G]?) == sizeof(Link[T @G])`).
   - **Compact 32-Bit Freestanding Handle (`Link32[T @G]` / Dekker 32-Bit `Id<R @G>`):** Bounded `@max_slots(65535)` freestanding topologies pack `(slot: u16, gen: u16)` (or Dekker's `22-bit slot + 10-bit retiring epoch`), preserving cache-dense 4-byte graph edges in L1-resident ECS and ISR tables.
2. **Zero Integer Forgery (`E_LINK_FORGERY`):**
   - `Link[T @G]` / `Id<R @G>` has **no public struct constructor, no integer literal coercion, no `as` numeric cast, no `.as_link()` helper, and no `handle == int` equality operator** in safe code. Any attempt raises `E_LINK_FORGERY`.
   - The **sole safe constructor** is `pool.mint(init_val) -> Link[T @G] ! PoolFull` (Dekker `region.Create(...) -> Id<R @G> ! RegionFull`), guaranteeing every handle in safe execution originates from a live `@G` instance with `slot < cap` and `gen >= 1`.
3. **Rank-2 Existential `@G` Pool-Scope Confinement (`E_BRAND_ESCAPE`, `E_BRAND_MISMATCH`, `E_DEAD_POOL_DEREF`):**
   - Opening a scoped mutable pool/region (`topology pool of TaskNode { ... }` at lexical block depth $d_{\text{pool}}$) introduces a fresh rank-2 skolem brand $\widehat{G}_{\text{pool}}$ recorded at depth $\Delta(\widehat{G}_{\text{pool}}) = d_{\text{pool}}$ (inspired by Haskell `ST s` and Rust `GhostCell`, without requiring lifetime syntax on non-pool code).
   - **Escape Judgment:** Any assignment `target <- expr` or `return expr` (where `return` has target depth $d_{\text{target}} = 0$) whose value type mentions $\widehat{G}_{\text{pool}}$ must satisfy:
     $$d_{\text{target}} \ge \Delta(\widehat{G}_{\text{pool}})$$
     Violating $d_{\text{target}} \ge \Delta(\widehat{G}_{\text{pool}})$ fails closed at compile time with **`E_BRAND_ESCAPE`**.
   - **Identity & Liveness Judgment:** Passing `Link[TaskNode @G1]` to a method or field expecting `Link[TaskNode @G2]` fails unification with **`E_BRAND_MISMATCH`** ($\widehat{G}_1 \neq \widehat{G}_2$). Dereferencing `h ~> field` when no live pool carrying $\widehat{G}$ is in scope raises **`E_DEAD_POOL_DEREF`**.
4. **Saturating Tombstone Retirement (Zero Wrap-Around ABA):**
   - Calling `pool.destroy(h) -> T ! StaleLink` checks `h.slot < pool.cap && pool.gens[h.slot] == h.gen`, extracts the row payload, and updates `pool.gens[h.slot]`:
     $$\text{gens}'[\text{slot}] = \begin{cases} \text{gens}[\text{slot}] + 1 & \text{if } \text{gens}[\text{slot}] < G_{\max} \\ G_{\max} \text{ (permanently retired tombstone)} & \text{if } \text{gens}[\text{slot}] + 1 = G_{\max} \end{cases}$$
     where $G_{\max} = \texttt{u32::MAX}$ for 64-bit `Link` ($\approx 4.29 \times 10^9$ reuses per slot) or $\texttt{u16::MAX}$ / $2^{10}-1$ for compact 32-bit freestanding handles. When a slot reaches $G_{\max}$, it is **never pushed back onto the free list** (mirroring Dekker's retiring-epoch design). Wrap-around ABA is therefore mathematically impossible (`0` false-positive generation collisions over infinite uptime).
5. **Dual Dereference Contract (Deterministic Trap vs. Recoverable `Option`):**
   - **Fast Direct Dereference (`h ~> field` in `.bck` / `r[id].Field` in `.dk` / `pool[h].field` in `.vd`):** Compiles to `LINK_TRAP_OP`—checking `h.slot < pool.cap && pool.gens[h.slot] == h.gen` against the live `@G` pool and **trapping deterministically** on stale/corrupt generation. Direct dereference *never* silently returns a zero default or swallows stale-handle bugs.
   - **Recoverable Lookup (`pool.get(h) -> Option[in T]` / `pool.get_mut(h) -> Option[inout T]`):** Compiles to `LINK_OPT_GET`, returning `None` (`none`) cleanly when `h` refers to a destroyed row, composing with `.OkOr(ErrKind)?` to keep working-memory load at $\le 3$ chunks.
6. **Sealed Append-Only `Coord32` Bitmasked Slabs (`SealedPool[T, Cap2K]`):**
   - Generation-free `Coord32` (`u32`) is forbidden on recyclable pools; it is permitted **strictly** on sealed/append-only power-of-two topologies (`SealedPool[T, Cap2K]`, e.g., AST arenas, static lookup tables, sealed wavefront graphs) that expose **no `destroy` method**.
   - Every indexed load executes `base[coord & (Cap2K - 1)]`, providing a branchless **per-load Spectre-v1 spatial bounds mask** for that array access without overclaiming language-wide speculative side-channel immunity.

---

### 2.2 Second-Class `in` / `inout` Disjoint Access-Path Borrows + `iso` (`OwnedId`) Transfers

Controlled human-subject trials (*Bronze*, Coblenz et al. ICSE 2022, $N=428$; Crichton et al. OOPSLA 2023, $N=342$) show that first-class reference types (`&'a T`, `&'a mut T`) impose a ~3x productivity slowdown on graph and stateful systems code because storing references inside structs or returning them across frames triggers viral lifetime parameters, variance constraints, and control-flow loan-graph puzzles. Conversely, omitting alias checking altogether forfeits memory safety, concurrency race freedom, and C/SIMD `noalias` (`restrict`) vectorization.

Binchkn `Freeze 0.2`, Verid, and Dekker converge on the exact Pareto-optimal midpoint—named with full epistemic honesty as a **Second-Class Access-Path Borrow Checker** (inspired by Hylo/Val mutable value semantics, Austral linear capabilities, and SPARK Ada anti-aliasing rules):

| Mode Category | `.bck` Surface | `.dk` Surface | `.vd` Surface | Semantic & Lowering Contract |
| :--- | :--- | :--- | :--- | :--- |
| **Immutable Value Binding** | `let x := ...` (`val`) | `const T x = ...;` | `let x: T = ...` | Deeply immutable local binding; freely copyable/shareable across scopes and parallel waves (`E_IMMUT_MUTATION` on write). |
| **Mutable Local Slot** | `var x := ...` (`mut`) | `T x = ...;` | `var x: T = ...` | Exclusive mutable local storage slot owned by the current lexical stack frame. |
| **Affine Unique Resource** | `iso T` | `OwnedId<R, S>` / `move` | `own T` | Uniquely owned linear/affine asset (file handle, DMA buffer, escrow state, owned pool). Consumed on move (`E_USE_AFTER_MOVE`); supports Perceus in-place typestate transitions. |
| **Second-Class Shared Borrow** | `in T` *(default param)* | `in T` / `in R` | `ro T` *(default param)* | Non-escaping read-only call projection. Small scalars ($\le 16\text{ B}$) pass in registers; aggregates/slabs pass as `const T* restrict`. |
| **Second-Class Exclusive Borrow** | `inout T` | `ref T` / `out T` / `R` | `rw T` | Non-escaping exclusive in-place mutation projection over a caller's `mut` or `iso` place; lowers to `T* restrict`. |
| **Constant-Time Secret** | `secret T` | `secret<T>` | `secret T` | Taint-tracked confidential value; bans branching/indexing (`E_SECRET_BRANCH`), emits volatile barriers & scope-exit zeroization. |

#### Three Formal Judgments Enforced in Polynomial Time

1. **Second-Class Storage Confinement (`E_SECOND_CLASS_ESCAPE`):**
   Neither `in T` nor `inout T` is a first-class type constructor. Any occurrence of `in` or `inout` inside a `schema`/`columns` field, `variant` payload, generic container element (`Vec[inout T]`), closure capture outliving a call, or function return signature is rejected during Pass 1 with **`E_SECOND_CLASS_ESCAPE`**. Because borrows exist strictly from call entry to call return, zero `'a` lifetime annotations exist anywhere in the grammar.
2. **Disjoint Syntactic Access-Path Prefix Law (`E_ALIAS_OVERLAP`):**
   Every argument place expression at a call site $f(a_1, \dots, a_k)$ reduces syntactically to a rooted access path $P_j = (r_j, \langle s_{j,0}, \dots, s_{j,m_j-1} \rangle)$, where $r_j$ is the root local/region binding and each step $s_{j,t} \in \text{FieldIdent} \cup \{\text{ConstIdx}(c), *\}$ represents a static field projection, constant array index, or dynamic index wildcard $*$. Two paths $P_1 = (r_1, \vec{u})$ and $P_2 = (r_2, \vec{v})$ **overlap** ($\text{Overlap}(P_1, P_2)$) if and only if:
   $$r_1 = r_2 \;\land\; \forall i < \min(|\vec{u}|, |\vec{v}|),\; \bigl(u_i = v_i \;\lor\; u_i = * \;\lor\; v_i = *\bigr)$$
   For every distinct argument pair $(j < \ell)$ at a single call site, if $\text{Overlap}(P_j, P_\ell)$ holds and **at least one** parameter mode requires exclusive access (`inout`, `ref`/`out`, or `iso`/`move`), the checker rejects the call with **`E_ALIAS_OVERLAP`**:
   - `swap_axes(inout particle.x, inout particle.y)` $\implies r_1 = r_2 = \texttt{particle}$, $u_0 = \texttt{x} \neq v_0 = \texttt{y} \implies \textbf{Valid}$ (certified `float* restrict` pair!).
   - `dot_self(in particle.x, in particle.x)` $\implies$ both shared `in` $\implies \textbf{Valid}$.
   - `collide(inout particle, in particle.x)` $\implies \min(0, 1) = 0$ vacuously true + `inout` exclusive $\implies \textbf{Rejected (`E_ALIAS_OVERLAP`)}$.
   - Combined with Dekker's physical SoA column layout (where `region.PosX` and `region.VelX` have distinct column roots $r_1 \neq r_2$), every multi-column SIMD loop and helper call emits mathematically sound C11 `restrict` qualifiers!
3. **Affine `iso` Consumption & Read-Before-Consume Typestate Law (`E_USE_AFTER_MOVE`):**
   - **Branch & Loop Conservatism:** An `iso` (`OwnedId`) binding consumed in *any* branch of an `if`/`when`/`match`/`switch` is marked consumed at the join point (requiring symmetric handling or explicit re-binding); an `iso` binding declared outside a `for`/`while`/`repeat` loop cannot be consumed inside the loop body.
   - **Read-Before-Consume Typestate Transition:** In an in-place typestate transition `let settled := acct@Settled(@balance acct.balance - fee)`, argument sub-expressions (`acct.balance - fee`) are evaluated as shared `in` reads *before* `acct` transitions to consumed, enabling zero-copy Perceus in-place struct reuse while rejecting any subsequent access to `acct` with **`E_USE_AFTER_MOVE`**.

---

### 2.3 The 5-Ring Freestanding-First Standard Library Architecture

Auditing C `libc`, C++ STL, Rust `core`/`std`, Go, C#, and Zig (``../trials/binchkn/docs/19-STANDARD-LIBRARY-AUDIT-AND-DUAL-SPEC.md`` (`./binchkn-monographs/19-STANDARD-LIBRARY-AUDIT-AND-DUAL-SPEC.md`)) reveals two chronic ecosystem failures: (1) core collections silently depend on an infallibly panicking global heap allocator, fracturing embedded/kernel code from userspace libraries, and (2) standard libraries expose ambient `fs::open` / `net::connect` / `SystemTime::now` singletons inside ordinary modules, destroying supply-chain sandboxing and deterministic simulation testing.

Dekker (`Std.*`), Binchkn (`bck.*`), and Verid (`vd.*`) adopt a unified **Five-Concentric-Ring Standard Library Architecture**:

| Ring | Canonical Namespace | Capability & Memory Contract | Shared Core Modules & Guarantees |
| :-: | :--- | :--- | :--- |
| **Ring 0** | **`core`** (`Std.Core` / `bck.core` / `vd.core`) | `using []` (`[UnsafeHw]` strictly for `mmio`/`ffi`); **zero OS, zero MMU, zero global heap**; caller-provided memory only. | Fixed-width scalars, Abelian SI/IEC/currency `[units]`, niche-packed `Option`/`T?`, `T ! E`, `Slice[T]`, 23-byte inline SSO `Str` (distinct from raw `Slice[u8]` & `NfkcIdent`), explicit endian readers (`buf.u32_le(off)`..`u64_be(off)`), volatile `Mmio[T]`, lock-free `SpscRing[T, N]`, quarantined `CAbi` wrappers. |
| **Ring 1** | **`math`** (`Std.Math` / `bck.math` / `vd.math`) | `using []`; **100% pure, total & bit-deterministic** across x86-64 and ARM64. | Strict IEEE-754 `DetFloat` (no implicit FMA contraction drift), ghost-branded `Affine[@Frame]` (`Point[@F] - Point[@F] -> Vec3[@F]`, banning `Point + Point`), remainder-exact `Conserved[T]` financial/energy splits, constant-time `secret` `Crypto` (BLAKE3, ChaCha20-Poly1305, Ed25519 + volatile zeroization). |
| **Ring 2** | **`data`** (`Std.Data` / `bck.data` / `vd.data`) | `using []`; **caller-provided slabs / `region`s / `arena`s** with explicit fallible `T ! AllocErr` / `T ! PoolFull` returns (**zero hidden OOM abort**). | Generational `Pool[T]` (`Link[T @G]` / `Id<R @G>` with saturating retirement), `SealedPool[T, Cap2K]` (`Coord32` bitmasked), 64B-aligned SoA `Columnar[Schema, N]` / `region`, `Vec[T]`, open-addressed `SwissMap[K, V]`, linear-time Thompson NFA `Regex` (ReDoS-impossible), residual-preserving wire `Codec`. |
| **Ring 3** | **`sys`** (`Std.Sys` / `bck.sys` / `vd.sys`) | Explicit Object-Capability tokens `using [Fs, Net, Clock, Rng, Console]` (`[Capability]`). Zero global authority singletons. | Branded `Clock[@Mono \| @Tai \| @Utc \| @Sample]` (banning cross-clock subtraction) + `Lease[T, MaxAge]`, crash-consistent `Fs` (`ReadFile`, `WriteDir`, real-`fsync` durability typestates), Sans-I/O `Net` protocol state machines, mandatory-capacity `Channel[T, Cap, Policy]` (`BlockBounded \| DropOldest \| RejectFull`). |
| **Ring 4** | **`frontier`** (`Std.Sim` / `bck.frontier` / `vd.sim`) | Post-baseline deterministic simulation, hardware pinning & external verification harnesses. | Single-seed `Dst` handler intercepting all Ring-3 capabilities (`Clock`, `Fs`, `Net`, `Rng`) for FoundationDB/TigerBeetle-style fault injection, finite-enum-only `Telemetry` (cardinality explosion impossible), linear `DmaTicket[Buf@Pinned]` async I/O buffer pinning, and `Diachronic` `morph` residual readers. |

#### Two Non-Negotiable Boundary Laws Inside the 5-Ring Stdlib

1. **Real OS `fsync` Barriers Behind Durability Typestates (Constitutional Law VIII):**
   In Ring 3 (`Fs`), writing a temporary file produces an affine handle `iso StagedFile@Volatile`. The transition `@Volatile -> @Flushed` is encapsulated inside `Fs.fsync_file(iso StagedFile@Volatile) -> StagedFile@Flushed ! IoErr` (invoking OS `fsync`/`FlushFileBuffers`), and `@Flushed -> @Anchored` is encapsulated inside `Fs.atomic_rename_and_fsync_dir(iso StagedFile@Flushed, name) -> AnchoredFile ! IoErr` (executing atomic rename followed by parent-directory `fsync`). Safe code **cannot** construct `@Flushed` or `@Anchored` without crossing the physical persistence barrier—and in Ring 4 (`Dst`), the deterministic simulator explicitly tests crash power-loss cuts between `@Volatile`, `@Flushed`, and `@Anchored`!
2. **Quarantined `extern "C"` FFI Wrapper Law:**
   Raw foreign declarations require `using [UnsafeHw]` (`[ModulePolicy(UnsafeFfi)]`) and obey three firewall rules before exposing a safe Ring-0/Ring-3 wrapper:
   - Raw C pointers (`CPtr[T]?`) typecheck as **nullable by default** and must be unpacked via `must ptr.non_null() else fail NullPtr` into a length-bounded `Slice[T]` borrowed exclusively for the synchronous call.
   - Branded `Link[T @G]` / `Id<R @G>` handles and `secret` values are **forbidden** across raw `extern "C"` signatures unless explicitly marshaled/unsealed.
   - C function-pointer callbacks accept only stateless functions or `@tail` (`const EffectVTable*`) capability thunks pinned to a live lexical scope—never multi-shot continuations or stack-unwinding frames.

---

### 2.4 The Agent Ergonomics Triad (Boundary Contracts Over Punctuation Golf)

Empirical measurements across `rosetta/01..07.bck` (``../trials/binchkn/docs/05-AGENT-ERGONOMICS-AND-PROFILES.md`` (`./binchkn-monographs/05-AGENT-ERGONOMICS-AND-PROFILES.md`)) demonstrate that shaving 5% of punctuation characters via significant indentation or cryptic sigils buys negligible LLM accuracy while introducing whitespace merge hazards. What actually cuts multi-file agent context bloat in half and eliminates hallucination loops is the **Agent Ergonomics Triad**:

1. **Expanded Boundary Contract Outlines (`.bcki` / `.vdi` / `dekker context`):**
   - Module authors may declare a module-level capability ceiling (`module escrow exports [...] using [Clock, Store]`) and rely on **Linear Brand Pass-Through** (automatically lifting `@Tenant` from `acct: Escrow` onto the signature) to keep focal lines within Cowan's $\le 3\text{–}4$ working-memory chunk budget.
   - However, per **Constitutional Law VI**, running `bck outline` / `bck sema --outline` (emitting `.bcki`), `verid0 outline` (emitting `.vdi`), or `dekker context` strips private function bodies while **expanding every inferred `using [...]` capability set, lifted `[@Brand]` / `[@G]` parameter, Abelian `[unit]` exponent, typestate transition, and `require`/`ensure` contract** directly onto each exported signature.
   - Across `rosetta/01..07.bck`, `.bcki` contract outlines achieve a measured **`49.3%` deterministic regex subword reduction (`1,795 -> 910` `BPE_SUBWORD_RE` subwords)** while giving human reviewers and AI coding agents 100% sound caller preconditions with zero hidden side effects.
2. **First-Class $k=1$ Typed Synthesis Holes (`??` / `?hole` + `--hole-json`):**
   - `??` (`.bck`) and `?hole` / `todo` (`.dk` / `.vd`) parse cleanly as $k=1$ primary expressions so unfinished drafts never cascade into spurious brace/statement recovery errors.
   - Invoking `--hole-json` emits a deterministic JSON **Hole Sequent** containing: `(hole_id, span, expected_type, expected_units, active_capabilities, live_pool_brands, in_scope_locals_with_modes_and_consumption_state, dominating_must_or_requires_facts, remaining_stack_and_effect_budget)`.
3. **Single-Line Structured JSONL Diagnostics (`--agent-diag`) & Deterministic C-Habit Healing (`fmt --heal`):**
   - `--agent-diag` emits one compact JSON object per diagnostic line (`{"code":"E_LINK_FORGERY","loc":"order.bck:18:14","msg":"cannot coerce u32 to Link[Order @G]","fix":"mint via pool.mint(val)"}`), saving hundreds of prose backtrace tokens per compile-fix iteration.
   - `fmt --heal` deterministically repairs unambiguous C/Rust muscle-memory slips (e.g., `let x =` $\to$ `let x :=`, `&&`/`||` $\to$ `and`/`or`, trailing `;` in `.bck`) while **failing closed** (`E_BARE_EQ`) on ambiguous bare `x = y` (which could mean mutation `x <- y` or equality `x == y`), keeping Dekker's generated `AGENTS.dekker.md` primer strictly under its `< 2,500`-token CI budget.

---

## 3. The Shared 3-Language Primary Backend Architecture (`../backend/`)

Rather than duplicating C11 code generators, generational pool runtimes, constant-time barriers, and RVSDG middle-end passes separately inside Dekker, Binchkn, and Verid, all three frontends converge on the **Shared 3-Language Primary Backend** workspace in [`../backend/`](https://github.com/SamKeightley/dekker/tree/main/backend)).

### 3.1 End-to-End Tri-Language Compilation & Verification Pipeline

```mermaid
flowchart TD
    subgraph Surface["Three Distinct $O(N)$ Frontends (Zero Grammar Contradiction)"]
        DK["Dekker (.dk)<br/>C#/C23-familiar surface<br/>SoA regions + (R,W,S) effects + QF-SMT"]
        BCK["Binchkn v3.0 (.bck)<br/>Clean C-Brace k=1 LL(1)<br/>Link[T @G] + in/inout/iso + using [...]"]
        VD["Verid (.vd)<br/>Zero-C-bias k=1 LL(1)<br/>First-principles cognitive chunking"]
    end

    subgraph Bridge["../backend/crates/tri-bridge"]
        NORM["Tri-Language AST Normalizer<br/>Canonicalizes types, [units], @G brands,<br/>in/inout/iso modes, T ! E & capabilities"]
    end

    subgraph CoreIR["../backend/crates/primary-ir"]
        MIR["PrimaryModule IR<br/>Deterministic BTreeMap symbols, SoA schemas,<br/>TypeInternTable & AccessPath trees"]
        VER["Unified Freeze 0.2 / Dekker Constitutional Verifier<br/>Pass 1: Storage Confinement (E_SECOND_CLASS_ESCAPE)<br/>Pass 2: Forgery, Rank-2 @G, Disjoint Paths, iso, Units, Secret<br/>Pass 3: Call-Graph OCap Fixed-Point (E_CAP_ESCALATION)"]
    end

    subgraph StageA["../backend/crates/primary-c11 (Stage-A Reference Backend)"]
        C11["Boring Freestanding C11 Emitter<br/>• Tagged-struct T ! E (zero .eh_frame)<br/>• alignas(64) + restrict SoA & borrows<br/>• Saturating u32::MAX / u16::MAX pools<br/>• @tail const EffectVTable* dispatch<br/>• Volatile secret value & wipe barriers"]
        CC["Clang / GCC (-std=c11 -Wall -Wextra -Wpedantic -Werror<br/>-fno-strict-aliasing -fwrapv) / MSVC (/std:c11)"]
    end

    subgraph StageB["../backend/crates/primary-bcast (Stage-B RVSDG & Native Research)"]
        BCAST["16-Byte (128-Bit) BCAST RVSDG<br/>4 nodes / 64B cache line<br/>32 opcodes across 6 structured families"]
        DIFF["Deterministic BCAST Evaluator &<br/>Stage-A C11 == Stage-B BCAST Differential Oracle"]
        NAT["Future Direct x86-64 / ARM64 Emitter (Tier-3 Research)<br/>Benchmarking H1 (CF=1 ABI), H2 (Loop Fusion),<br/>H3 (Clobber Masks), H4 (Size-Class Dedup), H5 (ELF64/PE32+)"]
    end

    DK --> NORM
    BCK --> NORM
    VD --> NORM
    NORM --> MIR
    MIR --> VER
    VER --> C11
    VER --> BCAST
    C11 --> CC
    CC <-->|"Bit-Exact I/O & Trap Parity"| DIFF
    BCAST --> DIFF
    BCAST -.->|"Graduates Only When Measured vs Stage-A"| NAT
```

#### Crate Decomposition of [`../backend/`](https://github.com/SamKeightley/dekker/tree/main/backend))

| Crate | Path | Responsibility & Clean-Room Constraints |
| :--- | :--- | :--- |
| **`primary-ir`** | [`../backend/crates/primary-ir/`](https://github.com/SamKeightley/dekker/tree/main/backend)crates/primary-ir/) | Canonical `PrimaryModule` AST/IR representation, `TypeInternTable` `(byte_size, align, unit_vec, brand_id)`, `AccessPath` prefix engine, and the **Unified 3-Pass Constitutional Verifier** (`#![forbid(unsafe_code)]`, zero external deps, `BTreeMap`/`BTreeSet`). |
| **`primary-c11`** | [`../backend/crates/primary-c11/`](https://github.com/SamKeightley/dekker/tree/main/backend)crates/primary-c11/) | **Stage-A Boring Freestanding C11 Backend**: deterministic LF-only C11 source/header emitter implementing tagged-struct `T ! E`, `alignas(64)` + `restrict` SoA slabs, saturating generational pools, `@tail` effect vtables, and volatile `secret` barriers. |
| **`primary-bcast`** | [`../backend/crates/primary-bcast/`](https://github.com/SamKeightley/dekker/tree/main/backend)crates/primary-bcast/) | **Stage-B 16-Byte (`128-Bit`) `BCAST` RVSDG Engine**: structured 32-opcode RVSDG builder, binary serializer (`0x4E4B4342` / `"BCKN"` compatible), invariant validator, and deterministic reference evaluator for differential equivalence testing against `primary-c11`. |
| **`tri-bridge`** | [`../backend/crates/tri-bridge/`](https://github.com/SamKeightley/dekker/tree/main/backend)crates/tri-bridge/) | **3-Language Frontend Lowering Bridge**: lowers **Dekker (`.dk`)**, **Binchkn (`.bck`)**, and **Verid (`.vd`)** modules into `primary-ir`, runs the Constitutional Verifier once centrally, and drives simultaneous C11 + `BCAST` emission and differential conformance checks. |

---

### 3.2 `tri-bridge` & `primary-ir` — Tri-Language Semantic Normalization & Constitutional Verifier

Because `.dk`, `.bck`, and `.vd` share the exact same underlying operational algebra despite differing surface notations, `tri-bridge` maps all three cleanly onto `primary-ir` without lossy approximations or lowest-common-denominator compromises:

| Semantic Concept | Dekker (`.dk`) Surface | Binchkn (`.bck`) Surface | Verid (`.vd`) Surface | Normalized `primary-ir` Representation |
| :--- | :--- | :--- | :--- | :--- |
| **Module & Capability Ceiling** | `[ModulePolicy(...)]` + `[Capability]` | `@profile(...) module M exports [...] using [...]` | `module M pub [...] cap [...]` | `PrimaryModule { profile, exports: BTreeSet, cap_ceiling: BTreeSet }` |
| **64B SoA Column Slab** | `region Particles { f32 PosX; f32 VelX; }` | `Columnar[Particle, N]` | `slab Particles[N] { pos_x: f32, vel_x: f32 }` | `SlabDecl { align: 64, columns: Vec<(Ident, TypeId)>, noalias: true }` |
| **Recyclable Generational Pool** | `region Pool` + `Id<Pool @G>` | `topology pool of T { ... }` + `Link[T @G]` | `pool p: T { ... }` + `Id[T @G]` | `TopologyScope { skolem_brand: BrandId, depth: u32, link_width: W64 \| W32 }` |
| **Sealed Bitmasked Slab** | `[Backing(Sealed2K)] region R` | `SealedPool[T, Cap2K]` (`Coord32`) | `sealed_slab S[Cap2K]` | `SealedSlab { cap_pow2_mask: u32, destroy_allowed: false }` |
| **Fast Trapping vs. `Option` Deref** | `pool[id].Field` vs. `pool.Get(id)` | `h ~> field` vs. `pool.get(h)` | `p[id].field` vs. `p.get(id)` | `Expr::LinkTrapDeref { pool, handle, field }` vs. `Expr::LinkOptGet { pool, handle, mutable }` |
| **Second-Class Parameter Borrows** | `in T` / `ref T` / `out T` | `in T` / `inout T` | `ro T` / `rw T` | `ParamMode::In` / `ParamMode::InOut` (checked for `E_SECOND_CLASS_ESCAPE` & `E_ALIAS_OVERLAP`) |
| **Affine Unique Resource** | `OwnedId<R, S>` / `move` | `iso T` + `x@NextState(...)` | `own T` + `@State` | `ParamMode::Iso` + `LinearState { typestate_tag, consumed_at }` |
| **Physical Unit Vector** | `unit` / `[Unit]` attributes | `f32[m / s]`, `i64[aud_cents]` | `f32[m / s]`, `i64[aud_cents]` | `UnitVec(BTreeMap<String, i32>)` (zero runtime bytes; Abelian exponent group) |
| **Value Error Union & Guards** | `T ! Err` + `?` + `requires`/`ensures` | `T ! Err` + `?` + `must P else fail E` | `T ! Err` + `?` + `guard P else E` | `Type::Result { ok, err }`, `Stmt::MustGuard { cond, fail_expr }` |
| **Constant-Time Confidential Data** | `secret<T>` | `secret T` | `secret T` | `PassMode::Secret` / `TypeFlag::Secret` (source branch gate + volatile C11 barrier) |
| **Typed Synthesis Hole** | `?hole` / `todo` | `??` | `?hole` | `Expr::Hole { id, span }` (emits unified Hole Sequent JSON; blocks codegen emission) |

#### Defense-in-Depth: The Unified 12-Gate Constitutional Verifier on `primary-ir`

No backend crate (`primary-c11` or `primary-bcast`) accepts an unverified `PrimaryModule`; `verify_constitutional(&PrimaryModule) -> Result<VerifiedModule, Vec<Diag>>` issues a move-only `VerifiedModule` token after checking:
1. **`E_SECOND_CLASS_ESCAPE`** — No `In`/`InOut` mode inside struct/column fields, sum variants, container type args, or cross-frame return types.
2. **`E_LINK_FORGERY`** — No integer literal, numeric variable, cast, or raw struct construction producing `Link[T @G]`; only `PoolMint` constructs links.
3. **`E_BRAND_ESCAPE`** — Every return ($d_{\text{target}} = 0$) and outer assignment ($d_{\text{target}} < \Delta(\widehat{G})$) is free of inner pool skolem brands $\widehat{G}$.
4. **`E_BRAND_MISMATCH`** — Handle brands unify strictly ($\widehat{G}_1 = \widehat{G}_2$) across `get`, `destroy`, `~>`, field stores, and calls.
5. **`E_DEAD_POOL_DEREF`** — Every `LinkTrapDeref` / `LinkOptGet` resolves to an active lexical or parameter-bound `@G` pool instance.
6. **`E_ALIAS_OVERLAP`** — Pairwise call arguments satisfy `!Overlap(P_i, P_j)` whenever either slot is `InOut` or `Iso`.
7. **`E_IMMUT_MUTATION`** — No mutation or `InOut` borrow of `Val`/`In` bindings or read-only borrowed pools.
8. **`E_USE_AFTER_MOVE`** — Affine `Iso` bindings are read-before-consumed in typestate transitions, never read after consumption across any branch path, and never outer-consumed inside loops.
9. **`E_UNIT_MISMATCH`** — Addition, subtraction, comparison, and assignment require identical `UnitVec` maps; multiplication/division combine exponent maps $U_a \pm U_b$.
10. **`E_SECRET_BRANCH`** — `Secret`-tainted expressions never reach branch conditions (`if`/`when`/`match`/`must`), loop bounds, or memory slice indices.
11. **`E_ISR_ALLOC`** — `@isr` functions forbid dynamic `arena` creation, `par` nurseries, and non-`@tail` suspending effects, enforcing bounded `@max_stack` frame sums.
12. **`E_CAP_ESCALATION`** — Transitive call-graph fixed-point effects (minus locally `handle`d capabilities) are a subset of each function's declared `using [...]` set and module capability ceiling.

---

### 3.3 Stage-A Boring Freestanding C11 Backend (`primary-c11`)

Per **Constitutional Law XII** and Binchkn Chapter 03 (``../trials/binchkn/docs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md`` (`./binchkn-monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md`)), Stage A deliberately targets **portable, freestanding, warning-free C11** (`-std=c11 -Wall -Wextra -Wpedantic -Werror -fno-strict-aliasing -fwrapv` on Clang/GCC; `/std:c11 /W4 /WX` on MSVC) with **zero `malloc` and zero OS headers in Rings `0–2`**:

1. **Deterministic Value-Struct `T ! E` Lowering (Zero `.eh_frame` Unwind Tables):**
   Every `T ! E` function return lowers to a deterministic tagged C11 struct:
   ```c
   typedef struct {
       bool is_err;
       union { uint64_t ok; bck_err_t err; } u;
   } pk_res_u64_err_t;
   ```
   Postfix `?` and `must P else fail E` lower to straight-line `if (PK_UNLIKELY(_tmp.is_err)) { return ...; }` checks—eliminating DWARF unwind tables, enabling freestanding `@isr` usage, and preserving 100% transparent `gdb`/`lldb` single-stepping.
2. **Certified `alignas(64)` + `restrict` SoA & Second-Class Borrow Lowering:**
   Because the Constitutional Verifier has already discharged `E_ALIAS_OVERLAP` and physical inter-column separation, `primary-c11` qualifies every `Columnar` / `region` column base pointer with `_Alignas(64)` and every `in` (`const T* restrict`) and `inout` (`T* restrict`) aggregate/column parameter with `restrict`. Standard `-O3` GCC/Clang vectorizers immediately emit packed `VFMADD231PS` / `FMLA` SIMD loops without conservative alias-check scalar fallbacks.
3. **Saturating Generational Pool Runtime (`pk_pool_*`):**
   ```c
   /* Saturating tombstone retirement: slot never re-enters free_list at UINT32_MAX */
   static inline bool pk_pool_retire_gen(uint32_t* restrict gen_slot) {
       if (*gen_slot == UINT32_MAX) {
           return false; /* Permanently retired — zero wrap-around ABA */
       }
       *gen_slot += 1u;
       return (*gen_slot < UINT32_MAX);
   }

   /* Fast deterministic trap on h ~> field (Constitutional Law IV) */
   static inline uint32_t pk_link_check_or_trap(
       uint32_t slot, uint32_t gen, uint32_t cap, const uint32_t* restrict gens
   ) {
       if (PK_UNLIKELY(slot >= cap || gen == 0u || gens[slot] != gen)) {
           pk_deterministic_trap(PK_TRAP_STALE_OR_OOB_LINK);
       }
       return slot;
   }
   ```
4. **Zero-Allocation `@tail` Capability VTables:**
   Every `@tail` capability (`Clock`, `Mmio`, `Telemetry`, `Console`, `Fs`, `Store`) lowers to a `const pk_cap_<name>_vtable_t* restrict` struct pointer threaded explicitly into functions declaring `using [...]`. Swapping production OS syscalls for a Ring-4 `Dst` deterministic simulation handler (`handle { ... } with { ... }`) is simply passing a stack-allocated vtable pointer—zero closures on the heap and zero dynamic linker hooks.
5. **Volatile `secret` Value Barriers & Scope-Exit Zeroization:**
   To prevent `-O3` C compilers from rewriting branchless constant-time masks (`(mask & a) | (~mask & b)`) back into data-dependent conditional branches (`EuroS&P` 2018 *What You Get is What You C*) or eliding stack key wipes via Dead Store Elimination, `primary-c11` routes `secret` masks through a `volatile` value launderer (`pk_ct_barrier_u64`) and emits `volatile uint8_t*` byte-wipe loops at every `secret` lexical scope exit (including early `?` / `fail` returns).

---

### 3.4 Stage-B 16-Byte (`128-Bit`) `BCAST` RVSDG (`primary-bcast`) & Native Hypotheses (`H1`–`H5`)

Alongside `primary-c11`, `VerifiedModule` lowers in parallel to **`primary-bcast`**, implementing Binchkn Chapter 15's **Regionalized Value-State Dependence Graph (RVSDG)** (``../trials/binchkn/docs/15-BCAST-128BIT-RVSDG-ALGEBRA.md`` (`./binchkn-monographs/15-BCAST-128BIT-RVSDG-ALGEBRA.md`)).

#### Packed 16-Byte (`128-Bit`) Node Layout (`4 Nodes / 64-Byte Cache Line`)

```text
 0                   1                   2                   3
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|   opcode (8)  |str|mod|pu|rsv |          type_id (16)         |  Bytes  0..3
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                     in_a / sym_or_const_id (32)               |  Bytes  4..7
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                     in_b / region_start_idx (32)              |  Bytes  8..11
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                     in_c / packed_src_span (32)               |  Bytes 12..15
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

- **`opcode` (`u8`):** Exact 5-bit core opcode (`0..31`) spanning 6 orthogonal RVSDG families.
- **`flags` (`u8`):** `str` (`2 bits`: Laminar Escape Stratum `S0` Loop-Scratch, `S1` DPS Cursor, `S2` Perceus In-Place, `S3` Explicit Slab), `mod` (`3 bits`: `val`, `in`, `inout`, `iso`, `secret`), and `pu` (`1 bit`: pure zero-effect region flag).
- **`type_id` (`u16`):** Index into the module's deduplicated `TypeInternTable` `(byte_size, align, unit_vec_id, brand_id)`.
- **`in_a`, `in_b`, `in_c` (`3 x u32`):** Three inline value/state edge indices supporting ternary operations (`FMA`, `SELECT`, `LINK_TRAP_OP` store) with zero variable-length pointer chasing (`4` complete IR nodes per 64-byte L1 cache line).

#### The Reconciled 32-Opcode `BCAST` RVSDG Algebra

| Family | Count | Opcodes (`32` Total) | Unified Operational Semantics Across `.dk`, `.bck` & `.vd` |
| :--- | :---: | :--- | :--- |
| **0. Terminals & Holes** | `4` | `CONST`, `PARAM`, `SYM_REF`, `HOLE` | Immediate/interned constants, `in`/`inout`/`iso`/`secret` region entry ports, deterministic symbol digests, and `??`/`?hole` synthesis placeholders. |
| **1. Pure Value Algebra** | `9` | `ADD`, `SUB`, `MUL`, `DIV`, `FMA`, `BIT_LOGIC`, `CMP`, `SELECT`, `GRAD` | Checked/wrapping/saturating arithmetic (mode in flags), comparisons, branchless `SELECT` (mandatory for `secret` muxing), and research reverse-mode `GRAD` over pure `pu=1` subgraphs. |
| **2. Aggregates & Links** | `6` | `PACK`, `FIELD`, `MORPH_STATE`, `LINK_TRAP_OP`, `LINK_OPT_GET`, `DIACHRONIC` | Tuple/schema assembly & projection, Perceus in-place `iso` typestate transitions (`MORPH_STATE`), trapping generational deref/store (`LINK_TRAP_OP` for `~>` / `r[id]`), recoverable `Option` lookup (`LINK_OPT_GET` for `pool.get`), and reserved `DIACHRONIC` residual lenses. |
| **3. Structured Regions** | `6` | `GAMMA`, `THETA`, `OMEGA_SIMD`, `PAR_NURSERY`, `STRATUM`, `FN_REGION` | Structured `GAMMA` branches (`if`/`when`/`match`), `THETA` tail-controlled loops (encoding structured `break`/`continue` exit predicates without unstructured `goto` CFGs), `OMEGA_SIMD` disjoint `Columnar`/SoA strip-mined loops, `PAR_NURSERY` structured parallel waves, `STRATUM` (`S0..S3`) watermarks, and `FN_REGION` bodies. |
| **4. Guards & Exits** | `4` | `MUST`, `FAIL_RET`, `CONTRACT`, `FORK_LAW` | Linear `QF_LIA`/`QF_BV` safety guards (`MUST`), early value-error/normal exits (`FAIL_RET`), modular `requires`/`ensures` boundaries (`CONTRACT`), and external CEGIS witness hooks (`FORK_LAW`). |
| **5. Effects & Rollbacks** | `3` | `EFF_CALL`, `HANDLE`, `COMPENSATE` | Explicit linear state-token threading ($\sigma_0 \to \sigma_1$) for `using [...]` capability invocations (`EFF_CALL`), scoped `handle ... with` vtable overrides (`HANDLE`), and deterministic Saga scope rollbacks (`COMPENSATE`). |

#### Differential Testing Today & Five Falsifiable Stage-B Native Hypotheses (`H1`–`H5`)

In `primary-bcast`, the deterministic RVSDG reference evaluator runs the exact same `.dk`, `.bck`, and `.vd` conformance suites as compiled `primary-c11` binaries—verifying bit-identical `Ok`/`Err` outputs, capability trace sequences, and deterministic stale-`Link` traps (`Stage-A C11 == Stage-B BCAST`). Under **Tier-3 Epistemic Candor**, direct non-LLVM x86-64/ARM64 machine-code emission from `primary-bcast` is structured around **five explicitly falsifiable hypotheses** measured head-to-head against `primary-c11 -O3`:

| ID | Stage-B Native Codegen Hypothesis | Mechanism Lowered from `primary-bcast` | Falsifiable Metric Benchmarked Against Stage-A `primary-c11 -O3` |
| :-: | :--- | :--- | :--- |
| **`H1`** | **Carry-Flag Error ABI (`CF=1`)** | Return `Ok` payloads in `RAX, RDX` (`X0, X1` on ARM64) with `CF = 0`; signal `Err` via `STC` (`CF = 1`, error tag/payload in `RAX`) so `MUST` / `FAIL_RET` (`?`) lowers to a 2-byte `JC .L_cold_err` (`B.CS` on ARM64) instead of stack-spilling tagged unions. | `.text` code-size delta and cycle throughput on error-dense binary parsers (`rosetta/04_wire_parser.bck`). |
| **`H2`** | **Multi-Stage `OMEGA_SIMD` Columnar Loop Fusion** | Fuse adjacent pure (`pu = 1`, `using []`) `OMEGA_SIMD` nodes sharing trip counts and disjoint SoA columns into a single strip-mined AVX2/NEON register pipeline with zero intermediate DRAM buffer writes. | LLC cache-miss reduction and GB/s effective bandwidth on multi-pass Verlet/ECS kernels (`rosetta/01_verlet_soa.bck`). |
| **`H3`** | **Bottom-Up Actual-Clobber Bitmasks** | Propagate exact 64-bit register clobber masks bottom-up across internal `FN_REGION` call DAGs so callers avoid spilling untouched System V / Win64 volatile registers. | Stack-frame spill/reload instruction count across non-inlined helper call chains. |
| **`H4`** | **Size-Class Container Deduplication** | Deduplicate generic machine bodies for structural Ring-2 operations (`Pool.mint/destroy`, `Vec.push`, `SwissMap` probing) across types sharing `(byte_size, align, ptr_mask)`, monomorphizing only `@hot` arithmetic `OMEGA_SIMD` kernels. | Total `.text` KiB binary footprint across 50+ distinct domain `schema`/`region` types vs. full C/Rust monomorphization. |
| **`H5`** | **Direct Non-LLVM ELF64 / PE32+ / Mach-O Emission** | Run a reverse linear-scan register allocator directly over flat 16-byte `BCAST` arrays into in-memory ELF64 / PE32+ / Mach-O writers (plus an automated **Constant-Time ISA Disassembly Verifier** rejecting branches or variable-time `DIV` on `mod=secret` nodes). | Wall-clock clean-build `LOC/s` throughput, `@profile(freestanding)` minimal KiB binary size, and `0` CT-ISA violations under `objdump` audit. |

---

## 4. Complete Binchkn v3.0 Archive Ledger (Pre-GitHub-Archive Manifest)

Prior to archiving the standalone external `Binchkn` (`/bin/chkn`) GitHub repository, **100% of its v3.0 (`Freeze 0.1 / 0.2` Reconciled) monograph, datasets, formal grammars, Python and `#![forbid(unsafe_code)]` Rust semantic checkers, adversarial negative-trap corpus, and Rosetta Stone programs have been verified and preserved inside [`../trials/binchkn/`](https://github.com/SamKeightley/dekker/tree/main/binchkn))**. This section serves as the permanent archival manifest and cross-reference index.

### 4.1 Complete 24-Chapter Binchkn v3.0 Monograph Index (`00`–`23`)

- **Master Monograph Index:** ``../trials/binchkn/docs/INDEX.md`` (`./binchkn-monographs/INDEX.md`)
- **Typeset 24-Chapter Consolidated PDF (`518,470` bytes):** ``../trials/binchkn/docs/binchkn_v3_0_analytical_report.pdf`` (`./binchkn-monographs/binchkn_v3_0_analytical_report.pdf`)

| Ch. | Preserved Monograph File in `../trials/binchkn/docs/` | Part & Epistemic Focus | Key Contribution Graduated or Archived |
| :-: | :--- | :--- | :--- |
| **`00`** | ``00-STATUS-AND-FREEZE-RECONCILIATION.md`` (`./binchkn-monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md`) | **Charter** (Tiers `1–4`) | Four-Tier Epistemic Status Ledger, reconciliation of `v2.2`–`v2.8` drift onto `Freeze 0.1`, and 9 architectural rulings. |
| **`01`** | ``01-RESEARCH-FOUNDATIONS.md`` (`./binchkn-monographs/01-RESEARCH-FOUNDATIONS.md`) | **Part I** (`Freeze 0.1/0.2`) | Multi-disciplinary HCI/PLT evidence matrix, GhostCell brands, Perceus reuse, OCap effects, and explicit decidability boundaries. |
| **`02`** | ``02-MEMORY-AND-SECURITY-LS-UCA.md`` (`./binchkn-monographs/02-MEMORY-AND-SECURITY-LS-UCA.md`) | **Part I** (`Freeze 0.2` Law) | Second-Class Access-Path Borrow Checker (`in`/`inout` + `iso`), complete `Link[T @G]` saturating lifecycle, narrowed `Coord32` Spectre-v1 scope, `LS-UCA` strata, and `secret` rules. |
| **`03`** | ``03-DIRECT-CODEGEN-AND-PERFORMANCE.md`` (`./binchkn-monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md`) | **Part I** (Stage A vs. B) | Retraction of unmeasured `v2.2` assembly claims; Stage-A boring freestanding C11 priority (`restrict`, tagged `T ! E`, `@tail` vtables) + Stage-B hypotheses `H1`–`H5`. |
| **`04`** | ``04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md`` (`./binchkn-monographs/04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md`) | **Part I** (`Tier 1` Live) | Single canonical Clean C-Brace `.bck` EBNF grammar (`{ ... }`, `//`, `[T]`, `:=`/`<-`, `break`/`continue`) proven conflict-free at $k=1$. |
| **`05`** | ``05-AGENT-ERGONOMICS-AND-PROFILES.md`` (`./binchkn-monographs/05-AGENT-ERGONOMICS-AND-PROFILES.md`) | **Part I** (`Tier 1` Live) | `.bcki` expanded outlines (`49.3%` subword compression), `??` hole JSON, `--agent-diag`, `fmt --heal`, and 4 `@profile` tiers (`freestanding`, `systems`, `app`, `script`). |
| **`06`** | ``06-NINE-LANGUAGE-BENCHMARK-STUDY.md`` (`./binchkn-monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md`) | **Part I** (Empirical Proxy) | Reproducible 9-language source comparison (`Binchkn, C23, C++23, C#, Go, Rust, Zig, Koka, Python`) explicitly disclosing `BPE_SUBWORD_RE` proxy methodology. |
| **`07`** | ``07-GRADUATION-LEDGER-AND-TOMBSTONES.md`` (`./binchkn-monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md`) | **Part I** (Governance) | Four Graduation Gates, `BCK-01..11` mechanism scorecard, and Tombstone rulings rejecting dual parsed `.bckc`, significant indentation, and silent stale `~>`. |
| **`08`** | ``08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md`` (`./binchkn-monographs/08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md`) | **Part I** (Grammar Law) | Proof why `<T>`, prefix pointer types (`A * b;`), `;`, and bare `=` break $k=1$ parsing, restricting `Flavour C` to a read-only `bck view --c-style` pretty-printer. |
| **`09`** | ``09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md`` (`./binchkn-monographs/09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md`) | **Part II** (Census & Theory) | Reconciliation of the Repository Evidenced Census (`4–6` OCap languages) with the 200-language exploratory CSV + 7 `"Omni-200"` feature-collision theorems. |
| **`10`** | ``10-DEKKER-BINCHKN-OMNI-AND-THE-MISSING-HORIZON.md`` (`./binchkn-monographs/10-DEKKER-BINCHKN-OMNI-AND-THE-MISSING-HORIZON.md`) | **Part II** (Cross-Lab Audit) | Candid audit of Dekker's experimental lab status and open integer-to-handle forgery gap, directly motivating `Link[T @G]` and 7 initial research horizons. |
| **`11`** | ``11-POPULARITY-WEIGHTS-PARETO-CORE-AND-PAIN-POINTS.md`` (`./binchkn-monographs/11-POPULARITY-WEIGHTS-PARETO-CORE-AND-PAIN-POINTS.md`) | **Part II** (Ecosystem Analysis) | Legacy inertia gap (heuristic weights disclosed transparently), 80/20 Pareto Vital Core, and major-language design-regret ledger. |
| **`12`** | ``12-TWENTY-EIGHT-BLIND-SPOTS-AND-UNIFICATION.md`` (`./binchkn-monographs/12-TWENTY-EIGHT-BLIND-SPOTS-AND-UNIFICATION.md`) | **Part II** (3-Tier Ledger) | Honest partition of 28 systemic blind spots into **8 Core Language Laws**, **11 5-Ring Stdlib/OS Contracts**, and **9 Post-Baseline Research Passes/Tools**. |
| **`13`** | ``13-FRONTIER-THEORIES-PARADIGMS-AND-ALGORITHMS.md`` (`./binchkn-monographs/13-FRONTIER-THEORIES-PARADIGMS-AND-ALGORITHMS.md`) | **Part II** (`Tier 3` Research) | Five decoupled opt-in algorithmic designs: `MinEntropyConeSlice`, `GeodesicTileSynthesizer`, `ComposeDiachronicLens`, `CheckLyapunovFlow`, `CausalDisambiguateCEGIS`. |
| **`14`** | ``14-DUAL-FLAVOUR-COGNITIVE-COMPRESSION.md`` (`./binchkn-monographs/14-DUAL-FLAVOUR-COGNITIVE-COMPRESSION.md`) | **Part III** (Ergonomics) | Pedagogical model for second-class `in`/`inout` borrows, module-ceiling signature compression with mandatory `.bcki` expansion, and read-only C views. |
| **`15`** | ``15-BCAST-128BIT-RVSDG-ALGEBRA.md`` (`./binchkn-monographs/15-BCAST-128BIT-RVSDG-ALGEBRA.md`) | **Part III** (Stage-B IR) | 16-byte (`128-bit`, `4 nodes / 64B`) RVSDG node layout and 32-opcode structured algebra adopted by `../backend/crates/primary-bcast/`. |
| **`16`** | ``16-MASTER-IMPLEMENTATION-PLAN.md`` (`./binchkn-monographs/16-MASTER-IMPLEMENTATION-PLAN.md`) | **Part III** (Sequencing) | Phased engineering plan (`Phases 0–6`) locking Job 1 = `Freeze 0.2` semantic checker + Stage-A freestanding C11 backend before research passes. |
| **`17`** | ``17-COMPLETE-THEORETICAL-MAP-AND-GAP-AUDIT.md`` (`./binchkn-monographs/17-COMPLETE-THEORETICAL-MAP-AND-GAP-AUDIT.md`) | **Part III** (12-Hole Audit) | Six-layer theoretical map and formal resolutions to 12 adversarial holes (ABA saturation, `@G` outliving, fallible slabs, closures, DMA pins, `break`/`continue`, CT ISA, `morph`). |
| **`18`** | ``18-COMPREHENSIVE-DUAL-SYNTAX-GUIDE.md`` (`./binchkn-monographs/18-COMPREHENSIVE-DUAL-SYNTAX-GUIDE.md`) | **Part III** (Reference) | End-to-end Clean C-Brace `.bck` construct reference (100% valid `bck_ll1.py` syntax) paired with one-way `bck view --c-style` projections. |
| **`19`** | ``19-STANDARD-LIBRARY-AUDIT-AND-DUAL-SPEC.md`` (`./binchkn-monographs/19-STANDARD-LIBRARY-AUDIT-AND-DUAL-SPEC.md`) | **Part III** (5-Ring Stdlib) | Full specification of concentric Rings `0–4` (`bck.core`..`bck.frontier`), fallible slabs, real-`fsync` durability typestates, and safe `extern "C"` boundary rules. |
| **`20`** | ``20-NOVEL-ALGORITHMS-AND-DATA-STRUCTURES.md`` (`./binchkn-monographs/20-NOVEL-ALGORITHMS-AND-DATA-STRUCTURES.md`) | **Part III** (`Tier 3` Research) | Language-aligned data structures separating sealed `SWCG` wavefront graphs (`Coord32`) from recyclable `Link[T @G]` pools, scratch D&C, and residual `BPlusSlab`. |
| **`21`** | ``21-ATOMIC-BUILDING-BLOCKS-AND-CODEBASE-MAP.md`` (`./binchkn-monographs/21-ATOMIC-BUILDING-BLOCKS-AND-CODEBASE-MAP.md`) | **Part III** (Repo Audit) | Five orthogonal semantic building blocks and transparent separation of live tested repository files vs. planned future directories. |
| **`22`** | ``22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md`` (`./binchkn-monographs/22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md`) | **Part III** (Constitution) | The Twelve Constitutional Laws (`Laws I–XII`) now adopted across Dekker, Binchkn, Verid, and `../backend/`. |
| **`23`** | ``23-FREEZE-02-SEMANTIC-CHECKER-PASS.md`` (`./binchkn-monographs/23-FREEZE-02-SEMANTIC-CHECKER-PASS.md`) | **Part III** (`Tier 1` Live) | Executable 3-pass `Freeze 0.2` modular semantic checker in Python (`prototype/bck_sema.py`) and `#![forbid(unsafe_code)]` Rust (`checker/`), enforcing all 10 semantic diagnostics (`23 / 23` tests passing). |

---

### 4.2 The 200-Language Census Reconciliation & `"Omni-200"` Collapse Manifest

Preserved in ``../trials/binchkn/docs/data/exploratory_200_census_weights.csv`` (`./binchkn-monographs/data/exploratory_200_census_weights.csv`) (`200` language rows $\times$ `19` columns) and analyzed in ``../trials/binchkn/docs/09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md`` (`./binchkn-monographs/09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md`), Binchkn v3.0 permanently reconciles two distinct empirical instruments alongside this library's [66-Language $\times$ 30-Dimension Syntax Corpus](./data/syntax_corpus_66.csv):

1. **Authoritative Ground Truth vs. Exploratory 200-Language Survey (`exploratory_200_census_weights.csv`):**
   - **Preserving `unknown_unverified` Cells Without Forced Binary Guesses:** Chapter 09 reports the audited subset as `n = 81` coded languages + `119` long-tail `unknown_unverified` entries (with the published 200-row CSV recording `24` `evidenced_spec` rows + `58` `survey_coded` rows = `82` coded rows [`56` Pre-2012 Established + `26` Post-2012 Modern] and `118` `unknown_unverified` historical/niche rows). Every unverified cell remains explicitly `unknown_unverified` rather than fabricated to reach `/100` denominators.
   - **Splitting General-Purpose OCap Authority (`gp_ocap_authority`) From Domain-Sandboxed DSLs (`domain_sandboxed_dsl`):** Earlier `v2.8` drafts conflated `51 / 200` "no ambient I/O" languages. The reconciled dataset separates genuine **general-purpose Object-Capability / capability-effect languages (`~4–6` rows total across 200 languages: `E`, `Pony`, `Wyvern`, `Effekt`, `Austral`, `Unison`)** from **domain-restricted shaders, pure config evaluators, and smart-contract VMs (`20` coded rows such as `GLSL`, `WGSL`, `Jsonnet`, `CUE`, `Dhall`, `Rego`, `Move`, `Cairo`)** that lack POSIX `open()`/`socket()` only because they cannot compile general systems programs.
   - **Confirming the Genuine Empty Cell:** Across both the 66-language Dekker corpus ([Volume 03](./03-statistical-syntax-analysis-66-languages.md)) and the 200-language Binchkn survey, **freestanding bare-metal execution + ergonomic value error unions (`T ! E`) + compile-time Object-Capability authority (`using [...]` / `[ModulePolicy]`) + zero-GC regional/pool memory safety** is virtually unoccupied (`0` pre-2012 languages; `~1` post-2012 verbose linear predecessor `Austral`), validating Dekker, Binchkn, and Verid's shared strategic niche.
2. **Why `"Omni-200"` Collapses (Seven Pairwise Feature-Collision Theorems):**
   Pooling every popular mechanism from 200 languages fails mathematically due to seven hard pairwise collisions documented in Chapter 09 ( complementing [Volume 06 Section 1](./06-first-principles-clean-slate-language-verid.md)):
   - *(1)* Unrestricted loops/recursion $\times$ quantified dependent verification $\implies$ Turing/Rice undecidability;
   - *(2)* Global Hindley-Milner inference $\times$ subtyping + higher-rank polymorphism + ad-hoc overloading $\implies$ Wells's System F undecidability;
   - *(3)* Unrestricted shared mutable graphs $\times$ modular `requires`/`ensures` contracts $\implies$ the Frame Problem collapse;
   - *(4)* Multi-shot algebraic continuations $\times$ affine `iso` handles / DMA pins / `extern "C"` frames $\implies$ double-free or leaked linear resources (hence `@tail` vtable stratification by default);
   - *(5)* C/C++ prefix pointer declarations (`A * b;`) + `<T>` generics $\times$ stateless lexing $\implies$ destruction of $O(N)$ $k=1$ parsing;
   - *(6)* Multi-paradigm kitchen-sink unions (PL/I, C++) $\times$ human cognition $\implies$ overflow of Cowan's $4 \pm 1$ working-memory chunk limit;
   - *(7)* Tracing-GC write barriers / atomic RC traffic $\times$ freestanding `@isr` & SIMD layout $\implies$ destruction of deterministic silicon execution.

---

### 4.3 The 3-Tier 28-Blind-Spot Classification Ledger

Preserved from ``../trials/binchkn/docs/12-TWENTY-EIGHT-BLIND-SPOTS-AND-UNIFICATION.md`` (`./binchkn-monographs/12-TWENTY-EIGHT-BLIND-SPOTS-AND-UNIFICATION.md`), all **28 systemic blind spots** (+ 3 foundational memory/totality anchors) identified across modern programming ecosystems are partitioned into their **honest enforcement layer** so core typecheckers stay sub-millisecond and polynomial:

| Enforcement Tier | Count | Blind-Spot IDs & Mechanisms | Exact Verification Boundary |
| :--- | :---: | :--- | :--- |
| **Tier A — Core Language & Checker Laws** (`Freeze 0.1 / 0.2` & `primary-ir`) | **`8` Laws** *(5 numbered + 3 foundational)* | **Foundational A:** Unforgeable `Link[T @G]` / `Id<R @G]` (`E_LINK_FORGERY`, `E_BRAND_ESCAPE`, saturating `gen`, trapping `~>`) · **Foundational B:** Second-class `in`/`inout` disjoint access paths + `iso` (`E_SECOND_CLASS_ESCAPE`, `E_ALIAS_OVERLAP`, `E_USE_AFTER_MOVE`) · **Foundational C:** Structured loop & `T ! E` totality (`must`, `E_LOOP_CTRL`, zero exceptions) · **`#4a`:** Source-level `secret` branch/index ban (`E_SECRET_BRANCH`) · **`#14`:** Bounds-checked endian wire primitives (`u16[le]..u64[be]`) · **`#15a`:** Quarantined `extern "C"` boundary (`using [UnsafeHw]` + `@tail` callbacks) · **`#18`:** Hermetic `const`/`comptime` (`using []`) · **`#22`:** Capability-safe module imports (`E_CAP_ESCALATION`). | Checked 100% statically in polynomial modular passes (`dekker-dir`, `bck-freeze02-sema`, `verid0`, and `primary-ir`). |
| **Tier B — 5-Ring Standard Library & OS Contracts** (`Rings 0–4` Runtime-Backed) | **`11` Contracts** *(+ DMA Ticket)* | **`#8`:** Strict IEEE-754 `DetF32`/`DetF64` (`math.det`) · **`#9`:** Ghost-branded multi-clock `Instant[@Mono \| @Tai \| @Utc \| @Sample]` (`sys.clock`) · **`#10`:** Frame-branded `Point[@Frame]`/`Vec3[@Frame]` affine spaces (`math.affine`) · **`#11`:** Remainder-exact `Conserved[T]` splits (`core.units`) · **`#12`:** Stratified `Utf8Str` vs. `NfkcIdent` vs. `GraphemeIter` (`core.str`) · **`#13`:** Real-`fsync` crash-consistency typestates `@Volatile -> @Flushed -> @Anchored` (`sys.fs`) · **`#19a`:** Mandatory-capacity `Channel[T, Cap, Policy]` saturation policies (`sys.sync`) · **`#20`:** Linear cancellation & Saga `compensate` scope guards (`sys.sync`) · **`#23`:** `@Tenant` row brands (`IDOR` defense) & `Untrusted[Str]` provenance (`sys`) · **`#24`:** Finite-enum-only `Telemetry` labels (`frontier.telemetry`) · **`#28`:** Monotonic witness `Lease[T, MaxAge]` sensor freshness (`sys.clock`) · **DMA Extension:** `DmaTicket[Buf@Pinned]` consuming `iso Buf` during in-flight hardware I/O. | Encoded via existing types, `@Brand`s, and `iso` typestates; backed by real OS syscalls and hardware barriers in `Std.*` / `bck.*` / `vd.*`. |
| **Tier C — Post-Baseline Static Passes & External Tools** (Decoupled from `check`) | **`9` Tooling Families** *(`#1–7`, `#15b`, `#16/17`, `#19b/21`, `#25–27`)* | **`#1`:** `morph` schema migration pass + `drop_to_residual` byte columns · **`#2`:** Post-codegen basic-block WCET, stack & energy envelope analyzer · **`#3`:** Heterogeneous CPU/GPU/NPU `@schedule` kernel lowering · **`#5`:** Stage-B Constant-Time ISA whitelist + `objdump` disassembly regression corpus · **`#6`:** Multiparty session-type choreographic deadlock projection · **`#7`:** Content-addressed spec-to-`impl_hash` causal provenance lockfiles (`.dmeta` / `bck.lock`) · **`#15b`:** Link-time `.bck_abi` ELF/PE cross-language section checker · **`#16/17`:** OS NUMA topology page bindings & `#MC` ECC trap handlers · **`#19b/21`:** Whole-graph Tarjan SCC / Lyapunov flow verifier & single-seed Ring-4 `Dst` simulator · **`#25/26/27`:** `@incremental` memoization, mutation testing oracles, and AST-aware VCS merge drivers. | Strictly **excluded** from fast baseline `check` (Constitutional Law X); built as opt-in post-codegen analyzers and external verification harnesses. |

---

### 4.4 Preserved Specifications, Checkers, Negative-Trap `corpus/` & `rosetta/01..07.bck` Manifest

Every normative specification file, executable checker, adversarial trap module, and Rosetta Stone program from the standalone Binchkn repository is preserved intact under [`../trials/binchkn/`](https://github.com/SamKeightley/dekker/tree/main/binchkn)):

| Archive Category | Preserved Paths in `../trials/binchkn/` | Verification & Archival Completeness |
| :--- | :--- | :--- |
| **Workspace Manifest & Agent Governance** | [`../trials/binchkn/README.md`](https://github.com/SamKeightley/dekker/tree/main/binchkn)README.md) · [`../trials/binchkn/AGENTS.md`](https://github.com/SamKeightley/dekker/tree/main/binchkn)AGENTS.md) · [`../trials/binchkn/bck.toml`](https://github.com/SamKeightley/dekker/tree/main/binchkn)bck.toml) · [`../trials/binchkn/DEFERRED.md`](https://github.com/SamKeightley/dekker/tree/main/binchkn)DEFERRED.md) · [`../trials/binchkn/LICENSE`](https://github.com/SamKeightley/dekker/tree/main/binchkn)LICENSE) | `100%` preserved; records binary magic `0x4E4B4342` (`"BCKN"`), Apache-2.0 license, and quarantine charter. |
| **`Freeze 0.1` Baseline Spec & Formal Grammar** | [`../trials/binchkn/SPEC.md`](https://github.com/SamKeightley/dekker/tree/main/binchkn)SPEC.md) · [`../trials/binchkn/grammar/binchkn.ebnf`](https://github.com/SamKeightley/dekker/tree/main/binchkn)grammar/binchkn.ebnf) · [`../trials/binchkn/spec/01-lexicon.md`](https://github.com/SamKeightley/dekker/tree/main/binchkn)spec/01-lexicon.md) through [`../trials/binchkn/spec/11-semantics.md`](https://github.com/SamKeightley/dekker/tree/main/binchkn)spec/11-semantics.md) | Complete 11-chapter `Freeze 0.1` normative baseline (`01-lexicon`, `02-grammar`, `03-modules-profiles`, `04-types`, `05-places-ownership`, `06-control-errors`, `07-memory`, `08-capabilities-secrets`, `09-runtime-ffi`, `10-diagnostics`, `11-semantics`) + $k=1$ `LL(1)` EBNF. |
| **Executable Python & `#![forbid(unsafe_code)]` Rust Checkers** | [`../trials/binchkn/prototype/bck_ll1.py`](https://github.com/SamKeightley/dekker/tree/main/binchkn)prototype/bck_ll1.py) · [`../trials/binchkn/prototype/bck_sema.py`](https://github.com/SamKeightley/dekker/tree/main/binchkn)prototype/bck_sema.py) · [`../trials/binchkn/checker/Cargo.toml`](https://github.com/SamKeightley/dekker/tree/main/binchkn)checker/Cargo.toml) · [`../trials/binchkn/checker/src/lib.rs`](https://github.com/SamKeightley/dekker/tree/main/binchkn)checker/src/lib.rs) · [`../trials/binchkn/tests/test_bck_ll1.py`](https://github.com/SamKeightley/dekker/tree/main/binchkn)tests/test_bck_ll1.py) · [`../trials/binchkn/tests/test_bck_sema.py`](https://github.com/SamKeightley/dekker/tree/main/binchkn)tests/test_bck_sema.py) | Synchronized zero-dep Python 3 (`bck_ll1.py` + `bck_sema.py`) and zero-dep Rust (`bck-freeze02-sema`) `Freeze 0.1 + 0.2` implementations + unit suites (`23 / 23` tests). |
| **Adversarial Conformance & Negative-Trap Corpus** | [`../trials/binchkn/corpus/INDEX.md`](https://github.com/SamKeightley/dekker/tree/main/binchkn)corpus/INDEX.md) · `corpus/positive/` (`w0_runqueue.bck` .. `w4_cli.bck`) · `corpus/negative/` (`21` trap modules: `e_ambient_io.bck`, `e_angle_generic.bck`, `e_bare_eq.bck`, `e_chained_cmp.bck`, `e_cycle_schema.bck`, `e_export_missing.bck`, `e_isr_alloc.bck`, `e_link_forge.bck`, `e_missing_cap.bck`, `e_mixed_bool.bck`, `e_must_else.bck`, `e_mut_alias.bck`, `e_nonexhaustive.bck`, `e_ref_escape.bck`, `e_secret_branch.bck`, `e_secret_index.bck`, `e_semicolon.bck`, `e_typestate.bck`, `e_unit_mismatch.bck`, `e_unused_result.bck`, `e_use_after_move.bck`) · [`../trials/binchkn/typechecks/README.md`](https://github.com/SamKeightley/dekker/tree/main/binchkn)typechecks/README.md) | `5` positive workload derivations (`w0`–`w4`), `21` targeted negative compile-fail traps, and hand-traced typing derivations (`typechecks/`). |
| **Canonical 7-Program Clean C-Brace Rosetta Suite** | [`../trials/binchkn/rosetta/01_verlet_soa.bck`](https://github.com/SamKeightley/dekker/tree/main/binchkn)rosetta/01_verlet_soa.bck) (64B `Columnar` SoA Verlet + `[m/s]` units) · [`02_ingest_pipeline.bck`](https://github.com/SamKeightley/dekker/tree/main/binchkn)rosetta/02_ingest_pipeline.bck) (`using [Net, Store, Clock]` OCap pipeline) · [`03_escrow_typestate.bck`](https://github.com/SamKeightley/dekker/tree/main/binchkn)rosetta/03_escrow_typestate.bck) (`Escrow@Created -> @Funded -> @Released` + `pick`) · [`04_wire_parser.bck`](https://github.com/SamKeightley/dekker/tree/main/binchkn)rosetta/04_wire_parser.bck) (endian wire parser + `secret` MAC check) · [`05_specs_and_mocks.bck`](https://github.com/SamKeightley/dekker/tree/main/binchkn)rosetta/05_specs_and_mocks.bck) (`verify` laws + `handle ... with` mocks) · [`06_baremetal_isr.bck`](https://github.com/SamKeightley/dekker/tree/main/binchkn)rosetta/06_baremetal_isr.bck) (`@profile(freestanding)` `@isr` + cyclic `Link[TaskNode @G]`) · [`07_scavenge_logs.bck`](https://github.com/SamKeightley/dekker/tree/main/binchkn)rosetta/07_scavenge_logs.bck) (`@profile(script)` OCap CLI filter) | All `7` canonical `.bck` programs preserved (alongside historical `rosetta/v2.2/`, `docs/v2.9/`, and `docs/research/` primary language-evidence text snapshots for audit provenance). |

> [!TIP]
> **Archive Readiness Verdict:** With all 24 v3.0 chapters, the analytical PDF, the 200-language reconciled CSV, the `Freeze 0.1` 11-part specification, the `Freeze 0.2` Python and `#![forbid(unsafe_code)]` Rust semantic checkers, all 26 `corpus/` positive/negative conformance modules, and all 7 `rosetta/*.bck` programs preserved under [`../trials/binchkn/`](https://github.com/SamKeightley/dekker/tree/main/binchkn))—and their core handle, borrow, capability, C11, and `BCAST` RVSDG semantics unified into [`../backend/`](https://github.com/SamKeightley/dekker/tree/main/backend))—the standalone external `Binchkn` GitHub repository can be archived cleanly with **zero loss of code, proofs, data, or historical provenance**.
