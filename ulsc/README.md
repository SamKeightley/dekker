# ULSC — Unified Logic Separation Core

> **Unified multi-skin semantic core, recursive silicon proof condenser (`ULSC = Condense(ULSC &* ULSC)`), and zero-dependency `#![forbid(unsafe_code)]` Rust compiler workspace.**

**ULSC** decouples human surface syntax—preserving 30–40 years of C#/C++, Python, Rust/ML, and ISO C muscle memory—from a canonical 16-byte Regionalized Value-State Dependence Graph (RVSDG) and a bottom-up Stratum-0 silicon proof condenser.

---

## The Four Simultaneous Meanings of `ULSC`

| Reading Layer | Formal Expansion | Domain Governed | Workspace Implementation |
| :--- | :--- | :--- | :--- |
| **1. Architectural Spine** | **U**nified **L**ogic **S**eparation **C**ore | Multi-skin semantic core separating human syntax from canonical meaning | `crates/ulsc-core` (`UlscNode`, `UlscArena`, 3-plane `BCAST`) |
| **2. Recursive Fixed-Point Law** | **U**LSC **L**ocally **S**eparates & **C**ondenses | Compositional proof induction (`ULSC = Condense(ULSC &* ULSC)`) from 1 opcode up to whole modules | `UlscCapsule::compose(lhs, rhs)` associative 64-byte monoid |
| **3. Primordial Silicon Calculus** | **U**pward-**L**ifted **S**ilicon **C**alculus | Stratum-0 ISA bit-vector & status-wire droplets bubbling upward into Skin `-1` Assembly and Core ops | `isa/x86_64_core.ulsc` & `crates/ulsc-condense` |
| **4. Memory Topology** | **U**nboxed **L**aminar **S**trata **C**ore | Zero-GC, zero-lifetime-sigil (`'a`) deterministic memory strata (`S0..S3`) & masked coordinates | `crates/ulsc-infer` (`S0LoopScratch` .. `S3ColumnarPool`) |

---

## Vertical Stack Architecture

```text
  [.bck LL(1)]   [.dek / .dk C#]   [.pyk Pythonic]   [.rsk Rust/ML]   [.c ISO C11/C23]
        \               \                 |                 /                /
        +---------------+-----------------+-----------------+----------------+
                                          |
                           Bidirectional Lenses (`ulsc-lens`)
                           + `.ulsci` Markov Contract Cones
                                          |
                                          v
        +--------------------------------------------------------------------+
        |  PLANE-0 UNIFIED LOGIC SEPARATION CORE (`ulsc-core`)               |
        |  - 16B `UlscNode` Structured RVSDG (4 nodes / 64B L1d cache line)  |
        |  - `WordVec` Casing-Neutral Symbols & Abelian `UnitVec` Types      |
        |  - 5-Pass Capability & S0..S3 Stratum Inference (`ulsc-infer`)     |
        |  - Disjoint Access-Path & QF_LIA Dominator (`ulsc-verify`)         |
        |  - 7 Orthogonal PolicySwitches (`portable` <-> `roofline`)         |
        +--------------------------------------------------------------------+
                                          |
                    +---------------------+---------------------+
                    v                                           v
        `ulsc-codegen-c23` (Oracle)                 `ulsc-codegen-native` + `ulsc-condense`
        Freestanding ISO C11/C23                    Direct x86-64 Bytes + 64B `UlscCapsule`
        ASan / UBSan Parity Baseline                Skin `-1` Assembly Lens + 480B `ELF64`
```

---

## Workspace Crates (`#![forbid(unsafe_code)]`, Zero External Dependencies)

| Crate | Responsibility |
| :--- | :--- |
| `crates/ulsc-core` | 16-byte `UlscNode` RVSDG arena, `WordVec` symbol interner, Abelian `UnitVec` type interner, 256-bit ARX `MerkleHasher`, 3-plane `BCAST` wire codec, 4-tier Red-Green cache digests, and 7 bifurcated `PolicySwitches`. |
| `crates/ulsc-condense` | Stateless `k=1 LL(1)` `.ulsc` silicon catalog parser (`isa/x86_64_core.ulsc` & `isa/aarch64_core.ulsc`), typed `AlgebraicSoup` CHAM droplet-bubbling & wire-cancellation engine (`bubble`), 10-family `LogicalPrimitive` crystallizer, and associative 64-byte `UlscCapsule` monoid. |
| `crates/ulsc-infer` | 5-pass modular whole-function inference solving QTT multiplicities (`0, 1, omega`), reference capabilities (`tag < val < mut < iso`), and 4 laminar escape strata (`S0..S3`). |
| `crates/ulsc-verify` | Pairwise disjoint syntactic access-path verifier (`in`/`inout`) and `QF_LIA` difference-bound `MustGuard` dominator bounds-check elider. |
| `crates/ulsc-lens` | Bidirectional surface projections across Skin `-1` (`.ulsc` Assembly/Physics + cancelled wires & bubbled primitives), Skin `0` (`.bck` `k=1 LL(1)`), `.dek` (C#/C++), `.pyk` (Pythonic), `.rsk` (Rust/ML), and `.ulsci` Markov Contract Cones (`-61.7%` to `-66.1%` context tokens). |
| `crates/ulsc-c11` | ISO C11/C23 surface docking (`ulsc cc`, Skin 4) mapping `restrict` pointers to Separation-Logic capabilities and eliding bounded signed-overflow traps (`U5`). |
| `crates/ulsc-codegen-c23` | Dual-mode freestanding ISO C11/C23 backend emitting both `portable_baseline` and `bare_metal_roofline` ABI profiles from one Plane-0 graph. |
| `crates/ulsc-codegen-native` | Dual-ISA (`x86-64` & `ARM64` A64) direct machine-byte encoders (`CF=1`/`C=1` Carry-Flag zero-unwind error ABI), Plane-0 `UlscArena` synthesis bridge (`lift`), and zero-linker standalone `ELF64` builders. |
| `crates/ulsc-cli` | Unified `ulsc` CLI exercising Skin `-1` assembly projection, `.ulsci` Markov cones, `QF_LIA` dominator elision, and dual-mode C23 lowering. |

---

## Quickstart & Verification

```bash
# Build and run all unit tests across all 9 workspace crates
cargo test --workspace

# Enforce strict zero-warning Clippy (all + pedantic)
cargo clippy --workspace --all-targets -- -D warnings

# Run the ULSC CLI demonstration (Skin -1 + ELF64 + .ulsci cone + dual C23 modes)
cargo run -p ulsc-cli

# Run the formal .ulsc LL(1) grammar & recursive 64B UlscCapsule monoid verifier
python3 scripts/ulsc_verifier_suite.py
```

---

## Specification & Research Library

- **Core Specifications (`01`–`16`):** [`docs/specs/`](./docs/specs/) — Full progression from minimal orthogonal primitives (`01`), storage/VCS (`02`), multi-skin lowering (`03`), bidirectional lens laws (`04`), 3-plane `BCAST` hashing (`05`), transcompiler prototype (`06`), 5-pass capability/stratum inference (`07`), Rust workspace architecture (`08`), 7 bifurcated `PolicySwitches` (`09`), 4-skin lenses & `.ulsci` Markov cones (`10`), dual-mode C23 benchmarks (`11`), direct x86-64 / `ELF64` emission (`12`), ULSC Master Charter & `.ulsc` EBNF Grammar (`13`), ISO C11/C23 surface docking (`14`), ARM64 silicon axiom catalog & dual-ISA `ELF64` (`15`), to **Algebraic Silicon Droplet Bubbling & Constructible Logical Primitives (`16`)**.
- **Research Monographs:** [`docs/research/`](./docs/research/) — Comparative compiler architecture audit, ISO C11/C23 CompCert `(BlockId, Offset)` provenance bridge, and Stratum-0 CHAM silicon proof-soup theory.
- **Executable Milestone Suites:** [`prototypes/`](./prototypes/) & [`scripts/ulsc_verifier_suite.py`](./scripts/ulsc_verifier_suite.py).
- **`New Language Dev` Research Library & Reference Snippets (`00`–`12`):** [`library/README.md`](../library/README.md) & [`library/snippets/README.md`](../library/snippets/README.md) (`python3 library/snippets/run_all_snippets.py`).

## License

Licensed under the [Apache License, Version 2.0](./LICENSE).
