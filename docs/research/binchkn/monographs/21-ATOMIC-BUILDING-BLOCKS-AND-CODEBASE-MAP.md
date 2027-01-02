# 21 — Core Building Blocks & Honest Repository Map (Live Snapshot vs. Planned Tree)

← [20 — Research Data Structures & Algorithms](./20-NOVEL-ALGORITHMS-AND-DATA-STRUCTURES.md) · [Index](../INDEX.md) · Next: [22 — Architectural Cohesion & Constitutional Laws →](./22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md)

---

## 1. Five Orthogonal Semantic Building Blocks (`Freeze 0.1 / 0.2`)

1. **Fixed Scalars & Abelian `[Units]`** (`u8..u128`, `i8..i128`, `f32`, `f64`, `[m / s]`, `[aud_cents]`) — checked arithmetic by default, zero runtime unit bytes.
2. **Product & Sum Value Types** (`schema`, `variant`, `state`, `pick` structural projections) — module-opaque fields by default, exhaustive `match`.
3. **Storage Capabilities & Second-Class Borrows** (`val`, `mut`, `iso`, `secret` + non-escaping `in` / `inout` parameter projections).
4. **Explicit Slabs & Generational `Link[T @G]` Pools** (`arena`, `Columnar[T, N]`, `topology` with `mint`, saturating `destroy`, trapping `~>`, and `pool.get` $\to$ `Option`).
5. **Explicit Capabilities & Value Error Unions** (`effect`, `using [...]`, `@tail` / `@isr`, `T ! E`, and `must ... else fail` linear guards).

---

## 2. Repository Map: Live Snapshot Files vs. Planned Roadmap Directories

> **Audit Correction:** `v2.8` listed `prototype/bcast_dual.py` and self-hosted `compiler/*.bck` directories in a single tree without distinguishing live repository files from planned roadmap targets. The map below separates **what exists and runs inside this package today** from **planned `Freeze 0.2+` directories**.

### 2.1 Live Files Present & Tested in This Snapshot (`v2.9`)

```text
binchkn/
├── README.md                          # [LIVE] Project identity, Freeze 0.1 alignment & quickstart
├── AGENTS.md                          # [LIVE] Agent command table & quarantine boundaries
├── LICENSE                            # [LIVE] Apache-2.0
├── bck.toml                           # [LIVE] Workspace manifest, single .bck grammar & profile rules
├── .gitignore & .gitattributes        # [LIVE] LF normalization & cache hygiene
├── .github/workflows/ci.yml           # [LIVE] Runs prototype/bck_ll1.py + unittest suite on push/PR
│
├── checker/                           # [LIVE] Zero-dep #![forbid(unsafe_code)] Rust Freeze 0.2 checker crate
│   ├── Cargo.toml
│   └── src/lib.rs
├── prototype/
│   ├── bck_ll1.py                     # [LIVE] Strict k=1 LL(1) lexer, parser & CLI driver
│   └── bck_sema.py                    # [LIVE] Freeze 0.2 modular semantic checker pass                     # [LIVE] Strict k=1 LL(1) Clean C-Brace lexer, parser, break/continue
│                                      #        loop gate, in/inout/iso/secret gate, .bcki outliner & CLI
├── rosetta/                           # [LIVE] 7 verified Clean C-Brace .bck reference programs:
│   ├── 01_verlet_soa.bck              #   64B Columnar SoA Verlet integrator with [m/s] units
│   ├── 02_ingest_pipeline.bck         #   OCap concurrent pipeline (using [Net, Store, Clock])
│   ├── 03_escrow_typestate.bck        #   Typestate Escrow@Created -> @Funded -> @Released + pick
│   ├── 04_wire_parser.bck             #   Panic-free endian binary wire parser + secret MAC check
│   ├── 05_specs_and_mocks.bck         #   Inline verify laws & deterministic handle...with mocks
│   ├── 06_baremetal_isr.bck           #   @profile(freestanding) @isr + cyclic Link[TaskNode @G]
│   └── 07_scavenge_logs.bck           #   @profile(script) OCap CLI log filter
│
├── tests/
│   ├── test_bck_ll1.py                # [LIVE] 7 LL(1), hole, outline & loop-control unit tests
│   └── test_bck_sema.py               # [LIVE] 16 Freeze 0.2 brand, forgery, borrow, iso & unit tests                # [LIVE] Unit tests covering Rosetta, 6 traps, break/continue, holes
│
└── docs/                              # [LIVE] Chapters 00–22 + INDEX.md + v2.9 PDF + 200-lang CSV:
    ├── INDEX.md
    ├── 00-STATUS-AND-FREEZE-RECONCILIATION.md  ..  23-FREEZE-02-SEMANTIC-CHECKER-PASS.md
    ├── binchkn_v3_0_analytical_report.pdf
    └── data/exploratory_200_census_weights.csv
```

### 2.2 Planned Implementation Directories (Not Yet Created — Phases 1–6)

```text
binchkn/ (Planned Additions)
├── checker/                           # [Phase 1] Full type/unit unifier, 2nd-class borrow & Link[@G] checker
├── backend_c11/                       # [Phase 2] Stage-A boring freestanding C11 code generator & pool runtime
├── std/{core,math,data,sys}/          # [Phase 3] Rings 0–3 freestanding & OCap standard library
└── research/{dst,flow,bcast,native}/  # [Phases 4–6] Post-baseline DST, Lyapunov pass, BCAST & native codegen
```
