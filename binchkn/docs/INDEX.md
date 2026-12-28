# Binchkn (`/bin/chkn`) v3.0 — Freeze 0.1 Reconciled Documentation Library

> *Within Arenas Scavenged* — Master index of the reconciled Binchkn v3.0 specification and research monograph. Explicitly grounded on **`Freeze 0.1` (`SPEC.md`)**, separating live checked mechanisms from specified `Freeze 0.2` laws and long-horizon research goals.

---

## Consolidated Analytical Report & Data

- **[`binchkn_v3_0_analytical_report.pdf`](./binchkn_v3_0_analytical_report.pdf)** — Complete 24-chapter typeset monograph opening with the One-Page Executive Status & `Freeze 0.1` Reconciliation Charter.
- **[`data/exploratory_200_census_weights.csv`](./data/exploratory_200_census_weights.csv)** — Published 200-language exploratory survey table with explicit `unknown_unverified` cells, split general-purpose OCap vs. domain-sandboxed DSL columns, and heuristic popularity weights.

---

## Chapters (`docs/00` – `docs/23`)

### Opening Charter
| Ch. | Title | Scope |
| :-: | :--- | :--- |
| **00** | **[Executive Status, `Freeze 0.1` Reconciliation & Epistemic Ledger](./00-STATUS-AND-FREEZE-RECONCILIATION.md)** | What `Freeze 0.1` + `prototype/bck_ll1.py` implement today, what `v3.0` specifies for `Freeze 0.2`, what remains unbuilt research, which `v2.2`/`v2.8` claims are retracted, and direct rulings on all 9 review questions. |

### Part I — Reconciled `Freeze 0.1 / 0.2` Core Specification (`01`–`08`)
| Ch. | Title | Scope |
| :-: | :--- | :--- |
| **01** | **[Research Foundations & Evidence Matrix](./01-RESEARCH-FOUNDATIONS.md)** | HCI syntax evidence, reference capabilities, Perceus reuse, GhostCell brands, OCap effects, and explicit No-UB / decidability boundaries. |
| **02** | **[Memory, Second-Class Borrows, Generational `Link[T @G]` & Security](./02-MEMORY-AND-SECURITY-LS-UCA.md)** | Second-Class Access-Path Borrow Checker (`in`/`inout` reconciled with `val`/`mut`/`iso`), complete `Link[T @G]` lifecycle (`mint`, saturating `destroy`, trapping `~>`, `pool.get`), narrowed `AND`-mask Spectre-v1 scope, and `secret` rules. |
| **03** | **[Backend Lowering Roadmap: Boring C11 Baseline First](./03-DIRECT-CODEGEN-AND-PERFORMANCE.md)** | Stage-A portable freestanding C11 backend priority vs. Stage-B direct native research hypotheses (`CF=1` ABI, loop fusion, clobber masks, Size-Class dedup). |
| **04** | **[Syntax Bundle Analysis & Reconciled `LL(1)` Grammar](./04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md)** | Single canonical Clean C-Brace `.bck` grammar (`{ ... }`, `//`, `[T]`, `break`/`continue`, `in`/`inout`) proven decidable at $k=1$. |
| **05** | **[Agent Ergonomics (`.bcki` Outlines) & `@profile` Tiers](./05-AGENT-ERGONOMICS-AND-PROFILES.md)** | Expanded `.bcki` contract outlines, `??` holes, `--agent-diag`, and occupying freestanding + `T ! E` + capabilities with caller-provided slabs. |
| **06** | **[Nine-Language Source Comparison (Subword Proxy)](./06-NINE-LANGUAGE-BENCHMARK-STUDY.md)** | Reproducible `BPE_SUBWORD_RE` measurements across Binchkn, C23, C++23, C#, Go, Rust, Zig, Koka, and Python with transparent proxy caveats. |
| **07** | **[Graduation Ledger & Counterfactual Tombstones](./07-GRADUATION-LEDGER-AND-TOMBSTONES.md)** | Honest implementation status tags (`BCK-01..11`) and tombstones ruling out dual parsed frontends, indentation drift, and silent stale `~>` defaults. |
| **08** | **[C-Family Syntax Cost & Single-Parser Decision](./08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md)** | Why Clean C-Brace is the sole parsed grammar and `Flavour C` is restricted to a non-parsed pretty-printer view (`bck view --c-style`). |

### Part II — Census Reconciliation, Dekker Lab Status & 28 Blind Spots (`09`–`13`)
| Ch. | Title | Scope |
| :-: | :--- | :--- |
| **09** | **[Census Reconciliation & Why "Omni-200" Collapses](./09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md)** | Reconciling the Repository Evidenced Census (`4` capability-effect rows, unknowns kept `unknown`) with the published 200-language survey CSV + 7 feature-collision theorems. |
| **10** | **[Consensus, Omni-200, Candid Dekker Lab Status & Binchkn](./10-DEKKER-BINCHKN-OMNI-AND-THE-MISSING-HORIZON.md)** | Accurate status of the Dekker experimental compiler lab (incomplete Core, Stage-1 lag, handle-forgery gap) and how Binchkn's `Link[T @G]` law prevents handle forgery. |
| **11** | **[The Legacy Inertia Gap, Pareto Core & Regret Ledger](./11-POPULARITY-WEIGHTS-PARETO-CORE-AND-PAIN-POINTS.md)** | Order-of-magnitude inertia trends from published heuristic weights, the 80/20 Vital Core, and major-language footgun responses. |
| **12** | **[The 28 Blind Spots Partitioned by Enforcement Layer](./12-TWENTY-EIGHT-BLIND-SPOTS-AND-UNIFICATION.md)** | Honest 3-tier split into **8 Core Language Laws**, **11 Standard-Library / OS Contracts**, and **9 Post-Baseline Research Passes & Tools**. |
| **13** | **[Five Long-Horizon Frontier Theories & Candidate Algorithms](./13-FRONTIER-THEORIES-PARADIGMS-AND-ALGORITHMS.md)** | Falsifiable studies and opt-in pass designs (`MinEntropyConeSlice`, `GeodesicTileSynthesizer`, `ComposeDiachronicLens`, `CheckLyapunovFlow`, `CausalDisambiguateCEGIS`). |

### Part III — Signatures, Research IR, Roadmap, 5-Ring Stdlib & Constitutional Laws (`14`–`23`)
| Ch. | Title | Scope |
| :-: | :--- | :--- |
| **14** | **[Second-Class `in`/`inout` Borrows, Compression & Read Views](./14-DUAL-FLAVOUR-COGNITIVE-COMPRESSION.md)** | Teaching second-class access-path borrows, signature compression with mandatory `.bcki` expansion, and non-parsed C-style views. |
| **15** | **[`BCAST` 128-Bit RVSDG Research IR (Stage-B Design)](./15-BCAST-128BIT-RVSDG-ALGEBRA.md)** | Proposed 16-byte/node structured RVSDG algebra reconciled with trapping `LINK_TRAP_OP` (`~>`) and `LINK_OPT_GET` (`pool.get`). |
| **16** | **[Master Implementation Plan (Checker + C11 First)](./16-MASTER-IMPLEMENTATION-PLAN.md)** | Job 1 = `Freeze 0.2` semantic checker + Stage-A freestanding C11 backend; research IR/native/DST/CEGIS cleanly staged later. |
| **17** | **[Complete Theoretical Map & Reconciled 12-Hole Audit](./17-COMPLETE-THEORETICAL-MAP-AND-GAP-AUDIT.md)** | 6-layer map and formal answers to ABA retirement, `@G` pool outliving, fallible allocation, closures, DMA pinning, `break`/`continue`, CT ISA corpus, and `morph` residuals. |
| **18** | **[Canonical Clean C-Brace Syntax Guide & C-View Mapping](./18-COMPREHENSIVE-DUAL-SYNTAX-GUIDE.md)** | 100% consistent `{ ... }` + `//` `.bck` construct reference alongside one-way `bck view --c-style` output. |
| **19** | **[5-Ring Standard Library Audit & Freestanding/OS Spec](./19-STANDARD-LIBRARY-AUDIT-AND-DUAL-SPEC.md)** | MMU-free Rings `0`–`2` with fallible slabs, Ring `3` real-`fsync` durability typestates & branded clocks, and safe `extern "C"` boundary laws. |
| **20** | **[Candidate Language-Aligned Data Structures & Algorithms](./20-NOVEL-ALGORITHMS-AND-DATA-STRUCTURES.md)** | Research designs separating sealed `SWCG` wavefront graphs from mutable generational `Link[T @G]` pools, scratch D&C, and residual `BPlusSlab`. |
| **21** | **[Core Building Blocks & Honest Live-vs-Planned Repo Map](./21-ATOMIC-BUILDING-BLOCKS-AND-CODEBASE-MAP.md)** | 5 orthogonal atoms + exact split between live tested files in this package (`prototype/bck_ll1.py`) and planned future directories. |
| **22** | **[Architectural Cohesion & Twelve Constitutional Laws](./22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md)** | Twelve reconciled governance laws enforcing single-surface `LL(1)`, No-UB, generational `Link[T @G]`, expanded `.bcki` outlines, and epistemic candor. |

| **23** | **[`Freeze 0.2` Modular Semantic Checker Pass](./23-FREEZE-02-SEMANTIC-CHECKER-PASS.md)** | Executable 3-pass Python (`prototype/bck_sema.py`) and `#![forbid(unsafe_code)]` Rust (`checker/`) implementations enforcing `E_LINK_FORGERY`, `E_BRAND_ESCAPE`, `E_BRAND_MISMATCH`, `E_SECOND_CLASS_ESCAPE`, `E_ALIAS_OVERLAP`, `E_USE_AFTER_MOVE`, `E_UNIT_MISMATCH`, and `E_CAP_ESCALATION`. |
