# 03 — Modules, names, and profiles

## Files and modules

A file may begin with attributes and an optional module declaration:

```
@profile(systems)
module wire.packet exports [PacketHeader, decode_packet]
```

If `module` is omitted, the file is a single-script compilation unit and
must use `@profile(script)` or contain only declarations permitted by the
active profile.

`exports [...]` is the complete public contract. A name not listed is
private to the module. If `exports` is omitted, every top-level name is
private except `main` in a script.

An exported name that is not declared is `E_EXPORT_MISSING`.
A public use of a private name from another module is `E_PRIVATE`.

## Imports

```
import wire.packet
```

Imported module names occupy the first path segment. `import` does not
inject exported names into the local scope. Callers write
`wire.packet.decode_packet` or import and qualify.

Cyclic imports are `E_IMPORT_CYCLE`.

## Name resolution

Resolution order inside a function:

1. local bindings, innermost first
2. function parameters
3. module-level declarations
4. prelude

Shadowing a parameter or local with another local in the same function is
`E_SHADOW`. Shadowing a module-level name with a local is allowed.

`result` is visible only in `ensure`.

## Profiles

| Profile | Purpose | Forbidden |
| --- | --- | --- |
| `freestanding` | ISR, kernel, no OS | heap growth, OS capabilities, `script` prelude |
| `systems` | native libraries and tools | ambient OS authority |
| `app` | hosted programs | ambient OS authority |
| `script` | CLI scripts | hidden capabilities; `main` is expanded |

The default profile is `systems`.

`@profile(freestanding)` functions may not allocate on a growable slab.
Fixed `Columnar[T, N]` and topology pools with a declared capacity are
allowed when the storage is provided by the caller.

## Script expansion

A script `main` may take capability parameters and `@label` flags:

```
@profile(script)
fn main(log_file : ReadFile, out_dir : WriteDir, @min_bytes : usize := 4096) -> usize ! IoErr using [Console]
```

The compiler synthesizes:

- `--min-bytes` from `@min_bytes`
- `--help`
- capability values for `ReadFile` and `WriteDir` from CLI paths
- an OS sandbox that grants only the capabilities named in the signature
  and `using` clause

`bck expand` must print the synthesized contract. The expansion is part of
the language, and it must remain inspectable.

A script that names `Fs`, `Net`, or `Clock` in `using` without receiving a
corresponding capability parameter is `E_AMBIENT_IO`.
