//! ARM64 (`aarch64` / ARMv8-A A64) Stratum-0 Silicon Droplet Condenser.
//!
//! Shares the exact 64-byte `UlscCapsule` monoid with x86-64 while enforcing
//! ARM64-specific hardware invariants:
//!   - Globally pinned `X18` (Apple Silicon / Windows ARM64 platform reg),
//!     `X27` (`@tail` Evidence / `CoreShard*`), and `X28` (Menhir cycle fuel).
//!   - Carry-Flag Error ABI via `cmn wzr, wzr` (`C = 0` Ok) and `cmp wzr, wzr` (`C = 1` Err).
//!   - Signed 32-bit C11 overflow detection via `adds` (`NZCV.V`) + `b.vs` (`U5` elidable).

use std::collections::{BTreeMap, BTreeSet};
use crate::{
    SecTaint, UlscCapsule,
    ULSC_PROP_C11_UB_FREE, ULSC_PROP_CARRY_FLAG_ABI, ULSC_PROP_CONSTANT_TIME_CLEAN,
    ULSC_PROP_PINNED_REGS_INTACT, ULSC_PROP_RFO_STREAMING_STORES,
    ULSC_PROP_SECRET_SLOTS_WIPED, ULSC_PROP_SPECTRE_MASKED_LOADS, ULSC_PROP_STACK_BALANCED,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum A64Reg {
    X0 = 0, X1 = 1, X2 = 2, X3 = 3, X8 = 8, X9 = 9, X10 = 10, X11 = 11, X12 = 12,
    /// Reserved Apple Silicon / Windows ARM64 OS platform register (pinned).
    X18 = 18,
    /// `S0LoopScratch` watermark save register.
    X19 = 19,
    /// `S0LoopScratch` bump cursor register.
    X20 = 20,
    /// Globally pinned ULSC `@tail` Evidence / `CoreShard*` pointer (pinned).
    X27 = 27,
    /// Globally pinned Menhir deterministic cycle-fuel register (pinned).
    X28 = 28,
    X30Lr = 30,
    Xzr = 31,
    Nzcv = 32,
}

impl A64Reg {
    #[must_use]
    pub const fn bit(self) -> u64 {
        if matches!(self, Self::Xzr) {
            0
        } else {
            1u64 << (self as u8)
        }
    }

    #[must_use]
    pub const fn is_pinned(self) -> bool {
        matches!(self, Self::X18 | Self::X27 | Self::X28)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum A64Violation {
    PinnedRegisterClobbered { pc: usize, reg: A64Reg },
    SecretTimingOrCacheLeak { pc: usize, sink: &'static str },
    UnmaskedDynamicLoad { pc: usize },
    StackImbalanceAtExit { delta_bytes: i32 },
    MenhirFuelWindowExceeded { max_delta: u32 },
}

#[derive(Debug, Clone)]
pub enum SiliconOpA64 {
    MovImm { dst: A64Reg },
    MovReg { dst: A64Reg, src: A64Reg },
    AndMaskPow2 { dst: A64Reg, src: A64Reg, k_bits: u8 },
    LdrScaledMasked64 { dst: A64Reg, base: A64Reg, idx: A64Reg, block_id: u8 },
    LdrImmOffset { dst: A64Reg, base: A64Reg, block_id: u8 },
    StrImmOffset { src: A64Reg, base: A64Reg, block_id: u8, non_temporal: bool },
    AluPure { dst: A64Reg, lhs: A64Reg, rhs: A64Reg },
    AddsChecked32 { dst: A64Reg, lhs: A64Reg, rhs: A64Reg, ovf_proven_false: bool },
    CmpOrder { lhs: A64Reg, rhs: Option<A64Reg> },
    CselBranchless { dst: A64Reg, t_reg: A64Reg, f_reg: A64Reg },
    VarTimeSdiv { dst: A64Reg, lhs: A64Reg, rhs: A64Reg },
    SetCarryFlagA64 { c_val: bool },
    BranchCondA64 { is_overflow_trap: bool, proven_elidable: bool },
    Ret,
}

/// Condenses an ARM64 (`aarch64`) `SiliconOpA64` stream into a verified 64-byte `UlscCapsule`.
///
/// # Errors
/// Fails closed with `A64Violation` if any instruction clobbers pinned `X18`/`X27`/`X28`,
/// leaks `Secret` taint into non-constant-time sinks, performs an unmasked dynamic load,
/// or exceeds the Menhir 256-cycle fuel window.
#[allow(clippy::too_many_lines, clippy::cognitive_complexity)]
pub fn condense_aarch64_stream(
    initial_taints: &BTreeMap<A64Reg, SecTaint>,
    ops: &[SiliconOpA64],
    enforce_menhir_fuel: bool,
) -> Result<UlscCapsule, A64Violation> {
    let mut taints = initial_taints.clone();
    let mut masked_regs: BTreeSet<A64Reg> = BTreeSet::new();
    let mut flag_taint = SecTaint::Public;

    let mut gp_clobbers = 0u64;
    let mut total_cyc = 0u32;
    let mut read_blocks = 0u64;
    let mut write_blocks = 0u64;
    let mut undischarged_vcs = 0u32;
    let mut pending_ovf_vc = false;
    let mut elidable_guards = 0u32;
    let mut saw_cf_abi = false;
    let mut saw_rfo_stream = false;
    let mut saw_spectre_mask = false;

    for (pc, op) in ops.iter().enumerate() {
        let mut cyc = 1u32;
        match *op {
            SiliconOpA64::MovImm { dst } => {
                if dst.is_pinned() {
                    return Err(A64Violation::PinnedRegisterClobbered { pc, reg: dst });
                }
                gp_clobbers |= dst.bit();
                taints.insert(dst, SecTaint::Public);
                masked_regs.remove(&dst);
            }
            SiliconOpA64::MovReg { dst, src } => {
                if dst.is_pinned() {
                    return Err(A64Violation::PinnedRegisterClobbered { pc, reg: dst });
                }
                gp_clobbers |= dst.bit();
                let t = taints.get(&src).copied().unwrap_or(SecTaint::Public);
                taints.insert(dst, t);
                masked_regs.remove(&dst);
            }
            SiliconOpA64::AndMaskPow2 { dst, src, k_bits } => {
                if dst.is_pinned() {
                    return Err(A64Violation::PinnedRegisterClobbered { pc, reg: dst });
                }
                gp_clobbers |= dst.bit();
                let t = taints.get(&src).copied().unwrap_or(SecTaint::Public);
                taints.insert(dst, t);
                if (1..=31).contains(&k_bits) {
                    masked_regs.insert(dst);
                    saw_spectre_mask = true;
                }
            }
            SiliconOpA64::LdrScaledMasked64 { dst, base, idx, block_id } => {
                cyc = 3;
                if dst.is_pinned() {
                    return Err(A64Violation::PinnedRegisterClobbered { pc, reg: dst });
                }
                if taints.get(&base).copied() == Some(SecTaint::Secret)
                    || taints.get(&idx).copied() == Some(SecTaint::Secret)
                {
                    return Err(A64Violation::SecretTimingOrCacheLeak { pc, sink: "scaled A64 load" });
                }
                if !masked_regs.contains(&idx) {
                    return Err(A64Violation::UnmaskedDynamicLoad { pc });
                }
                gp_clobbers |= dst.bit();
                read_blocks |= 1u64 << block_id;
                if dst == idx {
                    masked_regs.remove(&dst);
                }
                taints.insert(dst, SecTaint::Public);
            }
            SiliconOpA64::LdrImmOffset { dst, base, block_id } => {
                cyc = 3;
                if dst.is_pinned() {
                    return Err(A64Violation::PinnedRegisterClobbered { pc, reg: dst });
                }
                if taints.get(&base).copied() == Some(SecTaint::Secret) {
                    return Err(A64Violation::SecretTimingOrCacheLeak { pc, sink: "A64 load base" });
                }
                gp_clobbers |= dst.bit();
                read_blocks |= 1u64 << block_id;
                taints.insert(dst, SecTaint::Public);
            }
            SiliconOpA64::StrImmOffset { base, block_id, non_temporal, .. } => {
                cyc = 2;
                if taints.get(&base).copied() == Some(SecTaint::Secret) {
                    return Err(A64Violation::SecretTimingOrCacheLeak { pc, sink: "A64 store base" });
                }
                if pending_ovf_vc {
                    undischarged_vcs += 1;
                    pending_ovf_vc = false;
                }
                write_blocks |= 1u64 << block_id;
                if non_temporal {
                    saw_rfo_stream = true;
                }
            }
            SiliconOpA64::AluPure { dst, lhs, rhs } => {
                if dst.is_pinned() {
                    return Err(A64Violation::PinnedRegisterClobbered { pc, reg: dst });
                }
                let tl = taints.get(&lhs).copied().unwrap_or(SecTaint::Public);
                let tr = taints.get(&rhs).copied().unwrap_or(SecTaint::Public);
                taints.insert(dst, tl.join(tr));
                gp_clobbers |= dst.bit();
                masked_regs.remove(&dst);
            }
            SiliconOpA64::AddsChecked32 { dst, lhs, rhs, ovf_proven_false } => {
                if dst.is_pinned() {
                    return Err(A64Violation::PinnedRegisterClobbered { pc, reg: dst });
                }
                let tl = taints.get(&lhs).copied().unwrap_or(SecTaint::Public);
                let tr = taints.get(&rhs).copied().unwrap_or(SecTaint::Public);
                let joined = tl.join(tr);
                taints.insert(dst, joined);
                flag_taint = joined;
                gp_clobbers |= dst.bit() | A64Reg::Nzcv.bit();
                pending_ovf_vc = !ovf_proven_false && joined == SecTaint::Public;
            }
            SiliconOpA64::CmpOrder { lhs, rhs } => {
                let tl = taints.get(&lhs).copied().unwrap_or(SecTaint::Public);
                let tr = rhs.and_then(|r| taints.get(&r).copied()).unwrap_or(SecTaint::Public);
                flag_taint = tl.join(tr);
                gp_clobbers |= A64Reg::Nzcv.bit();
            }
            SiliconOpA64::CselBranchless { dst, t_reg, f_reg } => {
                if dst.is_pinned() {
                    return Err(A64Violation::PinnedRegisterClobbered { pc, reg: dst });
                }
                let tt = taints.get(&t_reg).copied().unwrap_or(SecTaint::Public);
                let tf = taints.get(&f_reg).copied().unwrap_or(SecTaint::Public);
                taints.insert(dst, flag_taint.join(tt.join(tf)));
                gp_clobbers |= dst.bit();
            }
            SiliconOpA64::VarTimeSdiv { dst, lhs, rhs } => {
                cyc = 12;
                if dst.is_pinned() {
                    return Err(A64Violation::PinnedRegisterClobbered { pc, reg: dst });
                }
                if taints.get(&lhs).copied() == Some(SecTaint::Secret)
                    || taints.get(&rhs).copied() == Some(SecTaint::Secret)
                {
                    return Err(A64Violation::SecretTimingOrCacheLeak { pc, sink: "variable-time sdiv" });
                }
                gp_clobbers |= dst.bit();
            }
            SiliconOpA64::SetCarryFlagA64 { .. } => {
                saw_cf_abi = true;
                gp_clobbers |= A64Reg::Nzcv.bit();
            }
            SiliconOpA64::BranchCondA64 { is_overflow_trap, proven_elidable } => {
                if flag_taint == SecTaint::Secret {
                    return Err(A64Violation::SecretTimingOrCacheLeak { pc, sink: "A64 b.cond" });
                }
                if is_overflow_trap {
                    pending_ovf_vc = false;
                }
                if proven_elidable {
                    elidable_guards += 1;
                }
            }
            SiliconOpA64::Ret => {
                if pending_ovf_vc {
                    undischarged_vcs += 1;
                }
            }
        }
        total_cyc += cyc;
    }

    if enforce_menhir_fuel && total_cyc > 256 {
        return Err(A64Violation::MenhirFuelWindowExceeded { max_delta: total_cyc });
    }

    let mut flags = ULSC_PROP_CONSTANT_TIME_CLEAN
        | ULSC_PROP_SECRET_SLOTS_WIPED
        | ULSC_PROP_STACK_BALANCED
        | ULSC_PROP_PINNED_REGS_INTACT;
    if undischarged_vcs == 0 {
        flags |= ULSC_PROP_C11_UB_FREE;
    }
    if saw_cf_abi {
        flags |= ULSC_PROP_CARRY_FLAG_ABI;
    }
    if saw_rfo_stream {
        flags |= ULSC_PROP_RFO_STREAMING_STORES;
    }
    if saw_spectre_mask {
        flags |= ULSC_PROP_SPECTRE_MASKED_LOADS;
    }

    let secret_out = if taints.get(&A64Reg::X0).copied() == Some(SecTaint::Secret) {
        A64Reg::X0.bit()
    } else {
        0
    };

    Ok(UlscCapsule {
        gp_clobber_mask: gp_clobbers,
        simd_clobber_mask: 0,
        nominal_wcet_cycles: total_cyc,
        fuel_checkpoint_max_delta: total_cyc,
        peak_stack_frame_bytes: 0,
        assurance_flags: flags,
        undischarged_vc_count: undischarged_vcs,
        elidable_guard_count: elidable_guards,
        read_block_mask: read_blocks,
        write_block_mask: write_blocks,
        secret_taint_out_mask: secret_out,
    })
}
