# 05 — Language feature census

← [04 — Theory synthesis](./04-THEORY-SYNTHESIS.md) · [Research notes](./README.md) · Next: [06 — Gap analysis](./06-GAP-ANALYSIS.md) · Seeds: [07 — Idea seeds](./07-IDEA-SEEDS.md)

This chapter is the 200-language thought experiment. It is a research
census, not a freeze change and not a compiler implementation.

**This census did not inspect 200 language implementations.** No
compiler sources were cloned as a set. Feature rows are filled only
where a catalog table, an official document, a GitHub README, or a
sample source file was actually read on 2026-12-27. Unknown stays
unknown. Percentages use the known denominator for that feature, not
the full unique set.

The first sitting left 142 of 198 unique languages unknown. This
sitting filled remaining TIOBE and newest rows from public docs and
catalog pages. The table is denser. It is still not a compiler audit.

## Methods

### Primary popularity list: TIOBE, December 2026

The primary top-100 list is the TIOBE Index for December 2026, fetched
from [https://www.tiobe.com/tiobe-index/](https://www.tiobe.com/tiobe-index/)
on 2026-12-27.

- Ranks 1–50 are ordered and rated.
- Ranks 51–100 are published alphabetically, without individual ranks.
- TIOBE measures search and community signals. It is not a quality
  ranking and not a count of lines of code.

The transcribed list is [`data/tiobe-2026-12.csv`](./data/tiobe-2026-12.csv).

Overlap notes, not used as the primary list:

- IEEE Spectrum Top Programming Languages 2025 ranks Python, Java,
  C++, SQL, C#, JavaScript, TypeScript, C, Shell, Go in its Spectrum
  view. Spectrum evaluates about 64 languages, so it cannot supply a
  top 100.
- RedMonk's January 2025 ranking is a GitHub plus Stack Overflow
  correlation. It is also not a top-100 systems list.

TIOBE includes items that are not ordinary application languages:
Scratch, Ladder Logic, SQL dialects, XSLT, assembly, Simulink,
SystemVerilog, VHDL, WebAssembly, LabVIEW. They stay on the list
because TIOBE published them.

### Newest-100 list: PLDB, window 2015–2026

Wikipedia's Timeline of programming languages and List of programming
languages were fetched. They do not yield 100 newest languages with
dates. The named catalog used here is PLDB.

- Download: [https://pldb.io/pldb.csv](https://pldb.io/pldb.csv) on
  2026-12-27
- Snapshot: 5324 rows
- SHA-256: `ec10643f46217c66c4ac1b1f52db674ade4609567f79cef17344b8425dcd8144`
- Local copy: [`data/pldb.csv`](./data/pldb.csv)

Inclusion rules, implemented in [`build_lists.py`](./build_lists.py):

1. `isLanguage` is true.
2. `primaryTag` is one of `pl`, `queryLanguage`, `assembly`,
   `contractLanguage`.
3. Esoteric languages are excluded, matching PLDB's `esolang` tag.
4. `appeared` year is 2015 or later.
5. Public evidence is a Wikipedia URL, or GitHub Linguist type
   `programming`, or both a website and a main repository **and**
   `pldbScore` at least 24000.
6. A short denylist drops mis-tagged config or joke entries such as
   Dockerfile, Procfile, and Dogescript.
7. Names containing "implementation" are dropped.
8. Sort by `appeared` descending, then `pldbScore` descending, then
   name. Take 100.

After those filters the pool contained 112 languages. The newest 100
are [`data/newest-100.csv`](./data/newest-100.csv).

Limits of this newest list:

- PLDB `appeared` years can disagree with Wikipedia. Example: PLDB
  dates Structured Text to 2019; IEC 61131-3 Structured Text is older.
- `pldbScore` is PLDB's composite, not a quality ranking.
- Many 2022–2026 entries have a website and a repository and thin
  public documentation.
- Wikipedia-plus-Linguist alone would not have produced 100 languages
  in 2015–2026. The score threshold is what made N=100 possible. That
  choice is recorded so it can be rerun.

### Deduplication

Name normalization is in [`build_census.py`](./build_census.py).
Overlap after normalization: **Zig** and **Structured Text**.

| Set | N |
| --- | --- |
| TIOBE top 100 | 100 |
| Newest 100 | 100 |
| Overlap | 2 |
| Unique set | **198** |

### Feature taxonomy

Each unique language has a row in [`data/census.csv`](./data/census.csv)
with these fields:

- syntax: block style; semicolons; assignment token; equality token;
  generics brackets; line comment; significant whitespace
- types: static/dynamic; inference; ADTs/sum types; null versus
  optional; units
- memory: GC, ARC, manual, ownership/borrow, regions/arenas,
  handles/indices
- safety: bounds checks, overflow policy, undefined behavior
- errors: exceptions, result types, errno
- effects/I/O: ambient versus capabilities
- concurrency: threads, async, actors, structured
- metaprogramming: macros, comptime, reflection
- modules/packages
- FFI/C ABI
- idea-useful extras, filled only when evidenced: first-class
  functions/closures; pattern matching; package manager present;
  REPL/script use; freestanding/no-OS story

Per-row source URLs or local evidence notes live in `docs_sources`
and `catalog_sources`. A sidecar copy is
[`data/census-sources.csv`](./data/census-sources.csv).

### Evidence levels

| Coverage label | Meaning |
| --- | --- |
| `docs` | Official docs, spec, language home, or project README fetched and read |
| `docs+source` / `docs+source+catalog` | Official docs plus a sample source file |
| `catalog` | Wikipedia comparison table, infobox, or Wikipedia language page |
| `catalog+partial-docs` | Catalog plus an incomplete official fetch |
| `unknown` | No usable feature evidence collected |

Catalog sources:

- Wikipedia, Comparison of programming languages by type system
- Wikipedia, Comparison of programming languages (syntax): statement
  delimitation and comments
- Wikipedia language infoboxes for typing and memory, when present
- Wikipedia language pages used only as catalog evidence

Official docs, specs, homes, or READMEs were preferred. When those
pages were thin, 404, or blocked by a bot check, the row stayed
catalog-only or unknown. Wikipedia comparison tables were labeled
catalog. They were not treated as official specs.

This sitting fetched additional official pages, GitHub READMEs, and
Wikipedia pages for remaining TIOBE and newest languages. A later
pass retried official URLs that had failed earlier. Failed fetches
were left unused. Examples: SAS documentation returned a bot check
or an empty 202; thinBasic help returned 403; Delphi DocWiki
returned 403, so Object Pascal was filled from the Free Pascal
reference; Uiua `/docs` 404, so Uiua was filled from the official
home page only. Tcl, Xojo, ReScript, PL/SQL, ABAP comments, Common
Lisp HyperSpec comments, Caml Light, Modula-2 tutorial, NASM, and
GNU `as` comments were filled from pages that did return.

`catalog+partial-docs` is not counted as docs-or-source. Docs-or-
source means the coverage label starts with `docs` or contains
`source`.

### Counting rules

[`tally_census.py`](./tally_census.py) counts a feature only when the
cell is not `unknown` and does not start with `unknown`. Percentages
are of **known** rows. A 45% static-typing figure means 45% of
languages whose typing was evidenced as the token `static`, not 45%
of 198.

Idea-seed buckets in [`idea_stats.py`](./idea_stats.py) group related
tokens, for example `gc`, `gc-BEAM`, and `js-gc` as a GC family.
Those buckets are analysis aids. The CSV keeps the original tokens.

## Coverage

Previous sitting, unique set: any evidence 56 / 198, docs or source
28 / 198, unknown 142. Newest 100 had 8 known rows.

This sitting:

| Coverage | Unique set | TIOBE 100 | Newest 100 |
| --- | --- | --- | --- |
| unknown | 4 | 2 | 2 |
| catalog | 17 | 16 | 2 |
| catalog+partial-docs | 6 | 5 | 1 |
| docs | 116 | | |
| docs+catalog | 51 | | |
| docs+source+catalog | 4 | | |
| **Any feature evidenced** | **194 / 198** | **98 / 100** | **98 / 100** |
| **Docs or source** | **171 / 198** | **77 / 100** | **95 / 100** |

Unknown unique rows, left unknown on purpose:

- **cT** — TIOBE lists cT. Wikipedia `CT` is a disambiguation page.
  Secondary pages disagree on which language TIOBE means. Left
  unknown.
- **thinBasic** — official help 403; Wikipedia ThinBasic 404.
- **Luna** — PLDB lists Luna. The GitHub URL now redirects to an
  Enso Analytics product README. Original Luna docs were not
  recovered.
- **UPIC** — Wikipedia UPIC is a music system, not a recovered
  language manual.

Thin rows with fewer than three known features: Hazel, xBase. They
stay in the table with the few fields that were evidenced.

Coverage is not uniform across fields. Typing is known for 184 / 198.
Memory is known for 132 / 198. Bounds checks are known for 18 / 198.
Overflow is known for 15 / 198. Undefined behavior is known for
17 / 198. A dense typing column does not make the safety columns
complete.

## Headline counts on the unique set

All figures are known-denominator counts from
[`data/census-tally.json`](./data/census-tally.json) and
[`data/idea-stats.json`](./data/idea-stats.json).

### Typing

Known 184 / 198.

| Token or bucket | Count | Of known |
| --- | --- | --- |
| `static` | 83 | 45.1% of token-known |
| static-family bucket | 106 | 57.6% of 184 |
| `dynamic` | 28 | 15.2% |
| dynamic-family bucket | 51 | 27.7% |
| mixed static+dynamic | 5 | 2.7% |

TIOBE known typing: static-family 51, dynamic-family 34. Newest known
typing: static-family 57, dynamic-family 17. Newest evidenced
languages lean static. That is now a real newest sample, not an
8-row docs accident.

### Memory

Known 132 / 198.

| Bucket | Count | Of known |
| --- | --- | --- |
| GC family | 54 | 40.9% |
| manual or allocators | 21 | 15.9% |
| ownership / linear | 10 | 7.6% |
| ARC / refcount | 8 | 6.1% |
| other evidenced tokens | 39 | 29.5% |

Token `gc` alone is 34 / 132. Among evidenced languages, tracing GC
is still the largest single memory story. Ownership is a minority.
Newest known memory: GC family 20, ownership/linear 8, manual 8.
TIOBE known memory: GC family 34, manual 14, ownership 2.

### Syntax, known subset only

| Feature | Known N | Majority in the known subset |
| --- | --- | --- |
| Block style | 120 | braces, 57 / 120 (47.5%); keywords-end 13; parens 11 |
| Line comment | 110 | `//`, 49 / 110 (44.5%); `#` 23; `--` 8 |
| Assignment | 108 | `=`, 62 / 108 (57.4%); `let` 11; `:=` 7 |
| Equality | 48 | `==`, 37 / 48 (77.1%) |
| Generics brackets | 32 | `<>`, 13 / 32 |
| Semicolons | 88 | no single majority; required 21, newline-terminated 9 |
| Significant whitespace | 32 | no, 22 / 32 |
| Modules | 174 | almost every evidenced row has some module story |

Significant whitespace remains a minority. Most evidenced languages
are free-form. Braces are the largest block-style token, but they
are no longer a 64% majority once BASIC-family, Lisp-family, and
visual languages are counted.

### Errors, null, effects, idea fields

| Feature | Known N | Majority or split in the known subset |
| --- | --- | --- |
| Errors | 90 | exceptions token 30 / 90; exceptions bucket 44 / 90 |
| Null policy | 73 | null-or-nil bucket 41 / 73; optional-or-no-null 28 / 73 |
| Effects / I/O | 102 | `ambient` 27 / 102; many hosted or sandbox tokens |
| Closures | 89 | `yes` 35; `no` 11; several lambda/block tokens |
| Pattern matching | 77 | `yes` 19; switch/match/case also present |
| Package manager | 86 | present in most known rows; `npm` 9; `no` 6 |
| REPL / script | 112 | `yes` 49; playground 10; `no` 11 |
| Freestanding / no-OS | 31 | too few known rows for a field-wide claim |
| Undefined behavior | 17 | too few known rows for a field-wide claim |
| Units | 11 | rare in the evidenced set |

Result types, optionals, and capabilities appear. They are minority
features. Capability-like effects rows in this table: Austral,
Blood, Hack, WebAssembly.

### TIOBE versus newest

Where both bands have known values, they differ:

- Newest evidenced typing is mostly static-family (57). TIOBE
  evidenced typing is mixed (static-family 51, dynamic-family 34).
- Newest evidenced memory is mixed: GC 20, ownership 8, manual 8.
  TIOBE evidenced memory is still mostly GC (34).
- Newest evidenced errors prefer result/error-union tokens more
  often (9) than TIOBE (5). TIOBE evidenced errors still lean
  exceptions (38). Newest evidenced exceptions: 6.

These newest differences are no longer an 8-row sample. They are
still evidence-limited: newest docs coverage is high, but many
newest rows are README-thin.

## Majority syntax versus safety-weighted syntax

These derived surfaces are thought-experiment sketches. They are not
proposals to change freeze grammar.

### Majority syntax, from the known subset

The evidenced majority surface looks like this:

- braces, when a block style is known
- `=` for assignment
- `==` for equality
- `//` comments
- `<>` generics, among the small generics-known subset
- modules or packages
- ambient or host I/O
- GC or another automatic heap, among popular languages
- exceptions still common
- closures common among known rows
- a package manager present in most known rows
- a REPL, playground, or script mode common

Semicolons are not a majority once newline-terminated languages are
counted. The C family still dominates the brace-and-`=` picture.

### Safety-weighted syntax

Weighting by the safety properties discussed in the conversation —
no undefined behavior in safe code, no null, defined errors, explicit
authority, bounds checks — the evidenced minority looks like this:

- distinct declare versus mutate, as in V's `:=` versus `=`, Go's
  `:=`, Toit's `:=` versus `=`, and Austral's `:=`
- optional or result types instead of null and exceptions
- bounds checks on by default
- overflow defined: trap, wrap with a named operator, or prove
- capabilities or an effect type instead of ambient I/O
- a named unsafe or capability door for FFI

This safety-weighted surface is closer to Binchkn and to newer
systems languages than to the TIOBE majority.

### Comparison with Binchkn, Dekker, and the combined sketch

| Choice | Majority known subset | Safety-weighted sketch | Binchkn freeze 0.1 | Dekker as read | Combined theory sketch |
| --- | --- | --- | --- | --- | --- |
| Blocks | braces largest token | braces or keywords, one style | braces | braces | one grammar, one formatter |
| Assignment | `=` | distinct bind / mutate | `:=` / `<-` | `=` | distinct bind / mutate / compare |
| Equality | `==` | `==` | `==` | `==` | `==` |
| Generics | `<>` | `[]` or named parameters if LL(1) matters | `[]` | `<>` | `[]` if LL(1) remains a goal |
| Comments | `//` | `//` | `//` | `//` | `//` |
| Semicolons | mixed | optional or newline | none | required | newline or one terminator, not both debates |
| Typing | static-family majority of known | static | static | static | static |
| Null | null-or-nil still larger than optional | optional | `T?` | `T?` | no null |
| Errors | exceptions | result / `T ! E` | `T ! E` | `T ! E` | `T ! E` |
| Memory | GC family | ownership, regions, or handles | values, pools, links | regions, handles | values + views + branded handles |
| I/O | ambient | capabilities | `using [...]` | capability attributes | capabilities in signatures |
| UB | C still has it; many safe languages restrict it | no UB in safe code | no UB in safe code | specified traps; Core incomplete | no UB in safe code |

Binchkn already sits nearer the safety-weighted column than the
majority column. Dekker sits nearer the majority surface and nearer
the safety-weighted memory and error columns. The combined sketch
takes Binchkn's surface laws and Dekker's slab lifecycle.

## Casting the census against theory

### Parsing: LL and LR

Majority practice uses braces, `<>` generics, and often a separate
lexer hack or multi-token lookahead. That practice agrees with LR
and GLR tooling more than with k=1 LL(1). Binchkn's LL(1) restriction
is a tooling and grammar-hygiene choice. The census does not show
that LL(1) is the popular parser class. Uiua's home page claims an
LL(3) grammar. That is one evidenced counter-example to "every new
language uses braces and `<>`," not a census of parser generators.

Go's inserted semicolons and Python's indentation are alternative
majority-adjacent answers to statement termination. Binchkn's
newline terminator is in that family. Dekker's required semicolons
follow C# discipline.

### Operational semantics and type soundness

Wright-Felleisen progress and preservation need a defined stuck
state. C, as read in the C23 draft, still defines undefined
behavior. Many GC languages define failure as exceptions or panics.
Rust and Zig define an unsafe or illegal-behavior boundary. Binchkn
freeze writes the no-UB law. Dekker writes overflow traps and
fail-closed prove, and Core is incomplete.

Majority practice agrees with "have a type system" more than with
"publish a soundness theorem." Static-family typing is a known-subset
majority. Mechanized soundness is not a census feature because
almost no language ships it as a user-facing property.

### Rice's theorem and undecidability

No language in the census decides all non-trivial program
properties. Languages that promise proof — Ada/SPARK, Lean, Dekker
`prove` — restrict the fragment. The conversation already recorded
Binchkn's refusal of unbounded SMT in typechecking. The census
agrees: mainstream languages check a decidable fragment and test or
trap the rest.

### HCI: Stefik, Pane, Cowan

Stefik and Siebert found C-style punctuation hard for novices and
word operators easier. The majority known subset still uses
punctuation-family surfaces in many C descendants; this census did
not re-count boolean tokens. Binchkn's `and` / `or` / `not` agrees
with that study. The majority surface disagrees.

Pane et al. found novices describe collection loops and flat guards.
The census did not measure loop syntax. Binchkn's `for x in`
direction agrees; omitted `break` / `continue` is a local grammar
choice, not a census finding.

Cowan's 4±1 working-memory budget is a design constraint, not a
language feature. Pony's six reference modes were already rejected
in Binchkn's tombstone ledger for that reason. The census cannot
score working-memory load.

### Capability security

Ambient I/O is still the largest effects token: 27 / 102 known
effects rows. Capabilities remain rare. Austral's official docs are
an explicit capability design. Blood's fetched guide uses a
capability-like `needs` story. Binchkn and Dekker both specify
explicit authority. Majority practice disagrees with capability
theory. The labs agree with the theory and have not yet shipped the
ecosystem that would make the theory ordinary.

### Regions and ownership literature

Cyclone, Rust, Austral, Mojo, Hylo, Vale, Neut, and Blood are the
public ownership, generational-reference, or static-memory line.
The census memory majority is still GC. Ownership is a systems
minority, and a larger newest minority than a TIOBE minority.
Dekker's handles and Binchkn's `iso`/`mut`/`val` plus topology
links sit in that minority. They are not behind the popular memory
practice; they are beside it.

### Performance and abstraction cost

The census did not remeasure runtime. GC languages dominate
popularity. Systems languages that keep manual allocation or
ownership do so for latency and footprint, not because the census
shows they are faster. Binchkn and Dekker performance claims remain
unremeasured here.

### Utility and ecosystem

TIOBE rank tracks familiarity, courses, and vendors. The top of
that list is Python, C, Java, C++, C#. Those languages win on
libraries, ABI, debuggers, and hiring. A feature census cannot
outrank that. Package-manager presence is now evidenced for 86
languages. That is an ecosystem fact, not a safety fact.

## What this census is not

- It is not a reading of 200 compilers.
- It is not a user study.
- It is not a remeasurement of Binchkn token counts.
- It is not a complete safety matrix. Bounds, overflow, and UB
  remain thinly evidenced.
- It is not evidence that combining every majority feature produces
  a good language. Majority features include null, exceptions,
  ambient I/O, and `=` assignment. Pooling every feature would
  combine contradictions.

The idea seeds in [`07-IDEA-SEEDS.md`](./07-IDEA-SEEDS.md) use this
table. The gap analysis uses these limits as first-class results.
