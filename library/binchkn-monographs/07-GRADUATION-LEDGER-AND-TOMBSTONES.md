# 07 — Graduation Ledger & Counterfactual Tombstones

← [06 — Nine-Language Empirical Study](./06-NINE-LANGUAGE-BENCHMARK-STUDY.md) · `Index` (`./INDEX.md`) · Next: `08 — C-Family Syntax Cost & Brace Hybrid →` (`./08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md`)

---

## 1. Quarantine Policy & Graduation Gates

Binchkn (`/bin/chkn`) is strictly quarantined as an independent research repository. No mechanism studied here is proposed to external compiler projects (such as the Dekker lab) until it clears four gates:
1. **Gate 1 — Strict $O(N)$ `LL(1)` ($k = 1$) Parse & Decidable Modular Check:** Stateless lexing, 1-token lookahead, and polynomial local checking.
2. **Gate 2 — Written Law + Conformance & Negative-Trap Corpus:** Formal typing/operational rule plus 100% pass/reject coverage in `tests/`.
3. **Gate 3 — Executable Backend Verification:** Compiled through at least the Stage-A C11 backend (and Stage-B native backend for ABI/ISA claims) with measured binary and cycle numbers.
4. **Gate 4 — Measured Ergonomic Value:** Verified `.bcki` outline sufficiency and real `tiktoken` BPE measurements without violating the $\le 3$-chunk per-line readability rule.

---

## 2. Reconciled Mechanism Scorecard (`BCK-01` through `BCK-11`)

| ID | Mechanism | Current Epistemic & Implementation Status | Remaining Work Before Graduation |
| :--- | :--- | :--- | :--- |
| **BCK-01** | **Clean C-Brace `LL(1)` + `break`/`continue` + Banned `=`** | **`[Freeze 0.1 + v2.9 Checker Live]`** (`E_BARE_EQ`, `E_LOOP_CTRL`, `E_AMBIGUOUS_BOOL`, `E_CHAINED_CMP`). | Lock `SPEC.md` `Freeze 0.2` grammar patch for `break`/`continue`. |
| **BCK-02** | **Second-Class `in` / `inout` Borrow Convention + `iso`** | **`[Syntax Live / Freeze 0.2 Law Written]`** | Implement full Disjoint Syntactic Access-Path & `iso` linear consumption pass. |
| **BCK-03** | **Generational `Link[T @G]` Pool Lifecycle** | **`[Syntax Live / Freeze 0.2 Law Written]`** (`mint`, saturating `destroy`, trapping `~>`, `pool.get` $\to$ `Option`). | Implement `@G` existential brand escape check and C11 pool runtime test suite. |
| **BCK-04** | **Declarative `Columnar[Schema, N]` + `[unit]` Algebra** | **`[Syntax Live]`** (`rosetta/01_verlet_soa.bck`). | Implement Abelian unit exponent unifier + Stage-A `alignas(64)` C11 SoA codegen. |
| **BCK-05** | **OCap Effects (`using [...]`) + `@tail` / `@isr` Rules** | **`[Syntax + @isr Arena/Par Gate Live]`** (`E_ISR_ALLOC`, `E_ISR_ASYNC`). | Implement call-graph capability propagation, `@max_stack` byte sum, and `@tail` C11 vtables. |
| **BCK-06** | **`T ! E` Value Errors + `must ... else fail` Guards** | **`[Syntax + Hole Fact Capture Live]`** (`rosetta/04_wire_parser.bck`). | Implement `QF_LIA` + `KnownBits` redundancy solver and Stage-A tagged-struct lowering. |
| **BCK-07** | **Carry-Flag (`CF=1`) Native Machine Error ABI** | **`[Research Hypothesis — Unimplemented]`** | Benchmark against Stage-A C11 structs once Stage-B x86-64/ARM64 emitter exists. |
| **BCK-08** | **`secret` Source Gate + Backend CT ISA Whitelist** | **`[Source Branch Gate Live (`E_SECRET_BRANCH`)]`**; backend ISA whitelist is **`[Research Goal]`**. | Build constant-latency instruction verifier + objdump disassembly regression corpus. |
| **BCK-09** | **`.bcki` Outlines (`bck outline`), `??` Holes & `--agent-diag`** | **`[Freeze 0.1 Live]`** (`49.3%` subword outline compression across `rosetta/`). | Expand inferred module-ceiling capabilities & brands automatically in `.bcki` output. |
| **BCK-10** | **5-Ring `bck.*` OS/Freestanding Library & Fallible Slabs** | **`[Paper Architecture Specified]`** (Ch. 19). | Implement Ring 0 (`bck.core`) and Ring 2 (`Pool`, `Slice`, `SwissMap`) on Stage-A C11. |
| **BCK-11** | **`BCAST` 16B RVSDG, Diachronic `morph`, Lyapunov & CEGIS** | **`[Long-Horizon Research Goals — Unimplemented]`** | Defer strictly until after `Freeze 0.2` checker + Stage-A C11 backend pass self-tests. |

---

## 3. Counterfactual Tombstone Ledger (Ruled-Out Designs)

| Date | Ruled-Out Design | Observed Failure / Contradiction | Revisit Only If |
| :--- | :--- | :--- | :--- |
| `2026-12-27` | **Co-equal parsed `Flavour C` (`.bckc`) frontend** | Reintroducing `<T>`, prefix types, `public`, `;`, and bare `=` into a second parser directly contradicts the $k=1$ `LL(1)` proof (Ch. 04/08) and splits tooling. `Flavour C` is restricted strictly to a non-parsed pretty-printer view (`bck view --c-style`). | Never as an authoritative parsed grammar. |
| `2026-12-27` | **Significant indentation + `#` comment drift in `.bck`** | Created two incompatible versions of Binchkn across early vs. late chapters (`{}` + `//` in Freeze 0.1 vs. indent + `#` in Ch. 17–21). Freeze 0.1 Clean C-Brace `{ ... }` + `//` is the single canonical `.bck` surface. | Never. |
| `2026-12-27` | **Silent `None` / default return on stale `h ~> field`** | Proposed briefly in `v2.8` Hole #1; masks use-after-destroy logic bugs and contradicts `Freeze 0.1`. `~>` must trap/fault deterministically on stale generation; recoverable lookup uses `pool.get(h) -> Option[in T]`. | Never. |
| `2026-12-27` | **Generation-less `Coord16`/`Coord32` on recyclable pools** | Bitmasking `(slot & MASK)` prevents spatial OOB but permits temporal ABA slot-reuse corruption after `destroy`. Recyclable pools require generational `Link[T @G]` with saturating retirement. | Only inside sealed append-only slabs lacking `destroy`. |
| `2026-12-27` | **Angle-bracket generics `Foo<T>` & prefix types `T x`** | Break $k=1$ `LL(1)` stateless parsing (`f(a < b, c > (d))` and `A * b;`). | Never. |
| `2026-12-27` | **Tarjan / Lyapunov / CEGIS inside core typechecking** | Violates sub-millisecond modular checking simplicity; advanced whole-graph analyses and mutant synthesis belong in opt-in verification passes (`bck verify` / `bck cegis-fork`). | Never inside baseline `bck check`. |
