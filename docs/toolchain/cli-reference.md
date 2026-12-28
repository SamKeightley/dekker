# Toolchain CLI Reference (`dekker0` & `dekker1`)

## Stage 0 Bootstrap Compiler (`dekker0`)

| Command | Purpose |
|---|---|
| `dekker0 check <target> [--perf] [--json]` | Parse, lower to `DIR`, enforce naming/capabilities/effects/races, optionally emit non-blocking `U8` performance warnings (`--perf`: `DK-W801`–`DK-W804`), and print AST SHA-256 (or JSON diagnostics) |
| `dekker0 fmt <targets>... [--check] [--stdout]` | Format `.dk` files or whole `dekker.toml` packages to canonical 100-column style; `--check` exits non-zero if changes are needed |
| `dekker0 inspect <target> [--layout] [--effects] [--json]` | Inspect SoA region physical layouts (`--layout`), interprocedural column effects / pipeline waves (`--effects`), or both (default); `--json` emits machine-readable layout and effect metadata |
| `dekker0 doc <target> [--format=html\|md] [-o <out>]` | Generate searchable HTML (`index.html` + `search-index.json`) or Markdown API docs from `//!`/`///` comments and live `DIR` effects |
| `dekker0 prove <target> [--mode=dev\|release] [--solver=auto\|builtin\|z3] [--emit-smt <dir>] [--json]` | Run SMT formal verification on arithmetic guards, contracts, and `claim` blocks |
| `dekker0 context <target>` | Emit token-compressed Semantic Skeleton (eliding bodies while retaining layouts, inferred effects, and contracts) |
| `dekker0 build <target> [--emit=c23\|c-lib] [-o <out.c>] [--header <out.h>] [--proofs <file.json>] [--no-line] [--single-thread-deterministic]` | Emit Tier 2 C23 executable source or linkable C ABI library + `.h` header + `dekker.proofs.json` |
| `dekker0 run <target> [--cc <clang\|gcc\|cl>] [--runtime-dir <poc>] [--single-thread-deterministic] [-- <args...>]` | Build via Tier 2 C23, compile with C compiler under `-Werror`, and execute |
| `dekker0 spec --agent` | Print the compact AI-agent language law banner |
| `dekker0 explain <CODE>` *(or `--explain <CODE>`)* | Print summary, rationale, guidance, and failing/fixed examples for a diagnostic code (for example `dekker0 explain DK-E326`) |

`<target>` accepts a single `.dk` file, a `dekker.toml` manifest path, or a package directory containing `dekker.toml`.

### Layout Inspection (`dekker0 inspect --layout`)

`dekker0 inspect <target> --layout [--json]` reports per-region capacity, silicon/storage flags, metadata payload estimates, and per-column element size, bank count, and raw payload bytes:

- **Zero-cost `ghost` columns (`R046`):** `ghost` columns occupy 0 physical bytes and are excluded from `raw_column_payload_bytes`. Human output reports `element_size=0 B`, `banks=0`, `raw_payload_total=0 B`, and `layout_attrs: [ghost]`; `--json` emits `"element_size_bytes": 0`, `"banks": 0`, `"raw_payload_per_bank_bytes": 0`, `"raw_payload_total_bytes": 0`, and `"ghost": true`.

### Diagnostic Explanations (`dekker0 explain <CODE>`)

`dekker0 explain <CODE>` (also accepted as `dekker0 --explain <CODE>`, case-insensitive) prints the plain-English summary, rationale, agent guidance, and concrete failing/fixed Dekker examples for any compiler diagnostic code, including `dekker0 explain DK-E326` for typed contract (`requires`/`ensures`/`invariant`/`decreases`) and `ghost` non-interference errors.

### Performance Lints (`dekker0 check --perf`)

Passing `--perf` to `dekker0 check` runs static `U8` performance lints (`DK-W801`–`DK-W804`; see [Diagnostic Code Index](../reference/diagnostics.md)) after error-free `DIR` lowering:

- **Non-blocking exit code:** Performance diagnostics carry `"severity": "warning"` (`category: "perf"`). Warnings print to `stderr` alongside the normal `OK:` line on `stdout` (or appear in `diagnostics` with `"status": "OK"` under `--json`) and exit **`0`**. Exit code **`1`** occurs only when compilation errors exist.
- **Short-circuit on errors:** If lexing, parsing, typechecking, or `DIR` lowering reports errors, `--perf` does not run.

## Stage 1 Native Self-Hosting Compiler (`dekker1`)

Compiled from 9 native `.dk` modules with zero `malloc`:

| Command | Purpose |
|---|---|
| `dekker1` *(no args)* | Run built-in self-test (Lex -> Parse -> DIR `DK-E012`/`DK-E706` -> SMT -> C23 -> Tier 1 PE32+/ELF64) |
| `dekker1 check <file.dk>` | Native zero-malloc Lex + Parse + DIR verification |
| `dekker1 context <file.dk>` | Native Semantic Skeleton emission |
| `dekker1 prove <file.dk> [out.proofs.json]` | Native formal prover (dominating guards + policy/static claims + `dekker.proofs.json`) |
| `dekker1 build <file.dk> <out.c>` | Compile a single `.dk` module to strict `-Werror` Tier 2 C23 |
| `dekker1 build-pkg <dekker.toml> <out.c>` | Multi-module package build (used for the 3-stage bit-exact self-hosting fixpoint `dekker2.c == dekker3.c`) |
| `dekker1 build-pe <file.dk> <out.exe>` | **Tier 1 Direct x86-64** standalone Windows PE32+ executable (zero C compiler) |
| `dekker1 build-elf <file.dk> <out>` | **Tier 1 Direct x86-64** standalone Linux ELF64 executable (zero C compiler) |
