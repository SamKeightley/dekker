---
description: The 7 Laws of Dual-Sympathy (Human + Agent) Code plus TC0 oracle delegation and current-base script hygiene—optimizing source files for human clarity, minimal AI token waste, literal grep-ability, and accurate reasoning.
---

# Agent-Legible & Token-Efficient Code (7 Laws)

1. **Locality of Behavior (LoB):** Keep cause and effect visible within one small viewport. Prefer flat, explicit control flow over hidden magic (control-flow-rewriting decorators/macros, distant event buses, 6-layer abstract factories) that forces extra file hops and wastes tokens.
2. **Literal Grep-Ability:** Keep every function, route, config key, and error code as a complete, literal, domain-specific identifier (e.g., `verify_epoch_seal`, never `handlers["verify_" + kind]`). If `ripgrep`/LSP cannot find a symbol literally, agents assume it does not exist and duplicate it.
3. **Explicit Types & Signatures as Inline Contracts:** Declare complete parameter/return types, domain newtypes, and boundary schemas on public APIs even when inference is optional, so readers grasp contracts from 20-line signatures instead of reading 800-line bodies.
4. **Inverted-Pyramid File Anatomy (Lines 1–60 Tell the Story):** Order source files predictably from top to bottom: (1) 2-line module doc stating responsibility & invariants, (2) public types, constants, and public function signatures, (3) core orchestration, (4) private helpers at the bottom. *(Language nuances: in C/C++, `.h`/`.hpp` headers serve as the pyramid apex; in Python/TypeScript, place executable top-level expressions below referenced definitions to avoid import-time `NameError` or Temporal Dead Zone failures.)*
5. **High Signal-to-Token Density (No Boilerplate, No Code-Golf):** Strip redundant getters/setters, pass-through wrappers, commented-out dead code, and syntax-restating comments (`// increment i`), while forbidding cryptic one-liners. Comment **only non-obvious *why*, invariants, and `// SAFETY:` proofs**.
6. **Explicit Effects, Zero Ambient Magic:** Pass dependencies, clocks, RNG, and state explicitly rather than reading hidden globals, singletons, or thread-locals—what appears in the signature must be everything the function reads or mutates.
7. **Unambiguous Domain Naming (Ban Junk Drawers):** Use concrete domain nouns everywhere; never create dumping-ground files (`utils.*`, `helpers.*`, `common.*`) or generic `Manager`/`Data` types that degrade search precision.

## Reasoning & Tool-Boundary Discipline

- **$\mathsf{TC}^0$ Oracle Delegation Law (`cs.CC`):** One transformer forward pass lies in constant-depth $\mathsf{TC}^0$ and cannot reliably simulate $\mathsf{NC}^1$- or $\mathsf{P}$-complete traces in-head (multi-hop call-graph reachability, bit-level math, regex/parser corner cases, concurrent interleavings, or type unification)—delegate trace and reachability checks to deterministic tools (compiler, LSP, tests, static analyzers) instead of mental execution.
- **Current-Base Grounding & Black-Box Script Hygiene:** Obey only rules, hooks, and gates present in the checked-out working tree—never resurrect missing scripts, hooks, or checks from `git stash`, sibling branches, or historical commits. Invoke bundled helper scripts as black-box CLIs via `--help` rather than reading helper implementation source into context unless debugging the helper itself.
