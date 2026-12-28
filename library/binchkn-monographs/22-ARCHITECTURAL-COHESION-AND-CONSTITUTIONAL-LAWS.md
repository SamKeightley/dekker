# 22 — Architectural Cohesion & The Twelve Reconciled Constitutional Laws

← [21 — Core Building Blocks & Honest Repository Map](./21-ATOMIC-BUILDING-BLOCKS-AND-CODEBASE-MAP.md) · `Index` (`./INDEX.md`) · Next: `23 — Freeze 0.2 Semantic Checker Pass →` (`./23-FREEZE-02-SEMANTIC-CHECKER-PASS.md`)

---

## 1. Cohesion Across Syntax, Memory, Capabilities & Agent Tooling

Reconciling `v2.8`'s design extensions back onto `Freeze 0.1` produces a tighter, contradiction-free architecture:
1. **One Canonical Clean C-Brace Surface (`.bck`):** Keeping `{ ... }` blocks and `//` comments while banning `;`, `<T>`, prefix types, `public`, and bare `=` preserves $O(N)$ $k=1$ `LL(1)` parsing without dual-parser contradictions or indentation drift.
2. **Honest Second-Class Borrows + Complete Generational `Link[T @G]` Pools:** Naming non-escaping parameter borrows `in` and `inout` simplifies day-to-day calls, while unforgeable `Link[T @G]` handles (with `@G` pool-scope confinement, saturating `u32::MAX` retirement, deterministic `~>` trap on stale access, and `pool.get` $\to$ `Option` recovery) handle cyclic graphs safely without a tracing GC.
3. **Explicit `.bcki` Outlines Over Token Golf:** Even when module-level capability ceilings (`module ... using [...]`) and implicit brand pass-through keep source lines compact ($\le 3$–$4$ chunks), `bck outline` always expands full per-function authority and brands so humans and AI agents have a complete boundary contract without reading callee bodies.
4. **Boring Baseline First, Verified Research Second:** Grounding execution in a complete semantic checker and freestanding C11 backend first ensures every advanced research goal (native Carry-Flag ABI, CT ISA whitelist, Diachronic `morph` residuals, DST, and counterfactual forks) is judged against working tests rather than paper estimates.

---

## 2. The Twelve Constitutional Laws of Binchkn (`v2.9`)

| Law | Name | Normative Rule |
| :-: | :--- | :--- |
| **I** | **Single Canonical $O(N)$ `LL(1)` Surface** | Binchkn parses **one** authoritative syntax: `Freeze 0.1` Clean C-Brace (`.bck`) with $k=1$ lookahead and zero symbol-table feedback. Alternative C++/C# skins exist only as non-parsed read-only views (`bck view --c-style`). |
| **II** | **No Undefined Behavior in Safe Code** | Every safe operation is total or deterministically checked (checked arithmetic by default, bounds-checked slices, trapping `~>`, structured `break`/`continue`); raw hardware/FFI pointers require `using [UnsafeHw]`. |
| **III** | **Second-Class `in`/`inout` Exclusivity** | Parameter borrows (`in`, `inout`) are second-class—never stored in structs or returned across frames—and checked for pairwise disjoint syntactic access paths at call sites. |
| **IV** | **Unforgeable Generational `Link[T @G]` Law** | Pool handles carry `(slot, gen)` + existential instance brand `@G`, cannot be cast from integers, cannot outlive `@G`, retire slots permanently at max generation, **trap on stale `~>`**, and expose `pool.get` $\to$ `Option` for recovery. |
| **V** | **Zero Ambient Authority (`using [...]`)** | No safe runtime function, stdlib ring, third-party package, or `const` compile-time function may access files, sockets, clocks, entropy, or hardware without an explicit `using [...]` capability. |
| **VI** | **Expanded `.bcki` Contract Sufficiency** | Whenever module shorthands elide capabilities or brands inside `.bck` bodies, `bck outline` (`.bcki`) must print the **complete inferred `using [...]` set, `@Brand` parameters, units, and contracts** on every signature. |
| **VII** | **Fallible & Freestanding-First Storage** | Rings `0`–`2` (`bck.core`, `bck.math`, `bck.data`) operate over caller-provided memory with explicit fallible `T ! AllocErr` / `PoolFull` returns and zero OS/MMU dependencies. |
| **VIII** | **Real Barriers Behind Physical Typestates** | Durability typestates (`@Volatile -> @Flushed -> @Anchored`) and DMA tickets (`@Pinned`) may advance only across real OS/hardware synchronization barriers (`fsync` + dir `fsync`, completion queues). |
| **IX** | **End-to-End `secret` Discipline** | `secret` values forbid source-level branching/indexing (`E_SECRET_BRANCH`), zeroize via volatile barriers on exit, and require backend disassembly verification before claiming ISA constant-time security. |
| **X** | **Fast Decidable Core Typechecking** | `bck check` stays strictly local and polynomial (`QF_LIA` intervals, units, access paths, capabilities). Whole-graph Tarjan/Lyapunov analyses and CEGIS mutant synthesis stay in separate opt-in tools. |
| **XI** | **Residual-Preserving Schema Evolution** | Any future `morph` migration pass must route dropped fields to preserved residual storage (`drop_to_residual`) so rolling back (`v2 -> v1 -> v2`) cannot silently destroy persisted data. |
| **XII** | **Epistemic Candor & Quarantine Law** | Paper proposals, heuristic survey weights, and proxy token counts must never be reported as verified compiler measurements, and Binchkn remains strictly quarantined from Dekker until all four Graduation Gates pass. |
