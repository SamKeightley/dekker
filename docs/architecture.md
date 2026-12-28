# Multi-Language ULSC & Dekker Monorepo Architecture

## Overview

This repository organizes the **Unified Logic Separation Core (`ULSC`)**, the **Dekker** systems language and self-hosting compiler, sibling clean-slate language skins (**Binchkn** and **Verid**), the shared 3-language middle-end (`backend/`), and the empirical/theoretical **Research Library** (`library/` + `library/snippets/`) into disjoint top-level workspaces:

| Workspace | Role | Primary Verification Gates |
| :--- | :--- | :--- |
| [`ulsc/`](../ulsc/README.md) | Multi-skin semantic core (`16B` Plane-0 RVSDG + 3-plane `BCAST`), `.ulsc` Stratum-0 silicon condenser (`64B` `UlscCapsule`), 7 Y-junction policy switches, C23 & direct x86-64/ELF64 backends | `cargo test --manifest-path ulsc/Cargo.toml --workspace` · `python3 ulsc/scripts/ulsc_verifier_suite.py` |
| [`dekker/`](../dekker/README.md) | Guard-paged SoA Memory Region systems language (`dekker0` Rust Stage 0 + `dekker1` native `.dk` Stage 1 + 3-stage `dekker2.c == dekker3.c` fixpoint + `poc/` C11/C23 runtime) | `cargo test --manifest-path dekker/compiler/Cargo.toml --workspace` · `python3 dekker/scripts/arch_fitness.py` · `python3 dekker/scripts/conformance.py` |
| [`binchkn/`](../binchkn/README.md) | Binchkn v3.0 (`Freeze 0.1 / 0.2`) Precision C-Brace `k=1 LL(1)` language, Python & `#![forbid(unsafe_code)]` Rust semantic checkers, and 24-chapter monograph archive | `python3 binchkn/prototype/bck_ll1.py` · `cargo test --manifest-path binchkn/checker/Cargo.toml` |
| [`verid/`](../verid/README.md) | Verid zero-C-bias first-principles language (`0`-conflict `LL(1)` prototype, `verid0` Stage-0 Rust compiler, and `.vd` Rosetta corpus) | `cargo test --manifest-path verid/compiler/Cargo.toml --workspace` · `python3 verid/prototype/verid_ll1.py` |
| [`backend/`](../backend/README.md) | Shared 3-language primary middle-end (`primary-ir`, `primary-c11`, `primary-bcast`, `tri-bridge`) lowering `.dk`, `.bck`, and `.vd` | `cargo test --manifest-path backend/Cargo.toml --workspace` |
| [`library/`](../library/README.md) | Empirical 66-language & 200-language studies, `New Language Dev` architectural syntheses, and runnable reference snippets (`library/snippets/`) | `python3 library/snippets/run_all_snippets.py` · `python3 library/scripts/run_syntax_statistics.py` |

## Key Invariants

1. **Zero-Unsafe, Zero-External-Crate Compilers:** `ulsc/crates/*`, `dekker/compiler/crates/*`, `binchkn/checker`, `verid/compiler/crates/*`, and `backend/crates/*` enforce `#![forbid(unsafe_code)]`, deterministic `BTreeMap`/`BTreeSet` collections, and zero third-party crates.
2. **Disjoint Language Folders Over One Semantic Core:** Each language surface (`dekker/`, `binchkn/`, `verid/`, and future skins) resides in its own top-level directory while sharing `ulsc/` (`BCAST` Plane-0 RVSDG + Stratum-0 `.ulsc` silicon rules) and `library/`.
3. **Self-Hosting Fixpoint Integrity:** Moving Dekker into `dekker/` preserves bit-exact 3-stage self-compilation (`dekker0 -> dekker1 -> dekker2.c == dekker3.c`) and byte-exact `dekker/AGENTS.dekker.md` generation.
