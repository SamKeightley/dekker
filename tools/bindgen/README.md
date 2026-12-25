# Dekker FFI binding generator

`dekker_bindgen.py` reads the public header and optional proofs manifest emitted
by `dekker0 build --emit=c-lib`. It uses only Python 3's standard library.

## Export a Dekker library

From `compiler/`, generate the C ABI, header, and proof manifest:

```sh
cargo run --bin dekker0 -- build examples/ledger.dk --emit=c-lib \
  -o build/ledger_lib.c \
  --header build/ledger_lib.h \
  --proofs build/ledger_lib.proofs.json
```

The package fixture works the same way:

```sh
cargo run --bin dekker0 -- build examples/pkg_demo/dekker.toml --emit=c-lib \
  -o build/pkg_demo.c \
  --header build/pkg_demo.h \
  --proofs build/pkg_demo.proofs.json
```

## Generate Rust bindings

```sh
python3 ../tools/bindgen/dekker_bindgen.py \
  --header build/ledger_lib.h --proofs build/ledger_lib.proofs.json \
  --lib ledger --lang rust -o build/ledger.rs
rustc --crate-type lib --edition 2021 build/ledger.rs
```

The result contains `#[repr(C)]` data types and raw `unsafe extern "C"`
declarations; it has no crate dependencies.

## Generate C++20 bindings

```sh
python3 ../tools/bindgen/dekker_bindgen.py \
  --header build/ledger_lib.h --proofs build/ledger_lib.proofs.json \
  --lib ledger --lang cpp -o build/ledger.hpp
```

Include `ledger.hpp` from a C++20 translation unit and link it with the
generated C library and Dekker runtime:

```cpp
#include "ledger.hpp"

void settle(DkRegion* accounts, DkId from, DkId to) {
    const auto result = dekker::Transfer(accounts, from, to, 100);
    (void)result;
}
```

The wrapper header includes the generated C ABI header and places typed,
header-only convenience wrappers in `namespace dekker`.

## Generate C# (.NET 8+)

```sh
python3 ../tools/bindgen/dekker_bindgen.py \
  --header build/ledger_lib.h --proofs build/ledger_lib.proofs.json \
  --lib ledger --lang csharp -o build/LedgerNative.cs
```

Place `LedgerNative.cs` in a .NET 8+ project, and make the generated native
library available under the name `ledger` to the platform loader. The output
uses `[LibraryImport]`, sequential-layout structs, and has no NuGet
dependencies.

## Run the tests

From the repository root:

```sh
python3 -m unittest tools/bindgen/test_bindgen.py
```

The tests build fresh `ledger.dk` and `pkg_demo` C ABI fixtures. If `rustc` or
`clang++` is installed, the corresponding generated output is also syntax/type
checked.
