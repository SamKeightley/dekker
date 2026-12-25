# Dekker Stage 1 Native Compiler (`dekker1`, v0.4.0)

> [← Documentation Hub](../docs/README.md) · [Stage 0 Bootstrap (`dekker0`)](../compiler/README.md) · [Roadmap](../docs/ROADMAP.md)

`dekker1` is the **self-hosting** Stage 1 compiler for **Dekker**, written 100% in native `.dk` with zero `malloc` across 12 Struct-of-Arrays (SoA) modules. It provides:

- **Full Tier-2 C23 parity** — compiles all Dekker examples and itself to a bit-exact 3-stage fixpoint (`sha256(dekker2.c) == sha256(dekker3.c)`).
- **Native formal verification (`prove`)** — proves arithmetic bounds and `[ModulePolicy]`/`static_proof` claims directly in `src/smt.dk` and emits `dekker.proofs.json`.
- **Tier-1 Direct x86-64 Machine-Code Backend (`build-pe` / `build-elf`)** — emits standalone Windows PE32+ `.exe` and Linux ELF64 binaries directly in memory with **zero external C compiler, assembler, or linker**.
- **Stage 1 formatting and documentation** — provides `fmt`, `fmt --check`, and `doc` commands in native Dekker.

`check`, `prove`, `build`, `build-pe`, `build-elf`, `fmt`, and `doc` fail closed on lex/parse errors. Tier 1 accepts the scalar x86-64 subset used by `examples/native_x64.dk` and rejects regions, methods, `T ! E`, `query`, floats, `Text`, `Arena`, unknown calls, and other unsupported constructs.
Tier-2 C23 builds support explicit numeric conversions (`ClampTo`, `TryTo`, and `ProvenTo`);
Tier-1 builds reject them.

## Architecture (12 Native `.dk` Modules, Zero Global Heap)

| Module | Namespace | Role |
|---|---|---|
| `src/token.dk` | `Dekker1.Token` | `TokenKind` enum + `[Static] region Tokens[32_768]` SoA token slab + `LexStats` |
| `src/lexer.dk` | `Dekker1.Lexer` | Pure zero-capability UTF-8 lexer (line & nested block comments, keywords, foreign-idiom guard, literals, operators) |
| `src/ast.dk` | `Dekker1.Ast` | Full-fidelity SoA `variant region` AST arenas (`Decls`, `Stmts`, `Exprs`, `Params`, `Members`, `ArgLinks`, `SwitchArms`) |
| `src/parser.dk` | `Dekker1.Parser` | Recursive-descent parser for all Dekker constructs (`T ! E`, `?`, `is ok/err`, `columns`/`include`, `where P : has`, `implement`, `pipeline`, `query \|>`, `claim`) |
| `src/diag.dk` | `Dekker1.Diag` | Structured diagnostics, human and JSON rendering, and diagnostic explanations |
| `src/dir.dk` | `Dekker1.Dir` | Semantic checker (`DK-E012` `camelCase`, `DK-E214` duplicate columns, `DK-E706` `[Capability(Fs)]`) + `context` skeleton emitter |
| `src/smt.dk` | `Dekker1.Smt` | Native formal prover (underflow/overflow dominating guards + `[ModulePolicy]`/`static_proof` claims) + `dekker.proofs.json` emitter |
| `src/c23.dk` | `Dekker1.C23` | Tier-2 C23 backend (`[Tmr]` voting, `T ! E`, `columns`/`include`, `where P : has` monomorphization, `implement`, `pipeline`, fused `query \|>`, RAII) |
| `src/x64.dk` | `Dekker1.X64` | **Tier 1 Direct x86-64 Machine-Code Compiler** + standalone Windows PE32+ (`KERNEL32.dll` IAT) and Linux ELF64 syscall binary emitters |
| `src/fmt.dk` | `Dekker1.Fmt` | Token-and-comment canonical formatter (`fmt` / `fmt --check`): UTF-8/LF, 4-space indent, same-line `{`, operator spacing, preserved `//!` / `///` |
| `src/doc.dk` | `Dekker1.Doc` | Documentation generator (`doc`): extracts `//!` / `///`, reprints item signatures, emits Markdown or HTML with intra-doc `[Name]` anchors |
| `src/main.dk` | `Dekker1.App` | `[Capability(Fs)]` CLI driver (`check`, `context`, `prove`, `build`, `build-pkg`, `build-pe`, `build-elf`, `fmt`, `doc`) + self-test |

## `fmt` and `doc`

```powershell
dekker1 fmt path\to\file.dk
dekker1 fmt --check path\to\file.dk
dekker1 doc path\to\file.dk -o path\to\out.md
dekker1 doc path\to\file.dk -o path\to\out.html
```

`fmt` rewrites one `.dk` file in place. `--check` exits 1 when the file is not already canonical. The formatter is a lexer/token rewriter (not a full AST reprint): it normalizes whitespace, indentation, same-line braces, binary/unary spacing, and comment text, and it is intended to be idempotent on its own output.

`doc` fail-closes on parse errors and writes Markdown by default. An `-o` path ending in `.html` / `.htm` emits HTML. If `-o` names an existing directory, `index.md` or `index.html` is written inside it.

### Remaining gaps versus `dekker0`

- `check` reports structured human diagnostics for parameter naming errors; other DIR
  and frontend errors still use summary counts. `check --json` is not supported.
- `ProvenTo` currently proves only unambiguously bound integer parameter widening;
  floating-point and other conversion proof obligations fail closed.
- `fmt` does not yet reprint from the AST, so it does not sort/group `using` imports, insert grouped numeric separators (`4096` → `4_096`), force trailing commas on every multi-line list, or wrap every long signature/call/`&&` chain at 100 columns. Wrapping is limited to commas once a line already exceeds 100 characters.
- `fmt` currently formats one file per invocation (no `dekker.toml` package walk, no `--stdout`).
- `doc` does not yet attach DIR-inferred column effects, TMR/SoA layout tables, Kahn pipeline waves, search-index JSON, or multi-module package sidebars. Signatures are reprinted from tokens on the item's declaration line, so attributes on earlier lines are omitted from the signature block.
- Intra-doc `[Name]` links become `#name` anchors; they are not resolved across modules.

## CLI Subcommands

| Command | Description |
|---|---|
| `dekker1 check <file.dk>` | Lex, parse, and run semantic checks (`DIR`) |
| `dekker1 --explain <code>` | Explain a diagnostic code |
| `dekker1 context <file.dk>` | Emit token-packed semantic skeleton (signatures, column effects, waves) |
| `dekker1 prove <file.dk> <out.proofs.json>` | Run native formal prover (`smt.dk`) and write proof manifest |
| `dekker1 build <file.dk> <out.c>` | Compile a single module via Tier-2 C23 backend |
| `dekker1 build-pkg <dekker.toml> <out.c>` | Compile a multi-module package via Tier-2 C23 backend |
| `dekker1 build-pe <file.dk> <out.exe>` | Compile directly to a Windows x86-64 PE32+ executable (Tier-1, no C compiler) |
| `dekker1 build-elf <file.dk> <out>` | Compile directly to a Linux x86-64 ELF64 executable (Tier-1, no C compiler) |
| `dekker1 fmt [--check] <file.dk>` | Format one module or verify its canonical formatting |
| `dekker1 doc <file.dk> -o <out.md|out.html>` | Generate Markdown or HTML API documentation |

## Quickstart: 3-Stage Self-Hosting Fixpoint & Tier-1 Direct x86-64

Run these commands from the repository root.

### Linux / macOS (Bash)

```bash
cd compiler
mkdir -p build_stage1
CC_BIN=$(command -v clang || command -v gcc)

# 1. 3-Stage Bit-Exact Self-Hosting Fixpoint (12 modules)
cargo run --bin dekker0 -- build ../dekker1/dekker.toml -o build_stage1/dekker1.c
"$CC_BIN" -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -I ../poc build_stage1/dekker1.c -o build_stage1/dekker1
./build_stage1/dekker1 build-pkg ../dekker1/dekker.toml build_stage1/dekker2.c
"$CC_BIN" -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -I ../poc build_stage1/dekker2.c -o build_stage1/dekker2
./build_stage1/dekker2 build-pkg ../dekker1/dekker.toml build_stage1/dekker3.c
cmp build_stage1/dekker2.c build_stage1/dekker3.c && echo "Fixpoint verified: dekker2.c == dekker3.c"
python3 ../dekker1/tests/test_conversions.py build_stage1/dekker2

# 2. Tier-1 Direct x86-64 Linux ELF64 Build (zero C compiler, assembler, or linker)
./build_stage1/dekker2 build-elf examples/native_x64.dk build_stage1/native_x64
chmod +x build_stage1/native_x64
./build_stage1/native_x64
```

### Windows (PowerShell)

```powershell
cd compiler
New-Item -ItemType Directory -Force -Path build_stage1 | Out-Null

# 1. 3-Stage Bit-Exact Self-Hosting Fixpoint (12 modules)
cargo run --bin dekker0 -- build ../dekker1/dekker.toml -o build_stage1/dekker1.c
clang -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -I ../poc build_stage1/dekker1.c -o build_stage1/dekker1.exe
.\build_stage1\dekker1.exe build-pkg ../dekker1/dekker.toml build_stage1/dekker2.c
clang -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -I ../poc build_stage1/dekker2.c -o build_stage1/dekker2.exe
.\build_stage1\dekker2.exe build-pkg ../dekker1/dekker.toml build_stage1/dekker3.c
(Get-FileHash build_stage1/dekker2.c).Hash -eq (Get-FileHash build_stage1/dekker3.c).Hash

# 2. Tier-1 Direct x86-64 Windows PE32+ Build (zero C compiler, assembler, or linker)
.\build_stage1\dekker2.exe build-pe examples/native_x64.dk build_stage1/native_x64.exe
.\build_stage1\native_x64.exe
```
