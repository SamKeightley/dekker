# `dekker1/` — Stage 1 Self-Hosting Compiler (Native `.dk`)

45 native `.dk` modules compiled in the forward-only DAG declared in [`dekker.toml`](./dekker.toml) ([`src/token.dk`](./src/token.dk) through [`src/main.dk`](./src/main.dk)), supporting both Classic `.dk` and Clean C-Brace `.bck` frontends, full DIR semantic/memory/effect verification, `DKMETA01` binary codecs, `.bcki` outlines, `dekker.toml` dependency ceilings, full native SSA WP + CDCL(T) SMT formal verification (`smt_core.dk`, `smt_solver.dk`, `smt_ssa.dk`, `smt_check.dk`, `smt_spec.dk`, `smt.dk`), 16-byte `BCAST` RVSDG (`bcast_ir.dk`, `bcast.dk`), flat SoA SSA `LIR` + fail-closed verifier (`lir_ir.dk`, `lir.dk`, `lir_verify.dk`), SSA optimizer & superopt (`opt*.dk`), linear-scan register allocator (`regalloc*.dk`), bounded slab-backed `Dyn<Proto, @G>` / `Dyn[Proto @G]` static-`switch` lowering, full Tier-2 C11/C23 emission (`c23_helpers.dk`, `c23_mem.dk`, `c23_par.dk`, `c23_bck.dk`, `c23_clib.dk`, `c23.dk`), and full lossless AST-based `fmt`/`view` + DIR-backed `doc` tooling (`canon_ast.dk`, `fmt.dk`, `doc.dk`).

## Local Invariants

- **Zero `malloc` & Strict Policy:** Allocate exclusively from `[Static] region` slabs and `Arena.Scratch`. Preserve `[ModulePolicy]` (`Deterministic = true`, `NoDynamicGrowth = true`, `MaxStackBytes = 4096`, `ForbidCapabilities = [Capability.Net, Capability.Ffi]`).
- **Capability Isolation:** `[Capability(Fs)]` is restricted strictly to [`src/main.dk`](./src/main.dk); all compiler passes remain pure.
- **Tier 2 Real Backend:** [`src/c23.dk`](./src/c23.dk) must emit `-std=c11 -Wall -Wextra -Wpedantic -Werror`-clean C linking [`../poc/dekker_region.h`](../poc/dekker_region.h).
- **Tier 1 Scalar Subset:** [`src/x64.dk`](./src/x64.dk) (`build-pe`/`build-elf`) supports scalar integers only and must fail closed on unsupported constructs.

## Local Verification

- **3-Stage Bit-Exact Fixpoint (from `compiler/`):** Run `dekker0 build ../dekker1/dekker.toml`, compile `dekker1` to emit `dekker2.c`, compile `dekker2` to emit `dekker3.c`, and verify `dekker2.c == dekker3.c` byte-for-byte.
- **Stage 1 Tests (from repo root):** `python3 dekker1/tests/test_conversions.py <dekker2>` · `python3 dekker1/tests/test_diagnostics.py <dekker2>` · `python3 dekker1/tests/test_p4a_frontend.py <dekker2>` · `python3 dekker1/tests/test_p4b_dir_dmeta.py <dekker2> <dekker0>` · `python3 dekker1/tests/test_p4c_c23_parity.py <dekker2>` · `python3 dekker1/tests/test_p4d_smt_parity.py <dekker2>` · `python3 dekker1/tests/test_p4e_fmt_doc_parity.py <dekker2> <dekker0>` · `python3 dekker1/tests/test_p5a_bcast_lir.py <dekker2>` · `python3 dekker1/tests/test_p5b_opt_regalloc.py <dekker2>` · `python3 scripts/conformance.py` (see [`tests/test_conversions.py`](./tests/test_conversions.py), [`tests/test_diagnostics.py`](./tests/test_diagnostics.py), [`tests/test_p4a_frontend.py`](./tests/test_p4a_frontend.py), [`tests/test_p4b_dir_dmeta.py`](./tests/test_p4b_dir_dmeta.py), [`tests/test_p4c_c23_parity.py`](./tests/test_p4c_c23_parity.py), [`tests/test_p4d_smt_parity.py`](./tests/test_p4d_smt_parity.py), [`tests/test_p4e_fmt_doc_parity.py`](./tests/test_p4e_fmt_doc_parity.py), [`tests/test_p5a_bcast_lir.py`](./tests/test_p5a_bcast_lir.py), [`../scripts/conformance.py`](../scripts/conformance.py)).

## Landmines

- **Zero XFAILs & XPASS Gate:** [`../tests/conformance/xfail_dekker1.txt`](../tests/conformance/xfail_dekker1.txt) now has **0** entries (`165/165` Stage 1 conformance PASS across `pass/`, `compile_fail/`, `run_output/`, `prove_pass/`, and `prove_fail/`, down from 144 after P4.1–P4.4). Never re-introduce XFAIL entries without tracking an explicit milestone gap; `XPASS` fails CI.
