# 06 — Broader Systems Language Post-Mortems: Four Recurring Failure Modes

[Cyclone and Carbon](02-lessons-from-cyclone-and-carbon.md) are the most famous case studies in safe systems language design, but they are far from alone. Over the last twenty-five years, a remarkable set of technically sophisticated systems languages—ranging from Microsoft Research prototypes to solo production compilers—pursued memory safety, region allocation, formal proofs, or C/C++ replacement and never achieved mainstream escape velocity.

Almost none of them failed because their underlying computer science was wrong. Instead, they repeatedly fell into **four structural failure modes**. Documenting them here gives Dekker a clear map of the mines to avoid as the compiler grows from Stage 0 (`dekker0`) into Stage 1–3 self-hosting.

---

## 1. Trap 1 — Patching C and C++ From the Inside

Like Cyclone and Carbon, these projects tried to retrofit memory safety or modern ergonomics directly onto existing C/C++ codebases.

### Checked C (Microsoft Research, 2016–2021)
* **Core Idea:** The closest modern descendant of Cyclone. Extended C directly with bounds-checked pointer types (`_Ptr<T>`, `_Array_ptr<T>`, `_Nt_array_ptr<T>`) and `_Checked` scopes to enforce spatial memory safety incrementally inside existing C code.
* **Why It Stalled:** Checked C only targeted *spatial* safety (bounds) and did not solve *temporal* safety (use-after-free). Porting real C libraries required dense manual bounds annotations across function signatures, and momentum evaporated once Microsoft ended active research funding (leaving only smaller community forks).

### Circle / Safe C++ (Sean Baxter, 2019–2025)
* **Core Idea:** Demonstrated via a working C++ compiler (`P3390R0`) that a full Rust-style borrow checker, lifetime model, and safe standard library subset could be grafted onto a 100% source-compatible C++ compiler.
* **Why It Stalled:** Despite being the strongest technical proof that borrow-checked C++ is possible, Circle was a closed-source solo compiler ("bus factor = 1"). Once the ISO C++ committee declined to prioritize the Safe C++ proposal in favor of incremental safety profiles, the effort effectively halted without an open ecosystem to carry it forward.

### Cpp2 / Cppfront (Herb Sutter, 2022–Present)
* **Core Idea:** A cleaner alternative "Syntax 2" that transpiles directly to standard ISO C++ to prototype simpler, safer idioms with zero migration friction.
* **Why It Stayed Niche:** Explicitly scoped as a personal research experiment to inform future ISO C++ standardization rather than a standalone production language, debugger, and package ecosystem.

**Dekker's Boundary:** Never warp the core language to mimic C/C++ pointer semantics, headers, or object layouts. Interoperate cleanly across explicit `extern "C"` boundaries (`[Capability(Ffi)]`) and quarantine legacy modernization into companion tooling (`dekker lift` / `dekker refine`).

---

## 2. Trap 2 — Great Memory Models Without Product Escape Velocity

Several modern languages arrived at instincts closely aligned with Dekker—replacing raw pointers, flat heaps, or Rust's borrow checker with regions, generational handles, or value semantics—yet remained stuck in research prototypes or long pre-1.0 development cycles.

### Vale (Evan Ovadia, 2019–Present)
* **Core Idea:** Combined **Generational References** (epoch-checked handles) with a **Region Borrow Checker** to achieve memory safety and zero-cost reads without Rust's lifetime battles—conceptually close to Dekker's epoch-tagged `Id<R>` handles and `region` slabs.
* **Why It Stalled:** Shipped promising `0.2`/`0.3` prototypes, but development paused when its creator joined Modular to work on Mojo (2024–2025), highlighting the risk of single-maintainer pre-1.0 compilers before self-hosting and CI maturity.

### Project Verona (Microsoft Research, 2019–Present)
* **Core Idea:** Explicitly inspired by Cyclone, Rust, and Pony, Verona explores **linear memory regions**, concurrent ownership groups (`cowns`), and compartmentalized infrastructure safety.
* **Why It Stayed Niche:** Intentionally scoped by Microsoft Research as an academic vehicle to prove out concurrency and compartmentalization concepts rather than to ship a production toolchain and standard library.

### Hylo (formerly Val, 2021–Present)
* **Core Idea:** Led by Dave Abrahams and Dimi Racordon, Hylo replaces references and borrow checking with **Mutable Value Semantics** (no reference aliasing, no function coloring) targeting LLVM with C interop research.
* **Where It Stands:** As of late 2026, Hylo remains an early-stage compiler with a sparse standard library while core language features and runtime ergonomics are still being completed.

### ParaSail (Tucker Taft / AdaCore, 2009–Present)
* **Core Idea:** A pointer-free, region-based, contract-verified language featuring automatic pervasive parallelism and **no global heap**—remarkably close to Dekker's foundational laws on paper.
* **Why It Stayed Niche:** Unfamiliar Ada-derived syntax, absence of mainstream cross-platform tooling/package infrastructure, and a narrow academic/Ada audience kept it virtually invisible to working systems programmers.

**Dekker's Boundary:** Pair a clean memory model with familiar C/C# syntax and product-grade tooling from commit one: zero-dependency safe Rust seed (`dekker0`), cross-platform CI (Ubuntu + Windows), zero-config `dekker fmt`, standalone native execution (`dekker run`), and a clear self-hosting roadmap.

---

## 3. Trap 3 — The Type-System & Proof Ergonomics Wall

These languages aimed squarely at formal verification, race-free concurrency, or microkernel safety, but exposed too much mathematical machinery directly to everyday programmers.

### BitC (Jonathan Shapiro, 2004–2012)
* **Core Idea:** Designed specifically to implement the formally verified Coyotos microkernel, combining unboxed hardware data layouts, formal operational semantics, and mutability/region inference.
* **Why It Ended:** Abandoned in 2012 when combining unboxed value representations, parametric polymorphism, and mutability inference spiraled into intractable type-system complexity and funding concluded.

### ATS (Hongwei Xi, 2008–Present)
* **Core Idea:** Combines C-level runtime speed with dependent types, linear types, and theorem proving so bounds and memory-safety proofs erase completely at runtime.
* **Why It Stayed Niche:** Achieved near-zero industrial adoption because its syntax is notoriously dense and proving non-trivial programs requires PhD-level manual theorem-proving effort.

### Pony (2015–Present)
* **Core Idea:** Introduced six **reference capabilities** (`iso`, `val`, `ref`, `box`, `trn`, `tag`) to guarantee compile-time data-race freedom across concurrent actors.
* **Why It Stayed Niche:** Memorizing six interacting capability qualifiers and viewpoint-adaptation matrices created a steep onboarding cliff for teams, and its per-actor garbage collector excluded bare-metal, kernel, and hard real-time workloads.

**Dekker's Boundary:** *"Heavy Theory Inside, C/C# Outside."* Keep column-effect inference (`R`/`W`/`S`), Kahn `pipeline` DAG scheduling, and SMT-LIB2 verification (`dekker-smt`) automated inside the compiler so developers write readable C/C#-like code with plain `requires`/`ensures` and `claim` blocks instead of manual theorem scripts or six-way reference-capability matrices.

---

## 4. Trap 4 — Default Compromise & Ecosystem Fragmentation

### D (Walter Bright & Andrei Alexandrescu, 2001–Present)
* **Core Idea:** Aimed to be a cleaner, faster-compiling, safer successor to C++ with built-in contract programming (`in`/`out`/`invariant`), slices, and compile-time function execution (`CTFE`).
* **Why It Missed the C++ Replacement Window:**
  1. **Garbage Collection by Default:** Shipping a GC as the default allocation strategy immediately alienated hardcore C/C++ systems, game-engine, and embedded engineers—the exact audience D wanted to win.
  2. **Standard Library Civil War:** A multi-year split between two incompatible standard libraries (**Phobos vs. Tango**) fractured libraries, tutorials, and community trust during D's peak adoption window.
  3. **Late Dialect Fragmentation:** Adding `@nogc` and `-betterC` years later split the language into mutually incompatible sub-dialects where large parts of the ecosystem could not be used without the GC.

**Dekker's Boundary:** Zero GC from day one, zero dialect splits, zero style flags (`dekker fmt`), and one unified Standard Library (`Std`) built cleanly on ordinary `region` declarations and composable hardware-backing attributes.

---

## 5. Failure Modes Mapped to Dekker's Guardrails

| Historical Failure Mode | Languages Affected | Dekker's Structural Guardrail |
|---|---|---|
| **C/C++ compatibility quicksand** | Cyclone, Checked C, Carbon, Circle | Clean-slate language; explicit `extern "C"` FFI + quarantined `dekker lift` |
| **Default GC alienation** | Cyclone, D, Pony | Zero GC everywhere; deterministic `using var` RAII and $O(1)$ bitset `region` slabs |
| **Proof / capability cognitive wall** | ATS, BitC, Pony | Familiar C/C# syntax outside; compiler-inferred column effects & automated SMT (`dekker prove`) inside |
| **Dialect & stdlib fragmentation** | D (`Phobos`/`Tango`, `@nogc`) | One canonical form (`dekker fmt`), zero style config, unified `Std` on ordinary `region`s |
| **Research-only / perpetual pre-0.1** | Vale, Verona, Hylo, ParaSail | Zero-dependency safe Rust seed (`dekker0`) compiling & verifying real native binaries in CI from commit one |
