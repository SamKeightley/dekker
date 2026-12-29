# Assurance Ledger — ULSC (`ulsc-workspace` v1.0)

> Finite coverage record for bounded, convergent security, soundness, and hardware-physics audits (`convergent-audit`, `translator-verify`, `protocol-audit`).

## Threat Model & Severity Floor

- **Trust Boundaries:** Surface source files (`.bck`, `.dek`, `.pyk`, `.rsk`), serialized `.bcast` frames, and `.ulsc` ISA catalog inputs are untrusted; emitted machine code (`NativeThunk`, `ELF64`) and C23 outputs must satisfy all Plane-0 capability, spatial-masking, and Stratum-0 constant-time/register-pinning invariants before sealing.
- **Out of Scope / Attacker Assumptions:** Physical CPU fault injection, kernel ring-0 page-table tampering, and unverified external FFI libraries linked outside `ulsc` are out of scope.
- **Release Gate:** `0 open Blocker / High findings`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `python3 scripts/ulsc_verifier_suite.py`, and `interlinked verify --target .` green.

## Attack-Surface & Invariant Coverage Matrix

| Surface / Invariant | Location | Lane | Status | Verified Commit | Notes / Proof |
| :--- | :--- | :--- | :--- | :--- | :--- |
| 16B `UlscNode` & 64B `BcastHeader` layout + `Origin` bit-6 hash invariance | `crates/ulsc-core/src/{node,bcast}.rs` | Protocol / Determinism | Verified (Tool + Test) | `v1.0.0` | Compile-time `size_of` assertions + `trivia_and_symbol_renames_preserve_semantic_root_hash` |
| Cross-skin `WordVec` identifier unification (`PascalCase` <-> `camelCase` <-> `snake_case`) | `crates/ulsc-core/src/symbol.rs` | Translator Soundness | Verified (Tool + Test) | `v1.0.0` | `cross_skin_identifiers_unify_to_same_sym_id` + 48-permutation hash convergence (`prototypes/m2_dual_decisions_suite.py`) |
| 5-pass capability & `S0LoopScratch` escape rejection (`ULSC-E014`) | `crates/ulsc-infer/src/lib.rs` | Memory Safety | Verified (Tool + Test) | `v1.0.0` | `infers_val_mut_iso_dps_and_loop_scratch_from_unannotated_facts` + `prototypes/m1_capability_inference.py` |
| Disjoint access-path borrow check & `QF_LIA` dominator bounds elision | `crates/ulsc-verify/src/lib.rs` | Soundness / SMT | Verified (Tool + Test) | `v1.0.0` | `qf_lia_dominator_elides_header_reads` (`u32_le(0)` & `u16_le(4)` proven; `u32_le(6)` retained) |
| Fail-closed Stratum-0 `secret` constant-time, pinned `R14`/`R15`, & Spectre-PHT mask gates | `crates/ulsc-condense/src/lib.rs`, `isa/x86_64_core.ulsc` | Crypto & Hardware | Verified (Tool + Test) | `v1.0.0` | `rejects_secret_indexed_memory_and_pinned_r15_clobber` + `scripts/ulsc_verifier_suite.py` Laws 1–3 |
| Associative 64B `UlscCapsule::compose` fixed-point monoid & zero-linker `ELF64` emission | `crates/ulsc-condense/src/lib.rs`, `crates/ulsc-codegen-native/src/lib.rs` | Native Codegen | Verified (Tool + Test) | `v1.0.0` | `parses_x86_64_ulsc_catalog_and_verifies_capsule_monoid_associativity` + `emits_verified_spectre_masked_thunk_and_elf64_image` |

> Allowed statuses: `Pending` · `Verified (Tool + Test)` · `Verified (Audit + Retraction)` · `Accepted Risk` · `Open Finding`

## Accepted Risks (Do Not Re-Report Unless Assumptions Change)

| ID | Risk Summary | Rationale / Compensating Control | Approved By & Date |
| :--- | :--- | :--- | :--- |
| `AR-0001` | Nominal `UlscCapsule` WCET sums microarchitectural baseline cycles without dynamic L3/DRAM cache-miss modeling | Used for deterministic `<= 256`-cycle Menhir fuel quantum enforcement and relative regression gating rather than hard physical bus timing | Sam Keightley (2026-12-29) |

## Audit Sign-Off History

| Date | Commit | Scope | Deterministic Gate | Confirmed Blocker/High | Verdict |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `2026-12-29` | `v1.0.0` | Initial 8-crate `ULSC v1.0` workspace + `.ulsc` silicon condenser + Interlinked v21.1.0 gates | `cargo clippy -D warnings` + `cargo test` + `ulsc_verifier_suite.py` + `interlinked verify` | 0 | Pass |
