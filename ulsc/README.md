# ULSC (`ulsc-workspace` v1.1 — ISO C11 Docking & Dual x86-64 / ARM64 Silicon Condenser)

**ULSC** operates simultaneously across four formal readings:
1. **U**nified **L**ogic **S**eparation **C**ore *(Umbrella Multi-Skin Semantic Spine)*
2. **U**LSC **L**ocally **S**eparates & **C**ondenses *(Recursive Fixed-Point Law: `ULSC = Condense(ULSC &* ULSC)`)*
3. **U**pward-**L**ifted **S**ilicon **C**alculus *(Stratum-0 `.ulsc` ISA Droplet Rules & 64B `UlscCapsule`)*
4. **U**nboxed **L**aminar **S**trata **C**ore *(Strata `S0..S3` Deterministic Memory Topology)*

## Workspace Crates (`#![forbid(unsafe_code)]`, Zero External Dependencies)
- `crates/ulsc-core`: 16-byte `UlscNode` RVSDG arena, `WordVec` symbol interner, Abelian `UnitVec` type interner, 3-plane `BCAST` serializer, 4-tier Red-Green Merkle digests, and 7 bifurcated `PolicySwitches`.
- `crates/ulsc-condense`: Dual-ISA Stratum-0 condensers (`isa/x86_64_core.ulsc` & `isa/aarch64_core.ulsc`) folding machine droplets into the 64-byte `UlscCapsule` monoid.
- `crates/ulsc-c11`: ISO C11/C23 Surface Docking (`ulsc cc` / Skin 4), mapping `restrict` pointers to Separation Logic `&*`, bubbling or `U5`-eliding C11 signed-overflow UB, and lifting `.c` into `.bck`/`.dek`/`.pyk`/`.rsk`.
- `crates/ulsc-infer`: 5-Pass Whole-Function Reference Capability (`tag < val < mut < iso`) & 4-Stratum Laminar Region (`S0..S3`) inference engine.
- `crates/ulsc-verify`: Pairwise disjoint syntactic access-path checker & `QF_LIA` difference-bound `MustGuard` dominator elider.
- `crates/ulsc-lens`: Bidirectional surface lenses across Skin `-1` (x86-64 & ARM64 Assembly/Physics Lenses), `.bck`, `.dek`, `.pyk`, `.rsk`, `.c` (Skin 4), and `.ulsci` Markov Contract Cones.
- `crates/ulsc-codegen-c23`: Dual-mode freestanding ISO C11/C23 parity & benchmark backend.
- `crates/ulsc-codegen-native`: Direct x86-64 & ARM64 (`aarch64`) machine-byte emitters, Carry-Flag (`CF=1` / `NZCV.C=1`) error ABIs, and zero-linker `ELF64` (`EM_X86_64` & `EM_AARCH64`) writers.
- `crates/ulsc-cli`: Unified `ulsc` CLI driver.
