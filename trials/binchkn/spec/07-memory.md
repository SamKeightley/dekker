# 07 — Memory

## User model

Programmers see three things:

1. Values live in their owner.
2. Pools own many items of one type. Links are coordinates.
3. Budgets bound scratch, stack, and freestanding storage.

Scratch rewind, destination passing, in-place morph, and slab layout are
compiler lowerings. Source code does not name strata.

## Pools

Two pool forms exist:

```
Columnar[T]          // growable, stable indices
Columnar[T, N]       // fixed capacity N
topology[T] @G       // branded cyclic pool
topology[T, N] @G    // branded cyclic pool with capacity N
```

`Columnar[T, N]` and `topology[T, N] @G` have compile-time capacity.
`Columnar[T]` may grow. Growth preserves existing indices. Outstanding
links remain valid.

A topology pool is branded. `Link[T @G]` may be used only with
`topology[T] @G` of the same brand. A brand mismatch is `E_BRAND`.

## Links

`Link[T @G]` is a copy value containing:

- a coordinate wide enough for the pool capacity class
- a generation

Only pool operations mint a link. Converting an integer, pointer, or any
non-`Link` value to `Link` is `E_LINK_FORGE`.

`link ~> field` loads a field of the live slot. The lowering is:

```
slot = coord & (capacity_pow2 - 1)
require generation matches
effective address = column_base + (slot << element_shift)
```

The mask confines the access to the typed column. The generation check
rejects a recycled slot.

If the checker cannot prove the link is live, the generation check
remains. A stale or vacant link traps with `E_STALE_LINK` in hosted
profiles and faults in `freestanding`. Recoverable lookup is:

```
pool.get(link) -> T ! Stale
```

`freestanding` code that cannot tolerate a trap must use `get` and handle
`Stale`.

## Cycles

Ordinary schemas cannot form cycles. Cyclic structure uses `topology`.
A schema field of type `Link[T @G]` is allowed only when `T` is a
topology node type, not when `T` is the schema itself.

## Strata, as lowerings

These rules are normative for a conforming native backend. An interpreter
may use a simpler heap provided the observable drop order and budget
checks match.

**Scratch.** Temporaries that do not escape the current loop body or
block are allocated on a per-thread scratch stack. At each loop
back-edge the scratch pointer is restored to the watermark saved at loop
entry. A temporary live across the back-edge is promoted.

**Destination passing.** A function that returns a non-copy aggregate
writes into caller-provided storage of the destination stratum.

**In-place morph.** Consuming an `iso` value and producing a same-layout
typestate or variant may reuse the slot.

**Slabs.** Long-lived collections and topology pools live in
power-of-two, 64-byte-aligned columns. Drop of the pool owner releases
the slab.

The first interpreter is not required to implement these lowerings. It is
required to implement the user-visible ownership, link, and budget laws.

## Budgets

```
@isr(@vector 36, @max_stack 256)
@max_scratch 4096
```

`@max_stack` is required on `@isr`. The checker rejects an ISR whose
frame plus called frames exceed the budget: `E_ISR_STACK`.

`@max_scratch` rejects a function whose proven scratch peak exceeds the
budget: `E_SCRATCH_BUDGET`.

Allocation failure in hosted profiles is a trap in freeze 0.1. Recoverable
allocation is deferred.

## Debug and release

Debug builds keep generation checks, bounds checks, and overflow checks.
Release builds may elide a check only when the checker has a proof or a
mask makes the illegal address unrepresentable. Overflow remains checked
in both modes in freeze 0.1. Wrapping arithmetic is deferred.
