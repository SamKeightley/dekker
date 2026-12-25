# C header importer

Part of #68 (P7.4b / R091). Generate Dekker declarations and an audit report
using only Python 3's standard library:

```sh
python3 tools/import_c/dekker_import_c.py library.h --namespace Vendor.Library \
    -o library.dk --report-json library.audit.json
```

Without `-o`, the module goes to stdout. Without `--report-json`, the JSON
report goes to stderr. Each report entry contains `kind`, `name`, `status`,
and `detail`; quarantine and review notes also appear in the generated module.
The importer does not invoke a C preprocessor or follow includes. It accepts a
simple outer `#ifndef` / `#define` / `#endif` guard and literal includes. Other
directives, macros, conditionals, and line splicing quarantine the **entire
header**, since their expansion could change any declaration. Malformed input
is rejected. Unsupported declarations are quarantined, never guessed.

## Mappings and limitations

| C | Dekker |
| --- | --- |
| `int8_t`, `int16_t`, `int32_t`, `int64_t` | `i8`, `i16`, `i32`, `i64` |
| `uint8_t`, `uint16_t`, `uint32_t`, `uint64_t` | `u8`, `u16`, `u32`, `u64` |
| `float`, `double`, `bool` / `_Bool` | `f32`, `f64`, `bool` |
| Named or typedef enum, literal or implicit values | `enum ... : i32` with explicit values |
| Named or typedef struct with supported fields | `wire struct` |
| `const char *` input parameter | `str` **stub parameter**, subject to manual review |

Nested imported structs and enums are supported. Enum expressions, arrays,
bitfields, unions, function pointers, pointer returns, output pointers,
unresolved types, and other unsupported declarations are quarantined. A struct
that contains one of these, directly or indirectly, is an opaque handle for
manual design; no guessed layout is emitted. Only prototypes with explicit
parameters (use `void` for no parameters) are accepted. C names are converted
to PascalCase declarations and camelCase parameters and fields; collisions are
quarantined.

## Law 7 and ABI quarantine

Every generated function is a `[Capability(Ffi)]` **unimplemented `todo;`
stub**, not an `extern "C"` binding or a callable wrapper. This does not grant
ambient authority or establish an ABI. A human must implement and audit the
boundary under the module's capability policy. In particular, `str` is not a
direct C string ABI: verify nullability, encoding, NUL termination, ownership
and lifetime. Design pointer outputs and buffers with appropriate `Span`/`out`
interfaces and review aliasing and bounds before enabling them.

`wire struct` has wire semantics and must **not** be assumed to match C layout.
Review padding, alignment, endianness, scalar widths, enum representations,
included-header definitions and platform ABI before any FFI use. The importer
cannot establish these properties or safety of the C library.

To run the integration tests against the actual bootstrap compiler:

```sh
cargo build --manifest-path compiler/Cargo.toml --bin dekker0
python3 -m unittest tools/import_c/test_import_c.py
```
