# 06 — Control flow and errors

## `must`

```
must cond else fail Err(...)
must cond else return
must cond else return expr
must cond else { ... }
```

`cond` has type `bool`. On success, `cond` is promoted as a fact for the
remainder of the block. Slice accessors and refinements may use that fact.

On failure, the chosen else branch runs. `must` without `else` is
`E_MUST_ELSE`.

A `secret` condition is `E_SECRET_BRANCH`.

## `when`

```
when cond => stmt
when cond => { ... }
```

`when` is a one-armed conditional. It does not promote facts. A `secret`
condition is `E_SECRET_BRANCH`.

## `match`

`match` requires an exhaustive set of arms for variants, `bool`, and
optionals. A missing arm is `E_NONEXHAUSTIVE`. `_` covers the remainder.

Matching on a `secret` value is `E_SECRET_BRANCH`.

## Loops

```
for p in swarm { ... }
while cond { ... }
```

`for` iterates a `Slice`, `Columnar`, or other prelude iterable. The
binding is a shared read, or a mutable projection when the collection
place is `mut`.

`while` re-evaluates a `bool` condition. A `secret` condition is
`E_SECRET_BRANCH`.

There is no `break` or `continue` in freeze 0.1. Early exit uses `return`
or `fail`.

## Pipelines

```
xs |> f
xs ?> f
```

`|>` passes the left value as the first argument of the right call.
`?>` does the same and propagates failure when the left value is `T ! E`.

Pipeline right-hand sides are calls or named functions.

## Errors

A function that can fail declares `-> T ! E`.

```
fail ParseErr.Truncated(...)
fail Truncated(...)
```

`fail` requires an expected error type from the enclosing function or
`must`. The variant constructor may be unqualified when the expected
error type is known.

`expr?` evaluates a `T ! E`. On success it yields `T`. On failure it
returns the error from the enclosing function, whose return type must be
`U ! E` or `U ! F` where `E` converts to `F`. Freeze 0.1 requires exact
error-type equality: `E_ERROR_MISMATCH` otherwise.

`?>` is the pipeline form of `?`.

A result that is neither propagated, matched, nor returned is
`E_UNUSED_RESULT`.

## Cleanup

When `fail` or `?` leaves a scope, every live `iso` value and every
`secret` value in that scope is dropped. Drop of `iso` releases owned
resources. Drop of `secret` zeroizes.

A moved `iso` value is not dropped by the mover.

## `handle`

```
handle expr with Handler { ... }
```

`handle` is the core form for tail-resumptive effects. Freeze 0.1 uses it
only as a reserved construct. The corpus does not require a user-written
handler. Effect declarations are permitted so capability names have a
home. Full effect inference beyond `using` is deferred.

## `verify` and `check`

```
verify name { ... }
verify "description" { ... }
check cond
```

A verify block is compiled in test builds and omitted from freestanding
images. It uses the same checker as ordinary code. `check` requires a
`bool` and fails the verify block when the condition is false.

`law`, `forall`, and handler `resume` arms are deferred.
