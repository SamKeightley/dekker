# Dekker Design Rationale & Architectural Context

> [← Documentation Hub](../README.md) · [Language Specification](../dekker-v0.1-spec.md) · [Roadmap](../ROADMAP.md)

This directory preserves the **why** behind Dekker: the historical lessons, empirical language surveys, rejected alternatives, and core trade-offs that shaped the [Dekker v0.1 Specification](../dekker-v0.1-spec.md).

Specs explain *what* a compiler enforces; rationale documents explain *why those rules exist* so future contributors, language evaluators, and AI coding agents do not accidentally re-litigate settled design knots.

---

## Library Index

| Document | Focus | Key Questions Answered |
|---|---|---|
| [**01 — Why Dekker Exists & Naming Lineage**](01-why-dekker-and-lineage.md) | Vision, pioneer lineage & naming | Why build a new systems language in 2027? Why honor Theodorus Dekker? Why were acronyms like `DEX`, `DEK`, `Dekron`, and `Cydek` evaluated and set aside? |
| [**02 — Lessons from Cyclone & Carbon**](02-lessons-from-cyclone-and-carbon.md) | Historical case studies | Why did Cyclone (2001–2006) stall despite pioneering safe regions? Why is Carbon (2020–present) still pre-0.1? What traps does Dekker structurally avoid? |
| [**03 — Memory Regions Over Flat Heaps**](03-memory-regions-over-flat-heaps.md) | Memory model & keyword evolution | What exactly is a `region`? Why was `plane` renamed to `region` (over `table`, `slab`, `zone`, `area`)? How do hardware backing attributes compose orthogonally with `Std` blocks? |
| [**04 — Syntax, Formatting & Top-50 Consensus**](04-syntax-formatting-and-top-50-consensus.md) | Grammar, style & ergonomics | Why same-line `{` everywhere (>80% curly-brace consensus)? Why zero-config `dekker fmt`? Why `()` + BODMAS with partial precedence (`DK-E145`), mandatory `{ }`, `camelCase`, and plain-English taxonomy? |
| [**05 — Concurrency, SMT Proofs & AI Legibility**](05-concurrency-smt-and-ai-legibility.md) | Compiler architecture & bootstrap | How does one column-effect engine power SIMD, `parallel`, Kahn `pipeline` waves, and `dekker context`? Why embed SMT-LIB2 proofs (`dekker-smt`) and design for AI pass@1 accuracy? Why Stage 0 Rust → Stage 1–3 self-hosting? |
| [**06 — Broader Systems Language Post-Mortems**](06-lessons-from-other-systems-languages.md) | Industry survey (11 languages) | Why did Checked C, Circle/Safe C++, Cpp2, Vale, Verona, Hylo, ParaSail, BitC, ATS, Pony, and D stall or stay niche—and what structural guardrails keep Dekker out of those four traps? |
| [**07 — Systems Language Design Playbook**](07-systems-language-design-playbook.md) | Macro design principles & lessons | What makes systems language design uniquely hard? What drove winners (C, C++, Ada/SPARK, Go, Rust, Zig), what traps sink new languages, and what concrete playbook guides Dekker? |

---

## Relationship to Normative Documents

- **Normative Authority:** [`docs/dekker-v0.1-spec.md`](../dekker-v0.1-spec.md) defines the binding grammar, type rules, memory model, and verification contracts.
- **Agent Bootstrap Primer:** [`AGENTS.dekker.md`](../../AGENTS.dekker.md) provides the compressed (`< 2,500` tokens) operational cheat sheet for AI coding agents.
- **Design Rationale (`docs/rationale/`):** Explains the engineering reasoning, historical precedents, and rejected paths behind those rules.
