# 01 — Lexicon

## Source

A source file is UTF-8 text. The extension is `.bck`. A shebang line
`#!...` is permitted as the first line and is discarded.

Comments begin with `//` and run to the end of the line. Comments are
discarded before parsing.

## Tokens

| Token | Form |
| --- | --- |
| `IDENT` | `[A-Za-z_][A-Za-z0-9_]*`, excluding keywords |
| `INT` | decimal digits, or `0x` hex digits; `_` separators allowed |
| `FLOAT` | decimal with a fraction, an exponent, or both |
| `STR` | `"..."` with `\\`, `\"`, `\n`, `\t`, `\r` |
| `NEWLINE` | U+000A after suppression |
| keywords | listed below |
| punctuation | listed below |

Keywords:

```
module exports import const state schema pick invariant variant effect
fn verify require ensure using let must else when match for in while
return fail handle with check and or not true false none some iso mut val
secret topology
```

Punctuation and operators:

```
( ) [ ] { } , . : := <- += -= *= == != < > <= >=
+ - * / % ! ? ?? |> ?> ~> @ -> | _
```

Bare `=` is not a token of the language. The lexer emits `E_BARE_EQ`.
A semicolon `;` is not a token of the language. The lexer emits
`E_SEMICOLON`.

`=>` is a single token used by `when` and `match`.

## Newlines

`NEWLINE` terminates statements and declarations. It is suppressed when:

1. The lexer is inside an unclosed `(`, `[`, or a non-block `{`.
2. The previous significant token is a continuation token:

```
:= <- += -= *= |> ?> , . ~> @ ( [ { + - * / %
== != < > <= >= and or not : -> ! ? | =>
```

Block `{` of `fn`, `schema`, `variant`, `effect`, `when`, `match`, `for`,
`while`, `handle`, and `must ... else {` is followed by a required
`NEWLINE`.

A file that ends without a trailing newline is accepted; the lexer inserts
a final `NEWLINE` before `EOF` when the last token can end a statement.

## Attributes

An attribute is `@` followed by an identifier and an optional argument
list. Core attributes:

| Attribute | Where | Meaning |
| --- | --- | --- |
| `@profile(freestanding\|systems\|app\|script)` | file or `fn main` | compilation profile |
| `@hot` | `fn` | numeric kernel; lowering hint only in this freeze |
| `@isr(@vector N, @max_stack B)` | `fn` | interrupt handler |
| `@max_scratch B` | `fn` | scratch budget in bytes |
| `@since(N)` | export or field | additive ABI version; recorded, not enforced until hot reload |
| `@G` or other `@Brand` | types and type parameters | pool brand |
| `@field` | argument or parameter | punning / CLI flag |

Unknown attributes are `E_UNKNOWN_ATTR`.

## Identifiers and reserved spellings

`result` is reserved inside `ensure` clauses and names the success value.
`_` is the wildcard pattern.

Prelude names used by the corpus are listed in
[09-runtime-ffi.md](09-runtime-ffi.md). They are ordinary identifiers, not
keywords.
