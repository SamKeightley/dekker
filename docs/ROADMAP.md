# Dekker Implementation Roadmap — Core vs. Extension Profiles

> [← Documentation Hub](README.md) · [Language Specification](dekker-v0.1-spec.md) · [Design Rationale](rationale/README.md)
>
> **Guiding Principle (from [`docs/rationale/07-systems-language-design-playbook.md`](rationale/07-systems-language-design-playbook.md)):** Every successful systems language shipped a small, rock-solid core first and layered domain profiles afterward. To prevent the scope-creep trap that stalled BitC, PL/I, and pre-0.1 C++ successors, Dekker strictly separates **Dekker Core** (the exact bar required to self-host `dekker1`) from **Domain Extension Profiles** (`v1.x+`).

---

## 1. Architectural Scope Split

### Tier A — Dekker Core (`v0.1.x` → `v1.0` | Self-Hosting Bar)

Everything required to write, verify, format, document, debug, and self-host **`dekker1`** in native Dekker.

**Current Status (`v0.4.1` — M1 Frozen, M2 Complete, M3 Partial; M4 Blocked on `P5.4`–`P5.8`).** Stage 0 (`dekker0`) is feature-frozen as the Core reference oracle (`P3.1`–`P3.6`, `U0`–`U2` landed). Stage 1 (`dekker1`, 45 modules) passed the Phase 4 Exit Gate (`165/165` Stage 1 conformance PASS, `0` XFAILs, AST `fmt`/`view` + DIR `doc`, native CDCL(T) SMT prover, 3-stage bit-exact C23 fixpoint) and landed `P5.1`–`P5.3` (`16B BCAST` RVSDG, SoA SSA `LIR` + verifier, LIR optimizer, and deterministic register allocator). Tier-1 native emission (`P5.4`–`P5.8`) remains open, so Tier 2 C23 is still the active production backend.

| Subsystem | Core Primitives & Tooling | Current Status |
|---|---|---|
| **Memory Substrate** | SoA `region`, `[GuardPaged]`, `[Static]`, `[Tmr]`, 32-bit `Id<R>` (22-bit slot + 10-bit epoch), `TryGet`, `TryGetAt`, `Spawn`, `Destroy`, `using var` RAII, `Arena`, `Text`, **`SliceRange<R>`** (zero-heap variable-length children) | **Live in Tier 2 C23 (`dekker0` & `dekker1`).** Runtime (`poc/dekker_region.h`), `M1`–`M24` lowering, and `DK-E328` unforgeable handle checks pass CI; Tier-1 zero-C native runtime (`P5.4`) remains open. |
| **Zero-Cost Abstractions** | `enum`, `struct`, `wire struct`, `columns` + `include` + `where P : has Schema`, static zero-vtable `interface` + `implement`, `variant region`, bounded `Dyn<Proto, @G>` | **Live in `dekker0` & `dekker1` (`P4.2`–`P5.1`).** Parser, `DIR`, type checking, bounded slab `Dyn`, and C23 lowering pass `165/165` differential conformance. |
| **Safety & Control Flow** | `T?`, `T ! E` + `?` + `is ok/err/some`, mandatory `{ }` (`DK-E131`), BODMAS + partial precedence (`DK-E145`), canonical `camelCase` (`DK-E012`), zero preprocessor, overflow traps, dual `.dk`/`.bck` Freeze 0.2 | **Live in `dekker0` & `dekker1` (`U1`, `P4.1`–`P4.3`).** Dual `.dk`/`.bck` frontends, Freeze 0.2 semantic laws, `T?`, `T ! E`, and checked overflow traps pass across both compilers. |
| **Effect & Concurrency Engine** | Interprocedural column effects (`R`/`W`/`S+`/`S-`), race-free `parallel` (`DK-E501`), Kahn-scheduled `pipeline` DAGs, **zero-`S-(R)` static epoch elision**, static work-stealing pool (`P2.8`) | **Live in Tier 2 C23 (`dekker0` & `dekker1`).** Column effects, Kahn waves, deterministic `parallel foreach ... reduce`, and `poc/dekker_region_par.h` pass ASan/TSan/UBSan; Tier-1 native pool (`P5.4`) remains open. |
| **Two-Speed Verification** | **Fast-path (`dev`):** Tier-0 local `QF_LIA` bounds + 1-cycle runtime traps (`--mode=dev`). **Deep proof (`prove` / `--release`):** fail-closed SSA WP VCGen + zero-dep builtin CDCL(T) (`QF_BV`/`QF_LIA`/Octagon/Simplex) + optional `z3`, runnable counterexamples, WCMC, `.dmeta` RFC-6962 Merkle proofs | **Live in `dekker0` & `dekker1` (`P3.2`–`P3.6`, `P4.4`).** Both compilers ship native CDCL(T) provers, proof-unlocked trap elision (`--prove-elide`), and `dekker.proofs.json` Merkle roots (`0` XFAILs). |
| **Debugging & Adoption Wedge** | **`#line` directives** for native `.dk` stepping in VS/LLDB/GDB; **`--emit=c-lib`** generating public `.h` ABI headers + linkable C23 static libraries + `.dmeta` proof certificates | **Live in `dekker0` & `dekker1` (`P4.3`).** `#line`, `--emit=c-lib --header`, and cross-stage `DKMETA01` binary interfaces pass Clang `-Werror` & MSVC `/std:c11`. |
| **Packages & Tooling** | `dekker.toml` multi-module packages, cross-module `using` Kahn linking, zero-trust dependency capability ceilings (`DK-E702`..`DK-E714`), AST `fmt --check`, DIR-backed `doc`, `outline` (`.bcki`), `view`, `check --json`/`--agent-diag`, `AGENTS.dekker.md` (`< 2,500` tokens) | **Live in `dekker0` & `dekker1` (`P4.1`–`P4.5`).** Stage 1 matches Stage 0 byte-for-byte on `fmt`, `view`, `outline`, and `doc` (31+ modules). |
| **Backend Strategy** | **Tier 2 C23** (Clang/GCC/MSVC) optimizing backend; **Tier 1 direct in-memory machine code** (`BCAST` RVSDG -> SoA SSA `LIR` -> `opt` -> `regalloc` -> native emitters) with zero external C compiler or linker | **Partial (`P5.1`–`P5.3` live; `P5.4`–`P5.8` open).** `BCAST`, SSA `LIR` + verifier, LIR optimizer, and register allocator are live in `dekker1`. Native runtime, full x86-64/ARM64/WASM emitters, and M4 native fixpoint remain open. |

### Current engineering bar

Finish Phase 5 (`P5.4`–`P5.8`) to unblock M4 (`v1.0.0`), then complete Phases 6–8 to finish Dekker before pivoting to Phase 2 hardware proof condensation:

1. **Zero-C native runtime & `CF=1` ABI (`P5.4`)** — direct syscall/IAT runtime (`rt_linux_x64.dk`, `rt_win64.dk`, `rt_arm64.dk`), cold trap stubs, and `< 1 KiB` crash breadcrumbs.
2. **Complete native emitters (`P5.5`–`P5.6`)** — full x86-64 PE32+/ELF64, ARM64 Mach-O/ELF64, and `wasm32` emission from register-allocated LIR.
3. **Hardware-facing verification (`P5.7`)** — static WCET (`[MaxCycles]`), `--ct-isa` whitelist, and `--verify-codegen` translation validation (`F10`).
4. **Native 3-stage fixpoint (`P5.8`, M4 Exit Gate)** — zero-C `dekker1 -> dekker2 -> dekker3` (`sha256(dekker2) == sha256(dekker3)`), verified `dekker.proofs.json`, and CI speed/size budgets (`B8`, `E8`).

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
| **M1 — Stage 0 Core (`v0.1.9`)** | Complete `dekker0` in safe, zero-dep Rust (`#![forbid(unsafe_code)]`) | **Frozen Reference Oracle (`P3.1`–`P3.6`, `U0`–`U2` complete).** Dual `.dk`/`.bck` frontend, Freeze 0.2 checker, builtin CDCL(T) SMT prover (`QF_BV`/`QF_LIA`/Octagon/Simplex), proof-unlocked trap elision, WCMC, `.dmeta` Merkle chains, and Tier 2 C23 + `--emit=c-lib` are live and frozen until M4 archives Stage 0. |
| **M2 — Stage 1 Native Self-Hosting Compiler (`dekker1`, `v0.3.0`)** | Rewrite lexer, parser, `DIR`, `fmt`, `doc`, `dekker-smt`, and C23 emitter in native `.dk` using `region` + `SliceRange<R>` | **Phase 4 Exit Gate Passed (`P4.1`–`P4.5`).** `165/165` Stage 1 conformance PASS (`0` XFAILs), byte-for-byte `fmt`/`view`/`doc` parity, native CDCL(T) SMT self-verification, and cross-compiler Clang `-Werror` + MSVC `/std:c11` 3-stage bit-exact C23 fixpoint (`sha256(dekker2.c) == sha256(dekker3.c)`). |
| **M3 — Tier 1 Direct Native Backend (`v0.4.x`)** | `16B BCAST` RVSDG, SoA SSA `LIR`, optimizer, register allocator, zero-C native runtime, and x86-64/ARM64/WASM emitters | **Partial (`P5.1`–`P5.3` live; `P5.4`–`P5.7` open).** `BCAST`, SSA `LIR` + V1–V8 verifier, `opt.dk`, and `regalloc.dk` + R1–R6 verifier are live in `dekker1`. Native runtime, full machine emitters, and `--verify-codegen` remain open; Tier 2 C23 is still the real backend. |
| **M4 — Stage 2/3 Native Fixpoint & `v1.0.0` Audit** | Zero-C native self-hosting reproducibility and proof audit | **Blocked on `P5.4`–`P5.8`.** Requires native `dekker1 -> dekker2 -> dekker3` bit-exact fixpoint on x86-64 and ARM64, verified `dekker.proofs.json`, and CI speed/size budgets before archiving `dekker0`. |
| **M5 — Full Ecosystem & Domain Profiles (`v1.x`)** | Phases 6–8 (security/sim/replay, 5-ring `Std`, LSP/MCP/REPL/showcases) and gated Profiles A–D | **Planned.** Phases 6–8 complete Dekker in Strategic Phase 1; Domain Profiles A–D activate behind explicit `environment` gates with end-to-end SMT and hardware tests. |

---

## 3. Three-Phase Strategic Horizon ([ADR 0003](decisions/0003-three-phase-dekker-hardware-proof-and-ulsc.md))

Dekker is the first phase of a three-phase architecture converging bottom-up hardware proofs with a multi-language Unified Logic Core (`ULSC`):

```mermaid
flowchart LR
    P1["Phase 1: Complete Dekker<br/>(P5.4-P5.8 M4 + Phases 6-8)"]
    P2["Phase 2: Hardware-to-Spec Proofs<br/>(Stratum-0 ISA Axioms -> Condense &*<br/>-> --verify-codegen Meeting Dekker)"]
    P3["Phase 3: Unified Logic Core (ULSC)<br/>(Wave 1: C, Rust -> Wave 2: Ada, Pascal, COBOL<br/>-> Wave 3: SQL, TS, JS, Python)"]
    P1 --> P2 --> P3
```

| Strategic Phase | Status | Scope & Exit Gate |
| :--- | :--- | :--- |
| **Phase 1 — Complete Dekker** | **In Progress (`P5.4` next)** | Finish Tier-1 native self-hosting (`P5.4`–`P5.8`, M4) and complete Phases 6–8 ([IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md)) so Dekker serves as the complete, verified reference compiler and runtime. |
| **Phase 2 — Bottom-Up Hardware Proof Logic** | **Planned** *(prototype in [`ulsc/`](../ulsc/README.md))* | Formalize Stratum-0 `x86-64` and `ARM64` ISA axioms, prove associative Separation-Logic upward condensation (`Condense(A &* B)`), and connect hardware semantics upward to meet Dekker's specification via translation validation (`--verify-codegen`). |
| **Phase 3 — Unified Logic Core & Multi-Language Translators** | **Planned** *(prototype in [`ulsc/`](../ulsc/README.md))* | Build certified, fail-closed language specification translators onto a minimal `ULSC` kernel with pluggable theory modules: **Wave 1** C (C11/C23) & Rust; **Wave 2** Ada (SPARK), Pascal & COBOL (exact decimal/record overlays); **Wave 3** SQL (relational/3VL), TypeScript, JavaScript & Python. |
