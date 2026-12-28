# 04 — Types

## Universes

Copy types may be duplicated. Non-copy types move or are borrowed.

Copy types: integer and float primitives, `bool`, unit-carrying versions of
those primitives, `Link[T @G]`, and schemas or variants whose fields are
all copy and that have no drop glue.

Non-copy types: `Slice[T]`, `Text`, `Columnar[T]`, `Columnar[T, N]`,
`topology[T] @G`, `SpscRing[T, N]`, capability handles, and any schema or
variant containing a non-copy field.

`secret T` is copy or non-copy according to `T`, and adds secrecy laws.

## Primitives

```
u8 u16 u32 u64 usize
i8 i16 i32 i64 isize
f32 f64
bool
unit
```

`unit` is the type of a statement list with no value. Its only value is
written as an empty return or an omitted return type.

## Units

A numeric type may carry a unit:

```
f32[m]
f32[m / s]
i64[aud_cents]
u64[cyc]
```

A type argument is an atom, or a sequence of atoms joined by `*` and `/`.
Atoms are integers or types. After the parse, the checker accepts `*` and
`/` only when the outer constructor is a numeric primitive. `f32[m / s]`
is a unit type. `Slice[u8]` is a generic type. `Slice[u8 / m]` is
`E_UNIT_MISMATCH`.

Unit algebra:

- `a[U] * b[V] : (typeof(a)*typeof(b))[U*V]`
- `a[U] / b[V] : (typeof(a)/typeof(b))[U/V]`
- `a[U] + b[U]` and `a[U] - b[U]` require identical units
- comparison of unit values requires identical units
- a unitless numeric literal may adopt the unit required by context
- a unit literal such as `0.0[s]` parses as a numeric primary with postfix
  type arguments and is checked as a value of that unit

A mismatch is `E_UNIT_MISMATCH`.

Units are compile-time only. They do not change layout.

## Named types

`schema`, `variant`, `state`, and prelude types are nominal.

Schema fields are private to the module unless the schema is exported and
the field is listed in a `pick` view. Cross-module field access is
`E_OPAQUE_FIELD`.

```
schema PacketView := PacketHeader pick [version, seq]
```

`pick` creates a DTO view with the listed fields. The view is a copy if
every picked field is copy.

## Optionals

`T?` is the optional type. Constructors are `some(expr)` and `none`.
The report spelling `Some(expr)` is accepted as an alias of `some(expr)`
in freeze 0.1 so the published examples remain valid.

`none` requires an expected type.

## Results

`T ! E` is a result. It is not a value that can be stored unless bound and
handled. `?` and `?>` propagate `E`. See
[06-control-errors.md](06-control-errors.md).

## Generics

```
fn integrate_verlet[N : usize](...)
schema TaskNode[@G]
fn splice_after[@G](...)
```

Value parameters used in types must be `usize` constants or `usize`
generic parameters. Brand parameters are written `@G`.

There is no angle-bracket form.

## Typestate

```
state EscrowState { Created | Funded | Released }
schema Escrow { ... }
```

`Escrow@Created` is a schema value tagged with a state. The state is
compile-time only and does not change layout. A function that requires
`iso Escrow@Created` rejects any other state with `E_TYPESTATE`.

## Layout and drop

The checker computes size and alignment. Drop glue exists for non-copy
types and for `secret` values. Drop of `secret` writes zeros with a
volatile store sequence that the optimizer may not delete.

Ordinary schemas cannot contain `Link` fields that point at their own
type or at a type that can reach them. That cycle is `E_CYCLE_SCHEMA`.
Cyclic structure belongs in `topology`.

## Inference

`let` bindings may omit the type when the initializer determines it.
Integer literals default to `i64` unless context requires another numeric
type. Empty `none` and `??` require context.

`??` is a typed hole. The checker reports `E_HOLE` with the expected type.
Holes are rejected in a successful compile.
