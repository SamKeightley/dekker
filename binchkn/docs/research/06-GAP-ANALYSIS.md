# 06 — Gap analysis

← [05 — Language feature census](./05-LANGUAGE-FEATURE-CENSUS.md) · [Research notes](./README.md) · Next: [07 — Idea seeds](./07-IDEA-SEEDS.md)

This chapter compares the census and the theories against Binchkn
freeze 0.1 as a snapshot, Dekker as read, and the theoretical
combined language from chapter 04. It also records what almost every
language is missing, and what this exercise itself is missing.

Neither lab is treated as frozen. Nothing here changes freeze 0.1.

## What Binchkn is missing

### Relative to majority useful features

Useful here means features that evidenced popular languages actually
use to ship software, not every syntactic habit.

- **A finished implementation.** Popular languages have compilers,
  runtimes, debuggers, and package ecosystems. Binchkn has a
  corpus-shaped checker and paper laws.
- **Libraries.** Python, Java, C#, JavaScript, and Go win on
  libraries. Binchkn has Rosetta programs, not a standard library
  that can carry applications.
- **C ABI and FFI in working form.** C remains the ABI of kernels
  and libraries. Freeze 0.1 names FFI; it does not yet ship it.
- **Structured loop exit.** Majority languages keep `break` and
  `continue`. Binchkn omitted them for grammar simplicity. That is
  a usability gap, not a soundness gap.
- **Familiar assignment and generics for dialect contact.** The
  known majority uses `=` and `<>`. Binchkn's `:=` / `<-` / `[]` are
  defensible. They still tax first contact. Britannica's
  mutual-intelligibility point applies.
- **Tooling registers.** Formatters, language servers, and outlines
  are ordinary in Go, Rust, and Python. Binchkn defers `.bcki` and
  agent diagnostics.
- **Concurrency that runs.** Go, Erlang, Java, and Rust ship
  concurrency. Binchkn defers `par`.
- **Teaching corpus.** Popular languages have books, tours, and
  error catalogs tested on novices. Binchkn does not.

### Relative to theory

- Pool lifecycle: mint, destroy, fallible mint, get, exhaustion.
- `Link` generation width, wrap, and retirement.
- Proven-live laws: when a generation check may be elided, and when
  that proof dies.
- Instance brands that name a pool value, not only a schema.
- Freestanding storage without an MMU.
- A checker that implements the written ownership, capability, and
  no-UB laws, beyond corpus heuristics.
- A small-step semantics that an interpreter can follow.
- Place-oriented views that can be passed without storing a handle.
- Structured concurrency tied to pool lifetime, if concurrency
  returns.

Binchkn is not missing a tracing collector, ambient I/O, or null.
Those are majority features the freeze already refused.

## What Dekker is missing

### Relative to majority useful features

- **A finished Core.** Docs still say M1–M3 partial and M4 blocked.
  Popular languages are usable before they are complete; Dekker is
  not yet a daily systems tool.
- **Stage 1 parity.** `dekker1` lags `dekker0`.
- **Libraries and a stable C ABI story** beyond `--emit=c-lib`
  sketches.
- **Hosted-to-freestanding completeness.** The user's first job is
  OS code. The tree as read is still mostly hosted.
- **Familiar surface with fewer C defects.** Bare `=`, `<T>`, and
  required semicolons match majority syntax and keep majority
  parser and assignment hazards.

### Relative to theory

- Unforgeable handles. Integer-to-`Id<R>` was accepted in the
  checker as read.
- Instance identity. `Id<R>` names a region type, not a region
  instance.
- Ordinary-value aliasing. Handles as the default persistent model
  leave trees, buffers, and typestate less disciplined than
  Binchkn's `iso` / `mut` / `val`.
- A written no-UB law as complete as Binchkn `spec/11`.
- Constant-time `secret` as Core, not only as specification.
- Capability values in function types, not only attributes.
- Freestanding and ISR law comparable to Binchkn profiles.
- A parallel runtime. Column effects are specified; the runtime is
  open.
- A full SMT solver. `prove` is Core by user intent and incomplete
  in the tree.

Dekker is ahead of Binchkn on specified spawn, destroy, lookup,
epochs, and a real region runtime. That lead is real and still
unfinished.

## What the theoretical combined language is missing

The chapter 04 sketch is values and views, instance-branded
generational handles, affine transfer, capabilities, no UB, and a
small surface.

It is still missing:

- An implementation. A sketch is not a checker.
- A pool lifecycle with numbers: generation width, retirement,
  compaction, exhaustion.
- A rule for handles that outlive pools, and for cycles of pool
  ownership.
- Place-oriented second-class references, ranked first among
  "better, but not here yet."
- Structured concurrency tied to region lifetime.
- A capability story that survives FFI and OS objects.
- Libraries, ABI, debugging, and teaching.
- Measured readability for novices, experts, and agents.
- A decision on surface familiarity versus LL(1). The sketch wants
  both. The census majority wants familiarity. Binchkn wants LL(1).
- Proof culture of the Ada/SPARK kind, without making SMT the
  typechecker.
- Fault domains of the Erlang kind.

Combining Binchkn laws with Dekker slabs does not create users.
The combined language is missing the same usefulness layer both
labs are missing.

## What almost every language is missing

These gaps showed up in the conversation, the census, or both.

1. **Explicit authority as the default.** Ambient I/O is the
   evidenced majority. Supply-chain and least-privilege design
   remain rare.
2. **No undefined behavior in safe code, written as a language
   law.** C still defines UB. Many languages restrict it in
   practice and do not publish the law.
3. **A finished cyclic-data story without GC pauses or lifetime
   fights.** Handles and topology pools are minority designs.
   Mainstream answers are GC, ARC, or borrow checking.
4. **Instance-safe names.** Indices, pointers, and even some
   handles can be forged or reused across owners.
5. **Units and dimensional analysis** as ordinary types. Binchkn
   and Dekker specify units. The census did not find units as a
   majority feature; known units rows were too few to tally as a
   majority, and the docs sample rarely treated units as core.
6. **Secret / constant-time laws** in the core language.
7. **Fault domains and supervision** as language features. Erlang
   remains the outlier.
8. **One grammar from freestanding to script.** Most ecosystems
   split systems, application, and scripting languages.
9. **Capability-safe package ecosystems.** Package managers ship
   ambient authority with the library.
10. **Honest deferred lists.** Many languages accumulate features
    faster than laws. Binchkn's deferred list is a process
    feature most languages lack.

"Every language" is too strong for some of these. C lacks memory
safety. Haskell lacks ambient-effect freedom in the I/O sense of
capability security, though it has an `IO` type. Rust lacks
capability I/O. The accurate claim is: **almost every popular
language is missing several of these at once.**

## What we are missing as a whole

The field, including these labs, is missing:

- Languages that are simultaneously implementable, teachable, and
  OS-capable.
- Checkers that match their written laws.
- User studies on the surfaces being proposed.
- Remeasured token and performance claims.
- Ecosystems for capability-safe systems code.
- A shared ABI story that does not reintroduce C undefined
  behavior at the boundary.
- Fault isolation as ordinary as memory isolation.
- Tools that make pool identity, authority, and failure visible
  without drowning the reader.

Popularity and safety are still split. The TIOBE head is useful
and familiar. The safety minority is closer to the theory. Almost
no language is both the default teaching language and the default
kernel language.

## What this exercise is missing

The census methods already limit the counts. The exercise as a
whole is also missing:

1. **Inspection of 200 implementations.** This sitting fetched
   catalogs, official docs, GitHub READMEs, and a few source
   files. 194 of 198 unique languages now have at least one
   evidenced feature. 4 remain unknown: cT, thinBasic, Luna,
   UPIC. Many safety fields are still unknown even on evidenced
   rows.
2. **A complete newest-100 feature matrix.** 98 of the newest 100
   now have some evidence. Luna and UPIC stay unknown. Newest
   rows are often README-thin. Newest-versus-TIOBE differences
   are still evidence-limited.
3. **A user study.** Stefik, Pane, and Cowan were cited from the
   literature. No novice, expert, or agent trial was run.
4. **Remeasured tokens.** The nine-language Binchkn table was not
   rerun.
5. **Runtime measurement.** No benchmarks were executed.
6. **Primary docs for every TIOBE language.** 77 of 100 TIOBE
   rows have docs or source. 16 remain catalog-only, 5 are
   catalog plus partial docs, and 2 are unknown.
7. **Stable catalog dates.** PLDB `appeared` years and TIOBE
   monthly ranks will drift. The snapshot hashes and URLs are
   recorded so the lists can be rebuilt.
8. **A combination operator.** Pooling every feature from 198
   languages does not define a language. Features contradict:
   GC versus manual memory, null versus optional, exceptions
   versus results, ambient I/O versus capabilities, `=` versus
   distinct bind. The useful combination is a theory choice, not
   a union.
9. **Independence from Wikipedia.** Catalog rows inherit
   Wikipedia's omissions and simplifications.
10. **Dekker implementation audit beyond docs.** Dekker was read
    as a laboratory. This census did not re-verify every Dekker
    claim against compiler source.

## Conclusions in brief

- Unique census set: 198 languages. Any feature evidence: 194.
  Official docs or source: 171. Unknown: 4.
- Among known rows, majority practice is static typing, GC,
  braces, `=` assignment, `//` comments, modules, ambient I/O,
  and still often exceptions.
- Idea seeds drawn from this table are in
  [`07-IDEA-SEEDS.md`](./07-IDEA-SEEDS.md).
- Binchkn is missing implementation, libraries, ABI, teaching,
  and finished pool laws. It is not missing a safety thesis.
- Dekker is missing finished Core, unforgeable instance-safe
  handles, ordinary-value discipline, and OS-first freestanding
  completeness. It is ahead on specified slabs and handles.
- The combined sketch is missing an implementation and the
  usefulness layer. It remains the best paper merge from the
  conversation.
- Almost every popular language is missing explicit authority,
  a written no-UB law, and a cyclic-data story that is neither
  GC nor lifetime-heavy.
- The field is missing languages that join safety laws to
  ecosystems. This exercise is missing the 200-compiler
  inspection the original question asked for, and it says so.
