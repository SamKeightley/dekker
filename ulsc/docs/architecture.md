# Architecture Overview — ULSC (`ulsc-workspace` v1.0)

> Concise structural map of the Unified Logic Separation Core. Update this file whenever crate boundaries, binary plane layouts, or silicon condensation rules change.

## System Summary

**ULSC** decouples concrete surface syntax (`.bck` `k=1 LL(1)`, `.dek` C#/C++, `.pyk` Pythonic, `.rsk` Rust/ML, plus Skin `-1` Assembly/Physics and `.ulsci` Markov Contract Cones) from a canonical 16-byte Plane-0 Regionalized Value-State Dependence Graph (RVSDG) and a bottom-up Stratum-0 Chemical Abstract Machine (CHAM) silicon proof condenser (`UlscCapsule`).

## Components & Unidirectional Crate DAG

| Component | Location | Direct Internal Deps | Responsibility |
| :--- | :--- | :--- | :--- |
| **Semantic Kernel** | `crates/ulsc-core` | *(none — leaf)* | 16B `UlscNode` arena, `WordVec` interner, Abelian `UnitVec` types, 256-bit ARX `MerkleHasher`, 3-plane `BCAST` wire codec, 4-tier Red-Green digests, & 7 `PolicySwitches`. |
| **Silicon Condenser** | `crates/ulsc-condense` | *(none — leaf)* | Stateless `k=1 LL(1)` `.ulsc` catalog parser (`isa/`), Bit-Vector Separation Logic (`&*`) CHAM reaction stepper, & associative 64B `UlscCapsule::compose` monoid. |
| **Capability & Stratum Solver** | `crates/ulsc-infer` | `ulsc-core` | 5-pass whole-function QTT multiplicity (`0, 1, omega`), `tag < val < mut < iso` join-semilattice, & `S0..S3` laminar region escape solver. |
| **Safety & Bounds Verifier** | `crates/ulsc-verify` | `ulsc-core` | Pairwise disjoint syntactic access-path borrow checker (`in`/`inout`) & `QF_LIA` difference-bound `MustGuard` dominator elider. |
| **C23 Oracle Backend** | `crates/ulsc-codegen-c23` | `ulsc-core` | Dual-mode freestanding ISO C11/C23 emitter supporting both `portable_baseline` and `bare_metal_roofline` switch profiles. |
| **Direct Native Backend** | `crates/ulsc-codegen-native` | `ulsc-condense` | Direct x86-64 machine-byte encoder (`CF=1` zero-unwind Carry-Flag ABI), paired `SiliconOp` condensation, & zero-linker standalone `ELF64` emitter. |
| **Bidirectional Lenses** | `crates/ulsc-lens` | `ulsc-core`, `ulsc-infer`, `ulsc-codegen-native` | Multi-skin diagnostics (`.bck`, `.dek`, `.pyk`, `.rsk`), Skin `-1` assembly/capsule overlay, & `MinEntropyConeSlice` (`.ulsci`) field-pruning cones. |
| **CLI Driver** | `crates/ulsc-cli` | All workspace crates | Unified `ulsc` CLI entrypoint exercising native condensation, `ELF64` output, `.ulsci` cones, `QF_LIA` elision, and dual C23 profiles. |

## Key Invariants & Contracts

1. **Zero Unsafe & Zero External Dependencies:** Workspace-wide `unsafe_code = "forbid"` and zero third-party crates across all 8 workspace members; deterministic `BTreeMap`/`BTreeSet` iteration enforced via `clippy.toml` and `.agents/fitness.json`.
2. **Cache-Line Binary Layouts:** `sizeof(UlscNode) == 16` (4 nodes per 64B L1d line, topological postorder `child_id < parent_id`), `sizeof(BcastHeader) == 64`, and `sizeof(UlscCapsule) == 64` (`align == 64`).
3. **Three-Plane `BCAST` Orthogonality:** Plane 0 (De Bruijn alpha-normalized RVSDG with `Origin` bit 6 masked out) is 100% invariant under Plane 1 (`WordVec` identifier renames / skin casing changes) and Plane 2 (`TriviaSidecar` comment / display-hint edits).
4. **Associative Recursive Condensation (`ULSC = Condense(ULSC &* ULSC)`):** `UlscCapsule::compose` satisfies `(A . B) . C == A . (B . C)`, intersecting universal safety invariants (`AND`) while unioning/summing clobber masks, WCET cycles, and stack peaks (`OR`/`+`/`max`).

## External Integrations & Data Stores

- **Silicon Axiom Catalogs (`isa/*.ulsc`):** Declarative `k=1 LL(1)` hardware reaction rules audited independently of compiler Rust code.
- **Zero-Dependency Verification Suites (`scripts/`, `prototypes/`):** Pure Python 3 verification scripts cross-checking `.ulsc` parsing, monoid associativity, 48-permutation skin convergence, and Linux `gcc -O3` / `objdump -D` / `ELF64` parity.

## Decision History

Architectural decisions and ruled-out dead ends are recorded in [`docs/decisions/0001-ulsc-four-layer-unification-and-policy-switches.md`](./decisions/0001-ulsc-four-layer-unification-and-policy-switches.md) and [`docs/decisions/TOMBSTONES.md`](./decisions/TOMBSTONES.md), alongside full specifications in [`docs/specs/`](./specs/).
