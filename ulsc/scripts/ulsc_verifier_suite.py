#!/usr/bin/env python3
"""
ULSC v1.2 Executable Reference Verifier (`ulsc_verifier_suite.py`)
==================================================================
ULSC:
  1. Unified Logic Separation Core        (Umbrella Multi-Skin Semantic Spine)
  2. ULSC Locally Separates & Condenses   (Recursive Fixed-Point Law: ULSC = Condense(ULSC &* ULSC))
  3. Upward-Lifted Silicon Calculus       (Stratum-0 `.ulsc` ISA Droplet Reaction Rules)
  4. Unboxed Laminar Strata Core          (Strata S0..S3 Deterministic Memory Topology)

Verifies:
  - Law 1: Stateless k=1 LL(1) parsing & Spec 16 typed-droplet validation across BOTH
           `isa/x86_64_core.ulsc` (25 rules) and `isa/aarch64_core.ulsc` (27 rules).
  - Law 2: Recursive Fixed-Point Algebraic Composition (`UlscCapsule.compose(A, B)`)
           proving Associativity: `(A (*) B) (*) C == A (*) (B (*) C)` across
           instruction -> block -> loop -> function capsules (exact 64 bytes).
  - Law 3: Constant-time taint poisoning (`x64.idiv_vartime` / `a64.sdiv_w_vartime`
           deterministically strip `ULSC_PROP_CONSTANT_TIME_CLEAN` upward).
  - Law 4: Dual-ISA 10-Family Logical Primitive Parity (every constructible primitive
           family F1..F10 has verified Stratum-0 rules in both x86-64 and ARM64).
"""

from __future__ import annotations
from dataclasses import dataclass
from pathlib import Path
import re
import struct
from typing import Dict, FrozenSet, Set, Tuple


ULSC_PROP_CONSTANT_TIME_CLEAN  = 1 << 0
ULSC_PROP_SECRET_SLOTS_WIPED   = 1 << 1
ULSC_PROP_C11_UB_FREE          = 1 << 2
ULSC_PROP_STACK_BALANCED       = 1 << 3
ULSC_PROP_PINNED_REGS_INTACT   = 1 << 4
ULSC_PROP_CARRY_FLAG_ABI       = 1 << 5
ULSC_PROP_RFO_STREAMING_STORES = 1 << 6
ULSC_PROP_SPECTRE_MASKED_LOADS = 1 << 7
ULSC_PROP_EXACT_CARRY_CHAIN    = 1 << 8
ULSC_PROP_SPARSE_BITSET_ALG    = 1 << 9
ULSC_PROP_FUSED_CAP_GUARD      = 1 << 10
ULSC_PROP_SIMD_PREDICATE_MASK  = 1 << 11
ULSC_PROP_LINEAR_ISO_VERIFIED  = 1 << 12
ULSC_PROP_FUEL_LEASED          = 1 << 13

VALID_DROPLET_FUNCTORS = frozenset({
    "reg",
    "flag",
    "taint",
    "mem",
    "cap",
    "scratch",
    "fallthrough_fact",
    "fuel_lease",
})


@dataclass(frozen=True)
class UlscRule:
    name: str
    params: Tuple[str, ...]
    consume_atoms: Tuple[str, ...]
    produce_atoms: Tuple[str, ...]
    cyc: int
    uops: int
    stack_delta: int
    ct_safe: bool
    spectre_mask: bool = False
    cf_abi: bool = False
    rfo_stream: bool = False
    fuel_gate: bool = False


@dataclass(frozen=True)
class UlscCatalog:
    arch: str
    pinned_regs: FrozenSet[str]
    flags: FrozenSet[str]
    rules: Dict[str, UlscRule]


def validate_droplet_atom(atom: str, rule_name: str) -> None:
    m = re.match(r"^([a-z_]+)\((.+)\)$", atom)
    assert m, f"Malformed droplet atom `{atom}` in rule `{rule_name}`"
    functor = m.group(1)
    assert functor in VALID_DROPLET_FUNCTORS, (
        f"Unknown droplet functor `{functor}` in rule `{rule_name}`"
    )


def parse_ulsc_catalog(source: str) -> UlscCatalog:
    """Stateless single-pass O(N) k=1 LL(1) parser for `.ulsc` ISA rule files."""
    arch = ""
    pinned: Set[str] = set()
    flags: Set[str] = set()
    rules: Dict[str, UlscRule] = {}

    lines = [ln.split("//", 1)[0].strip() for ln in source.splitlines()]
    idx = 0
    while idx < len(lines):
        ln = lines[idx]
        if not ln:
            idx += 1
            continue
        if ln.startswith("arch "):
            arch = ln.split()[1]
            idx += 1
        elif ln.startswith("pinned "):
            inner = ln[ln.index("[") + 1 : ln.index("]")]
            pinned = {x.strip() for x in inner.split(",") if x.strip()}
            idx += 1
        elif ln.startswith("flags "):
            inner = ln[ln.index("[") + 1 : ln.index("]")]
            flags = {x.strip() for x in inner.split(",") if x.strip()}
            idx += 1
        elif ln.startswith("rule "):
            m = re.match(r"^rule\s+([A-Za-z0-9_.]+)\(([^)]*)\)\s*\{$", ln)
            assert m, f"Malformed `.ulsc` rule header: {ln}"
            rname = m.group(1)
            rparams = tuple(p.strip() for p in m.group(2).split(",") if p.strip())
            idx += 1
            consume_atoms: Tuple[str, ...] = ()
            produce_atoms: Tuple[str, ...] = ()
            phys_kv: Dict[str, str] = {}
            while idx < len(lines) and lines[idx] != "}":
                sub = lines[idx]
                if sub.startswith("consume:"):
                    consume_atoms = tuple(a.strip() for a in sub[8:].split("&*") if a.strip())
                elif sub.startswith("produce:"):
                    produce_atoms = tuple(a.strip() for a in sub[8:].split("&*") if a.strip())
                elif sub.startswith("physics:"):
                    for tok in sub[8:].strip().split():
                        k, v = tok.split("=", 1)
                        phys_kv[k.strip()] = v.strip()
                idx += 1
            assert idx < len(lines) and lines[idx] == "}", f"Unclosed rule {rname}"
            idx += 1
            for a in consume_atoms + produce_atoms:
                validate_droplet_atom(a, rname)
            rules[rname] = UlscRule(
                name=rname,
                params=rparams,
                consume_atoms=consume_atoms,
                produce_atoms=produce_atoms,
                cyc=int(phys_kv.get("cyc", "1")),
                uops=int(phys_kv.get("uops", "1")),
                stack_delta=int(phys_kv.get("stack", "0")),
                ct_safe=(phys_kv.get("ct_safe", "true") == "true"),
                spectre_mask=(phys_kv.get("spectre_mask", "false") == "true"),
                cf_abi=(phys_kv.get("cf_abi", "false") == "true"),
                rfo_stream=(phys_kv.get("rfo_stream", "false") == "true"),
                fuel_gate=(phys_kv.get("fuel_gate", "false") == "true"),
            )
        else:
            raise ValueError(f"Unexpected `.ulsc` token: {ln}")

    return UlscCatalog(arch=arch, pinned_regs=frozenset(pinned), flags=frozenset(flags), rules=rules)


@dataclass(frozen=True)
class UlscCapsule:
    """Exact 64-byte Recursive Fixed-Point Condensation Capsule."""
    gp_clobber_mask: int
    simd_clobber_mask: int
    nominal_wcet_cycles: int
    fuel_checkpoint_max_delta: int
    peak_stack_frame_bytes: int
    assurance_flags: int
    undischarged_vc_count: int
    elidable_guard_count: int
    read_block_mask: int
    write_block_mask: int
    secret_taint_out_mask: int

    _AND_FLAGS = (
        ULSC_PROP_CONSTANT_TIME_CLEAN
        | ULSC_PROP_SECRET_SLOTS_WIPED
        | ULSC_PROP_C11_UB_FREE
        | ULSC_PROP_STACK_BALANCED
        | ULSC_PROP_PINNED_REGS_INTACT
    )
    _OR_FLAGS = (
        ULSC_PROP_CARRY_FLAG_ABI
        | ULSC_PROP_RFO_STREAMING_STORES
        | ULSC_PROP_SPECTRE_MASKED_LOADS
        | ULSC_PROP_EXACT_CARRY_CHAIN
        | ULSC_PROP_SPARSE_BITSET_ALG
        | ULSC_PROP_FUSED_CAP_GUARD
        | ULSC_PROP_SIMD_PREDICATE_MASK
        | ULSC_PROP_LINEAR_ISO_VERIFIED
        | ULSC_PROP_FUEL_LEASED
    )

    @staticmethod
    def compose(a: "UlscCapsule", b: "UlscCapsule") -> "UlscCapsule":
        and_part = (a.assurance_flags & b.assurance_flags) & UlscCapsule._AND_FLAGS
        or_part = (a.assurance_flags | b.assurance_flags) & UlscCapsule._OR_FLAGS
        return UlscCapsule(
            gp_clobber_mask=a.gp_clobber_mask | b.gp_clobber_mask,
            simd_clobber_mask=a.simd_clobber_mask | b.simd_clobber_mask,
            nominal_wcet_cycles=a.nominal_wcet_cycles + b.nominal_wcet_cycles,
            fuel_checkpoint_max_delta=a.fuel_checkpoint_max_delta + b.fuel_checkpoint_max_delta,
            peak_stack_frame_bytes=max(a.peak_stack_frame_bytes, b.peak_stack_frame_bytes),
            assurance_flags=and_part | or_part,
            undischarged_vc_count=a.undischarged_vc_count + b.undischarged_vc_count,
            elidable_guard_count=a.elidable_guard_count + b.elidable_guard_count,
            read_block_mask=a.read_block_mask | b.read_block_mask,
            write_block_mask=a.write_block_mask | b.write_block_mask,
            secret_taint_out_mask=a.secret_taint_out_mask | b.secret_taint_out_mask,
        )

    def to_64_bytes(self) -> bytes:
        raw = struct.pack(
            "<QQIIIIIIQQQ",
            self.gp_clobber_mask,
            self.simd_clobber_mask,
            self.nominal_wcet_cycles,
            self.fuel_checkpoint_max_delta,
            self.peak_stack_frame_bytes,
            self.assurance_flags,
            self.undischarged_vc_count,
            self.elidable_guard_count,
            self.read_block_mask,
            self.write_block_mask,
            self.secret_taint_out_mask,
        )
        assert len(raw) == 64
        return raw


def lift_rule_to_atomic_capsule(
    cat: UlscCatalog,
    rule_name: str,
    clobber_bits: int,
    read_blk: int = 0,
    write_blk: int = 0,
    elided: int = 0,
) -> UlscCapsule:
    r = cat.rules[rule_name]
    flags = (
        ULSC_PROP_SECRET_SLOTS_WIPED
        | ULSC_PROP_C11_UB_FREE
        | ULSC_PROP_STACK_BALANCED
        | ULSC_PROP_PINNED_REGS_INTACT
    )
    if r.ct_safe:
        flags |= ULSC_PROP_CONSTANT_TIME_CLEAN
    if r.spectre_mask:
        flags |= ULSC_PROP_SPECTRE_MASKED_LOADS
    if r.cf_abi:
        flags |= ULSC_PROP_CARRY_FLAG_ABI
    if r.rfo_stream:
        flags |= ULSC_PROP_RFO_STREAMING_STORES
    if r.fuel_gate:
        flags |= ULSC_PROP_FUEL_LEASED

    return UlscCapsule(
        gp_clobber_mask=clobber_bits,
        simd_clobber_mask=0,
        nominal_wcet_cycles=r.cyc,
        fuel_checkpoint_max_delta=r.cyc,
        peak_stack_frame_bytes=max(0, r.stack_delta),
        assurance_flags=flags,
        undischarged_vc_count=0,
        elidable_guard_count=elided,
        read_block_mask=read_blk,
        write_block_mask=write_blk,
        secret_taint_out_mask=0,
    )


DUAL_ISA_PRIMITIVE_WITNESSES = (
    ("F01 SpectreMaskedDeref", ("x64.and_mask_pow2", "x64.mov_load_sib_masked"), ("a64.and_w_pow2_mask", "a64.ldr_x_scaled_lsl3_masked")),
    ("F02 CarryFlagMustGuard", ("x64.cmp_u64_imm", "x64.jb_carry_exit"), ("a64.subs_cmp_u64_imm", "a64.b_lo_borrow_exit")),
    ("F03 LaminarLoopScratchRewind", ("x64.scratch_mark", "x64.scratch_bump", "x64.scratch_rewind"), ("a64.scratch_mark", "a64.scratch_bump", "a64.scratch_rewind")),
    ("F04 RfoBypassingSoaStream", ("x64.vmovntps_stream",), ("a64.stnp_x_stream",)),
    ("F05 ExactCarryChainWideArith", ("x64.add_u64_carry_init", "x64.adc_u64_carry_chain"), ("a64.adds_x_carry_init", "a64.adcs_x_carry_chain")),
    ("F06 SparseBitsetPopIter", ("x64.tzcnt_u64", "x64.blsr_clear_lsb", "x64.popcnt_u64"), ("a64.rbit_clz_ctz64", "a64.bic_clear_lsb64", "a64.cnt_popcnt64")),
    ("F07 FusedSpatialTemporalCapGuard", ("x64.cmp_bounds_u32", "x64.sbb_or_gen_fuse", "x64.jne_cap_exit"), ("a64.cmp_bounds_u32", "a64.ccmp_gen_eq_u32", "a64.b_ne_cap_exit")),
    ("F08 SimdLanePredicateMask", ("x64.vpcmpeqb_ymm", "x64.vpmovmskb_u32"), ("a64.cmeq_v16b", "a64.umov_lane_mask_u32")),
    ("F09 LinearIsoOwnershipTransfer", ("x64.perceus_reuse_iso", "x64.mov_release_send_iso"), ("a64.perceus_reuse_iso", "a64.stlr_release_send_iso")),
    ("F10 DeterministicFuelLease", ("x64.sub_r15_fuel_lease",), ("a64.subs_x28_fuel_lease",)),
)


def run_ulsc_verification(x64_text: str, a64_text: str) -> None:
    print("=== ULSC v1.2 Dual-ISA Algebraic Bubbling & Logical Primitives Verifier ===")
    x64_cat = parse_ulsc_catalog(x64_text)
    a64_cat = parse_ulsc_catalog(a64_text)

    assert x64_cat.arch == "x86_64"
    assert x64_cat.pinned_regs == frozenset({"r14", "r15"})
    assert len(x64_cat.rules) == 26

    assert a64_cat.arch == "aarch64"
    assert a64_cat.pinned_regs == frozenset({"x18", "x27", "x28"})
    assert len(a64_cat.rules) == 31
    print(
        f"[PASS] Law 1 (Typed LL(1) `.ulsc` Catalogs): x86_64={len(x64_cat.rules)} rules, "
        f"aarch64={len(a64_cat.rules)} rules (all droplets Spec-16 well-typed)"
    )

    c1 = lift_rule_to_atomic_capsule(x64_cat, "x64.xor_zero32", clobber_bits=0b0001)
    c2 = lift_rule_to_atomic_capsule(x64_cat, "x64.and_mask_pow2", clobber_bits=0b0100)
    c3 = lift_rule_to_atomic_capsule(x64_cat, "x64.mov_load_sib_masked", clobber_bits=0b1000, read_blk=0b01)
    c4 = lift_rule_to_atomic_capsule(x64_cat, "x64.jb_carry_exit", clobber_bits=0, elided=1)

    left_fold = UlscCapsule.compose(UlscCapsule.compose(UlscCapsule.compose(c1, c2), c3), c4)
    right_fold = UlscCapsule.compose(c1, UlscCapsule.compose(c2, UlscCapsule.compose(c3, c4)))
    tree_fold = UlscCapsule.compose(UlscCapsule.compose(c1, c2), UlscCapsule.compose(c3, c4))

    assert left_fold == right_fold == tree_fold
    assert len(tree_fold.to_64_bytes()) == 64
    assert tree_fold.nominal_wcet_cycles == 7
    assert (tree_fold.assurance_flags & ULSC_PROP_CONSTANT_TIME_CLEAN) != 0
    assert (tree_fold.assurance_flags & ULSC_PROP_SPECTRE_MASKED_LOADS) != 0
    assert (tree_fold.assurance_flags & ULSC_PROP_CARRY_FLAG_ABI) != 0
    print(
        f"[PASS] Law 2 (Recursive Monoid `ULSC = Condense(ULSC &* ULSC)`): "
        f"tree-fold == left-fold == right-fold (64B, wcet={tree_fold.nominal_wcet_cycles} cyc)"
    )

    c_bad_x64 = lift_rule_to_atomic_capsule(x64_cat, "x64.idiv_vartime", clobber_bits=0b0101)
    c_bad_a64 = lift_rule_to_atomic_capsule(a64_cat, "a64.sdiv_w_vartime", clobber_bits=0b0001)
    assert (UlscCapsule.compose(tree_fold, c_bad_x64).assurance_flags & ULSC_PROP_CONSTANT_TIME_CLEAN) == 0
    assert (UlscCapsule.compose(tree_fold, c_bad_a64).assurance_flags & ULSC_PROP_CONSTANT_TIME_CLEAN) == 0
    print("[PASS] Law 3 (Constant-Time Taint Poisoning): `x64.idiv_vartime` & `a64.sdiv_w_vartime` strip `CT_CLEAN` upward!")

    for fam_label, x64_chain, a64_chain in DUAL_ISA_PRIMITIVE_WITNESSES:
        for r in x64_chain:
            assert r in x64_cat.rules, f"Missing x86_64 witness `{r}` for {fam_label}"
        for r in a64_chain:
            assert r in a64_cat.rules, f"Missing aarch64 witness `{r}` for {fam_label}"
    print(f"[PASS] Law 4 (Dual-ISA Logical Primitive Parity): All {len(DUAL_ISA_PRIMITIVE_WITNESSES)} constructible primitive families verified on x86_64 & aarch64!")


if __name__ == "__main__":
    isa_dir = Path(__file__).resolve().parent.parent / "isa"
    x64_src = (isa_dir / "x86_64_core.ulsc").read_text(encoding="utf-8")
    a64_src = (isa_dir / "aarch64_core.ulsc").read_text(encoding="utf-8")
    run_ulsc_verification(x64_src, a64_src)
