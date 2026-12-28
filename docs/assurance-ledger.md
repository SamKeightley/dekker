# Assurance Ledger

| Claim / Invariant | Verification Gate | Status |
| :--- | :--- | :--- |
| `ULSC` 16B `UlscNode`, 64B `BcastHeader`, 64B `UlscCapsule`, 4-skin lens laws, & 480B direct ELF64 codegen | `cargo test --manifest-path ulsc/Cargo.toml --workspace` + `python3 ulsc/scripts/ulsc_verifier_suite.py` | Verified |
| `Dekker` Stage-0 (`dekker0`), Stage-1 (`dekker1`), 3-stage `dekker2.c == dekker3.c` fixpoint, & C11/C23 region runtime | `cargo test --manifest-path dekker/compiler/Cargo.toml --workspace` + `python3 dekker/scripts/arch_fitness.py` + `python3 dekker/scripts/conformance.py` | Verified |
| `Binchkn` Freeze 0.1/0.2 `k=1 LL(1)` & `Link[T @G]` brand-escape checker | `python3 binchkn/prototype/bck_ll1.py` + `cargo test --manifest-path binchkn/checker/Cargo.toml` | Verified |
| `Verid` `0`-conflict `LL(1)` & `verid0` Stage-0 Rust type/effect checker | `cargo test --manifest-path verid/compiler/Cargo.toml --workspace` | Verified |
| Shared 3-language `backend/` (`primary-ir`, `primary-c11`, `primary-bcast`, `tri-bridge`) | `cargo test --manifest-path backend/Cargo.toml --workspace` | Verified |
| Reference `library/snippets/` (`bcast_dual`, `blood_dkstore`, `pi0_psoup`, `ulsc_primordial_soup`) + C11 static layout assertions | `python3 library/snippets/run_all_snippets.py` | Verified |
