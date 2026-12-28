# 09 — Runtime, prelude, and FFI

## Failure policy

Freeze 0.1 distinguishes:

| Event | Hosted profiles | `freestanding` |
| --- | --- | --- |
| `fail` / `?` | structured error | structured error |
| bounds, stale link, overflow | trap | fault |
| allocation failure | trap | forbidden or fault |
| missing capability | compile error | compile error |

A trap prints the diagnostic code and exits. A fault is a target-defined
halt suitable for a kernel.

## Prelude used by the corpus

These names are in scope in every module.

Types:

```
Slice[T]
Text
Str
Columnar[T]
Columnar[T, N]
topology[T] @G
topology[T, N] @G
Link[T @G]
SpscRing[T, N]
Mmio[Device]
ReadFile
WriteDir
IoErr
Stale
ParseErr   (* only if declared by the user; listed here as a pattern *)
```

`Slice[T]` operations:

| Operation | Type | Notes |
| --- | --- | --- |
| `s.len` | `usize` | |
| `s.u8(i)` | `u8` | proven or trap |
| `s.u16_le(i)` | `u16` | proven or trap |
| `s.u32_le(i)` | `u32` | proven or trap |
| `s.u64_le(i)` | `u64` | proven or trap |
| `s.slice(i, n)` | `Slice[T]` | proven or trap |

`Columnar[Particle, N]` is iterable. Element projection exposes schema
fields.

| Operation | Type |
| --- | --- |
| `columnar_new[T]()` | `Columnar[T]` |
| `xs.as_slice()` | `Slice[T]` |

`topology` operations:

| Operation | Meaning |
| --- | --- |
| `pool` permission `mut` | exclusive pool access |
| `link ~> field` | field place or value |

`SpscRing[T, N]`:

| Operation | Type |
| --- | --- |
| `try_push(v)` | `bool` |

`Mmio[Device]`:

| Operation | Type |
| --- | --- |
| `read_volatile(off)` | `u8` or device-defined integer |
| `read_volatile(@offset off)` | `u8` or device-defined integer |
| `write_volatile(off, v)` | `unit` |

Requires `using [UnsafeHw]`.

Script and app handles:

| Operation | Type |
| --- | --- |
| `ReadFile.lines()` | `Lines ! IoErr` |
| `WriteDir.write_atomic(name, text)` | `unit ! IoErr` |
| `Console.println(text)` | `unit` |
| `Lines.filter_larger_than(n)` | `Lines` |
| `Lines.to_tsv()` | `Text` |
| `Lines.count_summary()` | `Text` |
| `Lines.len` | `usize` |

`Lines` is a prelude iterator of `Text`.

`secret_eq` is defined in the capabilities chapter.

`Some(expr)` and `None` are accepted aliases of `some(expr)` and `none`.
`Str` is an accepted alias of `Text`.

Effect operations used by Rosetta:

| Operation | Type |
| --- | --- |
| `Clock.now_mono()` | `i64[ms]` |
| `Net.recv_bounded(@max_bytes n, @timeout t)` | `Slice[u8] ! AppErr` |
| `Store.append_batch(@key k, @payload p)` | `u64 ! AppErr` |

These operations require the matching `using` capability.

## Integer overflow

`+`, `-`, and `*` on integers trap on overflow in freeze 0.1.
`/` and `%` trap on division by zero.

## FFI

C interop is deferred except for the following frozen boundary rules:

1. Safe code never sees a raw pointer.
2. A C pointer cannot be cast to `Link`.
3. `using [UnsafeHw]` is required for MMIO.
4. A future FFI module must copy or pin; it may not store a `Link` in C
   memory.

The corpus ISR uses MMIO, not general C FFI.

## Startup

Hosted `main` is the entry. Freestanding images export named functions
and ISRs; they have no implicit `main`.
