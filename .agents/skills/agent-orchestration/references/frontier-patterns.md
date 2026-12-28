# Frontier Patterns

Use these on high-assurance or critical subsystems after the fan-out gate in `SKILL.md` is satisfied. Everyday Tier 2/3 work stays on `plan-and-verify`.

## Clean-Room Blind Test vs. Implementation

One pass authors the spec and adversarial tests without seeing the implementation. A separate pass implements strictly from the spec and receives only pass/fail output, never internal test assertions. This blocks tautological tests that mirror the code under test.

## Clean-Room Specifier / Builder Split

When reimplementing behavior from an external, proprietary, or copyleft (`GPL`/`LGPL`/`AGPL`) system:

- **Specifier** may study the reference or black-box behavior, then writes a behavioral spec with protected expression stripped (no copied code, naming layouts, control-flow quirks, assets, or verbatim wording).
- **Builder** authors an independent, idiomatic implementation strictly from that spec.

## Differential Reference Oracle

Implement critical math, crypto, codecs, or consensus twice: a tiny, obviously correct reference model and the optimized production path. Fuzz a large input set and require bit-exact equivalence.

## Mutation-Guided Convergence

Point to the `mutation-tdd` pack skill when installed. Feed surviving mutants to an isolated test-hardening pass that forbids production edits until no real survivors remain.

## Seeded DST / Chaos Loop

Drive networking, concurrency, or storage under a seeded deterministic simulator. Pass any failing seed plus the minimal event trace to the fixing pass for one-shot reproduction.

## Blind Falsification-Dominant Consensus

Correlated agents with pairwise error correlation $\bar{\rho}$ yield only $n_{\text{eff}} = \frac{n}{1 + (n-1)\bar{\rho}}$ independent checks—open group debate induces conformity cascades that erase minority truths. Run parallel verifiers completely blind to peer verdicts prior to fan-in, and aggregate by **falsification dominance**: **1 executable counterexample or reproduction witness overrides $N$ correlated `PASS` votes**, whereas witness-free speculation cannot veto a deterministic proof.

## Inbound/Outbound Low-Trust Taint Quarantine

Run shards that parse or triage untrusted external inputs (issues, PR comments, scraped web/docs, third-party fixtures) inside credential-free, read-restricted sandboxes and stamp all emitted artifacts `quarantined`. Block `quarantined` outputs from reaching trusted source paths, control-plane rules, or outbound network sinks until cleared by a deterministic schema/policy gate or explicit human promotion.
