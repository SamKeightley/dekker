# Tombstone Ledger — Ruled-Out Designs & Optimizations

> Counterfactual failure memory. Record failed optimizations, rejected architectures, and rolled-back refactors here with concrete evidence so future sessions never waste turns re-trying dead ends.

## Entry Rules

- Record any design, optimization, or refactor that was tried, failed against measurable evidence, and rolled back.
- Keep each entry to **1 concise row** with observed evidence (benchmark, profile, error, or invariant failure) and a falsifiable **Revisit Only If** trigger.
- Consult this file during `orient-codebase` and `systematic-debug` before proposing alternatives in the same subsystem.

## Ruled-Out Approaches

| Date | Ruled-Out Design / Optimization | Context / Constraint | Observed Failure Evidence | Revisit Only If |
| :--- | :--- | :--- | :--- | :--- |
| `2026-12-25` | Auto-populating `repair` inside `diag.rs::to_json()` for all codes | `tools/lsp` quick-fix expectations vs. `dekker-front` JSON contract | Broke characterization test `json_shape_stays_stable_when_human_fills_help`; structured repairs must be explicitly attached at diagnostic emission sites (e.g., `emit_camel_case_diag`) | Diagnostic JSON schema explicitly bumps major version |
| `2026-12-26` | Hosting primary repository in Git SHA-256 object format | GitHub Actions CI (`actions/checkout@v4`) & GitHub/MCP tools | Every CI run failed at checkout (`fatal: couldn't find remote ref <64-char-sha>`); migrated to standard SHA-1 per [ADR 0001](./0001-sha1-history-rebuild-and-interlinked-baseline.md) | GitHub Actions checkout and ecosystem tooling achieve first-class SHA-256 parity |
| `2026-12-26` | `sigsetjmp`/`siglongjmp` inlined write-fault probes in `poc/bench_region_vs_aos.c` | GCC `-std=c2x -O3` POSIX guard-page verification | Violated C11 §7.13.2.1 on non-volatile automatic locals under `-O3` inlining; replaced with `fork()` + `waitpid()` after `fflush(NULL)` | POSIX harness drops `fork()` (e.g., embedded target without `fork`) and isolates probe in a `noinline` TU |
| `2026-12-26` | Plain `calloc()` for `alignas(64) EntityAoS` in `poc/bench_region_vs_aos.c` | Linux glibc + GCC `-O3` auto-vectorization | glibc `calloc()` guarantees only 16-byte alignment, causing aligned `vmovaps` SIGSEGV on 64-byte over-aligned struct; replaced with `aligned_alloc` / `_aligned_malloc` | `EntityAoS` drops `alignas(64)` |
