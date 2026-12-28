# 11 — Semantics

## No undefined behavior in safe code

In safe Binchkn, every illegal state is one of:

- a compile-time error
- a structured `fail`
- a defined trap in hosted profiles
- a defined fault in `freestanding`

The implementation may not treat overflow, out-of-bounds access, stale
links, or missing returns as unconstrained behavior.

## Evaluation

Evaluation is eager and left-to-right.

- Function arguments are evaluated left to right before the call.
- `and` and `or` short-circuit.
- `when`, `must`, and `match` evaluate only the taken arm.
- A `+=` place is evaluated once, then the right-hand side.

## Places and values

A place denotes storage. A value is the contents of a place or a
temporary. Assignment evaluates the right-hand side as a value and the
left-hand side as a place.

## Affine `iso`

`iso` values are unique and affine. They may be moved or dropped. They
are not required to be consumed exactly once. Drop on `fail` and scope
exit is the cleanup rule.

## Effects in the function type

`using [...]` is part of the function type. A caller must possess every
capability named by the callee.

## Compatibility

Freeze 0.1 has no implicit subtyping. Type compatibility is nominal
equality, plus the `Str` / `Text` and `Some` / `some` aliases.

## Soundness target

A well-typed program is a value, can take a defined step, or ends in a
defined trap or fault. Each step preserves type. Traps are terminal
states, not stuck states.

## Contracts

- `require` is the caller's obligation.
- `ensure` is the callee's obligation.
- schema `invariant` is checked after construction and after mutation of
  the schema value.
