# 01 — Research Foundations & Multi-Disciplinary Evidence Matrix

← [00 — Executive Status & Freeze 0.1 Reconciliation](./00-STATUS-AND-FREEZE-RECONCILIATION.md) · `Index` (`./INDEX.md`) · Next: `02 — Memory, Generational Handles & Security →` (`./02-MEMORY-AND-SECURITY-LS-UCA.md`)

---

## 1. Escaping Legacy Accidents Without Breaking Ergonomics

Most mainstream languages inherited C's punctuation, Algol's control structures, and Simula's heap-allocated object graphs through historical path dependence rather than controlled usability or hardware evaluation:
- **Ambiguous Punctuation Bundles:** C's 15-tier operator precedence table, overloaded `=` vs. `==`, `<...>` template brackets (adopted by C++, Java, C#, Rust, and Vala), and prefix pointer declarations (`Type *x;`) create lexer-parser feedback loops and recurring defect classes.
- **Architectural Boundaries Left to Convention:** Best practices such as *Functional Core, Imperative Shell*, *Sans-I/O protocol state machines*, *Information Hiding*, and *Design by Contract* routinely erode in production because compilers allow any helper deep in a call graph to perform ambient file, network, or clock I/O.

**Binchkn (`/bin/chkn`)** treats syntax as a decomposable bundle: retaining familiar `{ ... }` block structure and `//` comments (`Freeze 0.1`) while stripping the specific tokens (`;`, `<T>` generics, prefix types, bare `=`, and ambient syscalls) that cause parser ambiguity or hidden side effects.

---

## 2. Comparative Multi-Disciplinary Evidence Matrix

| Research Pillar & Source | Empirical Finding or Formal Result | Adoption in Binchkn (`Freeze 0.1` vs. Research Goals) |
| :--- | :--- | :--- |
| **Empirical HCI Syntax** — Stefik & Siebert (*ACM TOCE*, 2013) | Controlled trials found C-style `for(;;)`, symbolic `&&`/`\|\|`/`!`, and overloaded `=` yielded low novice accuracy, whereas distinct assignment operators and word booleans (`and`, `or`, `not`) reduced errors. | **`[Freeze 0.1]`** Ban bare `=` (`E_BARE_EQ`); separate `:` (type), `:=` (bind), `<-` / `+=` (mutate), and `==` (compare); use `and`/`or`/`not` and newline termination inside Clean C-Brace `{ ... }` blocks. |
| **Natural Control Flow** — Pane, Ratanamahatana & Myers (*IJHCS*, 2001) | `73%` of natural problem loops iterated over collections/aggregates rather than manual index counters, and `54%` of conditions took flat guard form. | **`[Freeze 0.1 / 0.2]`** Primary `for x in items` / `repeat while` loops with structured `break`/`continue`, `\|>` and `?>` pipelines, and positive `must <cond> else fail ...` guards. |
| **Reference Capabilities** — Clebsch et al., *Pony* (*AGERE*, 2015) | Alias-denial capabilities (`iso`, `val`, etc.) prevent data races statically and enable zero-copy ownership handoffs across actors. | **`[Freeze 0.1 / 0.2]`** Storage capabilities `val`, `mut`, `iso` (+ `secret`), paired with second-class non-escaping parameter projections `in` and `inout`. |
| **Linear Reuse Analysis** — Reinking et al., *Perceus* (*PLDI*, 2021) | Precise linear reference counting with reuse analysis compiles unique algebraic updates into in-place mutations (*Functional But In-Place*, FBIP) without a tracing GC. | **`[Freeze 0.1 Syntax / Research Backend]`** `e@State(...)` typestate morphing and scoped `arena` blocks; compile-time slot reuse and Laminar Strata (`LS-UCA`) targeted for native lowering after the Stage-0 C11 backend. |
| **Branded Graph Permissions** — Yanovski et al., *GhostCell* (*ICFP*, 2021) | Separating cyclic node handles from a rank-2 branded pool permission enables safe cyclic graphs (lists, CFGs, DOMs) without per-edge reference-count cycles. | **`[Freeze 0.1 / 0.2]`** `topology` pools branded by `@G` with generational `Link[Node @G]` handles (`~>` trapping dereference; `pool.get` recoverable `Option` lookup). |
| **Algebraic Effects & OCap** — Leijen, *Koka* (*POPL*, 2017); Miller (*OCap*, 2006) | Row-typed effect handlers unify error/state/async abstractions via evidence-passing without `sync`/`async` coloring; Object Capabilities eliminate ambient authority. | **`[Freeze 0.1]`** `effect` declarations and explicit `using [Net, Store, Clock]` capability lists; `@tail` C-vtable lowering specified for Stage-0/1 compilation. |
| **Content-Addressed ASTs** — Chiusano & Bjarnason, *Unison* | Hashing normalized ASTs prevents diamond version collisions and enables sound incremental verification caching. | **`[Freeze 0.1 Prototype]`** Dual digest tracking (`impl_hash` + `@since(N)`-invariant `abi_hash`) prototyped over normalized token streams in `prototype/bck_ll1.py`. |
| **Modularity & Working Memory** — Parnas (1972), Page-Jones, Cowan (2001) | Working memory holds $4 \pm 1$ chunks; leaked struct layouts and positional parameter swaps drive high-connascence bugs. | **`[Freeze 0.1]`** Line-1 `module ... exports [...]`, module-opaque `schema` fields, `pick` structural projections, and `@label` / `@field`-punned arguments. |

---

## 3. Explicit Non-Goals & Decidability Boundaries

1. **No Unbounded SMT Search in Typechecking:** Whole-program quantified SMT queries trigger unpredictable solver timeouts (Rice's Theorem cliff). Automatic checks stay within decidable modular linear bounds (`QF_LIA` + `KnownBits` intervals), promoting dynamic checks explicitly via `must`. Keep graph-wide passes (Tarjan/Lyapunov/CEGIS) out of the core typechecker.
2. **No Shadow Macro Language:** Neither C text macros nor procedural token-stream macros exist; compile-time logic uses pure `const` functions (`using []`).
3. **No Undefined Behavior in Safe Code:** Every safe construct has deterministic semantics (checked arithmetic by default, bounds-checked slices, generational `Link[T @G]` checks, and zero uninitialized reads); raw hardware pointers and MMIO require `using [UnsafeHw]`.
