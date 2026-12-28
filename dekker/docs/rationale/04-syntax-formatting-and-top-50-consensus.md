# 04 — Syntax, Zero-Config Formatting & Top-50 Language Consensus

Syntax is not cosmetic—especially for a language engineered for both human clarity and AI agent first-shot accuracy (`pass@1`). Every syntactic rule in Dekker was chosen to eliminate ambiguity, prevent classic C-family bugs, and kill style debates permanently.

---

## 1. Opening Curly Braces `{`: Same-Line Everywhere (>80% Consensus)

A perennial debate in curly-brace languages is **same-line `{`** (Java / 1TBS) versus **next-line `{`** (Allman / C#). Rather than guessing—or worse, making it configurable—we audited the **top 50 programming languages**:

* Roughly **half of the top 50 languages** do not use curly braces at all (Python, SQL, Ruby, Lua, Bash, MATLAB, Ada, Pascal/Delphi, Haskell, Elixir, Assembly, Fortran, COBOL).
* Among the **curly-brace languages**, **over 80% standardize on same-line `{`**—including virtually every major language created in the last 20 years:

| Brace Style | Languages & Official Formatters |
|---|---|
| **Same-line `{` everywhere** *(Java / 1TBS)* | **Java, JavaScript, TypeScript, Go** *(parser-enforced)*, **Rust** (`rustfmt`), **Kotlin, Swift, Dart** (`dartfmt`), **Zig** (`zig fmt`), **Scala, Groovy, Solidity, R, Google/LLVM C++** |
| **Hybrid** *(next-line for functions/classes, same-line for `if`/`for`)* | **C** *(K&R / Linux kernel)*, **PHP** *(PSR-12)* |
| **Next-line `{` everywhere** *(Allman)* | **C#** *(Microsoft)*, **Windows / Unreal Engine C++**, legacy PowerShell |

### Why Dekker Locks Same-Line `{` Everywhere
1. **Zero Exceptions:** One rule covers `region`, `struct`, `enum`, `columns`, `interface`, `implement`, functions, `pipeline`, `if`, `else`, `for`, `while`, `foreach`, and `claim`—no hybrid split like C or PHP.
2. **Higher Vertical Density & Cleaner Diffs:** Putting `{` on its own line wastes vertical screen space and bloats diffs without adding semantic information.
3. **Strongest LLM Alignment:** The overwhelming majority of modern curly-brace training code (Java, JS/TS, Go, Rust, Kotlin, Swift, Zig) uses same-line `{`.

---

## 2. Zero-Config `dekker fmt` (Ending Style Wars Permanently)

Go proved with `gofmt` that decades of academic and code-review arguments over whitespace and brace placement vanish overnight when the compiler ships a **single, non-configurable canonical formatter**.

`dekker fmt` (and its CI gate `dekker fmt --check`) accepts **zero style flags** and enforces One Canonical Form:
* UTF-8 (no BOM), `LF` line endings, 4-space indentation, 1 trailing newline.
* Same-line opening `{` everywhere.
* Alphabetically sorted, deduplicated `using` imports.
* Canonical underscore grouping on 4+ digit capacities (`region Accounts[4_096]`).
* Multi-line `query(r) |> ...` pipelines.
* Strict idempotency guarantee: `fmt(fmt(src)) == fmt(src)`.

---

## 3. Parentheses `()`, BODMAS & Partial Precedence (`DK-E145`)

### Keeping `()` on Control Flow and Math
Dekker keeps explicit parentheses `(...)` both for **BODMAS mathematical grouping** and for **C#-style control-flow conditions** (`if (...)`, `while (...)`, `for (...)`, `foreach (...)`). Standard infix BODMAS with `()` is the most readable notation for numerical, physics, financial, and DSP code (prefix Lisp or postfix Forth notations trade away human and agent readability without saving complexity).

### Fixing C's Precedence Traps via Partial Precedence
Standard arithmetic follows natural BODMAS (`*`, `/`, `%` bind tighter than `+`, `-`) so formulas like `e.Altitude += e.ClimbRate * dt;` read cleanly without noisy parentheses.

Where C and C# silently introduce severe bugs is mixing unrelated operator families—most famously:
* `flags & 1 == 0` in C silently parses as `flags & (1 == 0)` instead of `(flags & 1) == 0`.
* `a && b || c` forces readers to recall relative boolean precedence across mixed connectives.

Inspired by Zig's precedence discipline, Dekker enforces **partial precedence (`DK-E145`)** directly in the parser:
* Mixing **bitwise** (`&`, `|`, `^`) with **comparison** (`==`, `!=`, `<`, `<=`, `>`, `>=`) or **arithmetic** without explicit `(...)` is a compile error.
* Mixing **`&&`** and **`||`** without explicit `(...)` is a compile error.

This keeps everyday algebra completely natural while making precedence bugs structurally impossible.

---

## 4. Mandatory `{ }` Blocks & Uniform Semicolons

* **Mandatory `{ ... }` on Control Flow (`DK-E131`):** Braceless single-statement `if (cond) return;` bodies are forbidden (except `else if (...) { ... }` chaining). This permanently eliminates the dangling-`else` and Apple *"goto fail"* class of bugs while giving `dekker fmt` one unambiguous block structure.
* **Uniform Semicolon Terminators (C# Discipline):** Every statement and single-line declaration ends with `;` (including `return`, `break`, `continue`, `namespace`, `using`, and fields). Brace-delimited blocks `{ ... }` never take a trailing `;` (eliminating C/C++'s `struct Foo { ... };` vs. `void f() { ... }` inconsistency).

---

## 5. Canonical Casing & Plain-English Code Taxonomy

### Naming Rules
* **`PascalCase`:** Namespaces, Types (`enum`, `struct`, `region`, `columns`, `interface`), Columns, Fields, Functions, and Pipelines.
* **`camelCase` (`DK-E012`):** Parameters, local variables, loop cursors, `out var` bindings, `is` pattern bindings, and `query` lambda variables—enforced directly by the compiler with automated rename suggestions.

### Plain-English Hierarchy (Zero Ecosystem Slang)
Many languages invent cute or opaque ecosystem terms (*crates*, *gems*, *wheels*, *pods*) or abbreviate core keywords (`trait`/`impl`/`fn`/`mut`). Dekker uses plain, self-describing engineering vocabulary throughout:

| Level | Dekker Term | Role |
|---|---|---|
| File | **Module** | Atomic compilation, `[ModulePolicy]`, and verification unit (`*.dk`) |
| Grouping | **Namespace** | Logical dot-separated naming hierarchy (`Aerospace.Telemetry`) |
| Reusable Code | **Library** | Collection of Modules with no `Main()` (source or `.dlib` + `.dmeta`) |
| Runnable Target | **Application** | Target declaring `Main()` compiled to native binary / firmware |
| Distribution Unit | **Package** | Versioning, SHA-256 pinning, and capability ceilings (`dekker.toml`) |
| Multi-Package Repo | **Workspace** | Coordinates local Packages under shared `environment` and proof manifests |
| Runtime Extension | **Plugin** | Guard-paged, zero-capability, `[MaxCycles]`-bounded native extension |
| Core Packages | **Standard Library (`Std`)** | Compiler-shipped core Packages (`Std.Math`, `Std.Dsp`, `Std.Vision`, `Std.Ai`) |

Similarly, Dekker uses the full keywords **`interface`** and **`implement`** (firing foreign-idiom interceptors `DK-T009` / `DK-T010` if someone writes Rust's `trait` or `impl`).
