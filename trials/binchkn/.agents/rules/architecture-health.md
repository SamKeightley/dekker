---
description: Structural health standards covering essential vs accidental complexity, simple vs easy complecting checks, Parnas/Connascence file splitting, pattern selection, and Day-1 Quality Ratchets.
---

# Architecture Health & Day-1 Quality Ratchet

> Extends core [`engineering.md`](./engineering.md) with decidable modularization and quantitative ratchet gates.

- **Skip:** Typo-only, comment-only, or formatting diffs that do not change module boundaries, state, control flow, or public interfaces.
- **Essential vs accidental complexity (Out of the Tar Pit):** Keep **essential** domain rules. Kill **accidental** state and control: incidental mutable caches, flag-driven control flow, and order-dependent setup that the domain does not require. Decidable check: if deleting a piece of state or a control flag leaves the domain invariant intact, it is accidental—remove or isolate it.
- **Simple vs easy (Simple Made Easy):** Prefer **simple** (one role, one concept, uncomplected) over **easy** (familiar, nearby, or quick to type). Complecting check: if changing A forces a simultaneous change to unrelated B (state + control, identity + value, policy + mechanism), split the braid. Do not add a construct just because it is the local habit.
- **Parnas + Connascence file splitting:** Split by distinct *design secrets* (independent change axes, trust/I/O/`unsafe` boundaries, disjoint ownership)—never by arbitrary line counts, and never when splitting forces internals `pub` or breaks a single change vector. Refactor strongest dynamic connascence down to weakest static connascence (`design-and-modularize`).
- **Right pattern for the problem shape:** ADTs/Typestate, Sans-I/O, Functional Core/Imperative Shell, Data-Oriented/SoA, Bounded Channels/Actors, Immutable Pipelines—via `design-and-modularize`.
- **Day-1 Quality Ratchet (One-Way Gate):** Baseline on Commit #1 (or current brownfield debt); no PR may regress:
  - Cognitive Complexity `<= 10–15`
  - Clone ceiling via `jscpd` (respect Knowledge-DRY and Rule of Three)
  - Zero dead code; one-way downward lint-suppression cap
  - Architectural fitness functions for import/layer direction

## Kill-List
- New mutable state or control flags with no essential domain invariant.
- Abstractions that complect two independent change axes because they were easy to add.
- File splits by line count, or splits that widen visibility.
