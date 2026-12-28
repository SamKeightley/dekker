# 05 — Places and ownership

## Modes

| Mode | Meaning |
| --- | --- |
| `iso T` | unique owner; moved, never copied |
| `mut T` | exclusive mutable borrow for a scope |
| `val T` | deeply immutable owned value |
| unannotated `T` | copy if `T` is copy; otherwise a shared read borrow |
| `secret T` | value with secrecy laws; mode combines with the above |

Shared reads are inferred. There is no lifetime syntax. A shared read
lasts for the call or the local statement that created it, and it cannot
be stored in a schema, returned, or captured.

An explicit `ref` keyword is not part of freeze 0.1. The unannotated
parameter form is the shared-read form.

## Bindings

```
let name := expr
let name : Type := expr
```

`let` creates an immutable binding. Mutation of a local requires the
binding to have mode `mut`:

```
let swarm : mut Columnar[Particle, 64] := ...
```

A `let` of a non-copy initializer moves that value unless the initializer
is a shared read, which is allowed only as a call-scoped temporary.

## Places

A place is a postfix expression that denotes storage:

- a `mut` or `iso` binding
- a field of a mutable place
- `link ~> field` when the pool permission is `mut`
- an element projection of a `mut` columnar value

`<-`, `+=`, `-=`, and `*=` require a mutable place. Assignment to a `val`
or shared-read place is `E_IMMUTABLE`.

`+=` on a numeric field requires the same type and unit.

## Copies and moves

- Copy types are copied on bind, pass, and return.
- `iso T` is moved. Use after move is `E_USE_AFTER_MOVE`.
- Passing a non-copy value to an `iso` parameter moves it.
- Passing a non-copy value to an unannotated parameter borrows it for the
  call.
- Passing a non-copy value to a `mut` parameter requires exclusive access.

Two overlapping `mut` borrows of the same owner are `E_MUT_ALIAS`.
A `mut` borrow and a shared read of the same owner are `E_MUT_ALIAS`.
Two shared reads of the same owner are allowed.

## Borrows

A `mut` parameter is an exclusive borrow of the caller's place. The borrow
ends when the call returns.

A `for p in swarm` loop over `mut Columnar[...]` gives `p` as a mutable
element projection for the current iteration only. The projection cannot
be stored.

Returning a shared read or a `mut` borrow is `E_REF_ESCAPE`.

## Slice origins

`Slice[T]` is a non-owning view. Every slice has an origin: a caller
parameter, an owned buffer, or a local temporary.

- A function may return a slice, or a schema containing a slice, when
  every slice origin is a caller parameter or an owned buffer that is
  moved into the return.
- A function may not return a slice whose origin is a local temporary.
  That is `E_REF_ESCAPE`.
- `decode_packet(buf) -> PacketHeader ! ParseErr` may return
  `buf.slice(...)` because the origin is the caller parameter `buf`.

## Typestate morph

```
return e@Funded(@balance deposit - fee, @fee)
```

`e@Funded(...)` consumes `iso Escrow@Created` and produces
`iso Escrow@Funded`. Fields named in the argument list are replaced.
`@fee` puns the argument or local named `fee`. Unmentioned fields are
preserved.

The morph is legal only when the source is `iso` and the destination
state is a declared successor. Freeze 0.1 treats any declared state as a
legal morph target if the function signature says so; successor tables
may be added later without changing syntax.

A morph of a non-`iso` value is `E_TYPESTATE`.

## Function signatures

```
fn fund(e : iso Escrow@Created, deposit : i64[aud_cents], fee : i64[aud_cents]) -> iso Escrow@Funded
```

- `iso` parameters are moved in
- `mut` parameters are exclusive borrows
- unannotated copy parameters are copied
- unannotated non-copy parameters are shared reads
- returns of non-copy values transfer ownership to the caller

`require` predicates are checked at the call if they can be proven false,
and otherwise become runtime checks. `ensure` predicates are verified
against `result` where the checker can prove them; otherwise they are
runtime checks in debug builds.
