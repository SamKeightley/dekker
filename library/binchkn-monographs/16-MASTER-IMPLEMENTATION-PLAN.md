# 16 — Master Phased Implementation Plan (`Freeze 0.1` Checker First, Research Passes Later)

← [15 — `BCAST` 128-Bit RVSDG Research IR](./15-BCAST-128BIT-RVSDG-ALGEBRA.md) · `Index` (`./INDEX.md`) · Next: `17 — Complete Theoretical Map & 12-Hole Gap Audit →` (`./17-COMPLETE-THEORETICAL-MAP-AND-GAP-AUDIT.md`)

---

## 1. Sequencing Decision: What Is Job 1?

> **Explicit Answer ("Existing Checker vs. BCAST + Dual Frontends?"):** **Job 1 is extending the single Clean C-Brace `Freeze 0.1` checker + a boring C11 backend.** Building a 16-byte `BCAST` IR, a second frontend, or custom x86-64 encoders before the core type, borrow, unit, capability, and generational `Link[T @G]` rules execute real programs end-to-end is premature complexity and is explicitly deferred to Stage B (`Phases 4–6`).

---

## 2. Reconciled Phased Roadmap (`Phases 0–6`)

| Phase | Deliverable | Scope Classification | Exit Verification Gate |
| :---: | :--- | :---: | :--- |
| **Phase 0** *(Done)* | **`Freeze 0.1` + `v2.9` Single-Surface `LL(1)` Parser & Shallow Gate** (`prototype/bck_ll1.py`) | **Live Baseline** | Clean C-Brace `{ ... }`, `//`, `break`/`continue` (`E_LOOP_CTRL`), `in`/`inout`/`iso`/`secret` (`E_SECRET_BRANCH`), `@isr` gates, `.bcki` outliner, `7` Rosetta files + `6` negative traps passing. |
| **Phase 1** *(Next — Job 1)* | **Complete `Freeze 0.2` Modular Semantic Checker** (Types, Abelian `[units]`, Second-Class `in`/`inout` Disjoint Access-Path Borrow Checker, `iso` linearity, `@G` existential brand confinement on `Link[T @G]`, call-graph `using [...]` inference + expanded `.bcki` outlines) | **Core Milestone** | `100%` pass/reject conformance on 50+ positive/negative semantic tests (including integer-to-Link forgery rejection, stale/cross-pool `@G` escape rejection, and aliased `inout` rejection). |
| **Phase 2** | **Stage-A Boring Freestanding C11 Backend & Pool Runtime** (Tagged-struct `T ! E`, `restrict` pointers, `@tail` C-vtable structs, `Link[T @G]` generational pool with saturating `u32::MAX` retirement, `QF_LIA` `must` bounds checks) | **Core Milestone** | Compile and execute all `7` Rosetta programs as native binaries via `clang`/`gcc -ffreestanding -O2` under AddressSanitizer + UBSan with zero warnings or leaks. |
| **Phase 3** | **5-Ring `bck.*` Foundational Standard Library** (Rings 0–2 freestanding `core`/`math`/`data` with caller-provided slabs & fallible `T ! AllocErr`; Ring 3 OCap `Fs` with real `fsync` durability states, branded `Clock`, Sans-I/O `Net`) | **Core Library** | Run standalone freestanding Ring 0–2 binary with zero libc/OS imports + pass deterministic `handle ... with` mock tests on Ring 3 pipelines. |
| **Phase 4** | **Sequential & Concurrent DST Harness + External Flow Verifier** (`bck.frontier.dst` single-seed simulator, opt-in `bck verify --flow` Tarjan deadlock & queue-policy pass) | **Research Tooling** | Execute 1,000-seed deterministic fault-injection runs over `rosetta/02_ingest_pipeline.bck` (only *after* sequential Stage-A execution is stable). |
| **Phase 5** | **Stage-B `BCAST` RVSDG & Direct Native Backend Research** (16B `BCAST` lowering, benchmark Carry-Flag `CF=1` ABI vs. Phase-2 C11 structs, Size-Class dedup, Constant-Time ISA Whitelist + objdump corpus, ELF64/PE32+ writer) | **Research Backend** | Differential execution parity against Phase-2 C11 backend + empirical measurement of actual `LOC/s`, `.text` KiB, and `secret` disassembly cleanliness. |
| **Phase 6** | **Advanced Research Extensions** (Residual-preserving Diachronic `morph`, Geodesic `AoSoA` auto-tiling, external `bck cegis-fork` mutant disambiguator, `bck view --c-style` printer, self-hosting fixpoint) | **Long-Horizon Research** | Evaluated individually against Graduation Gates 1–4 (`Ch. 07`). |
