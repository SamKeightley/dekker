# 02 — Dekker and Binchkn idea transfer

← [01 — Conversation record](./01-CONVERSATION-RECORD.md) · [Research notes](./README.md) · Next: [03 — Memory models](./03-MEMORY-MODELS.md)

Ideas only. Dekker was read at `D:\-dev\dekker`. Nothing was copied into
Binchkn. Freeze 0.1 stays a snapshot.

## What Dekker is, as read

Dekker is a statically compiled systems language that tries to sit
between assembly and C. Persistent data lives in typed SoA `region`
slabs. The everyday reference is a copyable 32-bit `Id<R>`: slot plus
epoch. Lookup is `TryGet`. Direct indexing is allowed when the handle is
proven live. Affine `OwnedId` appears at transfer boundaries.

The surface is C/C#-familiar: braces, semicolons, bare `=`, `<T>`
generics. That is the opposite of Binchkn freeze grammar.

The stack includes `dekker0`, `dekker1`, a C23 backend, and a
guard-paged region runtime. Core remains incomplete. Stage 1 lags
Stage 0. The user's destination is OS-first, with `prove` as Core, and
with C23 and `dekker0` as temporary scaffolding.

## What Dekker can give Binchkn

The useful gift is handle **discipline**, applied to the `Link`s
Binchkn already has.

1. **A complete pool lifecycle.** Dekker names mint, lookup, destroy,
   fallible spawn, and live count. Binchkn freeze still leaves topology
   mint and destroy incomplete.
2. **Proven-live rules.** Dekker's `ProvenId` says when a handle is
   known live, and that destroy clears the proof. Binchkn allows eliding
   a generation check when liveness is proved, and does not yet say when
   that proof exists or dies.
3. **Generation packing and retirement.** Freeze 0.1 added a generation
   to `Link` and left width, wrap, and slot retirement unspecified.
   Dekker's 22-bit slot plus 10-bit epoch, with retire-instead-of-wrap,
   is one worked packing.
4. **Fallible structural operations.** `Spawn` traps; `TrySpawn` returns
   empty. Topology mint should get the same split.
5. **Freestanding backing without an MMU.** Dekker's `[Static]` region
   is the relevant idea: caller-provided or linker-placed storage. Guard
   pages can stay a hosted option.

Copyable region handles are Dekker's answer to cyclic graphs without
lifetime annotations. Binchkn already has copyable branded `Link[T @G]`
values inside `topology`. Ordinary values still use `iso` / `mut` /
`val`. Making every Binchkn reference a Dekker-style handle would fight
typestate morphs, slice origins, and the rule that cycles live in
topology. The transfer is the lifecycle and liveness laws, kept on
Binchkn's three layers: ordinary values, columnar tables, branded
topology links.

Later, after a real checker: column-effect analysis if `par` returns,
and a bounded overflow or contract prove pass. `prove` stays Dekker's
identity. SMT should not become Binchkn's typechecker.

## What Binchkn can give Dekker

These are ideas Dekker can study. They are not a plan to develop Dekker
in this laboratory.

1. **Freestanding and ISR law.** Binchkn already writes
   `@profile(freestanding)`, `@isr(@max_stack)`, MMIO, `SpscRing`, and a
   ban on growable allocation in an ISR. Dekker's stated first job is OS
   code; the tree as read is still mostly hosted.
2. **Corpus-tested `secret`.** Binchkn rejects secret branches and
   secret indices, and requires zeroizing drop. Dekker specifies
   `secret<T>` and has not yet made constant-time checking Core-complete.
3. **Capabilities as values and as function types.** `using [...]` is
   part of the callable contract. Scripts receive handle values. Dekker
   has capability attributes; Binchkn's handle-and-expand pattern is the
   sharper form.
4. **A no-undefined-behavior statement.** Safe Binchkn fails as a
   compile error, structured `fail`, hosted trap, or freestanding fault.
5. **One grammar, several profiles.** Freestanding through script share
   a parser. Allocation, authority, and entry change with the profile.
6. **Rosetta plus a negative corpus.** One small program per job, one
   trap file per law.
7. **Ghost brands and slice origins.** Two pools of the same node type
   cannot mix. A slice of a local temporary cannot be returned.
8. **Freeze as a later milestone.** The useful part is the shape:
   decisions, grammar, chapters, deferred list, conformance rule. Use it
   when a lab is actually defined enough.

Binchkn's LL(1) surface is a measured alternative if Dekker later wants
a one-token parser. Dekker can keep C/C# familiarity and still take
cheaper laws such as fail-closed diagnostics.

## What neither should take

Keep the quarantine. No shared compiler, runtime, or grammar.

- Dekker keeps copyable `Id<R>` as its memory identity.
- Binchkn keeps `iso` plus branded topology links.
- Hosted guard pages cannot become a Binchkn freestanding requirement.
- SMT should not become Binchkn's typechecker.
- Affine "must consume" drop rules should not be copied onto Binchkn
  `iso`, which may be dropped.
- Integer-to-handle conversion, currently accepted in the Dekker
  checker as read, should not be copied anywhere.

## Highest-value Binchkn definition work from this comparison

This is a research list, not a freeze change.

1. Write the pool lifecycle: mint, destroy, fallible mint, get,
   exhaustion.
2. Finish `Link` packing and proven-live laws.
3. Record that copyable handles stay topology-scoped.
4. Define freestanding storage without an MMU.
5. Grow the checker from corpus heuristics toward those written laws.
6. Keep an open-holes ledger so a later freeze is earned.
