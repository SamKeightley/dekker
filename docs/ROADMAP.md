# Dekker Implementation Roadmap — Core vs. Extension Profiles

> [← Documentation Hub](README.md) · [Language Specification](dekker-v0.1-spec.md) · [Design Rationale](rationale/README.md)
>
> **Guiding Principle (from [`docs/rationale/07-systems-language-design-playbook.md`](rationale/07-systems-language-design-playbook.md)):** Every successful systems language shipped a small, rock-solid core first and layered domain profiles afterward. To prevent the scope-creep trap that stalled BitC, PL/I, and pre-0.1 C++ successors, Dekker strictly separates **Dekker Core** (the exact bar required to self-host `dekker1`) from **Domain Extension Profiles** (`v1.x+`).

---

## 1. Architectural Scope Split

### Tier A — Dekker Core (`v0.1.x` → `v1.0` | Self-Hosting Bar)

Everything required to write, verify, format, document, debug, and self-host **`dekker1`** in native Dekker.

**Current Status (`v0.4.1` — M1–M3 Partial; Core incomplete).** Stage 0/1 C23 bootstrap and a Tier 1 integer demo exist. The table below keeps the Core bar in the middle column and records what is implemented today in the status column.

| Subsystem | Core Primitives & Tooling | Current Status |
|---|---|---|
| **Memory Substrate** | SoA `region`, `[GuardPaged]`, `[Static]`, `[Tmr]`, 32-bit `Id<R>` (22-bit slot + 10-bit epoch), `TryGet`, `TryGetAt`, `Spawn`, `Destroy`, `using var` RAII, `Arena`, `Text`, **`SliceRange<R>`** (zero-heap variable-length children) | **Partial.** Runtime (`poc/dekker_region.h`) and C23 lowering exist in `dekker0` and `dekker1`. `dekker0 check` now type-checks region operations. |
| **Zero-Cost Abstractions** | `enum`, `struct`, `wire struct`, `columns` + `include` + `where P : has Schema`, static zero-vtable `interface` + `implement`, `variant region` | **Partial.** Parser, `DIR`, type checking, and C23 lowering exist, including `variant region` + exhaustive `switch` `DK-E320` and `implement` conformance. |
| **Safety & Control Flow** | `T?`, `T ! E` + `?` + `is ok/err/some`, mandatory `{ }` (`DK-E131`), BODMAS + partial precedence (`DK-E145`), canonical `camelCase` (`DK-E012`), zero preprocessor, overflow traps | **Partial.** Braces, precedence, `camelCase`, preprocessor intercepts, C23 overflow traps, and `dekker0` `T?` (`none`, `??`, `is some`) exist. `dekker1` `T?` parity remains open. |
| **Effect & Concurrency Engine** | Interprocedural column effects (`R`/`W`/`S`), race-free `parallel` (`DK-E501`), Kahn-scheduled `pipeline` DAGs, **zero-`S(R)` static epoch elision** | **Partial.** `dekker0` checks column conflicts and Kahn waves. Current C23 lowering executes `parallel` / `pipeline` steps sequentially until a thread runtime ships. |
| **Two-Speed Verification** | **Fast-path (`dev`):** decidable local checks + 1-cycle runtime traps (`--mode=dev`). **Deep proof (`prove` / `--release`):** fail-closed `QF_BV` / `QF_LIA` SMT (`dekker-smt` + native `dekker1/src/smt.dk` + optional `z3`), concrete counterexamples, verified `dekker.proofs.json`. Unknown claims stay unproved. | **Partial.** `dekker0 prove` now walks nested statements, invalidates stale guards, and fails closed on unknown claims. It is still a narrow builtin checker, not a full SMT solver. |
| **Debugging & Adoption Wedge** | **`#line` directives** for native `.dk` stepping in VS/LLDB/GDB; **`--emit=c-lib`** generating public `.h` ABI headers + linkable C23 static libraries + SMT proof certificates for C/C++/Rust/C# callers | **Partial.** `#line` and `--emit=c-lib` exist on the C23 path. Proof certificates inherit the current prove bar. |
| **Packages & Tooling** | `dekker.toml` multi-module packages, cross-module `using` Kahn linking, zero-trust dependency capability ceilings (`DK-E702`..`DK-E705`), `dekker fmt --check` (100-char `rustfmt`-style), `dekker doc` (HTML/Markdown API generator), `dekker context`, `dekker check --json`, `dekker prove --json`, `dekker run`, `AGENTS.dekker.md` (`< 2,500` tokens) | **Partial.** `dekker0` ships `fmt`, `doc`, `check`, `prove`, and `run`. `check` now rejects ill-typed programs. `dekker1` `fmt`/`doc`/`DIR` parity is incomplete. |
| **Backend Strategy** | **Tier 2 C23** (compiled by Clang/GCC/MSVC) is the optimizing release backend (inheriting AVX-512/NEON vectorization for free); **Tier 1 direct in-memory machine code** (`dekker1/src/x64.dk`) emits standalone Windows PE32+ and Linux ELF64 executables with zero external C compiler, assembler, or linker | **Partial.** C23 is the real backend. Tier 1 currently compiles a small integer subset (`native_x64.dk`). |

### Current engineering bar

Make M1–M3 true before M4. Core is complete only when these gates are real:

1. **Type checker** — `dekker0 check` rejects ill-typed programs and `T?` is a working optional type in `dekker0`. `dekker1` still needs the same type-checking/`T?` bar.
2. **Fail-closed prove** — unknown claims and unmatched obligations stay unproved; the Core bar is a `QF_BV` / `QF_LIA` solver that fails closed on unknown.
3. **Overflow traps** — Law 8 arithmetic traps, or proved-safe elision, in generated code.
4. **`dekker1` reject-unsupported** — Stage 1 refuses constructs it cannot compile, including Tier 1 outside the integer demo subset.

M4 (archive `dekker0`, Tier 1 self-compile of `dekker1`) stays blocked until those Core gates are real. Domain profiles (M5) stay post-v1.0.

### Tier B — Domain Extension Profiles (`v1.x+` | Post-Self-Hosting)

Specified in [`docs/dekker-v0.1-spec.md`](dekker-v0.1-spec.md) so core syntax and IR stay future-proof, but explicitly **not** blockers for `dekker1` self-hosting:

| Profile | Extension Scope |
|---|---|
| **Profile A — Accelerators, Vision & AI** | `[Gpu]` / `[Shared]` / `[Npu]` backends (SPIR-V, PTX, Metal, DXIL), `Std.Vision.Image`, `Std.Ai.Tensor`, compiler-native `[Diff]` AutoDiff |
| **Profile B — Bare-Metal, Avionics & DSP** | Hardware MPU descriptors, `mmio` registers, `schedule` WCET cycle models, `Std.Dsp.Signal` (`[Ring]`, `[Dma]`), declarative `.dtarget` descriptors, FPGA HDL (`dekker.hdl` Verilog/VHDL) |
| **Profile C — Frontier Security & Verifiable IP** | `secret<T>` constant-time lowering, `lattice` / `clearance<L, T>`, `[NoSpeculate]`, `[FaultHardened]`, `Compartment` (PKU/POE/CHERI), `[OpaqueAbi]`, `[ExecuteOnly]`, `[Enclave]`, SMT-verified `[SealLogic]` MBA, `.dlib` + `.dmeta` supply-chain proofs |
| **Profile D — Legacy Modernization** | Companion `dekker lift` (PE/ELF/Mach-O → `[Legacy]` regions), `dekker refine --prove` (SMT equivalence), and `dekker import-c` |

---

## 2. Concrete Milestone Progression

| Milestone | Target | Exit Gate |
|---|---|---|
| **M1 — Stage 0 Core (`v0.1.9`)** | Complete `dekker0` in safe, zero-dep Rust (`#![forbid(unsafe_code)]`) | **Partial.** C23 bootstrap exists: type checker, overflow traps, fail-closed `prove`, `variant region`, exhaustive `switch`, `Text` interning, `Arena.Scratch`, `SliceRange<R>`, `dekker.toml` packages, `--emit=c-lib`. `dekker0` `T?` works. A full SMT solver and a parallel runtime remain open. |
| **M2 — Stage 1 Native Self-Hosting Compiler (`dekker1`, `v0.3.0`)** | Rewrite lexer, parser, `DIR`, `fmt`, `dekker-smt`, and C23 emitter in native `.dk` using `region` + `SliceRange<R>` | **Partial.** Bit-exact 3-stage C23 fixpoint exists (`sha256(dekker2.c) == sha256(dekker3.c)`). `dekker1` `fmt`/`doc`/`DIR` parity with `dekker0` remains incomplete. |
| **M3 — Tier 1 Direct x86-64 Native Backend (`v0.4.x`)** | In-memory x86-64 machine-code emission + integrated executable writer for sub-second `dekker dev` | **Partial.** `dekker1/src/x64.dk` emits PE32+ / ELF64 for a small integer subset (`native_x64.dk`). C23 is the real backend for Core language programs. |
| **M4 — Stage 2/3 Fixpoint & v1.0 Audit (`v1.0.0`)** | Self-hosted reproducibility and proof audit | **Blocked on finishing Core.** After the engineering bar above is real: Tier 1 self-compile of `dekker1`, `fmt`/`doc`/dependency ceilings in `dekker1`, bit-exact native fixpoint, verified `dekker.proofs.json`, then archive Stage 0 Rust as historical seed. |
| **M5 — Domain Profiles (`v1.1+`)** | Incremental activation of Profiles A–D | Each profile ships behind explicit `environment` gates with end-to-end SMT and hardware tests |
