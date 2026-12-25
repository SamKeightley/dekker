# 02 — Historical Lessons: Cyclone & Carbon

Every new systems language enters a graveyard of ambitious predecessors. Two projects in particular—**Cyclone** (an early memory-safe, region-based dialect of C) and **Carbon** (Google's C++ successor)—offer direct, concrete engineering lessons that shaped Dekker's boundaries from day one.

---

## 1. Cyclone (2001–2006): Ahead of Its Time, Trapped by C

### What Cyclone Was
Cyclone began in 2001 as a joint research project between **AT&T Labs Research** (Trevor Jim) and **Cornell University** (Greg Morrisett, Dan Grossman, Michael Hicks, and collaborators), culminating in Cyclone 1.0 in May 2006.

Cyclone was genuinely visionary. It pioneered production-viable **region-based memory management**, unique/affine pointers, non-null pointers, and safe multithreading in a C-like systems language. Its published research directly influenced **Rust** (ownership, lifetimes, safe aliasing) and Microsoft's **Project Verona**.

### Why Cyclone Did Not Succeed in Industry
Cyclone did not fail on theory—its type system worked. It stalled for four practical reasons:

1. **Academic Lifecycle, Not an Industrial Product:** Once the foundational papers were published and the core team graduated or moved to faculty posts across Harvard, the University of Washington, and the University of Maryland, there was no dedicated organization funding a cross-platform toolchain, debugger story, IDE integration, or long-term standard library maintenance.
2. **The "Uncanny Valley" of C Compatibility:** Cyclone intentionally looked like C so C developers would feel at home. In practice, porting real C programs meant rewriting pointer arithmetic and splitting C's single `*` pointer into three distinct pointer kinds:
   * `*` — nullable pointer
   * `@` — non-null pointer
   * `?` — fat bounds-checked pointer (which broke C struct ABI layouts)
   Cyclone ended up too incompatible with C for drop-in adoption, yet too burdened by C's legacy syntax and flat-heap assumptions to offer a clean modern experience.
3. **Annotation Overhead & Default GC Compromise:** Expressing region lifetimes across function signatures demanded noisy manual region annotations. Worse, to ease porting, Cyclone's default heap region still relied on a conservative garbage collector (Boehm GC)—alienating bare-metal and real-time C programmers who refused any GC dependency.
4. **Wrong Decade:** In 2006, industry urgency around memory safety was low. Teams tired of C memory bugs moved up to Java or C#, and systems teams were not yet facing modern regulatory or supply-chain security mandates.

### What Dekker Takes from Cyclone
* **Adopt regions, reject pointer sigils:** Instead of bolting `@`/`?`/`*` pointer annotations and manual region lifetimes onto a flat heap, Dekker makes the **SoA `region`** the container itself, accessed through uniform 32-bit epoch-checked `Id<R>` handles (`TryGet`) and zero-overhead `foreach` sweeps.
* **Zero GC, ever:** Even the default `[GuardPaged]` region uses deterministic lexical `using var` RAII cleanup and $O(1)$ bitset slot reuse—never a conservative collector.
* **Product-grade tooling from Stage 0:** Automated CI on Linux and Windows, zero-config formatting (`dekker fmt`), standalone native execution (`dekker run`), and machine-readable diagnostics (`--json`) are built in from the earliest commits, not bolted on after research papers.

---

## 2. Carbon (2020–Present): The Hidden Cost of Seamless C++ Interop

### Where Carbon Stands
Unveiled publicly by Chandler Carruth (Google) in July 2022, **Carbon has not been canceled**. Google and open-source contributors continue active development with weekly nightly builds and conference updates throughout 2026 (including NDC Toronto in May 2026 and memory-safety architecture talks in July 2026).

However, Carbon's timeline has stretched dramatically compared to its original projections:
* **Original 2022 targets:** `0.1` MVP by late 2022; `1.0` by 2024–2025.
* **Actual trajectory (as of late 2026):** Still an experimental, nightly-only toolchain; `0.1` targeted for late 2026 at earliest, `0.2` for 2027–2028, and a production `1.0` **beyond 2028**.

### Why Carbon's Timeline Stretched
1. **The Bidirectional C++ Interop Mountain:** Carbon's defining promise is zero-overhead, **bidirectional** interoperability with massive existing C++ codebases—handling C++ classes, inheritance, virtual dispatch, operator overloading, and eventually templates. Embedding Clang into the Carbon compiler and cleanly mapping C++'s notoriously intricate semantics into a new language has consumed years of engineering just to reach non-template C++ APIs.
2. **The Memory-Safety Pivot:** Carbon originally deferred compile-time memory safety to a post-interop future phase. As industry and government pressure for memory-safe systems languages intensified and Rust cemented its position, the Carbon team updated its roadmap in 2025 to design a Rust-style compile-time temporal and mutation safety system directly into the `0.1` milestone—adding another major design layer before users can even evaluate `0.1`.
3. **Solving Two Hardest Problems Simultaneously:** Because Carbon must preserve C++'s class/inheritance/aliasing object model for seamless migration, it has to graft strict compile-time aliasing and lifetime safety onto an object model that was never designed for it.

### What Dekker Takes from Carbon
* **Clean-slate object model, explicit FFI boundaries:** Dekker refuses to inherit C++ classes, inheritance hierarchies, virtual tables, or template instantiation rules. Interop with C libraries happens across explicit `extern "C"` boundaries with explicit `reads`/`writes` effect contracts and `[Capability(Ffi)]` gates—never by warping Dekker's internal memory model to mirror C++.
* **Migrate legacy binaries without poisoning the language:** When legacy code must be modernized, Dekker separates that job into companion tooling (`dekker lift` into quarantined `[Legacy, GuardPaged]` regions + `dekker refine` with SMT equivalence proofs), keeping the core language and compiler Trusted Computing Base clean and fast to ship.
* **Safety and proofs from commit one:** Memory safety (`region` slabs, guard pages, ABA epochs), race-free concurrency (`parallel` / Kahn `pipeline`), and formal SMT verification (`dekker-smt`) are foundational Stage 0 primitives—not deferred "Phase 2" promises.

---

## 3. Summary Comparison

| Dimension | Cyclone (2001–2006) | Carbon (2020–Present) | Dekker (2026–Present) |
|---|---|---|---|
| **Legacy Strategy** | Dialect of C (source-level similarity) | Bidirectional zero-overhead C++ interop (embeds Clang) | Clean-slate language; explicit `extern "C"` FFI + quarantined `dekker lift` |
| **Memory Model** | Flat heap + manual region lifetimes + 3 pointer kinds + Boehm GC default | C++-compatible objects + deferred-then-pulled-forward safety system | Unified SoA `region` slabs, guard pages, 32-bit `Id<R>` handles, zero GC |
| **OOP & Vtables** | None (C structs) | Full C++ class & vtable interop | None: `columns` + `include` + static `interface`/`implement` + `variant region` |
| **Core Takeaway** | Regions work, but C pointer sigils and default GC create fatal friction | Bidirectional C++ interop can consume a decade before `0.1` | Own your memory substrate cleanly so safety, SIMD, and proofs reinforce each other |

---

## 4. See Also

For the broader survey of systems languages that hit related traps—including **Checked C**, **Circle / Safe C++**, **Cpp2**, **Vale**, **Project Verona**, **Hylo**, **ParaSail**, **BitC**, **ATS**, **Pony**, and **D**—see [**06 — Broader Systems Language Post-Mortems**](06-lessons-from-other-systems-languages.md).
