# 05 — Agent Ergonomics (`.bcki` Outlines Over Token Golf) & `@profile` Tiers

← [04 — Canonical Syntax & Reconciled `LL(1)` Grammar](./04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md) · `Index` (`./INDEX.md`) · Next: `06 — Nine-Language Empirical Study →` (`./06-NINE-LANGUAGE-BENCHMARK-STUDY.md`)

---

## 1. Where Agentic Tooling Actually Helps (Outlines & Canonical Form > Punctuation Golf)

In real multi-file coding-agent loops, shaving 5% of punctuation tokens off a 20-line function body is a small second-order effect. What actually prevents wasted context windows and multi-turn hallucination loops are **complete boundary signatures**, **body-free module outlines**, and **single-canonical formatting**:

| Mechanism | Status | Command / Surface | Why It Matters More Than Punctuation Golf |
| :--- | :---: | :--- | :--- |
| **1. Complete `.bcki` Contract Outlines** | **`[Freeze 0.1 Live]`** | `bck outline <path>` | Emits exports, schemas, variants, effects, units, `@State` transitions, `T ! E` errors, **and full inferred `using [...]` capabilities + brands** (even if compressed in module source). Measured `49.3%` subword reduction across `rosetta/01..07.bck` (`1,795` $\to$ `910`). |
| **2. Typed Synthesis Holes (`??`)** | **`[Freeze 0.1 Live]`** | `bck check --hole-json` | `??` parses cleanly as a $k=1$ primary expression so incomplete agent drafts do not cascade into syntax errors; emits JSON listing expected return type, active capabilities, locals, and `require`/`must` predicates. |
| **3. Compact JSONL Diagnostics** | **`[Freeze 0.1 Live]`** | `bck check --agent-diag` | Single-line structured diagnostic (`{"code":"E_BARE_EQ","loc":"bad.bck:3:9","fix":":= / <-"}`) replacing multi-screen prose backtraces. |
| **4. Canonical Formatter & C-Habit Healer** | **`[Freeze 0.1 Live]`** | `bck fmt --heal` | Normalizes `let x =` $\to$ `let x :=`, `&&`/`\|\|` $\to$ `and`/`or`, and trailing `;` deterministically while failing closed on ambiguous bare `x = y`. |
| **5. Counterfactual 1-Bit Forks** | **`[Research Goal]`** | Future `bck cegis-fork` | Kept *strictly outside the fast typechecker*: an external synthesis/mutation tool that surfaces concrete inputs $x^*$ where a spec permits two distinct behaviors, rather than letting an LLM silently guess. |

---

## 2. Full-Spectrum `@profile` Tiers (Occupying Freestanding + `T ! E` + Capabilities)

As identified in our repository census, virtually **no existing general-purpose language occupies the intersection of freestanding bare-metal execution, ergonomic `T ! E` value errors, and capability-enforced `using [...]` authority**. Binchkn targets that exact cell purposefully across four profile contracts:

| Profile | Memory & Fallibility Contract | Capability & Entry-Point Contract | Status |
| :--- | :--- | :--- | :---: |
| **`@profile(freestanding)`** | **Caller-provided static slabs & fixed stack only.** Dynamic heap growth forbidden; `pool.mint` returns `Link[T @G] ! PoolFull`; `@isr(@max_stack N)` rejects `arena` and `par`. | Direct `@tail` vtable structs + volatile `Mmio[T]` gated behind `using [UnsafeHw]`; zero OS syscalls. | Syntax checked in `Freeze 0.1`; stack/C11 lowering in `Freeze 0.2`. |
| **`@profile(systems)`** | **Fallible explicit slab allocation (`T ! AllocErr`)** + scoped `arena` + 64B `Columnar[T, N]` + generational `Link[T @G]` pools. Zero hidden OOM panics. | Explicit `using [Fs, Net, Clock]` capabilities; deterministic C11 lowering (Stage A) $\to$ direct native lowering (Stage B). | Syntax checked in `Freeze 0.1`; full checker in `Freeze 0.2`. |
| **`@profile(app)`** | Turn-scoped scratch arena + value-semantics collections (`Str`, `Vec`, `SwissMap`) with turn-abort OOM handler. | Structured `par` concurrency + `@since(N)` additive schema lenses. | Paper specification. |
| **`@profile(script)`** | Optional `module` header; script-lifetime arena; `#!/usr/bin/env bck` runner. | `main` signature derives CLI `--flags`, `--help`, and OS capability wrappers (`ReadFile`, `WriteDir`). | Syntax checked in `Freeze 0.1`; CLI runner planned. |
