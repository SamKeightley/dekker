# 07 — Idea seeds from the feature census

← [06 — Gap analysis](./06-GAP-ANALYSIS.md) · [Research notes](./README.md)

This note is for design work. It extracts idea seeds from the denser
census in [`data/census.csv`](../data/census.csv). It is not a freeze
change, not a ranking of languages, and not a claim that any seed is
proven best.

Unknown stays unknown. Counts below use known denominators. Example
languages are illustrations from the table, not endorsements.

Orientation only: Binchkn freeze 0.1, Dekker as read, and the chapter
04 combined sketch. Those three are snapshots. They are not treated
as finished languages.

## What the denser table can support

Unique set: 198. Any feature evidenced: 194. Docs or source: 171.
Catalog plus partial official fetch: 6. Catalog only: 17.
Unknown: cT, thinBasic, Luna, UPIC.

The table is now usable for cluster and co-occurrence questions. It
is still weak on bounds checks (known 18), overflow (15), undefined
behavior (17), units (11), and freestanding (31). Seeds that need
those fields stay tentative.

## Majority clusters

These are the features most evidenced languages share.

1. **Static-family typing.** 106 / 184 known typing rows. Newest
   known: 57 static-family versus 17 dynamic-family. TIOBE known:
   51 versus 34.
2. **GC-family memory.** 54 / 132 known memory rows. Token `gc`
   alone is 34. TIOBE known memory is still GC-heavy (34).
3. **`=` assignment.** 62 / 108 known assignment rows.
4. **`==` equality.** 37 / 48 known equality rows.
5. **`//` comments.** 49 / 110 known comment rows. `#` is second
   at 23.
6. **Braces as the largest block token.** 57 / 120. Keywords-end
   13 and parens 11 keep this from being a two-thirds majority.
7. **Modules present.** 174 known modules rows. Almost every
   evidenced language has some module, package, import, or schema
   story.
8. **Exceptions as the largest error token.** 30 / 90. Bucketed
   exceptions: 44 / 90.
9. **Null or nil still larger than optionals.** 41 / 73 known null
   rows versus 28 optional-or-no-null.
10. **Ambient I/O as the largest effects token.** 27 / 102.
11. **Closures present.** 61 rows counted as closure-yes in the
    idea-stats pass. Known closures: 89.
12. **Package manager present.** 75 rows counted as package-manager
    present. Known: 86.
13. **REPL, playground, or script use.** 80 rows counted as
    REPL-yes. Known: 112.

A designer who copies only the majority cluster gets a familiar
application language: static or optionally typed, GC, `=`, `==`,
`//`, braces, modules, exceptions, null, ambient I/O, closures, a
package manager, and a REPL. That cluster is useful. It is also
the cluster Binchkn already refused in several places.

## Minority clusters

These clusters are smaller. Several of them line up with safety
docs or with newer languages.

1. **Ownership or linear memory.** 10 / 132 known memory rows.
   Newest known ownership: 8. TIOBE known ownership: 2. Examples:
   Rust, Blood, Bend, Austral, Mojo.
2. **Manual memory or explicit allocators.** 21 / 132. Examples:
   C, Zig, Odin, C3, FreeBASIC.
3. **Optional or no-null policy.** 28 / 73 known null rows.
   Static typing plus optional/no-null: 27 rows, including Swift,
   Dart, F#, OCaml, Carbon, C3, V, buzz, ReScript.
4. **Result or error-union errors.** 13 / 90 known error rows.
   Newest known result-like: 9. TIOBE: 5. Examples: Rust, Gleam,
   Zig, Roc, Borgo, ReScript advises option/result.
5. **Distinct bind versus mutate.** 8 rows. Examples: Go `=` and
   `:=`, V `:=` declare / `=` mutate, Toit `:=` declare / `=`
   mutate, ReScript `let` bind / `:=` mutate, Civet, Odin,
   Reason, Wa-lang. Pascal-family `:=` alone is a different
   token, not this pair.
6. **Pattern matching present.** 32 rows counted as pattern-yes.
   Known: 77. Examples: Haskell, OCaml, F#, Gleam, Rust, Lean,
   Blood, Bend.
7. **Capability-like effects.** 4 rows: Austral, Blood, Hack,
   WebAssembly. Ambient remains the larger token.
8. **Freestanding, PLC, HDL, VM, or sandbox stories.** 29 rows
   counted as freestanding-yes. Known: 31. Examples: Ada
   embedded profile, Zig, C++, C3, Solidity/Vyper EVM, Clarity,
   Ligo, Veryl, Spatial.
9. **No tracing collector, with safety claims.** Newest examples
   include Vale generational references, Neut static
   type-directed memory, Jule refcount plus bounds checks, Cyber
   borrow plus refcount, Rune SoA relations.

Newest languages are where ownership, optionals, and result-like
errors show up more often. That is a census observation, not a
proof that newest is safer.

## Opportunity gaps: combinations that almost never co-occur

These are empty or nearly empty cells in the known subset. An empty
cell is an opportunity, not a recommendation.

1. **Ownership plus Result.** 2 rows: Blood, Rust. buzz has an
   error-union sample and unknown memory, so it is not counted
   in this pair. A language can still have both and have one
   field left unknown.
2. **Manual memory plus Result.** 2 rows: V, Zig.
3. **GC plus Result.** 5 rows: Borgo, F#, Gleam, OCaml, ReScript.
   Result types are not confined to ownership languages.
4. **No-null plus Result.** 1 row in the strict token pass:
   Gleam. Other languages may have both with different tokens
   (`no-null`, `Option`, `error-unions`).
5. **Capabilities plus a package ecosystem.** Capability-like
   rows are 4. Package-manager-present rows are 75. The
   intersection is the interesting gap: almost no evidenced
   language ships capability I/O together with an ordinary
   package manager.
6. **Freestanding plus optional/result plus no ambient I/O.**
   Freestanding-yes is 29. Optional-or-no-null is 28. Result-like
   is 13. Capabilities are 4. The four-way intersection is not
   occupied in this table.
7. **Distinct bind/mutate plus `[]` generics plus LL(1)-friendly
   surface.** Distinct bind is 8. Generics `[]` is 4 of 32
   known generics rows. The census does not show this pair as a
   popular combination.
8. **Units as ordinary types.** Known units: 11 / 198. Pkl
   Duration and DataSize, Arturo quantities. Units plus systems
   memory is almost empty.
9. **Secret or constant-time types in the core language.** Rune's
   README documents `secret` types. Dekker specifies `secret`.
   The census has no majority or even a sizable minority here.
10. **One grammar from freestanding to script.** REPL-yes is 80.
    Freestanding-yes is 29. Languages that evidence both are
    uncommon. LFortran is an interactive Fortran compiler.
    That is a seed, not a finished intersection count.

## Contradictory pairs a new language must choose between

These pairs both appear in the table. A language cannot take both
sides of each pair without becoming two languages.

| Pair | Side A, with counts | Side B, with counts |
| --- | --- | --- |
| Assignment | `=` 62 / 108 | distinct bind/mutate 8; `:=` 7; `let` 11 |
| Equality versus assignment | SQL uses `=` for both | most known equality rows use `==` 37 / 48 |
| Null | null-or-nil 41 / 73 | optional-or-no-null 28 / 73 |
| Errors | exceptions bucket 44 / 90 | result-like 13 / 90 |
| Memory | GC family 54 / 132 | ownership 10; manual 21; ARC 8 |
| I/O | ambient 27 / 102 | capabilities 4 |
| Blocks | braces 57 / 120 | keywords-end 13; parens 11; indent 6 |
| Comments | `//` 49 / 110 | `#` 23; `--` 8 |
| Generics | `<>` 13 / 32 | `[]` 4; `()` 3 |
| Evaluation | hosted REPL 80 yes-count | freestanding 29 yes-count |
| Safety door | C/C++ UB evidenced | Rust unsafe-only; Zig illegal-behavior |

SQL is the clear evidenced case of `=` meaning both assign and
compare. Ada, OCaml, and Pascal-family languages use `=` for
equality and another token for assignment. That split is a real
design choice, not a census majority.

## Syntax choices versus safety choices, counted

Syntax and safety are not the same axis. The table lets them be
counted separately.

Syntax, known subsets:

- braces 57 / 120
- `=` assignment 62 / 108
- `==` equality 37 / 48
- `//` comments 49 / 110
- `<>` generics 13 / 32
- required semicolons 21 / 88
- significant whitespace yes 7 / 32

Safety-related, known subsets:

- static-family typing 106 / 184
- optional-or-no-null 28 / 73
- result-like errors 13 / 90
- ownership/linear 10 / 132
- bounds checks yes-like: 10 exact `yes`, plus several
  yes-default / yes-safe-modes tokens, known 18 total
- capabilities 4
- UB known 17, too thin for a majority claim

The popular syntax cluster and the safety minority overlap only
partly. Swift and Dart keep braces and `=` while evidencing
optionals. Go keeps braces and GC while evidencing `:=` and
multiple-return errors. Rust keeps braces and `=` while evidencing
ownership, Option, and Result. A designer can change safety without
changing every punctuation habit. The census does not say that is
always the better path. It says the two axes are separable in
existing languages.

Familiarity tax is real: `=` is 62 / 108. Binchkn's `:=` / `<-`
and Dekker's bare `=` sit on opposite sides of that count.

## Idea seeds

Each seed is a design prompt. Each cites counts and example
languages. None is claimed to be proven best.

1. **Keep `==` for equality, and decide assignment separately.**
   Equality known 48: `==` 37. Assignment known 108: `=` 62.
   SQL is the evidenced `=` / `=` collision. Prompt: if first
   contact matters, is distinct bind worth leaving the `=`
   majority?

2. **Offer distinct declare versus mutate without requiring a
   new type system.** Distinct bind/mutate appears in 8 rows:
   Civet, Go, Odin, Reason, ReScript, Toit, V, Wa-lang. Prompt:
   can a language keep familiar `==` and still refuse `=` as
   both declare and mutate?

3. **Treat optional types as a static-language default, not a
   niche.** Static plus optional/no-null: 27 rows. Null-or-nil
   remains 41 / 73 known null rows. Prompt: which null policy
   is the teaching default, and what happens at FFI?

4. **Do not assume Result requires ownership.** GC plus
   result-like: Borgo, F#, Gleam, OCaml, ReScript. Ownership plus
   result-like: Blood, Rust. Prompt: can an application
   language take Result and keep GC?

5. **Put Result on a systems language that is not Rust.**
   Manual plus result-like: V, Zig. Newest result-like known:
   9. Prompt: error unions, `T ! E`, or Result — which spelling
   survives C ABI contact?

6. **Make exceptions the explicit legacy door, not the default.**
   Exceptions bucket 44 / 90 known error rows. TIOBE known
   exceptions: 38. Prompt: if exceptions remain for host
   interop, where is the door written?

7. **Separate GC popularity from GC necessity.** GC family
   54 / 132 known memory. Newest known memory is mixed: GC 20,
   ownership 8, manual 8. Prompt: which heap story is the
   default, and which is the systems profile?

8. **Treat ownership as a newest-language minority worth
   studying, not a TIOBE majority.** TIOBE known ownership: 2.
   Newest known ownership: 8. Prompt: what did newest systems
   languages buy with ownership, and what did they pay in
   teaching cost?

9. **Study generational references and SoA handles as a third
   memory path.** Vale README: generational references, no GC,
   no borrow checker. Rune README: SoA relations and cascade
   destroy. Dekker uses regions and handles. Prompt: can cyclic
   data be named without tracing GC and without per-edge
   lifetimes?

10. **Keep ARC/refcount visible.** ARC/refcount bucket 8 / 132,
    including Swift, PHP, Objective-C, classic Visual Basic,
    Jule. Prompt: is deterministic release a language feature
    or a library convention?

11. **Write the no-UB law only if the census field can be
    filled.** UB known: 17 / 198. C evidences UB. Several safe
    languages restrict it. Prompt: what is the stuck state, and
    is it published?

12. **Default bounds checks, and record the exceptions.** Bounds
    known 18: exact `yes` 10; `no-by-default` 2 (C, C++);
    Object Pascal range checks optional. Prompt: are checks on
    in every profile, or only in debug?

13. **Define overflow instead of inheriting signed UB.** Overflow
    known 15. Evidenced policies include trap, wrap, checked,
    and debug-trap. Prompt: which overflow story is the safe
    default, and which operator is the wrapping door?

14. **Treat capabilities as an ecosystem problem.** Capability-like
    effects: 4 rows. Package manager present: 75. Prompt: how
    does a library declare authority if the package manager
    currently ships ambient I/O?

15. **Give hosted sandboxes a capability vocabulary.** Evidenced
    sandbox or host-limited effects include Solidity/Vyper EVM,
    Clarity, Starlark hermetic eval, JScript host sandbox.
    Prompt: is a smart-contract VM a capability language in
    practice?

16. **Design one module story that can host both REPL and
    freestanding profiles.** REPL-yes count 80. Freestanding-yes
    29. Prompt: can the same module system load in a script
    shell and on a board with no OS?

17. **Do not treat package managers as optional decoration.**
    Package manager known 86; present-count 75. `no` or
    `no-official` appears for C++, Odin, assembly, Scratch,
    Solidity. Prompt: is the language usable on day one without
    a package story?

18. **Keep closures, and decide capture rules.** Closures known
    89; yes-count 61. ArkScript README: closures with explicit
    capture. Bend README: affine, no share. Prompt: are
    closures first-class, and can they capture affine values?

19. **Add pattern matching where ADTs exist.** Pattern-yes count
    32. ADTs known 38. ML-family, Rust, Gleam, Lean, Blood,
    Bend, ReScript evidence both. Prompt: if the type system has
    sums, is `switch` enough?

20. **Use `[]` generics only with a parsing reason.** Generics
    known 32: `<>` 13, `[]` 4, `()` 3. Binchkn uses `[]` for
    LL(1). Prompt: is first-contact familiarity worth `<>`, or
    is parse hygiene worth `[]`?

21. **Count braces as a habit, not a law.** Braces 57 / 120.
    Keywords-end 13, parens 11, indent 6. Prompt: which block
    style serves the teaching corpus, and which serves the
    formatter?

22. **Put units in the type system if the language claims
    engineering use.** Units known 11 / 198. Arturo quantities
    and Pkl Duration/DataSize are evidenced. Prompt: are units
    core types or library types?

23. **Make supervision or fault domains a language feature only
    if the runtime exists.** Erlang and Elixir evidence
    let-it-crash and actors. Most rows do not. Prompt: is
    fault isolation a library, a runtime, or a type?

24. **Publish the deferred list as a language artifact.** The
    census did not find honest deferred lists as a majority
    feature. Binchkn already keeps one. Prompt: which safety
    claims are implemented, and which are still paper?

25. **Compare every seed against ecosystem gravity.** TIOBE head
    remains Python, C, Java, C++, C#. Feature novelty did not
    move that list. Prompt: which seed survives contact with
    libraries, ABI, debugging, and hiring?

26. **Use newest languages as a safety sample, not as a
    popularity sample.** Newest known typing is mostly static.
    Newest known memory is less GC-dominated than TIOBE.
    Prompt: which newest choices are design progress, and
    which are fashion?

## Orientation against Binchkn, Dekker, and the combined sketch

This is orientation, not a score.

- Binchkn freeze 0.1 already sits near several minority safety
  seeds: `:=` / `<-`, `T?`, `T ! E`, capabilities, no UB in safe
  code, pools and links. It sits away from majority `=`, GC,
  exceptions, and ambient I/O. It is missing implementation,
  libraries, and a finished package story.
- Dekker as read sits nearer majority surface tokens (`=`, `<>`,
  required semicolons) and nearer minority memory/error seeds
  (regions, handles, result-like errors). Core is incomplete.
  Integer-to-handle forgery was accepted in the checker as read.
- The chapter 04 sketch wants values and views, branded handles,
  affine transfer, capabilities, no UB, and a small surface. The
  census says that sketch is a minority combination. Minority is
  not a defect. It is a warning that ecosystem work will be
  harder than syntax work.

The useful next design question is not "which majority feature is
missing." It is "which contradictory pair will this language
choose, and which empty cell is worth occupying."

## Method limits for these seeds

- 200 compilers were not inspected.
- README-only newest rows can miss later language changes.
- Catalog rows inherit Wikipedia omissions.
- Safety fields remain thin.
- Co-occurrence counts require both fields known. A language can
  have two features and still be absent from a pair count if one
  cell is unknown.
- Bucketed counts regroup tokens. The CSV is the source table.
