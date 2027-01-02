# Binchkn core specification, freeze 0.1

This freeze is the implementation contract for the first Binchkn checker.
It incorporates the v2.2 research record and the pre-implementation repairs
required before coding: complete grammar, shared reads, generational links,
acyclic ordinary schemas, growable stable slabs, source-level errors, and
explicit authority.

Research monographs live in [`monographs/`](./INDEX.md). Where they disagree
with this freeze, this freeze wins. The map is
[`monographs/00-FREEZE-RECONCILIATION.md`](./monographs/00-FREEZE-RECONCILIATION.md).

## Frozen decisions

1. One surface grammar, defined in [grammar/binchkn.ebnf](grammar/binchkn.ebnf).
2. Ownership modes are `iso`, `mut`, `val`, and inferred shared reads.
3. Safe references are branded generational `Link` values. Raw pointers are
   absent from safe code.
4. Errors are `T ! E` in source. Machine lowering is deferred.
5. Programmers see values, pools, and budgets. Strata are compiler lowerings.
6. Authority is explicit: `using [...]`. Ambient filesystem, network, clock,
   and environment access are rejected.
7. Safe code has no undefined behavior. Illegal states are compile errors,
   structured `fail`, or defined traps.
8. Evaluation is eager and left-to-right.

## Chapters

| Chapter | Contents |
| --- | --- |
| [spec/01-lexicon.md](spec/01-lexicon.md) | Tokens, newlines, comments, attributes |
| [spec/02-grammar.md](spec/02-grammar.md) | Grammar notes, precedence, LL(1) obligations |
| [spec/03-modules-profiles.md](spec/03-modules-profiles.md) | Modules, names, profiles, script expansion |
| [spec/04-types.md](spec/04-types.md) | Types, units, optionals, layout, drop |
| [spec/05-places-ownership.md](spec/05-places-ownership.md) | Places, copies, moves, borrows, typestate |
| [spec/06-control-errors.md](spec/06-control-errors.md) | Control flow, `must`, `T ! E`, cleanup |
| [spec/07-memory.md](spec/07-memory.md) | Pools, links, strata, budgets, growth |
| [spec/08-capabilities-secrets.md](spec/08-capabilities-secrets.md) | `using`, `secret`, ISR rules |
| [spec/09-runtime-ffi.md](spec/09-runtime-ffi.md) | Failure, FFI, prelude surface used by the corpus |
| [spec/10-diagnostics.md](spec/10-diagnostics.md) | Error codes and fail-closed policy |
| [spec/11-semantics.md](spec/11-semantics.md) | Evaluation, undefined behavior, soundness target |

## Core versus deferred

The core includes modules, schemas, variants, functions, units, optionals,
typestate, slices, growable columnar slabs, topology pools, capabilities,
`secret`, and the freeze-aligned Rosetta programs.

The deferred list is [DEFERRED.md](DEFERRED.md). A conforming first compiler
may ignore deferred features. It may not invent core rules that contradict
this freeze.

## Conformance

A checker conforms to freeze 0.1 when:

1. It accepts every file in `rosetta/*.bck` and `corpus/positive/`.
2. It rejects every file in `corpus/negative/` with the code listed in
   `corpus/INDEX.md`.
3. Its diagnostics are fail-closed: unknown syntax, unknown names, and
   unsatisfied capabilities are errors.
4. The paper typechecks in `typechecks/` remain valid under the checker's
   rules.
