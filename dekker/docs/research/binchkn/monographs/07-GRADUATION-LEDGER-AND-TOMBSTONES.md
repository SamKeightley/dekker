# 07 — Graduation Ledger & Counterfactual Tombstones

← [06 — Nine-Language Benchmark Study](./06-NINE-LANGUAGE-BENCHMARK-STUDY.md) · [Documentation Index](./INDEX.md)

> Research record. “Verified (`LL(1)`)” in the v2.2 scorecard means the construct parsed in the research study. Freeze 0.1 graduation requires [`../prototype/bck_ll1.py`](../prototype/bck_ll1.py) to accept the freeze Rosetta suite and reject the negative corpus. See [`00-FREEZE-RECONCILIATION.md`](./00-FREEZE-RECONCILIATION.md).

---

## 1. Quarantine Policy & The Four Mandatory Graduation Gates

**Binchkn (`/bin/chkn`)** is strictly isolated as an independent language and compiler laboratory. No experimental grammar construct, memory stratum rule, or agent CLI protocol crosses over into external production toolchains (such as Dekker) unless it clears all four objective gates:

1. **Gate 1 — Strict $O(N)$ `LL(1)` ($k = 1$) Decidability:** Zero lexer-parser symbol-table feedback loops, zero unbounded lookahead or speculative backtracking, and sub-millisecond modular function verification.
2. **Gate 2 — Dual-Sympathy Token Reduction:** Demonstrated subword BPE token reduction across both authoring (`.bck` vs. Rust/C/C++/C#/Go/Zig baselines) and agent exploration (`.bcki` outline vs. full module source).
3. **Gate 3 — Hardware Instruction & Footprint Parity:** Zero extra hot-path instructions compared to optimal hand-written C/Rust/Zig (packed `VFMADD`/`FMLA` on `Columnar`, 2-byte `JC` on `! Err`, branchless `AND` mask on `~>` coordinates, `4–24 KiB` minimal freestanding binaries).
4. **Gate 4 — Negative-Corpus Fail-Closed Soundness:** `100%` static rejection of adversarial test cases (`E_BARE_EQ`, `E_AMBIGUOUS_BOOL`, `E_CHAINED_CMP`, `E_ISR_ALLOC`, `E_ISR_ASYNC`, `E_SECRET_BRANCH`).

---

## 2. Measured Mechanism Scorecard (`BCK-01` through `BCK-10`)

| ID | Mechanism | Friction Solved | Empirical / Verification Evidence | Status |
| :--- | :--- | :--- | :--- | :--- |
| **BCK-01** | **Declarative `Columnar[Schema, N]` + `[unit]` Algebra** | Manual AoS-to-SoA struct duplication & unit wrapper types | `173` BPE tokens in `01_verlet_soa.bck` vs. `256` Rust (`-32.4%`), `263` C23 (`-34.2%`), `265` C# (`-34.7%`). | **Verified (`LL(1)`)** |
| **BCK-02** | **`LS-UCA` Laminar Strata (Stratum 0 Loop Rewind + Stratum 1 `DPS`)** | Arena loop high-water-mark bloat & heap `malloc` overhead | 1-instruction `MOV r13, r12` iteration watermark reset bounds loop scratch RAM to $O(1)$ iteration footprint; `DPS` eliminates return copies. | **Specified (v2.2)** |
| **BCK-03** | **Ghost-Branded `topology[T] @G` & Masked `Coord16`/`Coord32` (`~>`)** | Cyclic mutable graphs + raw 64-bit pointer OOB / Spectre-PHT exploits | 50–75% smaller links; branchless `coord & CAPACITY_MASK` confines architectural & speculative loads without `LFENCE`. | **Verified (`LL(1)`)** |
| **BCK-04** | **`secret` Constant-Time & Volatile-Zeroized Capability Mode** | Timing side-channels & compiler dead-store removal of key wipes | Statically rejects branching/indexing on `secret` values (`E_SECRET_BRANCH`) and emits non-elidable volatile Stratum zeroization. | **Verified (`LL(1)`)** |
| **BCK-05** | **OCap Algebraic Effects (`using [...]`) + `@tail` / `@isr` Stratification** | Ambient supply-chain authority, colored `async` functions, & C FFI callbacks | Zero-cost `@tail` C-vtables cross `extern "C"` safely; `@isr` statically rejects `arena` (`E_ISR_ALLOC`) and `par` (`E_ISR_ASYNC`). | **Verified (`LL(1)`)** |
| **BCK-06** | **Carry-Flag Error ABI (`-> T ! E` in `CF=1`) + `must ... else fail`** | `.eh_frame` binary bloat, `Result` tag unpacking, & negated-guard bugs | Cut `04_wire_parser.bck` to `283` tokens vs. `414` Rust (`-31.6%`) and `426` C23 (`-33.6%`); lowers to 2-byte `JC .L_cold_fail`. | **Verified (`LL(1)`)** |
| **BCK-07** | **In-Place Typestate Morphing (`e@State(...)`)** | Multi-line `PhantomData` / rvalue struct reconstruction ceremony | `215` tokens in `03_escrow_typestate.bck` vs. `247` Rust and `282` C++23; mutates changed fields in place via Perceus Stratum 2. | **Verified (`LL(1)`)** |
| **BCK-08** | **Clean C-Brace `LL(1)` Exclusive 3-Bracket Partitioning** | C-family familiarity without `<T>` lookahead stalls or Rust `{}` literal clashes | `{...}` scopes, `[...]` compile-time meta, `(...)` values/constructors: `+0.5%` raw token delta vs. `do...end` with `100%` $k=1$ `LL(1)` speed. | **Verified (`LL(1)`)** |
| **BCK-09** | **`.bcki` Outlines (`bck outline`), `??` Holes & `<35`-Token `--agent-diag`** | LLM context-read burn & multi-turn compile-fix cascades | Cuts context read tokens by `55.9%` across all 7 Rosetta modules (`1,778` $\rightarrow$ `784` BPE tokens). | **Verified (`LL(1)`)** |
| **BCK-10** | **`@profile(script)` Auto-Derived OCap CLI** | Verbose `argparse`/`clap`/`flag` boilerplate & un-sandboxed scripts | `104` tokens in `07_scavenge_logs.bck` vs. `203` Python (`-48.8%`), `222` Rust (`-53.2%`), and `359` C23 (`-71.0%`). | **Verified (`LL(1)`)** |

---

## 3. Counterfactual Tombstone Ledger (Ruled-Out Designs)

| Date | Ruled-Out Design | Context / Experiment | Observed Failure Evidence | Revisit Only If |
| :--- | :--- | :--- | :--- | :--- |
| `2026-12-27` | Angle-bracket generics `Foo<T, U>` (C++/C#/Vala/Rust style) | C-family syntax cost trial | Destroys $k=1$ `LL(1)` parsing: `f(a < b, c > (d))` requires unbounded $k=\infty$ lookahead/backtracking and forces `::<T>` turbofish syntax at call sites. Square brackets `Foo[T, U]` parse at $k=1$ with zero ambiguity. | Never ($k=1$ `LL(1)` is non-negotiable). |
| `2026-12-27` | Prefix C-style variable & function types (`RetType foo(Type *x)`) | C-family syntax cost trial | Triggers C's context-sensitive "Lexer Hack" (`A * b;` multiply vs. pointer declaration), preventing stateless parallel parsing and misaligning function names horizontally. | Never. |
| `2026-12-27` | Mandatory semicolons `;` and per-field `public` modifiers | Dialect C token audit | Burned `36` semicolons and `20` `public` tokens across 4 tiny files (`+4.7%` to `+15%` dead tokens) with zero disambiguation benefit when newline termination and line-1 `exports [...]` exist. | Never (`bck fmt --heal` strips accidental `;` automatically). |
| `2026-12-27` | `ident : expr` named call arguments (`foo(x: 1, y: 2)`) | `LL(1)` call-site grammar | Collides with primary variable expressions at $k=1$ (requires $k=2$ lookahead to distinguish `foo(x)` from `foo(x: 1)`). Prefix `@label expr` and `@field` punning parse unambiguously at $k=1$. | Never. |
| `2026-12-27` | Full 6-mode Pony capability matrix (`iso/trn/ref/val/box/tag`) | Working-memory budget audit | Exceeds Cowan's $4 \pm 1$ chunk budget when combined with typestates and units; `val`/`mut`/`iso` + `secret` + `topology` cover all benchmark workloads cleanly. | A real concurrent pattern proves impossible under `iso` + `val` + `topology`. |
| `2026-12-27` | Naive non-rewound arena bump allocation inside loops | Peak-RAM stress analysis | Causes $O(\text{iterations})$ peak RAM explosion on long-running loops; replaced by **Stratum 0 Iteration-Rewound Scratch Stack** (`MOV r13, r12` at loop back-edge). | Never. |
