# Dekker Stage 1 Native Compiler (`dekker1`, v0.4.0)

> [← Documentation Hub](../docs/README.md) · [Stage 0 Bootstrap (`dekker0`)](../compiler/README.md) · [Roadmap](../docs/ROADMAP.md)

`dekker1` is the **self-hosting** Stage 1 compiler for **Dekker**, written 100% in native `.dk` with zero `malloc` across 45 Struct-of-Arrays (SoA) modules in the forward-only DAG declared in [`dekker.toml`](./dekker.toml). It provides:

- **Dual `.dk` / `.bck` Frontends & Full `DIR` Parity** — lexes, parses, and semantically verifies both Classic `.dk` and Clean C-Brace `.bck` (`k=1` `LL(1)`) modules, bounded slab-backed `Dyn<Proto, @G>` / `Dyn[Proto @G]` handles, `dekker.toml` capability/policy ceilings, `DKMETA01` binary `.dmeta` codecs, and `.bcki` outlines (`165/165` Stage 1 conformance PASS, `0` XFAILs).
- **16-Byte `BCAST` RVSDG & Flat SoA SSA `LIR` (`--emit=bcast|bcast-bin|lir`, `inspect`)** — lowers `.dk`/`.bck`/manifests into 16-byte LE `BCAST128` RVSDG nodes (`GAMMA`/`THETA` with isolated `THETA_COND`/`OMEGA_SIMD`/`STRATUM` S0..S3/`DPS`/`DYN_DISPATCH`, `B3`/`C7` dead/ghost stripping, `U1` streaming stores, `U5` SMT trap elision) and flat SoA SSA `LIR` verified fail-closed by `LirVerifyModule` (V1–V8: CFG, CHK dominators, SSA, S0 non-escape, dead stripping, and `Dyn` closure).
- **LIR Optimizer (`opt*.dk`, P5.2) & Linear-Scan Register Allocator (`regalloc*.dk`, P5.3)** — zero-heap SSA constant folding, strength reduction, Granlund-Montgomery `u32` division, `U4`/`U5`/`U8`/`F16` passes, `--opt=size` SHA-256 ICF, `--pgo`, `inspect perf` roofline estimation, plus deterministic Win64/SysV/AAPCS64 + `[RegCall]` linear-scan allocation with fail-closed R1–R6 verification (`test_p5b_opt_regalloc.py`).
- **Full Tier-2 C11/C23 Parity (`build` / `build-pkg` / `--emit=c-lib`)** — compiles all Core `.dk` and `.bck` programs (including zero-heap static-`switch` `Dyn` dispatchers) and itself to a cross-compiler bit-exact 3-stage fixpoint (`sha256(dekker2.c) == sha256(dekker3.c)` across Clang `-Werror` and MSVC `/std:c11`).
- **Native SSA WP + CDCL(T) Formal Verification (`prove`)** — verifies checked arithmetic, contracts, loop invariants, refinements, `[MaxUlp]`, static WCMC `MaxMemoryBytes`/`MaxStackBytes`, `verify equivalence`, and `[ModulePolicy]` claims natively with RFC-6962 `proof_merkle_root` `dekker.proofs.json` output.
- **Full AST-Based `fmt`, Bidirectional `view`, and DIR-Backed `doc`** — matches `dekker0 fmt`, `dekker0 view --style=classic|clean`, and `dekker0 doc` (Markdown, HTML, `search-index.json`, inferred column effects, SoA/TMR tables, Kahn pipeline waves, multi-module sidebars, XSS-hardened links).
- **Tier-1 Direct x86-64 Subset (`build-pe` / `build-elf`)** — emits standalone Windows PE32+ `.exe` and Linux ELF64 binaries directly in memory for the scalar integer demo subset (`examples/native_x64.dk`), failing closed on unsupported constructs.

`check`, `inspect`, `prove`, `build`, `build-pkg`, `build-pe`, `build-elf`, `outline`, `fmt`, `view`, and `doc` fail closed on lex/parse, DIR, IR verification, capacity, or buffer-overflow errors.

## Architecture (45 Native `.dk` Modules, Zero Global Heap) {#architecture}

| Layer | Modules | Role |
|---|---|---|
| **Frontend & Diagnostics** | `token.dk`, `diag.dk`, `lexer.dk`, `bck_lexer.dk`, `ast.dk`, `parser.dk`, `bck_parser.dk` | SoA token/AST slabs, `120` `DK-*` + `40` `E_*` diagnostics (`human`/`--json`/`--agent-diag`), $O(1)$ arena Classic `.dk` & Clean `.bck` lexers/parsers (incl. `Dyn<Proto, @G>` / `Dyn[Proto @G]`) |
| **DIR, `.dmeta` & Manifest** | `dir_types.dk`, `dir_memory.dk`, `dir_effects.dk`, `bck_check.dk`, `dir.dk`, `dmeta.dk`, `manifest.dk` | Strict typing, unforgeable `Dyn` & brand checks, `M1`–`M24` memory/silicon safety, column effects, Kahn waves, Freeze 0.2 `.bck` checker + `--hole-json`, `DKMETA01` codec + `.bcki` outlines, `dekker.toml` ceilings |
| **Native SMT Prover** | `smt_core.dk`, `smt_solver.dk`, `smt_ssa.dk`, `smt_check.dk`, `smt_spec.dk`, `smt.dk` | Zero-heap CDCL(T) (`QF_BOOL`/`QF_UF`/`QF_LIA`/`QF_BV`), SSA WP VCGen, `R036` elision, `F6`/`F17`/`F20`/`F22`/`M12`/`F1`, runnable `.dk`/`.bck` counterexamples, RFC-6962 `dekker.proofs.json` |
| **16B `BCAST` RVSDG & SSA `LIR`** | `bcast_ir.dk`, `bcast.dk`, `lir_ir.dk`, `lir.dk`, `lir_verify.dk` | Exact 16-byte `BcastNode16` + `BCAST128` codec, `B3`/`C7` stripping, `S0..S3`/`DPS`/`OMEGA_SIMD`/`THETA_COND`/`Dyn` tables, flat SoA SSA `LIR` (`LirFns`/`LirBlocks`/`LirInsts`/`LirOps`), fail-closed V1–V8 verifier & CHK dominators |
| **LIR Optimizer & RegAlloc** | `opt_ir.dk`, `opt_util.dk`, `opt_pgo.dk`, `opt_perf.dk`, `opt_fold.dk`, `opt_core.dk`, `opt.dk`, `regalloc_abi.dk`, `regalloc.dk` | P5.2 SSA optimizer (folding, DCE, CSE, `U4`/`U5`/`U8`/`F16`, `--opt=size` ICF, `--pgo`, `inspect perf`) & P5.3 Win64/SysV/AAPCS64 + `[RegCall]` linear-scan allocator with fail-closed R1–R6 verification (`test_p5b_opt_regalloc.py`) |
| **Codegen Backends** | `c23_helpers.dk`, `c23_mem.dk`, `c23_par.dk`, `c23_bck.dk`, `c23_clib.dk`, `c23.dk`, `x64.dk` | Full Tier-2 C11/C23 `.dk`/`.bck` + `--emit=c-lib` + zero-heap static-`switch` `Dyn` dispatchers, `B3` dead-fn/col stripping, `B4`/`F24` Size-Class Polymorphism, `R036` trap elision; Tier-1 scalar x86-64 PE/ELF subset |
| **Formatting, Views & Docs** | `canon_ast.dk`, `fmt.dk`, `doc.dk` | Lossless canonical AST, 100-col AST `fmt` + `.bck` `--heal` + `--convert=classic\|clean` + `view`, DIR-backed Markdown/HTML/`search-index.json` API docs |
| **CLI Driver** | `main.dk` | Sole `[Capability(Fs)]` boundary (`check`, `inspect`, `context`, `outline`, `prove`, `build`, `build-pkg`, `build-pe`, `build-elf`, `fmt`, `view`, `doc`) |

## `fmt`, `view`, and `doc` {#fmt-view-doc}

```powershell
dekker1 fmt [--check|--stdout] <file.dk|file.bck|dekker.toml|dir>...
dekker1 fmt --heal [--stdout] <file.bck>
dekker1 fmt --convert=classic|clean [--write] <file.dk|file.bck>
dekker1 view --style=classic|clean <file.dk|file.bck|dekker.toml>
dekker1 doc <file.dk|file.bck|dekker.toml> [--format=html|md] [-o <out_dir|out.html|out.md>]
```

- **`fmt` & `view`:** Parses `.dk` into the lossless canonical AST (`canon_ast.dk`), formats with `MAX_WIDTH = 100`, 3-group sorted/deduped `using`, grouped integer literals, trailing commas on multi-line lists, strict LF output, and preserved `//!`/`///`/`//` comments; supports `.bck` `--heal`, `--convert=classic|clean [--write]`, and merged-manifest `view`.
- **`doc`:** Lowers Classic `.dk` and Clean `.bck` single files or `dekker.toml` packages into Markdown, self-contained HTML with DOM-only client-side search, and `search-index.json` including inferred `(R, W, S+, S-)` column effects, SoA/TMR/silicon layout tables, Kahn pipeline waves, `dekker-ast-v2` SHA-256 hashes, and XSS-hardened intra-doc links.

### Scope Boundaries (What `dekker1` Does Not Guarantee Yet) {#scope-boundaries}

- **Tier 1 native backend (`src/x64.dk`):** Covers only the scalar integer subset (`examples/native_x64.dk`) and fails closed on regions, floats, and complex constructs until Phase 5 (`v1.0.0` native self-compile).
- **External Z3 invocation (`--solver=z3`):** Fails closed in `dekker1` by policy (`ForbidCapabilities = [Capability.Ffi]`); use the builtin zero-heap CDCL(T) prover or Stage 0 `dekker0 --solver=z3`.
- **Pipeline wave dispatch in Tier-2 C23:** Emits deterministic sequential wave dispatch until the static work-stealing parallel wave runtime integration lands.

## CLI Subcommands {#cli-subcommands}

| Command | Description |
|---|---|
| `dekker1 check [--json\|--agent-diag\|--hole-json] <target>` | Lex, parse, and run full `DIR` / Freeze 0.2 `.bck` checks |
| `dekker1 inspect <target> [--bcast\|--lir\|--dyn\|--json\|--prove-elide\|--release\|--emit=c-lib]` | Lower to 16B `BCAST` RVSDG + flat SoA SSA `LIR`, run fail-closed `LirVerifyModule`, and print IR or JSON telemetry |
| `dekker1 --explain <code>` | Explain a `DK-*` or Binchkn `E_*` diagnostic code |
| `dekker1 context <file.dk>` | Emit token-packed semantic skeleton (signatures, column effects, waves) |
| `dekker1 outline <file.dk\|file.bck\|file.dmeta>` | Emit `.bcki` agent-compact interface outline |
| `dekker1 prove [--mode=dev\|release] [--json] <target> [--out <file>]` | Run native CDCL(T) formal prover and emit `dekker.proofs.json` |
| `dekker1 build [--release\|--prove-elide\|--emit=c23\|c-lib\|dmeta\|bcast\|bcast-bin\|lir] <target> [-o] <out>` | Compile via Tier-2 C23 or emit `.dmeta`, `BCAST` text/binary (`BCAST128`), or verified SSA `LIR` |
| `dekker1 build-pkg <dekker.toml> <out.c>` | Compile a multi-module package via Tier-2 C23 backend |
| `dekker1 build-pe\|build-elf <file.dk> <out>` | Compile scalar x86-64 subset directly to Windows PE32+ or Linux ELF64 |
| `dekker1 fmt [--check\|--stdout\|--heal\|--convert=classic\|clean] <targets...>` | Canonical AST formatting, `.bck` healing, and dual-syntax conversion |
| `dekker1 view --style=classic\|clean <file\|dekker.toml>` | Project a module or merged package into Classic `.dk` or Clean `.bck` |
| `dekker1 doc [--format=html\|md] [-o <path>] <file\|dekker.toml>` | Generate DIR-backed Markdown/HTML/`search-index.json` documentation |

## Quickstart: 3-Stage Self-Hosting Fixpoint & Tier-1 Direct x86-64 {#quickstart}

Run these commands from the repository root.

### Linux / macOS (Bash)

```bash
cd compiler
mkdir -p build_stage1
CC_BIN=$(command -v clang || command -v gcc)

# 1. 3-Stage Bit-Exact Self-Hosting Fixpoint (45 modules)
cargo run --release --bin dekker0 -- build ../dekker1/dekker.toml -o build_stage1/dekker1.c
"$CC_BIN" -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -I ../poc build_stage1/dekker1.c -o build_stage1/dekker1
./build_stage1/dekker1 build-pkg ../dekker1/dekker.toml build_stage1/dekker2.c
"$CC_BIN" -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -I ../poc build_stage1/dekker2.c -o build_stage1/dekker2
./build_stage1/dekker2 build-pkg ../dekker1/dekker.toml build_stage1/dekker3.c
cmp build_stage1/dekker2.c build_stage1/dekker3.c && echo "Fixpoint verified: dekker2.c == dekker3.c"
python3 ../dekker1/tests/test_p5a_bcast_lir.py build_stage1/dekker2
python3 ../dekker1/tests/test_p5b_opt_regalloc.py build_stage1/dekker2

# 2. Tier-1 Direct x86-64 Linux ELF64 Build (scalar subset; zero C compiler, assembler, or linker)
./build_stage1/dekker2 build-elf examples/native_x64.dk build_stage1/native_x64
chmod +x build_stage1/native_x64
./build_stage1/native_x64
```

### Windows (PowerShell)

```powershell
cd compiler
New-Item -ItemType Directory -Force -Path build_stage1 | Out-Null

# 1. 3-Stage Bit-Exact Self-Hosting Fixpoint (45 modules)
cargo run --release --bin dekker0 -- build ../dekker1/dekker.toml -o build_stage1/dekker1.c
clang -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -I ../poc build_stage1/dekker1.c -o build_stage1/dekker1.exe
.\build_stage1\dekker1.exe build-pkg ../dekker1/dekker.toml build_stage1/dekker2.c
clang -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -I ../poc build_stage1/dekker2.c -o build_stage1/dekker2.exe
.\build_stage1\dekker2.exe build-pkg ../dekker1/dekker.toml build_stage1/dekker3.c
(Get-FileHash build_stage1/dekker2.c).Hash -eq (Get-FileHash build_stage1/dekker3.c).Hash

# 2. Tier-1 Direct x86-64 Windows PE32+ Build (scalar subset; zero C compiler, assembler, or linker)
.\build_stage1\dekker2.exe build-pe examples/native_x64.dk build_stage1/native_x64.exe
.\build_stage1\native_x64.exe
```
