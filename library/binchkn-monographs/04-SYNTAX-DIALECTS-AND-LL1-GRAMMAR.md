# 04 — Syntax Bundle Analysis & Formal `Freeze 0.1 / 0.2` Reconciled `LL(1)` Grammar

← [03 — Backend Lowering Roadmap](./03-DIRECT-CODEGEN-AND-PERFORMANCE.md) · `Index` (`./INDEX.md`) · Next: `05 — Agent Ergonomics & `@profile` Tiers →` (`./05-AGENT-ERGONOMICS-AND-PROFILES.md`)

---

## 1. Decomposing the C-Family Syntax Bundle (Why Only Clean C-Brace Is Parsed)

"Looking like C, C++, C#, or Vala" is a bundle of **seven independent syntactic choices**. Dissecting each choice individually explains why `Freeze 0.1` adopts **Clean C-Brace (`{ ... }` + `//`)** as Binchkn's **single canonical parsed surface** while permanently banning `<T>`, prefix types, `public`, mandatory `;`, and bare `=`:

| C-Family Feature | Runtime Cost | `LL(1)` Parser Cost | Subword Proxy Delta | Architectural Decision in Binchkn |
| :--- | :---: | :--- | :---: | :--- |
| **1. Curly Braces `{ ... }` & `//` Comments** | `0%` | **Zero (`k = 1` `LL(1)` preserved).** | `+0.5%` (`775` vs. `771`) | **ADOPTED (`Freeze 0.1` Canonical).** Familiar to systems engineers and pretrained LLMs with zero parser penalty. |
| **2. Mandatory Semicolons `;` & `if (c)` Parens** | `0%` | Zero, redundant tokens. | `+5%` to `+8%` noise | **REJECTED.** Newlines terminate statements cleanly (`bck fmt --heal` strips accidental trailing `;`). |
| **3. Angle-Bracket Generics `Foo<A, B>`** | `0%` | **Breaks `k = 1` `LL(1)` ($k = \infty$ lookahead).** | Forces `::<T>` turbofish | **REJECTED.** `f(a < b, c > (d))` is ambiguous in C#/Java/Vala; square brackets `Foo[A, B]` parse at $k = 1$. |
| **4. Prefix Types `RetType foo(Type *x)`** | `0%` | **Triggers C's Lexer Hack (`A * b;`).** | Hurts left-edge scanning | **REJECTED.** `fn`, `let`, `var`, and postfix `: Type` keep lexing 100% stateless and context-free. |
| **5. Per-Item `public` / `private` Modifiers** | `0%` | Zero. | `+20` tokens / 4 small files | **REJECTED.** Line-1 `module ... exports [...]` declares the complete public contract on line 1. |
| **6. Bare `=` & 15-Tier Precedence** | `0%` | Zero. | `~0%` | **REJECTED.** Distinct `:` / `:=` / `<-` / `+=` / `==` tokens eliminate assignment-in-condition bugs. |
| **7. Heap Reference `class` + `try`/`catch`** | High | Requires `.eh_frame` unwind tables. | Null/clone boilerplate | **REJECTED.** Value schemas + `T ! E` value errors preserve zero-GC determinism. |

---

## 2. Exclusive 3-Bracket Partitioning Law

Rust and Go hit a well-known parser ambiguity on `if x == Foo { a: 1 } { ... }` because `{` is overloaded for both struct literals and control-flow bodies. Binchkn's Clean C-Brace grammar assigns each bracket pair **one exclusive job**:
1. **`{ ... }` — Lexical Scopes & Declaration Bodies Only** (`schema`, `variant`, `state`, `effect`, `fn`, `when`/`if`, `for`/`repeat`, `match`, `arena`, `topology`, `par`, `handle`, `verify`).
2. **`[ ... ]` — Compile-Time Metadata Only** (generics `Columnar[Particle, N]`, dimensional units `f32[m / s]`, `using [Net]`, `pick [...]`, `exports [...]`).
3. **`( ... )` — Runtime Values, Grouping & Constructors Only** (`PacketHeader(@version 1, @flags 0, ...)`), with newlines suppressed automatically inside `(...)` and `[...]`.

---

## 3. Formal Binchkn `Freeze 0.1 / 0.2` Reconciled `LL(1)` EBNF Grammar

*Reconciliation Notes:* Labels updated from `v2.2` to `Freeze 0.1 / 0.2 Reconciled`; canonical blocks use `{ ... }` and `//` comments (legacy `do ... end` accepted only as a compatibility alias in `prototype/bck_ll1.py`); **`break` and `continue` structured loop exits** and **`in` / `inout` parameter modes** are now formally included and verified.

```ebnf
File         ::= Attr* ( "module" Path ( "exports" "[" IdentList? "]" )? NL )?
                 ( Attr* ( TopDecl | Stmt ) )* EOF ;
Attr         ::= "@" IDENT ( "(" ArgList? ")" )? NL? ;
Path         ::= IDENT ( "." IDENT )* ;
IdentList    ::= IDENT ( "," IDENT )* ;

TopDecl      ::= ImportDecl | ConstDecl | SchemaDecl | VariantDecl
               | StateDecl  | EffectDecl | FnDecl     | VerifyDecl ;

ImportDecl   ::= "import" Path NL ;
ConstDecl    ::= "const" IDENT ":" Type ":=" Expr NL ;
StateDecl    ::= "state" IDENT "{" IDENT ( "|" IDENT )* "}" NL? ;

SchemaDecl   ::= "schema" IDENT TypeParams?
                 ( ":=" IDENT "pick" "[" IdentList "]" NL
                 | "{" NL ( Attr* IdentList ":" Type ( ":=" Expr )? NL )*
                   ( "invariant" Expr NL )* "}" NL? ) ;

VariantDecl  ::= "variant" IDENT TypeParams? "{" NL
                 ( "case"? IDENT ParamList? NL )* "}" NL? ;

EffectDecl   ::= "effect" IDENT TypeParams? "{" NL
                 ( Attr* "fn" IDENT ParamList ( "->" RetSig )? NL )* "}" NL? ;

FnDecl       ::= "fn" IDENT TypeParams? ParamList ( "->" RetSig )?
                 ( "using" "[" TypeList? "]" )?
                 ( "=>" Expr NL
                 | NL? ( ( "require" | "ensure" ) Expr NL )*
                   "{" NL Stmt* "}" NL? ) ;

RetSig       ::= Type ( "!" Type )? ;
VerifyDecl   ::= "verify" STR "{" NL Stmt* "}" NL? ;

TypeParams   ::= "[" TypeParam ( "," TypeParam )* "]" ;
TypeParam    ::= "@" IDENT | IDENT ( ":" Type )? ;
ParamList    ::= "(" ( Param ( "," Param )* )? ")" ;
Param        ::= "@"? IDENT ":" Type ( ":=" Expr )? ;

Type         ::= CapMode*
                 ( "topology" "[" Type ( "," TypeOrUnit )? "]" ( "@" IDENT )?
                 | IDENT ( "@" IDENT )? ( "[" TypeOrUnit ( "," TypeOrUnit )* "]" )? "?"? ) ;
CapMode      ::= "in" | "inout" | "iso" | "mut" | "val" | "secret" ;
TypeOrUnit   ::= INT | "@" IDENT | Type ( ( "/" | "*" ) IDENT )* ;
TypeList     ::= Type ( "," Type )* ;

Stmt         ::= LetOrVarStmt | MustStmt | FailStmt | BreakStmt | ContinueStmt
               | TopologyStmt | ArenaStmt | WhenStmt | MatchStmt
               | LoopStmt | ParStmt | HandleStmt | LawStmt
               | ReturnStmt | CheckStmt | AssignOrPipeStmt ;

LetOrVarStmt ::= ( "let" | "var" ) ( IDENT | "(" IdentList ")" ) ( ":" Type )? ":=" Expr NL ;
MustStmt     ::= "must" Expr "else" InlineAction ;
FailStmt     ::= "fail" Expr NL ;
BreakStmt    ::= "break" NL ;       // Valid only when _loop_depth > 0 (E_LOOP_CTRL)
ContinueStmt ::= "continue" NL ;    // Valid only when _loop_depth > 0 (E_LOOP_CTRL)

TopologyStmt ::= "topology" IDENT "of" Type "{" NL Stmt* "}" NL? ;
ArenaStmt    ::= "arena" IDENT "{" NL Stmt* "}" NL? ;
ReturnStmt   ::= "return" Expr? NL ;
CheckStmt    ::= "check" Expr NL ;

WhenStmt     ::= ( "when" | "if" ) Expr
                 ( "=>" InlineAction
                 | "{" NL Stmt* "}"
                   ( "else" ( "when" | "if" ) Expr "{" NL Stmt* "}" )*
                   ( "else" "{" NL Stmt* "}" )? NL? ) ;
InlineAction ::= ReturnStmt | FailStmt | BreakStmt | ContinueStmt | Stmt ;

MatchStmt    ::= "match" Expr "{" NL
                 ( "case"? Pattern "=>" ( NL Stmt* | Stmt ) )* "}" NL? ;
Pattern      ::= Path ( "(" IdentList? ")" )? ;

LoopStmt     ::= ( "for" IDENT "in" Expr
                 | "repeat" ( "each" IDENT "in" Expr | "while" Expr ) )
                 "{" NL Stmt* "}" NL? ;

ParStmt      ::= "par" "{" NL ( "branch" IDENT ":=" Expr NL )* Stmt* "}" NL? ;
HandleStmt   ::= "handle" "{" NL Stmt* "}" "with" "{" NL
                 ( "case"? Pattern "=>" Expr NL )* "}" NL? ;
LawStmt      ::= "law" IDENT "forall" ParamList "{" NL Stmt* "}" NL? ;

AssignOrPipeStmt ::= PostfixExpr ( MutOp Expr | ( ( "|>" | "?>" ) LogicExpr )* ) NL ;
MutOp        ::= "<-" | "+=" | "-=" | "*=" ;

Expr         ::= LogicExpr ( ( "|>" | "?>" ) LogicExpr )* ;
LogicExpr    ::= NotExpr ( "and" NotExpr ( "and" NotExpr )* | "or" NotExpr ( "or" NotExpr )* )? ;
NotExpr      ::= "not"? CmpExpr ;
CmpExpr      ::= RangeExpr ( ( "==" | "!=" | "<" | "<=" | ">" | ">=" ) RangeExpr )? ;
RangeExpr    ::= AddExpr ( ".." AddExpr )? ;
AddExpr      ::= MulExpr ( ( "+" | "-" ) MulExpr )* ;
MulExpr      ::= UnaryExpr ( ( "*" | "/" | "%" ) UnaryExpr )* ;
UnaryExpr    ::= "-"? PostfixExpr ;
PostfixExpr  ::= PrimaryExpr ( "." IDENT | "~>" IDENT | "@" IDENT
                             | "(" ArgList? ")" | "[" TypeOrUnit ( "," TypeOrUnit )* "]" | "?" )* ;
ArgList      ::= Arg ( "," Arg )* ;
Arg          ::= "@" IDENT Expr? | Expr ;
PrimaryExpr  ::= "??" | INT | FLOAT | STR | "true" | "false"
               | CapMode IDENT | IDENT | "(" Expr ")" ;
```
