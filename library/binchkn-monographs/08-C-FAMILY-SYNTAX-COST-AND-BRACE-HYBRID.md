# 08 — C-Family Syntax Cost Analysis & the Single-Parser Decision

← [07 — Graduation Ledger & Tombstones](./07-GRADUATION-LEDGER-AND-TOMBSTONES.md) · `Index` (`./INDEX.md`) · Next: `09 — 200-Language Census & Methodology Reconciliation →` (`./09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md`)

---

## 1. Separating Surface Delimiters from Runtime Semantics

Using `{ ... }` block braces, `//` line comments, and `+=` compound operators carries **zero runtime execution overhead and zero binary size penalty**, provided the language does not import reference-class heap allocation, implicit `null`, or stack-unwinding exception semantics.

At the parser and developer-ergonomics layer, however, C-family syntax is a **seven-part bundle** (analyzed in Chapter `04`). Keeping **Item 1 (`{ ... }` + `//` + `+=`)** while rejecting **Items 2–7 (`;`, `<T>`, prefix `T x`, `public`, bare `=`, heap `class` exceptions)** gives Binchkn its `Freeze 0.1` Clean C-Brace grammar.

---

## 2. Resolving the `v2.8` Dual-Flavour Contradiction: One Parser, Optional Read Views

In `v2.8`, Chapters `14`–`22` proposed parsing two co-equal surface files—an indentation-based `Flavour M` and a `<T>`/prefix-type/semicolon `Flavour C` (`.bckc`). Review against `Freeze 0.1` exposed two immediate contradictions:
1. **Parser Contradiction:** Making `Flavour C` a parsed input language forces the compiler to parse `<T>` generics, prefix return/parameter types, `public` modifiers, `;`, and `=`—the exact tokens Chapters `04` and `08` proved break $k=1$ `LL(1)` parsing and cause C-family ambiguity traps.
2. **Surface Drift:** Moving `.bck` to indentation and `#` comments broke `Freeze 0.1` (`SPEC.md`), which already standardized `.bck` on `{ ... }` braces and `//` comments.

### The `v2.9` Architectural Resolution
- **One Canonical Parsed Surface (`.bck` Clean C-Brace):** Every `.bck` file in `rosetta/`, `std/`, and user projects uses `Freeze 0.1` Clean C-Brace (`{ ... }`, `//`, `[T]`, `:=` / `<-` / `+=` / `==`, newline termination). It already looks natural to C, Rust, Go, Swift, and Kotlin programmers without sacrificing $k=1$ `LL(1)` parsing.
- **C#/C++ Skin Demoted to a Non-Authoritative Read View (`bck view --c-style` Research Goal):** If teams auditing or onboarding from C++/C# want a prefix-type `<T>` rendering for side-by-side reading or documentation generation, `bck view --c-style` can pretty-print the checked AST one-way without ever parsing `.bckc` as source code.
