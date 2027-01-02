# 16 - Spec 13: Algebraic Silicon Droplet Bubbling & Constructible Logical Primitives

## 1. Closing the Bottom-Up Loop: From Typed `.ulsc` Droplets to Plane-0 `UlscNode` Primitives

In `ulsc-workspace` v1.0–v1.1 (Specs 12, 13, 15), Stratum-0 condensation proved that x86-64 and ARM64 machine instructions fold associatively into a single 64-byte `UlscCapsule` (`ULSC = Condense(ULSC &* ULSC)`), while `.ulsc` rule catalogs (`isa/x86_64_core.ulsc`, `isa/aarch64_core.ulsc`) documented the resource consumption/production clauses. However, `consume:` and `produce:` droplets were parsed only as raw strings rather than executed as an algebraic rewriting system.

**Spec 16 (`ulsc-condense::bubble`)** upgrades `.ulsc` droplets into a **Typed Chemical Abstract Machine (CHAM) Term-Rewriting & Molecule Crystallization Engine**:

```text
  Stratum 0: Typed `.ulsc` Rule Trace (x86-64 / ARM64)
      |  1. Parameter Substitution & Separation-Logic Precondition Gate
      |     (Sorts, `Secret`/`Public` Taints, Pinned Regs, Linear `Cap::Iso` Tokens)
      v
  Algebraic Droplet Soup (`reg &* flag &* mem &* taint &* cap &* scratch &* fuel`)
      |  2. Transient Wire Cancellation (`CancelledWire` Proof Ledger)
      |     (Intermediate `CF`/`OF`/`NZCV`, `bv32_masked`, `simd_mask`, `+N` scratch debt)
      v
  Stratum 1: Crystallized `LogicalPrimitive` Molecules + 64-Byte `UlscCapsule`
      |  3. Constructive Plane-0 Synthesis (`synthesize_plane0_arena`)
      v
  Plane 0: 16-Byte `UlscNode` Structured RVSDG (`UlscArena`)
```

---

## 2. Typed `.ulsc` Droplet Algebra (`k=1` LL(1) Compatible)

Every atom in a `consume:` or `produce:` conjunction (`A &* B &* C`) parses deterministically into one of eight orthogonal `SiliconDroplet` resource forms:

| `.ulsc` Atom Syntax | Typed `SiliconDroplet` Resource | Physical Hardware Meaning |
| :--- | :--- | :--- |
| `reg(r : sort [== expr])` | `Reg { reg, sort, val_expr }` | Architectural GP/SIMD register carrying `bv32`, `bv32_masked`, `bv64`, `bv128`, `bv256`, `simd_mask`, or `ptr`. |
| `flag(F [== pred(...)])` | `Flag { flag, expr }` | Status wire (`CF`, `OF`, `ZF`, `SF` / `N`, `Z`, `C`, `V`) bound to a concrete bit or symbolic bit-vector predicate. |
| `taint(x : Public \| Secret)` | `Taint { target, level }` | Information-flow lattice tag (`Public < Secret`); consuming `taint(x : Public)` fails closed on `Secret` inputs. |
| `mem(base, R\|RW\|WO\|RelW\|AcqR\|Cas)` | `Mem { base, perm }` | Disjoint Separation-Logic memory capability (`R`, `RW`, RFO-free `WO`, `RelW` release, `AcqR` acquire, `Cas`). |
| `cap(target : Iso\|Mut\|Val\|Tag)` | `CapToken { target, cap }` | Linear/affine cache-coherency ownership token (`MESI M-state` $\leftrightarrow$ `Iso`/`Mut`; `S-state` $\leftrightarrow$ `Val`). |
| `scratch(mark, cur : delta)` | `ScratchDebt { mark, cursor, delta }` | Laminar `S0LoopScratch` bump displacement (`0` vs `+bytes`), proving net-zero loop allocation when rewound. |
| `fallthrough_fact(F == 0\|1)` | `FallthroughFact { flag, expected }` | Dominating control-flow predicate established on branch fallthrough after cold-exit guard. |
| `fuel_lease(quantum)` | `FuelLease { quantum }` | Verified Menhir deterministic preemption window (`<= 256` nominal cycles) minted by `fuel_gate=true` rules. |

### Four Fail-Closed Algebraic Reaction Laws

1. **Sort & Spatial-Mask Unification:** Consuming `reg(idx : bv32_masked)` requires the live soup to hold `Bv32Masked` on `idx`. Any subsequent write of `reg(idx : bv32)` replaces the droplet in place, automatically stripping the Spectre mask on pointer-chasing overwrites (`idx := pool[idx].next`).
2. **Automatic Constant-Time Taint Join & Public-Sink Rejection:** Consuming `taint(x : Public)` when `x` carries `Secret` taint fails closed (`SecretLeakToPublicSink`). Otherwise, every produced `reg` or `flag` without an explicit architectural zeroing Reset (`taint(dst : Public)` on `xor r, r` / `movz`) inherits the join $\bigsqcup_{i} \text{taint}(\text{in}_i)$ of all consumed registers and flags—allowing `Secret` data to flow through `adc`/`adcs` carry chains and `cmovcc`/`csel` selects while preserving `ULSC_PROP_CONSTANT_TIME_CLEAN`.
3. **Substructural Linear `Cap::Iso` Consumption:** Consuming `cap(x : Iso)` removes the linear ownership token from the soup. Unless the rule re-emits `cap(x : Iso)` (as in `S2PerceusReuse` in-place slot rewrite), any subsequent instruction touching `cap(x : Iso)` fails closed (`LinearCapabilityConsumed`), enforcing zero-copy ownership transfer (`SendIso`) at Stratum 0.
4. **Pinned Executive Register Protection with `fuel_gate` Witness:** Writing any register listed in `pinned [...]` (`r14`/`r15` on x86-64; `x18`/`x27`/`x28` on ARM64) fails closed (`PinnedRegisterClobbered`) unless the `.ulsc` rule carries `physics: ... fuel_gate=true` (reserved exclusively for deterministic Menhir cycle-fuel deduction).

---

## 3. Ten Hardware-Bubbled Logical Primitives (Dual-ISA x86-64 & ARM64)

When adjacent Stratum-0 rules react in `AlgebraicSoup`, cancelled transient wires trigger deterministic crystallization into ten **Plane-0 Constructible Logical Primitives**:

| # | Logical Primitive (`LogicalPrimitive`) | x86-64 `.ulsc` Reaction Chain | ARM64 `.ulsc` Reaction Chain | Cancelled Transient Silicon Wire(s) | Synthesized Plane-0 `Opcode` Subgraph |
| :- | :--- | :--- | :--- | :--- | :--- |
| **1** | **`SpectreMaskedDeref`** | `x64.and_mask_pow2` $\to$ `x64.mov_load_sib_masked` | `a64.and_w_pow2_mask` $\to$ `a64.ldr_x_scaled_lsl3_masked` | `reg(idx : bv32_masked)`, `CF=0`, `OF=0` | `BitLogic(And)` $\to$ `HandleTrapDeref` |
| **2** | **`CarryFlagMustGuard`** | `x64.cmp_u64_imm` $\to$ `x64.jb_carry_exit` | `a64.subs_cmp_u64_imm` $\to$ `a64.b_lo_borrow_exit` | `flag(CF/C == borrow(lhs, K))` | `Cmp` $\to$ `MustGuard` + `AbortRet` |
| **3** | **`LaminarLoopScratchRewind`** | `x64.scratch_mark` $\to$ `x64.scratch_bump` $\to$ `x64.scratch_rewind` | `a64.scratch_mark` $\to$ `a64.scratch_bump` $\to$ `a64.scratch_rewind` | `scratch(mark, cur : +bytes)` $\to$ `0` | `RegionScope(S0LoopScratch)` in `ThetaLoop` |
| **4** | **`RfoBypassingSoaStream`** | `x64.vmovntps_stream` | `a64.stnp_x_stream` | Write-combining line without L1d RFO | `OmegaSimd` (`Stratum::S3ColumnarPool`) |
| **5** | **`ExactCarryChainWideArith`** | `x64.add_u64_carry_init` $\to$ `x64.adc_u64_carry_chain` | `a64.adds_x_carry_init` $\to$ `a64.adcs_x_carry_chain` | `flag(CF/C == uadd_carry64(lo_a, lo_b))` | Limb `Add` + carry `Add` $\to$ `Pack(u128)` |
| **6** | **`SparseBitsetPopIter`** | `x64.tzcnt_u64` $\to$ `x64.blsr_clear_lsb` (+ `x64.popcnt_u64`) | `a64.rbit_clz_ctz64` $\to$ `a64.bic_clear_lsb64` (+ `a64.cnt_popcnt64`) | `reg(mask' == mask & (mask-1))`, `ZF/Z` | `BitLogic(Ctz)` + `BitLogic(ClearLsb)` |
| **7** | **`FusedSpatialTemporalCapGuard`** | `x64.cmp_bounds_u32` $\to$ `x64.sbb_or_gen_fuse` $\to$ `x64.jne_cap_exit` | `a64.cmp_bounds_u32` $\to$ `a64.ccmp_gen_eq_u32` $\to$ `a64.b_ne_cap_exit` | Spatial borrow wire fused with generation wire | `Cmp` $\to$ `HandleOptGet` (1-branch guard) |
| **8** | **`SimdLanePredicateMask`** | `x64.vpcmpeqb_ymm` $\to$ `x64.vpmovmskb_u32` | `a64.cmeq_v16b` $\to$ `a64.umov_lane_mask_u32` | `reg(v_mask : simd_mask)` vector-to-GP bridge | `OmegaSimd` $\to$ `Cmp` $\to$ `BitLogic` |
| **9** | **`LinearIsoOwnershipTransfer`** | `x64.perceus_reuse_iso` or `x64.mov_release_send_iso` | `a64.perceus_reuse_iso` or `a64.stlr_release_send_iso` | Consumed `cap(x : Iso)` on `M`-state / release | `Consume(Cap::Iso)` $\to$ `Pack` / `EffCall` |
| **10** | **`DeterministicFuelLease`** | `x64.sub_r15_fuel_lease` | `a64.subs_x28_fuel_lease` | Resets un-yielded cycle window $\le 256$ cyc | `Contract(FuelLease)` in `ThetaLoop` |

---

## 4. Deep Dive on Key New Hardware-Bubbled Primitives

### 4.1 Carry-Wire Exact Wide Arithmetic (`ExactCarryChainWideArith`)

High-level languages treat hardware carry flags as invisible compiler internals, forcing multi-precision or checked arithmetic through slow software comparisons (`sum < a`). At Stratum 0, `add` + `adc` (x86-64) and `adds` + `adcs` (ARM64) treat the physical 1-bit `CF`/`NZCV.C` wire as a linear Separation-Logic droplet:

- `add_u64_carry_init(lo_dst, lo_rhs)` produces `flag(CF == uadd_carry64(lo_dst, lo_rhs))`.
- `adc_u64_carry_chain(hi_dst, hi_rhs)` **consumes** `flag(CF == uadd_carry64(...))`, cancelling the intermediate carry wire and producing an exact 128-bit sum in **2 cycles, 0 branches, and full `Secret` constant-time safety** (`ULSC_PROP_CONSTANT_TIME_CLEAN`).

### 4.2 Sparse Bitset Iteration & Succinct Rank (`SparseBitsetPopIter`)

Scanning a 64-slot occupancy array with a scalar loop costs 64 iterations and unpredictable branches. In silicon:

- `tzcnt idx, mask` (ARM64 `rbit` + `clz`) extracts the next active element index in 1–3 cycles.
- `blsr mask, mask` (`mask & (mask - 1)`) clears that exact lowest set bit **and simultaneously sets `ZF = 1` on the exact cycle `mask` becomes `0`**.
- Pairing with `popcnt(bitmap & ((1 << idx) - 1))` bubbles up `O(1)` succinct Rank/Select indexing into packed SoA columns (`SuccinctColumn<T>`).

### 4.3 Fused Spatial + Temporal Capability Check (`FusedSpatialTemporalCapGuard`)

Generational handles (`Handle<T, @Pool> = (Index32, Gen32)`) normally require *two* branches (`if idx >= cap` and `if slot.gen != expected_gen`), doubling branch-predictor pressure. On ARM64, `cmp w_idx, w_cap` sets `C = 1` iff `idx < cap` (no unsigned borrow), and **`ccmp w_gen, w_exp, #0, hs`** conditionally compares `w_gen == w_exp` if `C == 1` or forces `NZCV = 0b0000` (`Z = 0`) if `C == 0`. Both spatial and temporal proofs collapse onto a **single `Z == 1` wire** checked by one `b.ne .fault` instruction. On x86-64, `cmp` + `sbb` borrow-masking + `xor`/`or` achieves the exact same single-branch conjunction.

### 4.4 Linear `Cap::Iso` Ownership & Cache-Coherency Exclusivity (`LinearIsoOwnershipTransfer`)

At the hardware cache protocol level, a cache line in MESI `Modified (M)` state is physically unaliased across all other cores—the silicon Dual of `Cap::Iso`. Two primitives emerge directly:

- **Perceus In-Place Reuse (`S2PerceusReuse`):** Consuming `cap(slot : Iso)` and immediately writing the replacement record into the same cache-hot `[slot]` re-mints `cap(slot : Iso)` with zero allocator traffic and zero cache misses.
- **Zero-Copy Release Hand-Off (`SendIso`):** Executing a store-release (`stlr` on ARM64; TSO release store on x86-64) of an `Iso` pointer into a channel ring permanently consumes `cap(ptr : Iso)` from the sender's `AlgebraicSoup`—making post-send use-after-transfer unrepresentable at Stratum 0.
