---
description: Anti-theater testing standards enforcing Feathers characterization, Beck Red-Green TDD, risk-matched property oracles, t-way covering arrays, schedule-invariant counter PRNGs, mutation checks, deterministic fakes, and 4-quadrant coverage.
---

# Testing Architecture Standards

- **Skip:** Docs-only, comment-only, or generated-artifact diffs with no executable logic change. Do not skip characterization when touching untested legacy behavior.
- **Kill test quality theater:** Line coverage alone proves nothing. Never write assertion-free smoke tests, weak `is not null` checks, or tautological tests derived from already-written buggy code.
- **Characterization before changing untested code (Feathers):** When behavior is undocumented or untested, pin *observed* current behavior with characterization tests *before* editing production code. Lock those assertions; never weaken them to force a refactor green.
- **Strict Red → Green → Refactor (Beck) & Day-1 mutation check:** Derive tests from the specification *before* implementation; observe the expected failure; then write the minimal production code. After every new passing test, break the covered branch, watch the test fail, then revert.
- **Test public behavior; prefer relational assertions:** Assert observable outputs, state transitions, and side effects. Prefer relations (ordering, conservation, bounds, lossless round-trip) over magic numbers or wall-clock sleeps.
- **Match oracle strength to risk (QuickCheck-style properties):**
  - *Low risk* (pure glue, trivial mapping): example tests covering the 4 quadrants are enough.
  - *Medium risk* (parsers, codecs, state machines, money/authz): add property-based checks (`proptest`, `fast-check`, `Hypothesis`, `go test -fuzz`) for round-trip, idempotence, and invariant preservation.
  - *High risk / no closed-form oracle* (compilers, ranking, DSP, simulations): add differential tests against a simple reference **or** metamorphic relations (permutation, scaling, monotonicity) with explicit tolerances.
  - Always pair property/mutation work with a shrinking or minimized counter-example checked into the suite.
- **$t$-way combinatorial covering arrays:** When a function, CLI, parser, or configuration surface exposes $k \ge 4$ discrete flags/modes (arity $v$), replace 3 ad-hoc hand-picked examples or intractable $v^k$ Cartesian grids with a deterministic pairwise ($t=2$) or 3-way ($t=3$) Covering Array ($O(t v^t \log k)$ cases via `interlinked matrix` or deterministic IPOG) plus explicit invalid-combination tests.
- **Schedule-invariant counter-based PRNGs:** Across parallel test workers, fuzzers, simulations, and data loaders, forbid `seed + worker_id` LCG/MT19937 offsetting (correlated streams) and un-reseeded `fork()` RNG state cloning; derive draws from stateless counter-based keyed PRNGs (`Philox`, `ChaCha`, or `SplitMix` keyed on `(root_seed, logical_item_id)`) so results stay bit-identical regardless of worker count, batch size, or execution order.
- **Real fakes & determinism:** Keep pure logic mock-free. At I/O boundaries prefer in-memory fakes; run the same conformance suite against fake and real backends. Inject clocks, seeds, UUIDs, and temp dirs; forbid `sleep()`, shared mutable globals, and live third-party calls. Subscribe to events *before* issuing requests. Never save-and-restore the developer's clipboard or display.
- **Visual regression (when UI pixels are the contract):** Prefer baseline-free invariants (repeatability, translation invariance) before golden PNGs. Vary one parameter per cell across `1x`/`1.25x`/`1.5x`/`2x` light and dark; keep baselines as ephemeral CI artifacts.
- **4-quadrant coverage + hostile corpus:** Cover happy, boundary/empty, error, and concurrency/idempotency paths. Graduate every crash/parser bug into a permanent hostile-input sweep; keep large corpora out of Git via `corpus.lock`.
- **Dedicated test-cut PRs:** Never delete, skip, or ignore existing tests inside a feature/fix PR.
