# 06 — Nine-Language Source Comparison (Subword Proxy & Safety Trade-Offs)

← [05 — Agent Ergonomics & `@profile` Tiers](./05-AGENT-ERGONOMICS-AND-PROFILES.md) · `Index` (`./INDEX.md`) · Next: `07 — Graduation Ledger & Tombstones →` (`./07-GRADUATION-LEDGER-AND-TOMBSTONES.md`)

---

## 1. Methodological Disclosure (Regex Subword Proxy vs. True BPE)

To compare authoring verbosity and static guarantees across systems, managed, functional, and scripting paradigms, four identical workloads were written idiomatically in nine languages: **Binchkn (`Freeze 0.1/0.2` Clean C-Brace)**, **C (C23)**, **C++ (C++23)**, **C# (.NET 9/10)**, **Go (1.23+)**, **Rust**, **Zig**, **Koka 3**, and **Python (3.12+)**:
1. **W1 — 64B-Aligned SoA Verlet Integrator** (`px, py, vx, vy, ax, ay` + dimensional `Seconds` / `[m/s]` wrapper).
2. **W2 — Bounds-Checked Binary Wire Packet Parser** (16-byte header, magic check, 16 KiB max payload, structured errors).
3. **W3 — Typestate Financial Escrow** (`Created -> Funded -> Released` + minor currency units `AudCents`).
4. **W4 — CLI Flag Parser & Atomic Temp-File Log Filter** (`--min-bytes` default `4096` + atomic rename).

> **Measurement Caveat:** Because the offline verification sandbox does not bundle `tiktoken`, token counts below are reproducible measurements from the regex subword proxy **`BPE_SUBWORD_RE = r"[A-Za-z]{1,8}|\d{1,3}|[^\sA-Za-z\d]"`** after stripping comments (`prototype/bck_ll1.py`). They measure **lexical/subword density**, not exact `cl100k_base` / `o200k_base` merge counts (where common multi-character punctuation like ` {\n` or ` != ` often merges into single tokens across all curly-brace languages). Re-running the 36 source snippets through `tiktoken` (`o200k_base`) is tracked as a local benchmark task.

---

## 2. Nine-Language Comparison Table

*(Note: Binchkn's backend/footprint cell reflects its **Stage-A C11 / Stage-B direct native design target**; today only the `LL(1)` frontend checker is executable.)*

| Language | W1: SoA | W2: Wire | W3: State | W4: CLI | Total Subword Proxy | Memory & Pause Model | Spatial + Temporal + Race Safe? | Explicit OCap Authority? | Backend Reality Today |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- | :--- | :--- | :--- |
| **Binchkn** *(Clean C-Brace)* | 173 | 283 | 215 | 104 | **775** *(Outline: **370**)* | Arenas + `Link[T @G]` + 2nd-class `in`/`inout` (`0` GC) | **Specified Law** (`Freeze 0.1/0.2`; full checker in progress) | **Yes** (`using [...]`) | **`LL(1)` checker live**; C11 backend next (no native binaries yet) |
| **Python 3.12+** | 145 | 234 | 178 | 203 | **760** (`-1.9%`) | Refcount + cyclic GC | VM memory-safe; dynamic type & race bugs | No (ambient `os.*`) | Production bytecode VM |
| **Koka 3** | 161 | 320 | 197 | 188 | **866** (`+11.7%`) | Perceus linear RC (`0` GC) | Spatial/temporal safe (boxed functional lists default) | Effect rows (`<fsys,net>`) | Production C11 backend |
| **Go 1.23+** | 191 | 300 | 168 | 223 | **882** (`+13.8%`) | Concurrent tracing GC | Mostly safe; **slice/map data races & `nil` panics** | No (ambient `os`/`net`) | Production direct native (`~1.8 MiB` min) |
| **C# (.NET 9/10)** | 265 | 358 | 253 | 224 | **1,100** (`+41.9%`) | Generational GC + `Span<T>` | Safe outside `unsafe`; shared-state data races | No (ambient BCL) | Production JIT / NativeAOT (`~1.2–4 MiB`) |
| **Rust** | 256 | 414 | 247 | 222 | **1,139** (`+47.0%`) | First-class `'a` borrow checker (`0` GC) | **Yes** (`Send`/`Sync` + `'a` lifetimes) | No (ambient `std::fs`/`net`) | Production LLVM (`8 KiB` `no_std`, `~300 KiB` std) |
| **Zig** | 280 | 288 | 259 | 380 | **1,207** (`+55.7%`) | Manual `Allocator` (`0` GC) | Checked modes; **temporal UAF & race UB remain** | No (ambient syscalls) | Production LLVM + self-hosted (`4–20 KiB`) |
| **C++ (C++23)** | 244 | 397 | 282 | 286 | **1,209** (`+56.0%`) | RAII + raw/smart ptrs (`0` GC) | **No** (dangling `span`/ref, UAF, OOB, races) | No (ambient syscalls) | Production LLVM/GCC (`15–80 KiB`) |
| **C (C23)** | 263 | 426 | 226 | 359 | **1,274** (`+64.4%`) | Manual `malloc`/`free` (`0` GC) | **No** (manual pointer/buffer UB) | No (ambient syscalls) | Production LLVM/GCC (`4–16 KiB`) |

---

## 3. Structural Insights (Why Defensive C/C++/Rust Grow Verbose)

1. **Defensive C23 (`1,274`) and C++23 (`1,209`) Pay a Heavy Boilerplate Tax:** Writing non-UB binary parsing and atomic CLI file updates in C requires manual endian `memcpy`, hand-rolled tagged unions, fixed path buffers, and `argc`/`argv` loops—consuming ~64% more subwords than Binchkn while still leaving temporal dangling pointers (`out->body`) unchecked.
2. **Where Binchkn's Savings Actually Come From:** Binchkn does not achieve brevity through cryptic glyphs; its reductions vs. Rust (`1,139` $\to$ `775`) come from four domain abstractions: declarative `Columnar[Particle, N]` (vs. manual SoA struct arrays in `W1`), `T ! E` + `must ... else fail` + `.u32_le(off)` (vs. `Result<PacketHeader<'a>, ParseErr>` and `u64::from_le_bytes([...])` in `W2`), built-in `@State` transitions (vs. `PhantomData<S>` in `W3`), and `@profile(script)` CLI derivation (vs. `clap` derive structs in `W4`).
