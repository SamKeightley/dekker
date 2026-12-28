# Deferred features

These items stay out of the first compiler. The core freeze does not
depend on them.

## Backend and lowering

- Direct emission of ELF64, PE32+, or Mach-O
- Carry-flag error ABI
- Dedicated scratch registers `R12` / `R13`
- Interprocedural clobber masks
- SIMD loop fusion
- E-graph superoptimization
- Size-class polymorphism
- Custom linker

A first implementation may interpret the core or lower it through C,
QBE, or Cranelift.

## Runtime extras

- Recoverable allocation failure
- Wrapping arithmetic operators
- User-written effect handlers beyond the reserved `handle` form
- `par`, `arena`, `law` / `forall`, and handler `resume` arms
- `do ... end` blocks and `=> expr` function bodies
- `par` and the full concurrency runtime
- Hot reload and `@since` enforcement
- Dual `impl_hash` / `abi_hash` lockfiles

## Tooling extras

- `.bcki` outline emission
- `bck patch`
- `--agent-diag` JSONL
- `bck check --hole-json`
- Nine-language token study
- Formatter expansion policy beyond a canonical pretty-print

## Claims that are not implementation requirements

- Token-count supremacy
- Suitability for every software domain
- Outperforming hand-written assembly
- Hardware Spectre enforcement

## First compiler job

1. Lex and parse freeze 0.1.
2. Check the positive and negative corpora.
3. Run the five positive programs on a boring backend.
4. Keep diagnostics fail-closed.
