# ULSC & Dekker — Multi-Language Systems Compiler Workspace

Unified repository housing the **Unified Logic Separation Core (`ulsc/`)**, the **Dekker (`dekker/`)** systems programming language and self-hosting compiler, sibling language skins (**`binchkn/`** and **`verid/`**), the shared 3-language primary backend (**`backend/`**), and the **`New Language Dev` Research Library (`library/`)**.

## Repository Layout

| Directory | Description |
| :--- | :--- |
| [`ulsc/`](./ulsc/README.md) | **Unified Logic Separation Core (ULSC v1.0)** — `16B` Plane-0 RVSDG + 3-plane `BCAST`, 7 bifurcated policy switches, 4+1 bidirectional skin lenses (`.bck`, `.dek`, `.pyk`, `.rsk`, Skin `-1` asm), Stratum-0 `.ulsc` silicon proof condenser (`64B` `UlscCapsule`), C23 oracle backend, and zero-linker 480B `ELF64` x86-64 emitter. |
| [`dekker/`](./dekker/README.md) | **Dekker Programming Language** — Guard-paged SoA Memory Regions, column-effect concurrency, zero-trust capabilities, fail-closed CDCL(T) SMT prover, `dekker0` Rust Stage-0 compiler, `dekker1` self-hosted `.dk` Stage-1 compiler (`dekker2.c == dekker3.c` fixpoint), C11/C23 region runtime (`poc/`), `std/`, `showcase/`, and developer toolchain (`tools/`). |
| [`binchkn/`](./binchkn/README.md) | **Binchkn (`/bin/chkn`) v3.0** — Precision C-Brace `k=1 LL(1)` language, Freeze 0.1/0.2 Python & `#![forbid(unsafe_code)]` Rust `Link[T @G]` brand-escape checkers, 22-trap negative corpus, and `.bck` Rosetta suite. |
| [`verid/`](./verid/README.md) | **Verid** — Clean-slate zero-C-bias first-principles language (`0`-conflict `LL(1)` prototype, `verid0` Stage-0 Rust compiler, grammar, and `.vd` Rosetta programs). |
| [`backend/`](./backend/README.md) | **Shared 3-Language Primary Backend** — `primary-ir`, `primary-c11`, `primary-bcast`, and `tri-bridge` lowering `.dk`, `.bck`, and `.vd` through a unified Constitutional Verifier. |
| [`library/`](./library/README.md) | **Programming Language Research Library & Reference Snippets** — 66-language & 200-language quantitative studies, 63 empirical/cognitive studies, `New Language Dev` conversation syntheses (`00`–`12`), and verified runnable reference snippets ([`library/snippets/`](./library/snippets/README.md)). |

## Quick Verification

```bash
# 1. ULSC workspace & verifier suite
cargo test --manifest-path ulsc/Cargo.toml --workspace
python3 ulsc/scripts/ulsc_verifier_suite.py

# 2. Dekker Stage-0 compiler, architecture fitness & conformance
cargo test --manifest-path dekker/compiler/Cargo.toml --workspace
python3 dekker/scripts/arch_fitness.py
python3 dekker/scripts/conformance.py

# 3. Sibling language frontends & shared backend
cargo test --manifest-path backend/Cargo.toml --workspace
cargo test --manifest-path binchkn/checker/Cargo.toml
cargo test --manifest-path verid/compiler/Cargo.toml --workspace

# 4. Research library reference code snippets & Interlinked harness
python3 library/snippets/run_all_snippets.py
interlinked verify --target .
```

## License

Apache-2.0 — see [`LICENSE`](./LICENSE).
