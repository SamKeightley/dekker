# Binchkn (`/bin/chkn`) v3.0 — Complete `Freeze 0.1` Reconciled & `Freeze 0.2` Unification Archive

> **Status:** Complete, authoritative read-only reference archive of **Binchkn Edition v3.0 (`Freeze 0.1` Reconciled + `Freeze 0.2` Modular Semantic Checker)** for the Binchkn-into-Dekker unification.
> **Governance:** [`docs/decisions/0002-unify-binchkn-into-dekker.md`](../../decisions/0002-unify-binchkn-into-dekker.md) · **Master Index:** [`INDEX.md`](./INDEX.md) · **Conformance Corpus:** [`tests/conformance/binchkn/INDEX.md`](../../../tests/conformance/binchkn/INDEX.md).

This directory preserves the complete Binchkn v3.0 specification, `k = 1` `LL(1)` Clean C-Brace grammar, deferred-feature ledger, all 24 reconciled architectural monographs (`00`–`23`), typeset analytical PDF, reconciled 200-language census dataset, distilled research synthesis notes (`01`–`08`), `Freeze 0.2` modular semantic checker specification and paper typecheck derivations, and v3.0 Rosetta `.bck` programs. Dekker remains the authoritative implementation codebase; documents here serve as the normative design baseline and parity reference across unification phases `U0`–`U6`.

---

## 1. Key Architectural Foundations in Binchkn v3.0 (`Freeze 0.1` + `Freeze 0.2`)

1. **Executable `Freeze 0.2` Modular Semantic Checker Pass ([`monographs/23-FREEZE-02-SEMANTIC-CHECKER-PASS.md`](./monographs/23-FREEZE-02-SEMANTIC-CHECKER-PASS.md) & [`typechecks/FREEZE-02-CHECKER-SPEC.md`](./typechecks/FREEZE-02-CHECKER-SPEC.md)):**
   - Advances Binchkn from `Freeze 0.1` syntax/shallow-gate checking ([`trials/binchkn/prototype/bck_ll1.py`](../../../trials/binchkn/prototype/bck_ll1.py)) to an executable 3-pass modular semantic checker delivered in zero-dependency Python 3 ([`trials/binchkn/prototype/bck_sema.py`](../../../trials/binchkn/prototype/bck_sema.py), `23 / 23` unit tests passing) and `#![forbid(unsafe_code)]` Rust (`checker/src/lib.rs`).
   - Formalizes and enforces ten `Freeze 0.2` static diagnostics: `E_LINK_FORGERY`, `E_BRAND_ESCAPE`, `E_BRAND_MISMATCH`, `E_DEAD_POOL_DEREF`, `E_SECOND_CLASS_ESCAPE`, `E_ALIAS_OVERLAP`, `E_IMMUT_MUTATION`, `E_USE_AFTER_MOVE`, `E_UNIT_MISMATCH`, and `E_CAP_ESCALATION`.
2. **Four-Tier Epistemic Status Ledger ([`monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md`](./monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md) & [`monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](./monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)):**
   - Partitioned strictly into: **(Tier 1)** Live & tested today (`Freeze 0.1` `LL(1)` + `Freeze 0.2` semantic checker); **(Tier 2)** Specified normative paper laws ready for Stage-A C11 lowering; **(Tier 3)** Long-horizon unbuilt research hypotheses (`16-byte BCAST`, `CF=1` ABI, CT ISA whitelist, `morph`, DST, CEGIS); **(Tier 4)** Retracted or narrowed `v2.2`/`v2.8` overclaims.
3. **Saturating `u32::MAX` / `u16::MAX` Tombstone Retirement on `Link[T @G]` ([`monographs/02-MEMORY-AND-SECURITY-LS-UCA.md`](./monographs/02-MEMORY-AND-SECURITY-LS-UCA.md) & [`monographs/17-COMPLETE-THEORETICAL-MAP-AND-GAP-AUDIT.md`](./monographs/17-COMPLETE-THEORETICAL-MAP-AND-GAP-AUDIT.md)):**
   - `Link[T @G]` packs `(slot: u32, gen: u32)` with `gen >= 1` (`0` reserved for zero-byte `Option` niche; `Link32[T @G]` packs `(u16, u16)` on bounded freestanding pools).
   - When `pool.destroy(h)` increments `pool.gens[slot]` to `u32::MAX` (or `u16::MAX`), the slot is **permanently tombstoned** and never returned to the free list—eliminating generation wrap-around ABA completely.
   - `h ~> field` traps deterministically on stale generation; recoverable lookup uses `pool.get(h) -> Option[in T]`. Non-generational `Coord32` (`slot & CAPACITY_MASK`) is restricted strictly to append-only `SealedPool[T, Cap2K]` slabs lacking `destroy`.
4. **Rank-2 Existential `@G` Skolem Lexical Depth Law (`E_BRAND_ESCAPE` & `E_BRAND_MISMATCH`):**
   - Opening `topology pool of Node { ... }` at block depth $d_{\text{pool}}$ binds fresh skolem brand $\widehat{G}_{\text{pool}}$ with $\Delta(\widehat{G}_{\text{pool}}) = d_{\text{pool}}$. Any return ($d_{\text{target}} = 0$) or outer assignment ($d_{\text{target}} < d_{\text{pool}}$) of a type mentioning $\widehat{G}_{\text{pool}}$ fails closed with `E_BRAND_ESCAPE`; mixing handles across `pool_a` and `pool_b` fails with `E_BRAND_MISMATCH`; integer-to-handle casts fail with `E_LINK_FORGERY`.
5. **Formal Prefix-Overlap `E_ALIAS_OVERLAP` Judgment & Second-Class Borrow Confinement (`E_SECOND_CLASS_ESCAPE`):**
   - Reconciles `in` (default shared borrow) and `inout` (`mut` exclusive place borrow) with `val` / `mut` / `iso` ([`monographs/02`](./monographs/02-MEMORY-AND-SECURITY-LS-UCA.md), [`monographs/14`](./monographs/14-DUAL-FLAVOUR-COGNITIVE-COMPRESSION.md), [`monographs/23`](./monographs/23-FREEZE-02-SEMANTIC-CHECKER-PASS.md)).
   - Forbids storing `in`/`inout` in structs, variants, type arguments, or return types (`E_SECOND_CLASS_ESCAPE`), eliminating first-class `'a` lifetime annotations, and enforces pairwise access-path disjointness at call sites.
6. **Stage-A Freestanding C11 Baseline Before Stage-B `BCAST` / `CF=1` Discipline ([`monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](./monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md) & [`monographs/16-MASTER-IMPLEMENTATION-PLAN.md`](./monographs/16-MASTER-IMPLEMENTATION-PLAN.md)):**
   - Sequences portable freestanding C11 codegen (tagged-struct `T ! E`, `restrict` pointers proven by `in`/`inout` disjointness, `alignas(64)` `Columnar` slabs, `const BckEffectVTable*` `@tail` capabilities) ahead of Stage-B 16-byte `BCAST` RVSDG lowering and `CF=1` Carry-Flag machine ABI experiments.
7. **Typeset v3.0 Analytical Monograph PDF & Reconciled 200-Language Census ([`binchkn_v3_0_analytical_report.pdf`](./binchkn_v3_0_analytical_report.pdf) & [`data/`](./data/exploratory_200_census_weights.csv)):**
   - Preserves the byte-exact 24-chapter typeset PDF (`518,470` bytes, SHA-256 `fa9904097717889b131c9c6e031a3804460a30ab907d83e0a008a24b28ebb76f`) alongside the evidenced repository census ([`data/census.csv`](./data/census.csv)) and reconciled 200-language exploratory survey ([`data/exploratory_200_census_weights.csv`](./data/exploratory_200_census_weights.csv)).

---

## 2. Normative Specification & Grammar (`Freeze 0.1`)

| File | Description |
| :--- | :--- |
| [`INDEX.md`](./INDEX.md) | Master Binchkn v3.0 documentation library index covering all 24 chapters (`00`–`23`) and companion suites |
| [`binchkn_v3_0_analytical_report.pdf`](./binchkn_v3_0_analytical_report.pdf) | Typeset 24-chapter v3.0 analytical report (`518,470` bytes, `SHA-256: fa9904097717889b131c9c6e031a3804460a30ab907d83e0a008a24b28ebb76f`) |
| [`SPEC.md`](./SPEC.md) | Binchkn core specification, Freeze 0.1 (top-level index and authority rules) |
| [`DEFERRED.md`](./DEFERRED.md) | Features intentionally deferred out of Freeze 0.1 |
| [`grammar/binchkn.ebnf`](./grammar/binchkn.ebnf) | Authoritative `k = 1` `LL(1)` EBNF grammar for Freeze 0.1 |

### Specification Chapters (`spec/01..11`)

| File | Chapter |
| :--- | :--- |
| [`spec/01-lexicon.md`](./spec/01-lexicon.md) | 01 — Lexicon |
| [`spec/02-grammar.md`](./spec/02-grammar.md) | 02 — Grammar notes |
| [`spec/03-modules-profiles.md`](./spec/03-modules-profiles.md) | 03 — Modules, names, and profiles |
| [`spec/04-types.md`](./spec/04-types.md) | 04 — Types |
| [`spec/05-places-ownership.md`](./spec/05-places-ownership.md) | 05 — Places and ownership |
| [`spec/06-control-errors.md`](./spec/06-control-errors.md) | 06 — Control flow and errors |
| [`spec/07-memory.md`](./spec/07-memory.md) | 07 — Memory |
| [`spec/08-capabilities-secrets.md`](./spec/08-capabilities-secrets.md) | 08 — Capabilities and secrets |
| [`spec/09-runtime-ffi.md`](./spec/09-runtime-ffi.md) | 09 — Runtime, prelude, and FFI |
| [`spec/10-diagnostics.md`](./spec/10-diagnostics.md) | 10 — Diagnostics |
| [`spec/11-semantics.md`](./spec/11-semantics.md) | 11 — Semantics |

---

## 3. Complete v3.0 Architectural Monographs (`monographs/00`–`23`)

| Ch. | File | Scope & Focus |
| :-: | :--- | :--- |
| `00a` | [`monographs/00-FREEZE-RECONCILIATION.md`](./monographs/00-FREEZE-RECONCILIATION.md) | Freeze 0.1 authority contract vs. the v2.2 research record |
| `00b` | [`monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md`](./monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md) | Executive Status, Freeze 0.1/0.2 Reconciliation, 4-Tier Epistemic Ledger & 9 Rulings |
| `01` | [`monographs/01-RESEARCH-FOUNDATIONS.md`](./monographs/01-RESEARCH-FOUNDATIONS.md) | HCI syntax evidence, reference capabilities, Perceus reuse, GhostCell brands, OCap effects & No-UB boundaries |
| `02` | [`monographs/02-MEMORY-AND-SECURITY-LS-UCA.md`](./monographs/02-MEMORY-AND-SECURITY-LS-UCA.md) | Second-Class `in`/`inout` borrows, generational `Link[T @G]` saturating `u32::MAX` retirement & `secret` rules |
| `03` | [`monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](./monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md) | Stage-A portable freestanding C11 backend priority before Stage-B native/`CF=1` lowering |
| `04` | [`monographs/04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md`](./monographs/04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md) | Single canonical Clean C-Brace `.bck` grammar proven decidable at $k = 1$ `LL(1)` |
| `05` | [`monographs/05-AGENT-ERGONOMICS-AND-PROFILES.md`](./monographs/05-AGENT-ERGONOMICS-AND-PROFILES.md) | Expanded `.bcki` contract outlines, `??` JSON holes, `--agent-diag`, and `@profile` tiers |
| `06` | [`monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md`](./monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md) | Reproducible `BPE_SUBWORD_RE` 9-language source comparison across Binchkn, C23, C++23, C#, Go, Rust, Zig, Koka & Python |
| `07` | [`monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](./monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md) | Four objective v3.0 graduation gates, mechanism scorecard (`BCK-01..11`) & counterfactual tombstones |
| `08` | [`monographs/08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md`](./monographs/08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md) | Single-parser Clean C-Brace decision; `Flavour C` restricted to read-only `bck view --c-style` |
| `09` | [`monographs/09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md`](./monographs/09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md) | Evidenced repository census vs. 200-language survey reconciliation + 7 feature-collision theorems |
| `10` | [`monographs/10-DEKKER-BINCHKN-OMNI-AND-THE-MISSING-HORIZON.md`](./monographs/10-DEKKER-BINCHKN-OMNI-AND-THE-MISSING-HORIZON.md) | Consensus designs, Omni-200, Dekker lab status & unforgeable `Link[T @G]` handle soundness |
| `11` | [`monographs/11-POPULARITY-WEIGHTS-PARETO-CORE-AND-PAIN-POINTS.md`](./monographs/11-POPULARITY-WEIGHTS-PARETO-CORE-AND-PAIN-POINTS.md) | Heuristic popularity weights, legacy inertia gap, 80/20 Vital Core & Regret Ledger |
| `12` | [`monographs/12-TWENTY-EIGHT-BLIND-SPOTS-AND-UNIFICATION.md`](./monographs/12-TWENTY-EIGHT-BLIND-SPOTS-AND-UNIFICATION.md) | 28 systemic blind spots partitioned into 8 Core Laws, 11 Stdlib Contracts & 9 Research Tools |
| `13` | [`monographs/13-FRONTIER-THEORIES-PARADIGMS-AND-ALGORITHMS.md`](./monographs/13-FRONTIER-THEORIES-PARADIGMS-AND-ALGORITHMS.md) | Five opt-in frontier research theories & candidate algorithms (cone slicing, tiling, diachronic lenses, Lyapunov, CEGIS) |
| `14` | [`monographs/14-DUAL-FLAVOUR-COGNITIVE-COMPRESSION.md`](./monographs/14-DUAL-FLAVOUR-COGNITIVE-COMPRESSION.md) | Teaching `in`/`inout` borrows, ceiling compression & mandatory `.bcki` authority/brand expansion |
| `15` | [`monographs/15-BCAST-128BIT-RVSDG-ALGEBRA.md`](./monographs/15-BCAST-128BIT-RVSDG-ALGEBRA.md) | Stage-B 16-byte `BCAST` RVSDG structured IR algebra reconciled with generational `Link[T @G]` |
| `16` | [`monographs/16-MASTER-IMPLEMENTATION-PLAN.md`](./monographs/16-MASTER-IMPLEMENTATION-PLAN.md) | Phases 0–6 roadmap sequencing `Freeze 0.2` semantic checker + Stage-A freestanding C11 first |
| `17` | [`monographs/17-COMPLETE-THEORETICAL-MAP-AND-GAP-AUDIT.md`](./monographs/17-COMPLETE-THEORETICAL-MAP-AND-GAP-AUDIT.md) | 6-layer theoretical map & formal 12-hole adversarial gap audit |
| `18` | [`monographs/18-COMPREHENSIVE-DUAL-SYNTAX-GUIDE.md`](./monographs/18-COMPREHENSIVE-DUAL-SYNTAX-GUIDE.md) | Canonical Clean C-Brace `.bck` construct reference alongside one-way `bck view --c-style` mapping |
| `19` | [`monographs/19-STANDARD-LIBRARY-AUDIT-AND-DUAL-SPEC.md`](./monographs/19-STANDARD-LIBRARY-AUDIT-AND-DUAL-SPEC.md) | 5-Ring OS/MMU/heap-free freestanding & hosted `bck.*` standard library specification |
| `20` | [`monographs/20-NOVEL-ALGORITHMS-AND-DATA-STRUCTURES.md`](./monographs/20-NOVEL-ALGORITHMS-AND-DATA-STRUCTURES.md) | Sealed `SWCG` wavefront graphs vs. mutable `Link[T @G]` pools, scratch D&C & residual `BPlusSlab` |
| `21` | [`monographs/21-ATOMIC-BUILDING-BLOCKS-AND-CODEBASE-MAP.md`](./monographs/21-ATOMIC-BUILDING-BLOCKS-AND-CODEBASE-MAP.md) | Five orthogonal language atoms & candid live-vs-planned repository map |
| `22` | [`monographs/22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md`](./monographs/22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md) | Twelve Reconciled Constitutional Laws governing grammar, No-UB, `Link[T @G]`, `.bcki` & epistemic candor |
| `23` | [`monographs/23-FREEZE-02-SEMANTIC-CHECKER-PASS.md`](./monographs/23-FREEZE-02-SEMANTIC-CHECKER-PASS.md) | Executable 3-pass `Freeze 0.2` Python & `#![forbid(unsafe_code)]` Rust modular semantic checker |

---

## 4. `Freeze 0.2` Checker Spec, Typechecks, Research Notes, Census Data & Rosetta Suites

### Semantic Checker Spec & Paper Typecheck Derivations (`typechecks/`)

- [`typechecks/FREEZE-02-CHECKER-SPEC.md`](./typechecks/FREEZE-02-CHECKER-SPEC.md) — Formal 16-code `Freeze 0.1` + `Freeze 0.2` diagnostic matrix and Rust `ModuleIr` verification rules
- [`typechecks/README.md`](./typechecks/README.md) — Paper typechecks index:
  - [`typechecks/w0_runqueue.md`](./typechecks/w0_runqueue.md) — Bare-metal `@G` topology pool & `@isr` handler (`w0_runqueue.bck`)
  - [`typechecks/w1_verlet.md`](./typechecks/w1_verlet.md) — SIMD SoA Verlet integration & Abelian units (`w1_verlet.bck`)
  - [`typechecks/w2_packet.md`](./typechecks/w2_packet.md) — Wire packet parser & `secret` MAC check (`w2_packet.bck`)
  - [`typechecks/w3_escrow.md`](./typechecks/w3_escrow.md) — Linear typestate financial escrow (`w3_escrow.bck`)
  - [`typechecks/w4_cli.md`](./typechecks/w4_cli.md) — Sandboxed `@profile(script)` CLI (`w4_cli.bck`)
  - [`typechecks/negative.md`](./typechecks/negative.md) — Negative diagnostic rejection derivations

### Distilled Research Synthesis Notes (`research-notes/01..08`)

- [`research-notes/README.md`](./research-notes/README.md) — Synthesis notes overview and authority boundary:
  - [`research-notes/01-CONVERSATION-RECORD.md`](./research-notes/01-CONVERSATION-RECORD.md) — Architectural dialogue & stance decisions
  - [`research-notes/02-DEKKER-AND-BINCHKN-IDEA-TRANSFER.md`](./research-notes/02-DEKKER-AND-BINCHKN-IDEA-TRANSFER.md) — Bidirectional Dekker/Binchkn idea transfer
  - [`research-notes/03-MEMORY-MODELS.md`](./research-notes/03-MEMORY-MODELS.md) — Guard-paged SoA regions vs. branded generational pools
  - [`research-notes/04-THEORY-SYNTHESIS.md`](./research-notes/04-THEORY-SYNTHESIS.md) — Unified theory synthesis & syntax verdict
  - [`research-notes/05-LANGUAGE-FEATURE-CENSUS.md`](./research-notes/05-LANGUAGE-FEATURE-CENSUS.md) — 200-language census methodology & counts
  - [`research-notes/06-GAP-ANALYSIS.md`](./research-notes/06-GAP-ANALYSIS.md) — Gap analysis across Binchkn, Dekker & the field
  - [`research-notes/07-IDEA-SEEDS.md`](./research-notes/07-IDEA-SEEDS.md) — Data-backed design prompts from census co-occurrences
  - [`research-notes/08-GOALS-AND-MOUNTAINS.md`](./research-notes/08-GOALS-AND-MOUNTAINS.md) — Long-horizon numeric ambitions & verification climbs

### Reconciled 200-Language Census Dataset (`data/`)

- [`data/exploratory_200_census_weights.csv`](./data/exploratory_200_census_weights.csv) — Reconciled 200-language exploratory survey with explicit `unknown_unverified` cells & heuristic popularity weights
- [`data/census.csv`](./data/census.csv) & [`data/census-sources.csv`](./data/census-sources.csv) — Authoritative Repository Evidenced Census and primary-source citation sidecar
- [`data/census-tally.json`](./data/census-tally.json), [`data/census-build-summary.json`](./data/census-build-summary.json), [`data/coverage-report.json`](./data/coverage-report.json), [`data/idea-stats.json`](./data/idea-stats.json), [`data/list-meta.json`](./data/list-meta.json) — Reproducible census tallies and cluster statistics
- [`data/tiobe-2026-12.csv`](./data/tiobe-2026-12.csv), [`data/tiobe-2026-12.json`](./data/tiobe-2026-12.json), [`data/newest-100.csv`](./data/newest-100.csv), [`data/newest-100.json`](./data/newest-100.json) — Source cohort snapshots

### Rosetta v3.0 (`rosetta-v3/`) & Conformance Corpus (`tests/conformance/binchkn/`)

- **v3.0 `Freeze 0.2` Rosetta Suite ([`rosetta-v3/README.md`](./rosetta-v3/README.md)):**
  - [`rosetta-v3/01_verlet_soa.bck`](./rosetta-v3/01_verlet_soa.bck) · [`rosetta-v3/02_ingest_pipeline.bck`](./rosetta-v3/02_ingest_pipeline.bck) · [`rosetta-v3/03_escrow_typestate.bck`](./rosetta-v3/03_escrow_typestate.bck) · [`rosetta-v3/04_wire_parser.bck`](./rosetta-v3/04_wire_parser.bck) · [`rosetta-v3/05_specs_and_mocks.bck`](./rosetta-v3/05_specs_and_mocks.bck) · [`rosetta-v3/06_baremetal_isr.bck`](./rosetta-v3/06_baremetal_isr.bck) · [`rosetta-v3/07_scavenge_logs.bck`](./rosetta-v3/07_scavenge_logs.bck)
- **Freeze 0.1 Conformance Corpus ([`tests/conformance/binchkn/INDEX.md`](../../../tests/conformance/binchkn/INDEX.md)):**
  - [`tests/conformance/binchkn/rosetta/`](../../../tests/conformance/binchkn/rosetta/) — 7 stripped `Freeze 0.1` Rosetta baseline programs (`01_verlet_soa.bck` .. `07_scavenge_logs.bck`)
  - [`tests/conformance/binchkn/positive/`](../../../tests/conformance/binchkn/positive/) — 5 positive conformance workloads (`w0_runqueue.bck` .. `w4_cli.bck`)
  - [`tests/conformance/binchkn/negative/`](../../../tests/conformance/binchkn/negative/) — 21 negative diagnostic traps (`e_*.bck`)
