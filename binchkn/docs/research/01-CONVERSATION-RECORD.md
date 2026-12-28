# 01 — Conversation record

← [Research notes](./README.md) · Next: [02 — Idea transfer](./02-DEKKER-AND-BINCHKN-IDEA-TRANSFER.md)

This note records the 2026-12-27 conversation about Binchkn, Dekker, and
language theory. It is a research record. Freeze 0.1 remains a snapshot.

## Stance decisions

The user set these constraints during the conversation. Later notes keep
them.

| Decision | Meaning |
| --- | --- |
| Unfrozen labs | Binchkn should not be treated as frozen until it is defined and developed enough. Dekker likewise. Freeze 0.1 is a working snapshot, not a locked destination. |
| Quarantine | Dekker was shown as an idea source. The user was not asking to develop Dekker in that sitting, and the labs stay uncoupled. |
| OS-first for Dekker | The first program Dekker must be good at is operating-system code. Wider use — infrastructure, aerospace, clusters, defense, finance — is the later envelope. |
| `prove` is Core | For Dekker, proof is part of the language identity: traps in development, fail-closed proof in release. |
| Temporary scaffolding | C23 and `dekker0` are temporary. The intended replacements are Dekker emitting its own machine code, and Stage 1 replacing Stage 0. |
| Theory-only exercise | After the lab comparison, the user asked for theory and technology, not product development of either language. |
| Copyable region handles | The user regards Dekker's copyable region handles as that language's memory-safety answer. The conversation tested that claim; it did not adopt it as a complete theory. |

## Sequence of the discussion

### Report review and pre-implementation repairs

The conversation began from the Binchkn v2.2 analytical report. The
opening claims — general purpose, suitable for every application, most
efficient token use, bare-metal without inherited debt — were treated as
research goals, not as established facts.

The useful next step was to close holes before implementation: complete
grammar, shared reads, generational links, acyclic ordinary schemas,
growable stable slabs, source-level errors, and explicit authority.
Those repairs became freeze 0.1.

### Britannica and programming-language theory

Two Britannica language pages were read as natural-language analogies,
not as compiler science.

From the variants page: keep profiles as dialects of one language; treat
precision jargon as justified only when it removes ambiguity; keep
source, outlines, expansion, and diagnostics as registers of one
language; collapse idiolects with a formatter; treat familiarity as
dialect contact.

From the Characteristics of language section: a language is a shared
convention; notation shapes what is easy to think; phonology, grammar,
and semantics are the study levels that transfer.

The Wikipedia programming-language-theory overview was only a map. The
useful missed material was in the topics it points to: formal semantics,
type systems, type safety, evaluation strategy, subtyping, parametric
polymorphism, Hoare logic, and undefined behavior. Several of those
obligations were written into [`spec/11-semantics.md`](../../spec/11-semantics.md):
no undefined behavior in safe code, eager left-to-right evaluation,
places versus values, affine `iso`, `using [...]` as part of the
function type, no implicit subtyping, a progress-and-preservation
soundness target, and contract check points.

Those repairs are already partly in the freeze. They are not a claim
that the first checker implements a mechanized semantics.

### Tree merge

The user added a `binchkn-v2.2-complete` tree and asked that it be
merged into one cohesive repository. The resulting split is:

- normative freeze: `SPEC.md`, `spec/`, `grammar/binchkn.ebnf`
- freeze programs: `rosetta/*.bck` and `corpus/`
- research history: `docs/01`–`07` and `rosetta/v2.2/`

The nested package folder was removed. After checker fixes, the freeze
verifier and unit tests passed. Remaining notes from that sitting:
research chapters still read in places like implementation facts; the
checker is still parse plus heuristics; several negative tests use
post-parse string checks rather than full semantics.

### Dekker review

Dekker was read as an unfinished systems laboratory. The lasting thesis
is: no global heap; persistent data in guard-paged SoA `region` slabs;
32-bit epoch handles; compiler-inferred column effects; `T?` and `T ! E`;
explicit capabilities; overflow traps or proofs.

The stack is real: Stage 0 `dekker0` in Rust, Stage 1 `dekker1` in
Dekker, a C23 backend, a region runtime in `poc/`, conformance tests,
and small showcases. Docs still say Core is incomplete: M1–M3 partial,
M4 blocked.

The user then fixed the destination questions: OS-first, `prove` is
Core, C23 and `dekker0` are temporary, no freeze yet.

### Idea transfer, memory, and theory

The user asked what each lab can give the other, then which memory
model is superior, then — as an exercise — what merge of theories is
best, what top languages still do better, and whether Binchkn syntax is
best in the world.

The answers recorded in later notes:

- Ideas may travel; compilers, runtimes, and grammars may not.
- Neither memory model is globally superior.
- The best merge on paper is values and views, instance-branded
  generational handles, affine transfer, capabilities, no undefined
  behavior, and a small surface.
- Binchkn syntax is disciplined. It is not proven best in the world.
- Token, Spectre, and beats-assembly claims remain unsupported.
- Top languages still win on ecosystem, ABI, libraries, proof culture,
  and fault domains.

### This census

The user then asked to write these notes and to run a thought
experiment: combine features from the top 100 languages and the top 100
newest languages, count occurrences, derive syntax, cast the data
against language-design theories, and compare the result with Dekker,
Binchkn, and a theoretical combined language.

That experiment is [`05-LANGUAGE-FEATURE-CENSUS.md`](./05-LANGUAGE-FEATURE-CENSUS.md)
and [`06-GAP-ANALYSIS.md`](./06-GAP-ANALYSIS.md). The census did not
inspect 200 compilers. The methods section says what was actually
fetched.

## What this record does not do

It does not change freeze 0.1. It does not freeze either lab. It does
not import Dekker into Binchkn. It does not treat conversation verdicts
as measured user studies.
