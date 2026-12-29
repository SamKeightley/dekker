# 10 — Comparing Consensus Designs, Omni-200, the Dekker Lab & Binchkn

← [09 — Language Census & Omni-200 Limits](./09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md) · `Index` (`./INDEX.md`) · Next: `11 — Popularity Inertia, Pareto Core & Language Regrets →` (`./11-POPULARITY-WEIGHTS-PARETO-CORE-AND-PAIN-POINTS.md`)

---

## 1. Candid Four-Way Comparison (Including Actual Dekker Lab Status)

> **Factual Correction on Dekker:** `v2.8` referred to **Dekker** as a finished *"production systems compiler."* Candid inspection of the Dekker laboratory as it actually stands today shows an active **experimental self-hosting compiler project** whose Core specification is still incomplete, where Stage 1 lags Stage 0, and where integer-to-handle forgery is still accepted in the checker. Recognizing Dekker's real experimental state clarifies *why* Binchkn is strictly quarantined: Binchkn serves as a clean-room specification and checker testbed so handle-forgery, borrow, and capability laws are nailed down cleanly on paper and in small reference checkers before touching Dekker.

| Dimension | Mainstream Consensus *(Go / Swift / Kotlin)* | Omni-200 *(Maximalist Union)* | Dekker *(Sibling Experimental Compiler Lab)* | Binchkn *(`Freeze 0.1` Snapshot + `v2.9` Spec)* |
| :--- | :--- | :--- | :--- | :--- |
| **Actual Status Today** | Mature production toolchains | Mathematically inconsistent thought experiment | Active multi-stage compiler lab (`dekker0` Rust / `dekker1` self-host): Core incomplete, Stage 1 lags Stage 0, integer-to-handle forgery open | **`Freeze 0.1` `SPEC.md` + `prototype/bck_ll1.py` syntax/shallow gate live**; full type/borrow checker & Stage-A C11 backend next |
| **Parsed Syntax** | `{ ... }`, postfix types, optional `;` (`<T>` in Swift/Kotlin, `[T]` in Go) | Ambiguous macro + template soup | Static systems grammar + 100-col formatter | **Single Clean C-Brace `LL(1)`** (`{ ... }`, `//`, `[T]`, `:=`/`<-`/`+=`/`==`, `break`/`continue`) |
| **Memory & Handle Safety** | Tracing GC or ARC | Colliding GC + manual + borrow rules | `Region`-based arenas (handle forgery rule still being tightened) | Second-class `in`/`inout` + `iso` + **unforgeable branded generational `Link[T @G]`** (no integer-to-Link casts in safe code) |
| **Effects & Authority** | Ambient OS syscalls everywhere | Multi-shot continuations break FFI | Freestanding intrinsic boundary (`--freestanding`) | Explicit OCap `using [...]` + `@tail` vtable stratification |
| **Errors & Contracts** | `try`/`catch` or `(T, error)` tuples | Mixed exceptions & undecidable Z3 | `Result` values + offline SMT checks | `T ! E` value union + `must ... else fail` modular linear guards |

---

## 2. Direct Lesson from Dekker's Handle-Forgery Gap

The open integer-to-handle forgery gap in Dekker directly motivates Binchkn's **Unforgeable `Link[T @G]` Law** (Chapter `02`):
1. `Link[T @G]` is an **opaque nominal capability struct**—never an alias or cast target for `u32` or `u64` in safe code (`as` integer-to-link conversion does not exist).
2. The *only* safe constructor of `Link[T @G]` is `pool.mint(val)` on the live `@G` topology instance, ensuring every handle in safe code carries both a valid slot bound and a live non-zero generation matching `@G`.

---

## 3. Initial Seven Cross-Ecosystem Research Horizons

Stepping back across existing languages highlights seven recurring blind spots that motivate Part II's research agenda (expanded to 28 items and partitioned into Language Laws, Library Contracts, and External Tooling in Chapter `12`):
1. **Schema Evolution Across Versions (`t = 0` Myopia)**
2. **Resource & Execution-Cost Envelopes (WCET, Stack & Allocation Bounds)**
3. **Host-Accelerator ABI Drift (CPU vs. GPU/DMA)**
4. **Information-Flow Taint & Tenant Isolation Beyond OCap**
5. **Backend Optimizer Damage to Source-Level Constant-Time Code**
6. **Distributed Protocol Liveness & Backpressure**
7. **Loss of Engineering Intent & Counterfactual Decisions in Flat Source Text**
