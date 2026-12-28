# 00 — Freeze 0.1 and the v2.2 research record

← `Documentation Index` (`./INDEX.md`) · Next: `01 — Research Foundations →` (`./01-RESEARCH-FOUNDATIONS.md`)

The v2.2 monographs describe the research language. Freeze 0.1 is the
implementation contract. This chapter is the map between them.

## Authority

1. [`SPEC.md`](../../binchkn/SPEC.md), [`spec/`](../../binchkn/spec), and
   [`grammar/binchkn.ebnf`](../../binchkn/grammar/binchkn.ebnf) are normative.
2. The monographs in this folder remain the research history.
3. [`rosetta/`](../../binchkn/rosetta) holds freeze-aligned programs.
4. [`rosetta/v2.2/`](../../binchkn/rosetta/v2.2) holds the original v2.2 programs.

## Differences that affect implementation

| Topic | v2.2 research record | Freeze 0.1 |
| --- | --- | --- |
| Block syntax | `{ ... }` primary; `do ... end` accepted by the research grammar | `{ ... }` only |
| Function bodies | `=> expr` and optional braces | Brace blocks only |
| Grammar file | Research EBNF in chapter 04 | [`grammar/binchkn.ebnf`](../../binchkn/grammar/binchkn.ebnf) |
| Shared reads | Three written modes: `val` / `mut` / `iso` | Those modes plus inferred shared reads |
| Links | Masked 16/32-bit coordinates | Masked coordinates plus a generation |
| Cycles | Topology pools | Topology pools; ordinary schemas stay acyclic |
| Errors | `T ! E` lowered to the carry flag | `T ! E` in source; ABI deferred |
| Backend | Direct ELF/PE/Mach-O | Interpreter or C/QBE/Cranelift first |
| `par`, `arena`, `law` | Present in research Rosetta | Deferred |
| Positive programs | Seven v2.2 Rosetta files | Seven freeze-aligned Rosetta files |
| Checker | Research prototype described in the package README | [`prototype/bck_ll1.py`](../../binchkn/prototype/bck_ll1.py) |

## Claims that stay research claims

The following remain in the monographs as research goals. They are not
freeze 0.1 implementation requirements:

- token-count supremacy
- carry-flag error ABI
- beating hand-written assembly
- hardware Spectre enforcement
- 500k–1.5M LOC/s and 4–24 KiB binaries

## How to read the rest of `docs/`

Read chapters 01–07 as the v2.2 study. When writing or checking code, use
the freeze. If a research example uses deferred syntax, the freeze-aligned
Rosetta file is the program the first checker must accept.
