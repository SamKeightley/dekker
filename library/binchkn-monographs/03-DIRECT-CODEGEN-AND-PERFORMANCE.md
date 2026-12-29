# 03 — Backend Lowering Roadmap: Boring Baseline First, Native Targets Second

← [02 — Memory, Generational Handles & Security](./02-MEMORY-AND-SECURITY-LS-UCA.md) · `Index` (`./INDEX.md`) · Next: `04 — Canonical Syntax & Reconciled `LL(1)` Grammar →` (`./04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md`)

---

## 1. Correction of `v2.2` Performance Claims & Staging Philosophy

> **Epistemic Correction:** Earlier drafts titled this chapter *"Outperforming Hand-Written Assembly"* and cited `500k–1.5M+ LOC/s` compilation speeds, `4–24 KiB` binaries, and a CPU Carry-Flag (`CF=1`) error ABI in the present tense. **None of those native backend mechanisms exist yet.** Furthermore, no compiler "beats" optimal hand-written assembly on a small fixed kernel; what strong language semantics *actually* buy is **preserving `noalias` and layout invariants across large multi-module codebases** where humans and C compilers conservatively spill registers or reload memory.

To ship a trustworthy language without drowning in simultaneous frontend, verifier, and machine-encoder bugs, Binchkn separates backend engineering into **Stage A (The Boring Reference Backend — `Freeze 0.2`)** and **Stage B (Direct Native Backend Research Goals)**.

---

## 2. Stage A: The Boring Reference Backend (`Freeze 0.2` Priority)

Following `Freeze 0.1`'s mandate for a **boring backend first**, the initial runnable compiler lowers verified Binchkn ASTs to **portable freestanding C11 (with `-fno-strict-aliasing -fwrapv` and explicit `restrict` annotations)**:

1. **Deterministic Value & Error Lowering:** `T ! E` lowers to a plain C11 tagged value struct `struct { bool is_err; union { T ok; E err; }; }` with zero DWARF `.eh_frame` exception tables and 100% predictable debugging under `gdb`/`lldb`.
2. **Explicit `restrict` Emission from `in` / `inout` / `Columnar`:** Because the Second-Class Access-Path Borrow Checker proves `inout` and `in` arguments non-overlapping before codegen, generated C11 qualifies pointer parameters with `restrict` and `alignas(64)` on `Columnar[Schema, N]` slabs—unlocking reliable GCC/Clang `-O3` SIMD vectorization (`VFMADD` / `FMLA`) immediately without writing custom x86-64/ARM64 instruction selectors first.
3. **Zero-Allocation `@tail` Effect VTables:** `@tail` effects (`Clock`, `Mmio`, `Telemetry`, `Console`) lower to a `const BckEffectVTable*` struct pointer passed as an explicit C parameter, keeping `@profile(freestanding)` and `extern "C"` interop completely transparent.

---

## 3. Stage B: Direct Native Codegen Hypotheses (Post-Baseline Research Goals)

Once semantics, standard-library rings, and differential conformance tests are locked against the Stage-A C11 backend, Stage B investigates replacing the C compiler dependency with a direct machine-code emitter targeting five testable hypotheses:

| Research Hypothesis | Proposed Mechanism | Target Benefit to Measure Against Stage-A C11 |
| :--- | :--- | :--- |
| **H1. Carry-Flag Error ABI (`CF=1`)** | Return `Ok` payloads directly in standard registers (`RAX, RDX` / `X0, X1`) with `CF = 0`, signaling `Fail` via `STC` (`CF = 1`, error payload in `RAX`) so `?` and `must` emit a 2-byte `JC .L_cold_fail` (`B.CS` on ARM64). | Measure `.text` size reduction and register-spill elimination on error-heavy parsers (`rosetta/04_wire_parser.bck`) vs. C11 tagged structs. |
| **H2. Multi-Stage `Columnar` Loop Fusion** | Exploit pure `using []` + disjoint `Columnar[T, N]` columns to fuse chained `\|>` transformations into single strip-mined SIMD loops without intermediate buffer writes. | Measure LLC cache-miss and DRAM bandwidth reduction on multi-pass physics/analytics pipelines. |
| **H3. Bottom-Up Actual-Clobber Masks** | Record exact 64-bit register clobber bitmasks per internal function during topological codegen so callers avoid spilling untouched System V / Win64 caller-saved registers. | Measure stack-spill instruction reduction across non-inlined helper calls. |
| **H4. Size-Class Container Deduplication** | Share one compiled machine body for structural container operations (`Vec.push`, `SwissMap` probing, `Pool.mint/destroy`) across types sharing `(byte_size, align, ptr_mask)`, monomorphizing only `@hot` arithmetic loops. | Test whether `.text` binary bloat drops significantly vs. full C++/Rust monomorphization on 50+ domain types. |
| **H5. Non-LLVM Direct Binary Emission** | Lower flat 16-byte IR arrays through reverse linear-scan register allocation straight to ELF64 / PE32+ / Mach-O bytes in memory (patterned on Go and Zig's self-hosted backends). | Measure actual clean-build `LOC/s` throughput and minimal `@profile(freestanding)` binary KiB footprint (replacing unmeasured `v2.2` estimates with real benchmarks). |
