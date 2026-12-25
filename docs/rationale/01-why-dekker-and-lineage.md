# 01 — Why Dekker Exists, Pioneer Lineage & Naming Decisions

## 1. The Problem Dekker Was Built to Solve

Modern systems programming sits on an unresolved three-way tension:

1. **C and C++** offer direct hardware control and universal reach, but inherit a 1970s flat, untyped global heap (`malloc`/`free`), unchecked pointer aliasing, undefined behavior, preprocessor macro soup, and decades of syntactic ambiguity.
2. **Rust** proved that compile-time memory safety without garbage collection is viable in production, but achieving that safety over a general-purpose flat heap requires intricate lifetime annotations, borrow-checker friction on cyclic graphs, heavy third-party dependency trees, and proc-macro complexity that slows down both human engineers and AI coding agents.
3. **Managed languages (C#, Java, Go)** offer crisp readability and productivity, but surrender deterministic latency, bare-metal/GPU reach, and zero-overhead memory layout to garbage collectors and runtime indirection.

Dekker asks a different foundational question: **What happens if a systems language drops the flat global heap altogether and builds directly on Struct-of-Arrays (SoA) Memory Regions, compiler-inferred column effects, and embedded SMT proofs—while keeping clean C/C#-familiar syntax with exactly one canonical form?**

The result targets four simultaneous goals:
* **Faster-than-C deterministic execution:** Distinct columns in a `region` are statically guaranteed `noalias`, unlocking auto-vectorization and cache-dense iteration without manual pointer gymnastics.
* **Invisible memory safety:** Guard-paged `region` slabs, 32-bit epoch-checked `Id<R>` handles, and affine `OwnedId<R>` transfer handles eliminate use-after-free, buffer overflows, null dereferences, and data races without a GC or borrow-checker battles on cyclic graphs.
* **Machine-checked truth:** An embedded SMT engine (`dekker-smt`) proves overflow/underflow guards, postconditions, and capability policies at compile time, emitting auditable `dekker.proofs.json` manifests.
* **First-class legibility for humans and AI agents:** Zero preprocessor macros, zero style-config flags, zero syntactic synonyms, and structured JSON diagnostics maximize first-shot accuracy (`pass@1`) for both engineers and coding agents.

---

## 2. The Pioneer Lineage & Theodorus Dekker

Dekker deliberately follows the industrial lineage of languages named after mathematicians and computing pioneers whose core theoretical breakthroughs directly define the language's identity:

| Language | Namesake | Core Breakthrough Carried Forward |
|---|---|---|
| **Pascal** *(1970)* | Blaise Pascal | Structured control flow and strong static typing |
| **Ada** *(1980)* | Ada Lovelace | Mission-critical contracts, bounded ranges, and avionics rigor |
| **Haskell** *(1990)* | Haskell Curry | Pure algebraic data and disciplined effect tracking |
| **Dekker** *(2027)* | **Theodorus Dekker** | Guard-paged Memory Regions, column-effect concurrency, zero-trust hardware security, and embedded SMT proofs |

Dutch mathematician **Theodorus Dekker (1927–2021)** made two landmark contributions that mirror Dekker's exact twin pillars:
1. **Dekker's Algorithm:** The first provably correct software solution to the mutual exclusion problem in concurrent programming—anchoring Dekker's commitment to mathematically proven, race-free concurrency.
2. **Dekker's Arithmetic (Double-Double Splitting):** Exact, error-free floating-point splitting (`f64x2`)—anchoring Dekker's commitment to silicon-level numerical precision and zero silent arithmetic bugs.

---

## 3. Naming Exploration: Why We Tested Alternatives and Kept `Dekker`

Before locking the toolchain past Stage 0 (`v0.1.6`), we ran a thorough naming audit to test whether a shorter coined name or recursive acronym would better fit the CLI and ecosystem. Recording that evaluation here prevents revisiting the same dead ends later.

### Recursive Acronyms Evaluated

| Candidate | Proposed Expansion | Strengths | Why Set Aside |
|---|---|---|---|
| **TAUT** | *TAUT Assures Unambiguous Truth* | Clever tie to zero-slack layout and SMT tautologies; clean collision profile | Felt abstract compared to an established pioneer name |
| **KEEL** | *KEEL Enforces Explicit Layout* | Strong structural spine metaphor; zero collisions | Narrower metaphor (layout only, less tied to proofs/concurrency) |
| **PAVE** | *PAVE Aligns Verified Execution* | Captures "one paved golden road" + aligned regions | Sounds more like a build tool or deployment CLI than a systems language |
| **WARD** | *WARD Assures Race-free Determinism* | Strong security/guard-page resonance | Leans heavily toward security tooling rather than general systems |
| **PLANE** | *PLANE Lacks Ambiguity, Null & Exceptions* | Punchy GNU-style recursive wit | Collided with `.pl` (Perl/Prolog) and with the container keyword itself |

### Short & Industrial Names Evaluated

| Candidate | Appeal | Collision / Friction Findings |
|---|---|---|
| **DEK** | 3-letter CLI, recursive (*DEK Enforces Knowns* / *DEK Executes Kernels*) or *Deterministic Execution Kernel*; keeps `.dk` and `DK-E...` | Shares initials with Donald E. Knuth (minor); works cleanly as an informal nickname or future short alias, while **Dekker** carries stronger formal weight |
| **DEX** | Punchy 3-letter feel | **Disqualified by four major collisions:** Google Research's existing **Dex** (`dex-lang`, typed array/effect/autodiff language), Android **`.dex`** (Dalvik Executable), **Samsung DeX**, and crypto **DEX** (Decentralized Exchange). High LLM token/grammar interference with Google's `dex-lang`. |
| **Dekron / Cydek / Sydek / Shodak / Shodex / Dek84** | Hard-consonant retro-industrial hardware vibe | **Shodex** is a 50-year-old chromatography brand; **Shodak** echoes Kodak; **Dek84** reads like a retro emulator; **Cydek** triggers "what is the `y` for?" and C-dialect assumptions (like Cython/Cyclone); coined sci-fi names lacked the timeless authority of **Dekker**. |

### Final Decision
**Dekker** stays the permanent name of the language (`.dk` source extension, `DK-E...` / `DK-T...` diagnostic codes, `dekker.toml` manifest). It has zero active programming-language collisions, zero cross-language interference in LLM weights, authentic mathematical heritage, and stands cleanly beside Pascal, Ada, and Haskell.
