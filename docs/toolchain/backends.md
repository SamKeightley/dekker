# Codegen Backends (Tier 1 & Tier 2)

Dekker implements a two-tier compilation architecture. **C23 is the real backend** for Core language programs. Tier 1 currently compiles a small integer subset.

## Tier 1 — Direct In-Memory x86-64 Machine Code (`dekker1/src/x64.dk`)

Designed for instant `dekker dev` builds and standalone zero-dependency compilation with **no external C compiler, assembler, or linker**. Today this path compiles the integer demo subset (`compiler/examples/native_x64.dk`), not the full language:

| Target | Command | Executable Format | Runtime Syscalls / Imports |
|---|---|---|---|
| **Windows x64** | `dekker1 build-pe in.dk out.exe` | PE32+ (`ImageBase = 0x140000000`, `.rdata` + `.text`) | `KERNEL32.dll` IAT (`ExitProcess`, `GetStdHandle`, `WriteFile`) with 16-byte stack-aligned Win64 ABI stubs |
| **Linux x64** | `dekker1 build-elf in.dk out` | Static ELF64 (`ET_EXEC`, `EM_X86_64`, `0x400000` load base) | Direct `syscall` (`SYS_write = 1`, `SYS_exit = 60`) |

Supported constructs in `v0.4.1`: recursive & mutual functions (up to 6 integer params, 16-byte aligned stack frames, `rel32` call patching), `enum` constants, integer arithmetic & bitwise ops (`+`, `-`, `*`, `/`, `%`, `&`, `|`, `^`, unary `-`/`!`), comparisons, short-circuit `&&`/`||`, `if`/`else`, `while`/`for`/`break`/`continue`, `switch`, `PrintStr`, `PrintU64` (native stack-formatted decimal emitter), and `Assert`. Regions, `T?`, `T ! E`, and the rest of Core stay on the C23 backend. `dekker1` should reject unsupported Tier 1 input once that Core gate lands.

## Tier 2 — Optimizing Strict C23 (`dekker-c23` & `dekker1/src/c23.dk`)

C23 is the real backend. It targets `poc/dekker_region.h` and compiles under Clang, GCC, and MSVC with `-Wall -Wextra -Wpedantic -Werror`:

- Emits `restrict`-qualified SoA column pointers so host C optimizers auto-vectorize loops into AVX2 / AVX-512 / NEON.
- Lowers the current Core subset: `region`, `variant region`, `SliceRange<R>`, `Text`, `Arena.Scratch`, `[Tmr]` voting, `columns`/`include`, `where P : has Schema` monomorphization, static `interface`/`implement`, `T ! E` (`?`, `is ok`/`is err`), Kahn `pipeline`s, fused `query |>`, `#line` native debugger stepping, and zero-`S(R)` static epoch elision.
- Current C23 lowering executes `parallel` and `pipeline` steps sequentially until a thread runtime ships.
- C23 lowering traps integer overflow, `dekker0 check` type-checks programs, and `T?` lowers through `none`, `??`, and `is some`.
- **`--emit=c-lib` C ABI Interop:** Exports external `dk_*` symbols alongside a generated `.h` header (`--header`) and `dekker.proofs.json` certificate (`--proofs`) so C, C++, Rust, and C# codebases can link Dekker libraries directly. Proof certificates inherit the current prove bar.
