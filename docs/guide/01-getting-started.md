# 01 — Getting Started

Dekker is a statically compiled systems programming language with **no global heap**, **no null pointers**, and **no exceptions**. All persistent data lives in cache-aligned Struct-of-Arrays (SoA) `region` slabs. Stage 0 (`dekker0`) ships formatter (`fmt`), documentation generator (`doc`), `prove`, and the C23 backend (`build`). Direct x86-64 (`build-pe` / `build-elf`) currently compiles a small integer subset. `dekker0 check` type-checks programs, C23 lowering traps integer overflow, `T?` works with `none` / `??` / `is some`, and `prove` fails closed. A full SMT solver is still being completed.

## Prerequisites

- **Rust stable toolchain** (to build the Stage 0 bootstrap seed `dekker0`)
- **Clang or GCC** (for Tier 2 optimizing C23 compilation and compiling the Stage 1 self-hosting compiler `dekker1`)

> Once `dekker1` is built, its **Tier 1 x86-64 backend** (`build-pe` on Windows, `build-elf` on Linux) emits standalone native executables for the integer demo subset (`native_x64.dk`) with **zero external C compiler, assembler, or linker**. C23 remains the backend for Core language programs.

## Your First Dekker Program

For quick scripts and standalone apps defining `Main`, `namespace` is optional (defaulting to `App`), `void Main()` is a valid entry point, and `Print(x)` dispatches at compile time for `str`, `bool`, integers, and floats:

```dekker
void Main() {
    for (var i in 0..3) {
        Print(i);
    }
    Print("hello, dekker");
}
```

For libraries and verified modules, declare an explicit `namespace` and `[ModulePolicy(...)]`. Create `hello.dk`:

```dekker
//! Minimal deterministic Dekker example.

[ModulePolicy(
    Environment = Std.Env.Sys,
    ForbidCapabilities = [Capability.Net, Capability.Fs, Capability.Ffi],
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace Hello.App;

/// Computes the `n`-th Fibonacci number recursively.
u64 Fib(u64 n) {
    if (n <= 1) {
        return n;
    }
    return Fib(n - 1) + Fib(n - 2);
}

/// Entry point returning process exit code `0` on success.
i32 Main() {
    u64 result = Fib(20);
    PrintU64("Fib(20)", result);
    Assert(result == 6_765);
    return 0;
}

claim "HELLO-01: Executes deterministically with zero dynamic heap growth" {
    verify policy(Hello.App, Deterministic && NoDynamicGrowth);
}
```

## Running, Formatting, Proving & Documenting

```bash
cd compiler

# 1. Format to Dekker's single canonical 100-column style
cargo run --bin dekker0 -- fmt hello.dk

# 2. Parse, type-check, lower DIR, verify column effects and policy rules
cargo run --bin dekker0 -- check hello.dk

# 3. Run prove (fail-closed builtin checker; Core bar is a full SMT solver)
cargo run --bin dekker0 -- prove hello.dk

# 4. Generate searchable HTML API documentation (with inferred effects & claims)
cargo run --bin dekker0 -- doc hello.dk --format=html -o target/doc/hello

# 5. Compile via Tier 2 C23 and run natively
cargo run --bin dekker0 -- run hello.dk
```

## Canonical File Anatomy

Every `.dk` file follows one strict top-to-bottom layout (enforced by diagnostic `DK-E010`):

1. **Module Documentation (`//!`)** — Optional inner Markdown doc comments describing the namespace.
2. **Header** — Optional `[ModulePolicy(...)]`, `namespace Qual.Name;` (required for library modules; optional for script entries defining `Main`), and grouped `using` imports (`Std.*`, external dependencies, then local package namespaces).
3. **Domain Declarations** — `unit`, `enum`, `struct`, `wire struct`, `columns`, `interface`, `region`, and `variant region`.
4. **Executables** — `implement` blocks, functions, and `pipeline` DAGs.
5. **Verification Claims** — `claim "..." { verify ...; }` blocks.

Next: [02 — Regions, Handles & Zero-Heap Memory](02-regions-and-handles.md).
