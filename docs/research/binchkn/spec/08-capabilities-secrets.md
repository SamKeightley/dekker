# 08 — Capabilities and secrets

## Authority

A function that performs an effectful operation must name the capability
in `using [...]` or receive a capability value as a parameter.

Core capabilities:

| Name | Permits |
| --- | --- |
| `Console` | stdout and stderr writes |
| `Fs` | ambient filesystem; rejected in script unless a handle is passed |
| `Net` | sockets |
| `Clock` | wall clock and sleep |
| `Env` | environment variables |
| `UnsafeHw` | volatile MMIO and raw hardware |
| `Store` | abstract store effect, used by hosted libraries |

Capability handles such as `ReadFile` and `WriteDir` are values. They
grant only the authority of that handle.

A call to an effectful prelude function without the capability is
`E_MISSING_CAP`.

A dependency whose public functions omit a capability cannot acquire that
capability internally. The checker treats the module export list as the
authority ceiling.

## Linking rule

If module A imports module B, A must possess every capability required by
the B functions it calls. Capabilities are not ambient.

## `secret`

```
key : secret Slice[u8, 32]
```

Laws:

1. `when`, `must`, `match`, and `while` may not branch on a `secret`
   value: `E_SECRET_BRANCH`.
2. A `secret` value may not be used as an index: `E_SECRET_INDEX`.
3. A `secret` value may not be converted to a non-secret type:
   `E_SECRET_LEAK`.
4. Drop of `secret` zeroizes.
5. A conforming optimizer may not introduce a secret-dependent branch or
   a secret-dependent memory index.

Constant-time comparison is provided by the prelude function
`secret_eq(a, b) -> bool`. The returned `bool` is non-secret and may be
branched on. The comparison itself is constant time.

## ISR rules

An `@isr` function:

- must declare `@max_stack`
- may use `using [UnsafeHw]`
- may not allocate on a growable slab: `E_ISR_ALLOC`
- may not use `Console`, `Fs`, `Net`, `Clock`, or `Env`
- may call only functions whose stack use is known

## Concurrency, core subset

Freeze 0.1 is single-threaded at the source level, with these laws
already frozen:

1. `iso` values may be transferred to another owner.
2. `val` values may be shared.
3. A topology pool has one `mut` permission at a time.
4. `par` is deferred and is not parsed.

These laws keep the later concurrency model from contradicting the core
checker.
