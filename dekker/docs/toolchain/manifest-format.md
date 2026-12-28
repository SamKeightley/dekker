# Package Manifest Format (`dekker.toml`)

A Dekker package is defined by a declarative `dekker.toml` manifest at the package root. Arbitrary build scripts (`build = ...`) and `[build-dependencies]` are strictly forbidden (**`DK-E712`**) to eliminate supply-chain execution attacks at build time.

## Schema

```toml
[package]
name = "dekker1"
version = "0.4.1"
edition = "2027"
environment = "Std.Env.Sys"
entry = "src/main.dk"
modules = [
    "src/token.dk",
    "src/lexer.dk",
    "src/ast.dk",
    "src/parser.dk",
    "src/dir.dk",
    "src/smt.dk",
    "src/c23.dk",
    "src/x64.dk",
    "src/main.dk",
]

[policy]
deterministic = true
no_dynamic_growth = true
max_stack_bytes = 4096
forbid_capabilities = ["Net", "Ffi"]

[dependencies]
math_safe = { path = "deps/math_safe", version = "0.1.0", allow = [], require = ["Deterministic", "NoDynamicGrowth"] }
```

## Zero-Trust Dependency Capability Ceilings

Every `[dependencies]` entry acts as a strict sandbox enforced during `load_package`:

1. **`allow = [...]` (`DK-E702`):** Explicit upper bound on capabilities the dependency may use. `allow = []` proves the dependency performs zero I/O, networking, FFI, or filesystem access.
2. **`require = [...]` (`DK-E703`):** Guarantees the dependency satisfies named policies (e.g., `Deterministic`, `NoDynamicGrowth`).
3. **Policy Non-Weakening (`DK-E704`, `DK-E705`):** No dependency can weaken the root package's `deterministic`, `no_dynamic_growth`, `constant_time`, or `max_stack_bytes` guarantees.
4. **Topological Module Linking:** Modules listed in `modules = [...]` are topologically ordered by their `using` imports and merged with lossless arena ID remapping.
