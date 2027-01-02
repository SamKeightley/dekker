# 03 — Memory models

← [02 — Idea transfer](./02-DEKKER-AND-BINCHKN-IDEA-TRANSFER.md) · [Research notes](./README.md) · Next: [04 — Theory synthesis](./04-THEORY-SYNTHESIS.md)

Neither language is globally superior. For OS and systems work, Dekker
is ahead on specified allocation, reclamation, and a real handle
runtime. Binchkn is ahead on ordinary-value aliasing, unforgeable
links, and a written rule that safe code has no undefined behavior.

## Binchkn's take

The programmer sees values, pools, and budgets. Everyday data is
ordinary values: `iso` unique ownership, `mut` exclusive borrows, `val`
immutable values, and inferred shared reads that cannot escape. Slices
are views with an origin. Typestate morphs consume `iso` values.

Cycles stay out of ordinary schemas. Cyclic structure lives in branded
`topology[T] @G`. `Link[T @G]` is already a **copyable** generational
coordinate. Only pool operations may mint a link. Traversal is
`link ~> field`. A stale link traps when hosted and faults when
freestanding.

Safety is split. The checker rejects use-after-move, overlapping `mut`,
slice escape, forged links, and brand mismatch. Runtime keeps
generation, bounds, and overflow checks unless a proof or mask makes
the illegal state unrepresentable.

The holes are real. Topology mint and destroy APIs are incomplete.
Generation width and wrap are unspecified. There is no Binchkn runtime
yet. The current checker is still corpus-shaped.

## Dekker's take

The programmer sees no global heap. Persistent data lives in typed SoA
`region` slabs, interned `Text`, or scratch arenas. The everyday
reference is a copyable 32-bit `Id<R>`: 22-bit slot plus 10-bit epoch.
Lookup is `TryGet`. Direct indexing is allowed only when the handle is
proven live. Affine `OwnedId` appears at transfer boundaries.

Safety is also split. The checker tracks region identity, proven-live
indexing, span escape, and column-effect races. The runtime checks
slot, liveness, and epoch, and can use guard pages on hosted targets.

The holes are also real. Core is incomplete. Integer literals are
currently accepted as `Id<R>`, so handles are not unforgeable in the
checker as read. `Id<R>` names a region **type**, not a region
**instance**. Guard pages assume an MMU. `secret` is specified and not
yet Core-complete.

## Side by side

| Dimension | Stronger today |
| --- | --- |
| Specified spawn, destroy, lookup, epochs | Dekker |
| Cyclic graphs without lifetime annotations | Both; Dekker makes this the default, Binchkn confines it to topology |
| Ordinary trees, buffers, typestate | Binchkn |
| Aliasing discipline on paper | Binchkn |
| Unforgeable references | Binchkn freeze; Dekker currently allows integer-to-id |
| Runtime evidence | Dekker |
| No-UB law in the contract | Binchkn |
| Concurrency story on paper | Dekker; neither has a finished parallel runtime |
| Secret memory laws in the core contract | Binchkn |
| Freestanding fitness | Mixed: Binchkn writes ISR law; Dekker has more of an allocator |

## Copyable region handles

The user's claim is right for cyclic systems data. Copyable epoch
handles avoid tracing-collector pauses, ARC cycle leaks, and Rust
lifetime fights on graphs. Dekker's ledger example shows the temporal
check: destroy a row, reuse the slot, and the old id fails.

They do not finish memory safety by themselves:

- Two copies of a live id can still name the same slot. Safety then
  depends on region mutability, lookup checks, and not using a stale id.
- Handles do not replace slices, stack values, or typestate.
- A handle is only as safe as minting, instance identity, epoch width,
  and pool lifetime.
- Affine ownership is still required at transfer. Dekker's own laws say
  so with `OwnedId`. Binchkn says the same with `iso`.
- Spatial safety still needs bounds, masks, or guard pages.

Binchkn already uses this idea in branded form: copyable `Link`s inside
topology. The difference is scope. Dekker makes handles the
persistent-data model. Binchkn keeps ordinary values on `iso` / `mut` /
`val` and uses handles for cycles.

## Other ways, already refused or borrowed

- **Tracing GC:** rejected by both labs for OS latency and heap
  headroom. The census in chapter 05 finds GC still common among
  evidenced popular languages.
- **ARC:** rejected for atomics and cycle leaks.
- **Rust borrows:** Binchkn takes a compressed subset; Dekker rejects
  lifetime friction on cycles.
- **Cyclone-style regions:** both take bulk lifetime. Binchkn adds
  loop-rewound scratch.
- **Pony capabilities:** Binchkn compresses the lattice; Dekker uses
  column effects.
- **GhostCell:** Binchkn's branded topology is the explicit adoption.
  Dekker is close, without a ghost instance brand.
- **CHERI:** hardware bounds as a second wall, later, not as the core
  model.

## Hybrids that could beat either snapshot

These are theory sketches. They do not merge the labs.

1. **Finished split model.** Ordinary values with affine ownership and
   non-escaping views. Cyclic data only in instance-branded pools.
   Copyable generational handles that only the pool can mint. Explicit
   spawn, destroy, and get. Epoch retirement. Handles cannot outlive
   the pool.
2. **Ghost permission plus generation.** A linear pool token for
   mutation, copyable keys for edges, generation checks as the temporal
   backstop, and no handles on stack buffers or slices.
3. **Handles for graphs, hardware for space.** Keep software handles,
   and add MPU, static SRAM backing, or CHERI-style bounds on targets
   that have them.

A tracing GC or a full Rust borrow checker would be a different
language. Both labs have already refused those as the core.

## Bottom line

Dekker's copyable region handles are a coherent answer to cyclic
systems data without a GC or Rust lifetimes. They avoid several real
flaws of C heaps, ARC, and borrow-checked trees. They are not a
complete safety story, and they are not unique to Dekker: Binchkn
already uses copyable branded links for topology.

For OS work today, Dekker is the stronger specified slab machine.
Binchkn is the stronger paper discipline for ordinary values,
unforgeable links, and no-UB safe code. A freeze-quality claim needs
finished minting, lifetimes, checkers, and runtimes in whichever model
a lab keeps.
