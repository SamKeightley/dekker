# Toolchain CLI Reference (`dekker0` & `dekker1`)

## Stage 0 Bootstrap Compiler (`dekker0`)

| Command | Purpose |
|---|---|
| `dekker0 check <target> [--json]` | Parse, lower to `DIR`, enforce naming/capabilities/races, and print AST SHA-256 (or JSON diagnostics) |
| `dekker0 fmt <targets>... [--check] [--stdout]` | Format `.dk` files or whole `dekker.toml` packages to canonical 100-column style; `--check` exits non-zero if changes are needed |
| `dekker0 doc <target> [--format=html\|md] [-o <out>]` | Generate searchable HTML (`index.html` + `search-index.json`) or Markdown API docs from `//!`/`///` comments and live `DIR` effects |
| `dekker0 prove <target> [--mode=dev\|release] [--solver=auto\|builtin\|z3] [--emit-smt <dir>] [--json]` | Run SMT formal verification on arithmetic guards, contracts, and `claim` blocks |
| `dekker0 context <target>` | Emit token-compressed Semantic Skeleton (eliding bodies while retaining layouts, inferred effects, and contracts) |
| `dekker0 build <target> [--emit=c23\|c-lib] [-o <out.c>] [--header <out.h>] [--proofs <file.json>] [--no-line] [--single-thread-deterministic]` | Emit Tier 2 C23 executable source or linkable C ABI library + `.h` header + `dekker.proofs.json` |
| `dekker0 run <target> [--cc <clang\|gcc\|cl>] [--runtime-dir <poc>] [--single-thread-deterministic] [-- <args...>]` | Build via Tier 2 C23, compile with C compiler under `-Werror`, and execute |
| `dekker0 spec --agent` | Print the compact AI-agent language law banner |

`<target>` accepts a single `.dk` file, a `dekker.toml` manifest path, or a package directory containing `dekker.toml`.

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
