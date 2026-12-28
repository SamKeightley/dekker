---
name: safe-refactor
description: Use when refactoring legacy or high-blast-radius code via seams, Mikado trees, and characterization tests. Skip greenfield or local edits.
---

# Safe Brownfield Refactoring

Modernize legacy or high-blast-radius code incrementally without breaking observable behavior, caller contracts, or hot-path performance.

## Ground Rules

- **Two Hats — never mix structure and behavior:** Refactoring changes internal structure while preserving observable behavior. Keep bug fixes, features, and deliberate rewrites in separate commits. Use **Preparatory Refactoring** (*make the change easy, then make the easy change*) as a standalone `refactor:` commit ahead of `feat:`/`fix:`.
- **When NOT to refactor:** Stop if the target is stable low-churn code not blocking current work, throwaway prototype code, during an active incident or pre-release freeze, or lacks a green safety net.
- **Immutable Characterization Gate:** Once characterization or approval tests pass against *unmodified* code, never weaken or edit their assertions to force a refactor green. Any divergence requires explicit user review.
- **Performance is observable behavior:** On hot paths, profile or benchmark before and after (`performance-audit`) so cleaner abstractions never regress latency or allocations.

## Steps (`Identify -> Decide -> Prep -> Execute`)

1. **Map Blast Radius & Set a Measurable Goal (Identify + Decide):**
   - Run `interlinked impact --target . --files <csv>` alongside LSP (`find-references`, call hierarchy), workspace dependency tools (`cargo tree`, `nx graph`, `go list -deps`), or code-graph tools (falling back to targeted `rg`) to list reverse dependents, historical co-change partners, affected tests, trait/interface impls, serialized schemas, and side effects.
   - Check `AGENTS.md` for **Legacy Quarantine** notes and the target **Canonical Example** pattern.
   - State a concrete before/after target (cognitive complexity, coupling/clones, or testability) and confirm scope before modifying unhealthy code.
2. **Pin Behavior at Pinch Points (Prep):**
   - Find narrow choke points (**pinch points**) through which execution or data flows, and write characterization or **Approval / Golden-Master** tests capturing current outputs, boundary values, errors, and quirks on the *unmodified* code.
   - Run them with the **Single Test** command and confirm 100% pass before touching production code.
3. **Break Dependencies & Transform Incrementally (Execute):**
   - **Seams, Sprout & Wrap (Feathers):** To add logic to untestable code without touching tangled internals, use **Sprout Method/Class** (new tested unit called from a 1-line call site) or **Wrap Method/Class** (pre/post wrapper around the untouched core). Otherwise introduce a narrow seam, interface, or facade isolating one vertical slice (**Strangler Fig**).
   - **Mikado Method (for entangled multi-file refactors):** Attempt the direct edit; if it cascades into failures, record each missing prerequisite as a leaf node, **revert immediately to green**, and execute leaves bottom-up so every commit builds and passes tests.
   - **AST / LSP Codemods over regex:** For mechanical multi-site renames or signature changes, use IDE/LSP refactoring or AST tools (`ast-grep`, `comby`, `jscodeshift`, `libcst`, `Rector`, `gofmt -r`) rather than brittle regex search-and-replace.
   - Mirror the repo's **Canonical Example** rather than adjacent legacy patterns.
4. **Verify Against the Immutable Gate, Affected Graph & Latency:**
   - Re-run the untouched characterization tests, then the **Affected / Package Test** command plus lint/typecheck.
   - On performance-sensitive paths, compare before/after profiles or microbenchmarks.
5. **Refiner-Critique Review & Cutover:**
   - For multi-file or shared-interface refactors, run a fresh-context read-only verifier pass auditing `git diff` for semantic equivalence, caller contracts, and silent edge-case drops.
   - Delete superseded legacy paths only after all callers, compatibility checks, and characterization tests pass.
