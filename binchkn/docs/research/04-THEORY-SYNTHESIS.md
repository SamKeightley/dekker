# 04 — Theory synthesis

← [03 — Memory models](./03-MEMORY-MODELS.md) · [Research notes](./README.md) · Next: [05 — Language feature census](./05-LANGUAGE-FEATURE-CENSUS.md)

This note records the theory-only exercise. The user was not asking to
develop Binchkn or Dekker. Both labs were treated as evidence of
theories.

Neither Binchkn nor Dekker is best-in-world. The strongest all-around
theory on paper is a merge: ordinary values and views, instance-branded
generational handles, affine transfer, explicit capabilities, defined
failure, and a small unambiguous surface.

## Best values all around

A language that wants memory safety without a tracing collector,
readable source, modest agent cost, and real systems utility should
take:

- **Values, places, and non-escaping views** as the ordinary
  programming model.
- **Pools** for long-lived collections and graphs, addressed by
  **unforgeable, instance-branded, generational handles**.
- **Affine ownership** at transfer boundaries, not on every graph edge.
- **No undefined behavior** in safe code.
- **Capabilities** instead of ambient I/O.
- **`T?` and `T ! E`** instead of null and exceptions.
- **A small surface**, with familiarity weighted at least as heavily as
  token count.

Binchkn contributes the cleaner laws: LL(1), `:=` / `<-` / `==`,
branded links, inferred shared reads, `using [...]`, `secret`, and
honesty about deferred claims. Dekker contributes the more specified
slab machine: SoA regions, epoch handles, `TryGet`, strict epoch
retirement, compaction, proven-live indexing, and column effects.

What neither lab has finished is the part that decides usefulness: a
sound checker on real programs, libraries, FFI, debugging, teaching,
and an ecosystem.

## Best of both worlds

Keep everyday code as values and views. Use pools only where identity
and bulk lifetime matter.

**Memory.** Values live in owners. Pools own many items of one type. A
handle is a copyable coordinate plus generation. Only pool operations
mint it. A handle is typed by the pool **instance**, not only by the
schema. Stale lookup fails closed. Unique resources and pool islands
move affinely. Scratch rewinds at loop boundaries.

**Safety.** Safe code has no undefined behavior. Evaluation is eager
and left-to-right. Overflow traps unless wrapping is written.
Capabilities sit in signatures. Secrets do not affect branches or
addresses.

**Surface.** One grammar, one formatter, distinct bind/mutate/compare,
word booleans, `[T]` generics if LL(1) remains a goal.

**Drop.** Token supremacy, carry-flag ABI, beating assembly, hardware
Spectre enforcement, integer-to-handle literals, and the belief that
copyable handles are a complete memory theory. An index mask is a
Spectre-v1 mitigation for that load. It does not make a language
Spectre-proof.

Copyable region handles are a good answer to cyclic graphs and to
Rust's lifetime fights. They are an incomplete answer to memory
safety. The complete answer is handles plus brands, generations, pool
ownership, affine transfer, and a defined stale path.

## Better, but not here yet

Ranked by value:

1. **Place-oriented / second-class references** (Hylo, Swift `inout`,
   Ada `in`/`out`). Most functions want to read or mutate a place
   without storing a pointer. Hylo's official introduction, read for
   the census, is the current public statement of mutable value
   semantics without stored references.
2. **A finished handle discipline.** Unforgeable mint, instance brand,
   generation width, retirement or compaction, recoverable stale
   lookup.
3. **Structured concurrency tied to region lifetime** (Verona, Erlang
   supervision). Tasks should not outlive the pools they name.
4. **Checked refinements without whole-program SMT.** Prove what is
   cheap; check the rest; fail closed.
5. **Capability security with linear tokens**, plus CHERI or process
   isolation as the hardware/OS complement. Austral's official
   capability tutorial is a public example of linear capability values.
6. **Effect handlers**, only after the sequential language is sound.
7. **Column effects and pool queries**, after the memory model is
   stable.
8. **Perceus reuse and destination passing**, as compiler lowerings,
   not source syntax.

## What top languages do better

There is no honest top-100 ranking these labs win or lose as a block.
The advantages that matter:

| Language | What it still does better |
| --- | --- |
| Rust | Production aliasing proof, unsafe boundary, crates, tooling, libraries |
| C | ABI, ubiquity, debuggers, kernels |
| Zig | Implemented simplicity, `comptime`, C interop |
| Ada / SPARK | Proof culture, ranges, contracts, verified systems |
| Erlang / OTP | Fault domains, supervision, live upgrade |
| Go | Simplicity, build speed, one formatter, service concurrency |
| Python | Libraries, glue, teaching, hiring |
| Swift | Value-type ergonomics |
| Haskell / OCaml | Algebraic types and inference |
| SQL | Declarative queries over tables |
| JavaScript / TypeScript | Reach, packages, agent familiarity |

Winning languages pair one sharp thesis with tools, libraries, and
real programs. These labs currently have theses and partial checkers.

The census in chapter 05 does not overturn that table. Popular
languages win by ecosystem even when their surfaces keep `=`, null,
exceptions, and ambient I/O.

## Is Binchkn syntax the best in the world?

**No.** It is a careful, internally consistent surface with some
evidence-backed choices. Published studies do not establish a world
ranking of syntax, and they do not evaluate Binchkn.

**Parser hygiene is strong.** LL(1), exclusive bracket roles, and no
angle-bracket generics avoid real parser problems. LL(1) helps
tooling. It is not a readability theorem.

**Novice readability is partly supported.** Stefik and Siebert (2013)
support word booleans, distinct assignment, and less C punctuation.
They do not test `~>`, `@label`, `must`, or Binchkn as a whole. Pane
et al. (2001) support collection loops and flat guards. They do not
prove pipelines or columnar types are optimal.

**Expert density is mixed.** `fn`, braces, and `match` transfer.
`<-`, `~>`, and `T ! E` impose a learning tax. Omitting `break` /
`continue` simplifies the grammar and hurts ordinary loops.

**Agent token supremacy is unproven.** The nine-language table is a
research claim, not a remeasured fact for current agents. Agent cost
is dominated by libraries, diffs, errors, and repair. Familiar syntax
can beat a 10% token win.

**It can be better** by keeping the unambiguous core, restoring
structured loop exit, considering more familiar named arguments,
keeping one formatter, and measuring novices, experts, and agents
separately.

The census majority surface is C-family: braces, `=`, `==`, `//`,
`<>` generics, ambient I/O. That majority is a familiarity fact. It
is not a proof that the majority surface is safest or most readable.

## Theoretical limitations

**Memory.** Non-trivial program properties are undecidable. A checker
proves some facts and must reject or dynamically check the rest.
Copyable handles let many parties name a slot; generations turn
use-after-recycle into a defined miss, and they do not reclaim
forgotten slots. Finite generations wrap. Without instance brands,
handles can cross pools. A handle that outlives its pool is
use-after-free of the slab. Compaction invalidates coordinates unless
every dependent is remapped. Handles solve cycles inside one pool; a
cycle of pool ownership still needs an island or a leak. "No global
heap" is a discipline: strings, FFI, and OS objects still allocate
somewhere.

**Readability.** Novel glyphs tax first contact. Hiding lowering is
good; hiding pool identity is not. Shared reads that cannot be stored
are sound and sometimes clumsy. Neither lab has a teaching corpus or
novice-tested errors.

**Agent tokens.** Source tokens are a small term. Training priors
favor C, Python, Rust, and TypeScript. Canonical form helps more
reliably than shaving punctuation. Outline tooling helps only if the
compiler actually emits it.

**Utility.** Libraries dominate elegance. SoA pools fit engines,
compilers, parsers, and kernels better than document UIs or ad-hoc
scripts. Kernels need MMIO, interrupts, allocators, and a C ABI.
Performance claims such as "faster than C" or "beats assembly" remain
unsupported. A strong memory paper does not create users.

## Ideal sketch

Values live in owners. Views do not escape their origin. Graphs live
in typed pools. Handles are copyable, unforgeable, instance-branded,
and generational. Unique resources move affinely. There is no safe
raw pointer and no tracing collector.

One grammar, one formatter, one spelling per construct. Signatures
show types, errors, and capabilities. Handles appear when identity
must be stored.

Safe code has no undefined behavior. Null is absent. Matching is
exhaustive. Capabilities are explicit. Secrets do not affect branches
or addresses. FFI is a gated copy-or-pin boundary. Concurrency is
structured. Cheap facts are proved; the rest is checked; unknown
stays unproved.

Handlers, whole-program SMT, GPU profiles, speculation modes, hot
reload, and self-hosting wait until the sequential memory and
capability laws are implemented, tested, and teachable.

A reader should be able to see who owns memory, who may mutate it,
and who may perform I/O. A cyclic graph should be ordinary. A stale
name should fail closed. A dependency should not open a socket unless
the signature says so.

This sketch is a research target. It is not freeze 0.1, and it is not
a claim that either lab is ready to lock.
