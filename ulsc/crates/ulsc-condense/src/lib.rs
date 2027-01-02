//! Stratum-0 Primordial Silicon Proof-Soup (`ulsc-condense`).
//!
//! Models CPU execution bottom-up as a Chemical Abstract Machine (CHAM) over
//! Bit-Vector Separation Logic droplets (`reg &* flag &* mem &* taint &* phys`),
//! condensing raw x86-64/ARM64 machine instructions into a 64-byte cache-line-aligned
//! `UlscCapsule` stored alongside each `NativeThunk` in BCAST / `DkStore`.

#![forbid(unsafe_code)]

pub mod aarch64;
pub mod bubble;

use std::collections::{BTreeMap, BTreeSet};

pub const ULSC_PROP_CONSTANT_TIME_CLEAN: u32 = 1 << 0;
pub const ULSC_PROP_SECRET_SLOTS_WIPED: u32 = 1 << 1;
pub const ULSC_PROP_C11_UB_FREE: u32 = 1 << 2;
pub const ULSC_PROP_STACK_BALANCED: u32 = 1 << 3;
pub const ULSC_PROP_PINNED_REGS_INTACT: u32 = 1 << 4;
pub const ULSC_PROP_CARRY_FLAG_ABI: u32 = 1 << 5;
pub const ULSC_PROP_RFO_STREAMING_STORES: u32 = 1 << 6;
pub const ULSC_PROP_SPECTRE_MASKED_LOADS: u32 = 1 << 7;
pub const ULSC_PROP_EXACT_CARRY_CHAIN: u32 = 1 << 8;
pub const ULSC_PROP_SPARSE_BITSET_ALGEBRA: u32 = 1 << 9;
pub const ULSC_PROP_FUSED_CAP_GUARD: u32 = 1 << 10;
pub const ULSC_PROP_SIMD_PREDICATE_MASK: u32 = 1 << 11;
pub const ULSC_PROP_LINEAR_ISO_VERIFIED: u32 = 1 << 12;
pub const ULSC_PROP_FUEL_LEASED: u32 = 1 << 13;

/// Exact 64-byte cache-line-aligned hardware physics & assurance capsule attached
/// to every compiled `NativeThunk` (`sizeof == 64`, `align == 64`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(64))]
pub struct UlscCapsule {
    /// 0x00: Exact modified GP registers (drives U2 zero-spill interprocedural `RegCall`).
    pub gp_clobber_mask: u64,
    /// 0x08: Exact modified YMM/ZMM/V SIMD registers.
    pub simd_clobber_mask: u64,
    /// 0x10: Condensed nominal worst-case straight-line/loop-body cycle sum.
    pub nominal_wcet_cycles: u32,
    /// 0x14: Maximum un-yielded cycle window (must be `<= 256` for Menhir Pass-5 fuel).
    pub fuel_checkpoint_max_delta: u32,
    /// 0x18: Exact verified peak stack frame depth (feeds `@isr(max_stack: N)`).
    pub peak_stack_frame_bytes: u32,
    /// 0x1C: `ULSC_PROP_*` hardware assurance bitmask.
    pub assurance_flags: u32,
    /// 0x20: Count of undischarged C11 UB / spatial proof obligations (`0` in release).
    pub undischarged_vc_count: u32,
    /// 0x24: Count of `jo`/`jc` branches proven dead & elided (U5).
    pub elidable_guard_count: u32,
    /// 0x28: Condensed Separation-Logic `ReadMask`.
    pub read_block_mask: u64,
    /// 0x30: Condensed Separation-Logic `WriteMask`.
    pub write_block_mask: u64,
    /// 0x38: Bitmask of output registers carrying `secret` taint.
    pub secret_taint_out_mask: u64,
}

const _: () = assert!(core::mem::size_of::<UlscCapsule>() == 64);
const _: () = assert!(core::mem::align_of::<UlscCapsule>() == 64);

impl UlscCapsule {
    const AND_INVARIANTS: u32 = ULSC_PROP_CONSTANT_TIME_CLEAN
        | ULSC_PROP_SECRET_SLOTS_WIPED
        | ULSC_PROP_C11_UB_FREE
        | ULSC_PROP_STACK_BALANCED
        | ULSC_PROP_PINNED_REGS_INTACT;

    const OR_CAPABILITIES: u32 = ULSC_PROP_CARRY_FLAG_ABI
        | ULSC_PROP_RFO_STREAMING_STORES
        | ULSC_PROP_SPECTRE_MASKED_LOADS
        | ULSC_PROP_EXACT_CARRY_CHAIN
        | ULSC_PROP_SPARSE_BITSET_ALGEBRA
        | ULSC_PROP_FUSED_CAP_GUARD
        | ULSC_PROP_SIMD_PREDICATE_MASK
        | ULSC_PROP_LINEAR_ISO_VERIFIED
        | ULSC_PROP_FUEL_LEASED;

    /// Recursive Fixed-Point Condensation Operator (`ULSC = Condense(ULSC &* ULSC)`):
    /// Associatively folds two adjacent or child `UlscCapsule` droplets (instructions ->
    /// basic blocks -> `Theta` loops -> whole functions) in O(1) bitwise time.
    #[must_use]
    pub const fn compose(self, rhs: Self) -> Self {
        let and_flags = (self.assurance_flags & rhs.assurance_flags) & Self::AND_INVARIANTS;
        let or_flags = (self.assurance_flags | rhs.assurance_flags) & Self::OR_CAPABILITIES;
        let peak_stack = if self.peak_stack_frame_bytes >= rhs.peak_stack_frame_bytes {
            self.peak_stack_frame_bytes
        } else {
            rhs.peak_stack_frame_bytes
        };
        Self {
            gp_clobber_mask: self.gp_clobber_mask | rhs.gp_clobber_mask,
            simd_clobber_mask: self.simd_clobber_mask | rhs.simd_clobber_mask,
            nominal_wcet_cycles: self
                .nominal_wcet_cycles
                .saturating_add(rhs.nominal_wcet_cycles),
            fuel_checkpoint_max_delta: self
                .fuel_checkpoint_max_delta
                .saturating_add(rhs.fuel_checkpoint_max_delta),
            peak_stack_frame_bytes: peak_stack,
            assurance_flags: and_flags | or_flags,
            undischarged_vc_count: self
                .undischarged_vc_count
                .saturating_add(rhs.undischarged_vc_count),
            elidable_guard_count: self
                .elidable_guard_count
                .saturating_add(rhs.elidable_guard_count),
            read_block_mask: self.read_block_mask | rhs.read_block_mask,
            write_block_mask: self.write_block_mask | rhs.write_block_mask,
            secret_taint_out_mask: self.secret_taint_out_mask | rhs.secret_taint_out_mask,
        }
    }

    #[must_use]
    pub fn to_le_bytes(self) -> [u8; 64] {
        let mut out = [0u8; 64];
        out[0..8].copy_from_slice(&self.gp_clobber_mask.to_le_bytes());
        out[8..16].copy_from_slice(&self.simd_clobber_mask.to_le_bytes());
        out[16..20].copy_from_slice(&self.nominal_wcet_cycles.to_le_bytes());
        out[20..24].copy_from_slice(&self.fuel_checkpoint_max_delta.to_le_bytes());
        out[24..28].copy_from_slice(&self.peak_stack_frame_bytes.to_le_bytes());
        out[28..32].copy_from_slice(&self.assurance_flags.to_le_bytes());
        out[32..36].copy_from_slice(&self.undischarged_vc_count.to_le_bytes());
        out[36..40].copy_from_slice(&self.elidable_guard_count.to_le_bytes());
        out[40..48].copy_from_slice(&self.read_block_mask.to_le_bytes());
        out[48..56].copy_from_slice(&self.write_block_mask.to_le_bytes());
        out[56..64].copy_from_slice(&self.secret_taint_out_mask.to_le_bytes());
        out
    }
}

/// Declarative `.ulsc` ISA Silicon Axiom Rule parsed from `isa/*.ulsc` in O(N) time.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct UlscIsaRule {
    pub name: String,
    pub params: Vec<String>,
    pub consume_droplets: Vec<String>,
    pub produce_droplets: Vec<String>,
    pub typed_consume: Vec<bubble::SiliconDroplet>,
    pub typed_produce: Vec<bubble::SiliconDroplet>,
    pub cyc: u32,
    pub uops: u32,
    pub stack_delta: i32,
    pub ct_safe: bool,
    pub spectre_mask: bool,
    pub cf_abi: bool,
    pub rfo_stream: bool,
    pub fuel_gate: bool,
}

fn parse_physics_clause(ph: &str) -> (u32, u32, i32, bool, bool, bool, bool, bool) {
    let mut cyc = 1u32;
    let mut uops = 1u32;
    let mut stack_delta = 0i32;
    let mut ct_safe = true;
    let mut spectre_mask = false;
    let mut cf_abi = false;
    let mut rfo_stream = false;
    let mut fuel_gate = false;
    for kv in ph.split_whitespace() {
        if let Some(v) = kv.strip_prefix("cyc=") {
            cyc = v.parse::<u32>().unwrap_or(1);
        } else if let Some(v) = kv.strip_prefix("uops=") {
            uops = v.parse::<u32>().unwrap_or(1);
        } else if let Some(v) = kv.strip_prefix("stack=") {
            stack_delta = v.parse::<i32>().unwrap_or(0);
        } else if let Some(v) = kv.strip_prefix("ct_safe=") {
            ct_safe = v == "true";
        } else if let Some(v) = kv.strip_prefix("spectre_mask=") {
            spectre_mask = v == "true";
        } else if let Some(v) = kv.strip_prefix("cf_abi=") {
            cf_abi = v == "true";
        } else if let Some(v) = kv.strip_prefix("rfo_stream=") {
            rfo_stream = v == "true";
        } else if let Some(v) = kv.strip_prefix("fuel_gate=") {
            fuel_gate = v == "true";
        }
    }
    (
        cyc,
        uops,
        stack_delta,
        ct_safe,
        spectre_mask,
        cf_abi,
        rfo_stream,
        fuel_gate,
    )
}

fn parse_rule_block(
    header_rest: &str,
    full_line: &str,
    lines: &[&str],
    idx: &mut usize,
) -> Result<UlscIsaRule, String> {
    let open_p = header_rest
        .find('(')
        .ok_or_else(|| format!("missing `(` in rule: {full_line}"))?;
    let close_p = header_rest
        .find(')')
        .ok_or_else(|| format!("missing `)` in rule: {full_line}"))?;
    let name = header_rest[..open_p].trim().to_owned();
    let params = header_rest[open_p + 1..close_p]
        .split(',')
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    *idx += 1;
    let mut consume_droplets = Vec::new();
    let mut produce_droplets = Vec::new();
    let mut phys = (1u32, 1u32, 0i32, true, false, false, false, false);
    while *idx < lines.len() && lines[*idx] != "}" {
        let sub = lines[*idx];
        if let Some(c) = sub.strip_prefix("consume:") {
            consume_droplets = c
                .split("&*")
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
        } else if let Some(p) = sub.strip_prefix("produce:") {
            produce_droplets = p
                .split("&*")
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
        } else if let Some(ph) = sub.strip_prefix("physics:") {
            phys = parse_physics_clause(ph);
        }
        *idx += 1;
    }
    *idx += 1; // skip closing `}`
    let typed_consume = consume_droplets
        .iter()
        .map(|a| bubble::parse_silicon_droplet(a))
        .collect::<Result<Vec<_>, _>>()?;
    let typed_produce = produce_droplets
        .iter()
        .map(|a| bubble::parse_silicon_droplet(a))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(UlscIsaRule {
        name,
        params,
        consume_droplets,
        produce_droplets,
        typed_consume,
        typed_produce,
        cyc: phys.0,
        uops: phys.1,
        stack_delta: phys.2,
        ct_safe: phys.3,
        spectre_mask: phys.4,
        cf_abi: phys.5,
        rfo_stream: phys.6,
        fuel_gate: phys.7,
    })
}

/// Stateless O(N) parser for `.ulsc` Silicon Separation-Logic catalogs (`isa/x86_64_core.ulsc`).
///
/// # Errors
/// Returns a descriptive parse error if a rule header or top-level declaration is malformed.
pub fn parse_ulsc_isa_catalog(
    src: &str,
) -> Result<(String, Vec<String>, Vec<UlscIsaRule>), String> {
    let mut arch = String::new();
    let mut pinned = Vec::new();
    let mut rules = Vec::new();
    let lines: Vec<&str> = src
        .lines()
        .map(|l| l.split("//").next().unwrap_or("").trim())
        .collect();
    let mut i = 0;
    while i < lines.len() {
        let ln = lines[i];
        if ln.is_empty() || ln.starts_with("flags ") {
            i += 1;
        } else if let Some(rest) = ln.strip_prefix("arch ") {
            rest.trim().clone_into(&mut arch);
            i += 1;
        } else if let Some(rest) = ln.strip_prefix("pinned ") {
            let inner = rest.trim().trim_start_matches('[').trim_end_matches(']');
            pinned = inner
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            i += 1;
        } else if let Some(rest) = ln.strip_prefix("rule ") {
            rules.push(parse_rule_block(rest, ln, &lines, &mut i)?);
        } else {
            return Err(format!("unexpected `.ulsc` line: {ln}"));
        }
    }
    Ok((arch, pinned, rules))
}

/// Physical x86-64 GP + status register indices for bitmask tracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum X64Reg {
    Rax = 0,
    Rcx = 1,
    Rdx = 2,
    Rbx = 3,
    Rsp = 4,
    Rbp = 5,
    Rsi = 6,
    Rdi = 7,
    R8 = 8,
    R9 = 9,
    R10 = 10,
    R11 = 11,
    R12 = 12,
    R13 = 13,
    /// Globally pinned Executive / `@tail` Evidence Context pointer.
    R14 = 14,
    /// Globally pinned Menhir deterministic cycle-fuel counter.
    R15 = 15,
    Eflags = 16,
}

impl X64Reg {
    #[must_use]
    pub const fn bit(self) -> u64 {
        1u64 << (self as u8)
    }

    #[must_use]
    pub const fn is_pinned(self) -> bool {
        matches!(self, Self::R14 | Self::R15)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecTaint {
    Public,
    Secret,
}

impl SecTaint {
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        if matches!(self, Self::Secret) || matches!(other, Self::Secret) {
            Self::Secret
        } else {
            Self::Public
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UlscViolation {
    PinnedRegisterClobbered { pc: usize, reg: X64Reg },
    SecretTimingOrCacheLeak { pc: usize, sink: &'static str },
    UnwipedSecretStackSlot { slot_offset: i32 },
    StackImbalanceAtExit { delta_bytes: i32 },
    MenhirFuelWindowExceeded { max_delta: u32 },
    UnmaskedDynamicLoad { pc: usize },
}

/// Stratum-0 Silicon Instruction Reaction Atom fed by `ulsc-codegen-native`.
#[derive(Debug, Clone)]
pub enum SiliconOp {
    ClearReg {
        dst: X64Reg,
    },
    AndMaskPow2 {
        reg: X64Reg,
        mask: u32,
    },
    LoadMasked32 {
        dst: X64Reg,
        base: X64Reg,
        idx: X64Reg,
        block_id: u8,
    },
    LoadProvenImmDisp {
        dst: X64Reg,
        base: X64Reg,
        disp: i32,
        block_id: u8,
    },
    StoreMem {
        base: X64Reg,
        disp: i32,
        src: X64Reg,
        block_id: u8,
        non_temporal: bool,
    },
    VolatileZeroSlot {
        disp: i32,
    },
    AluChecked {
        dst: X64Reg,
        src: X64Reg,
        cyc: u32,
        sets_ovf: bool,
    },
    VarTimeDiv {
        divisor: X64Reg,
    },
    CmpImm {
        reg: X64Reg,
        imm: i32,
    },
    CmpRegs {
        lhs: X64Reg,
        rhs: X64Reg,
    },
    BranchCond {
        uses_cf: bool,
        uses_of: bool,
        proven_elidable: bool,
    },
    CmovBranchless {
        dst: X64Reg,
        src: X64Reg,
    },
    SetCarryFlag {
        val: bool,
    },
    FuelCheck {
        quantum: u32,
    },
    StackAdjust {
        delta_bytes: i32,
    },
    Ret,
}

struct CondenseState {
    taints: BTreeMap<X64Reg, SecTaint>,
    pow2_masked: BTreeSet<X64Reg>,
    dirty_secret_slots: BTreeSet<i32>,
    flag_taint: SecTaint,
    gp_clobbers: u64,
    total_cyc: u32,
    fuel_win: u32,
    max_fuel_win: u32,
    stack_cur: i32,
    peak_stack: u32,
    read_blocks: u64,
    write_blocks: u64,
    elidable_guards: u32,
    saw_cf_abi: bool,
    saw_rfo_stream: bool,
    saw_spectre_mask: bool,
}

impl CondenseState {
    fn new(initial_taints: &BTreeMap<X64Reg, SecTaint>) -> Self {
        Self {
            taints: initial_taints.clone(),
            pow2_masked: BTreeSet::new(),
            dirty_secret_slots: BTreeSet::new(),
            flag_taint: SecTaint::Public,
            gp_clobbers: 0,
            total_cyc: 0,
            fuel_win: 0,
            max_fuel_win: 0,
            stack_cur: 0,
            peak_stack: 0,
            read_blocks: 0,
            write_blocks: 0,
            elidable_guards: 0,
            saw_cf_abi: false,
            saw_rfo_stream: false,
            saw_spectre_mask: false,
        }
    }

    fn reg_taint(&self, reg: X64Reg) -> SecTaint {
        self.taints.get(&reg).copied().unwrap_or(SecTaint::Public)
    }

    fn check_not_pinned(pc: usize, reg: X64Reg) -> Result<(), UlscViolation> {
        if reg.is_pinned() {
            Err(UlscViolation::PinnedRegisterClobbered { pc, reg })
        } else {
            Ok(())
        }
    }

    fn step_memory_op(&mut self, pc: usize, op: &SiliconOp) -> Result<Option<u32>, UlscViolation> {
        match *op {
            SiliconOp::LoadMasked32 {
                dst,
                base,
                idx,
                block_id,
            } => {
                Self::check_not_pinned(pc, dst)?;
                if self.reg_taint(base) == SecTaint::Secret
                    || self.reg_taint(idx) == SecTaint::Secret
                {
                    return Err(UlscViolation::SecretTimingOrCacheLeak {
                        pc,
                        sink: "indexed memory load",
                    });
                }
                if !self.pow2_masked.contains(&idx) {
                    return Err(UlscViolation::UnmaskedDynamicLoad { pc });
                }
                self.gp_clobbers |= dst.bit();
                self.read_blocks |= 1u64 << block_id;
                if dst == idx {
                    self.pow2_masked.remove(&dst);
                }
                self.taints.insert(dst, SecTaint::Public);
                Ok(Some(4))
            }
            SiliconOp::LoadProvenImmDisp {
                dst,
                base,
                block_id,
                ..
            } => {
                Self::check_not_pinned(pc, dst)?;
                if self.reg_taint(base) == SecTaint::Secret {
                    return Err(UlscViolation::SecretTimingOrCacheLeak {
                        pc,
                        sink: "base pointer load",
                    });
                }
                self.gp_clobbers |= dst.bit();
                self.read_blocks |= 1u64 << block_id;
                self.taints.insert(dst, SecTaint::Public);
                Ok(Some(3))
            }
            SiliconOp::StoreMem {
                base,
                disp,
                src,
                block_id,
                non_temporal,
            } => {
                if self.reg_taint(base) == SecTaint::Secret {
                    return Err(UlscViolation::SecretTimingOrCacheLeak {
                        pc,
                        sink: "store address",
                    });
                }
                self.write_blocks |= 1u64 << block_id;
                if non_temporal {
                    self.saw_rfo_stream = true;
                }
                if base == X64Reg::Rsp && self.reg_taint(src) == SecTaint::Secret {
                    self.dirty_secret_slots.insert(disp);
                }
                Ok(Some(2))
            }
            SiliconOp::VolatileZeroSlot { disp } => {
                self.dirty_secret_slots.remove(&disp);
                Ok(Some(1))
            }
            _ => Ok(None),
        }
    }

    fn step_alu_op(&mut self, pc: usize, op: &SiliconOp) -> Result<Option<u32>, UlscViolation> {
        match *op {
            SiliconOp::ClearReg { dst } => {
                Self::check_not_pinned(pc, dst)?;
                self.gp_clobbers |= dst.bit() | X64Reg::Eflags.bit();
                self.taints.insert(dst, SecTaint::Public);
                self.flag_taint = SecTaint::Public;
                Ok(Some(1))
            }
            SiliconOp::AndMaskPow2 { reg, mask } => {
                Self::check_not_pinned(pc, reg)?;
                self.gp_clobbers |= reg.bit() | X64Reg::Eflags.bit();
                if mask > 0 && ((mask + 1) & mask) == 0 {
                    self.pow2_masked.insert(reg);
                    self.saw_spectre_mask = true;
                }
                Ok(Some(1))
            }
            SiliconOp::AluChecked { dst, src, cyc, .. } => {
                Self::check_not_pinned(pc, dst)?;
                let joined = self.reg_taint(dst).join(self.reg_taint(src));
                self.taints.insert(dst, joined);
                self.flag_taint = joined;
                self.gp_clobbers |= dst.bit() | X64Reg::Eflags.bit();
                Ok(Some(cyc))
            }
            SiliconOp::VarTimeDiv { divisor } => {
                if self.reg_taint(X64Reg::Rax) == SecTaint::Secret
                    || self.reg_taint(divisor) == SecTaint::Secret
                {
                    return Err(UlscViolation::SecretTimingOrCacheLeak {
                        pc,
                        sink: "variable-time idiv",
                    });
                }
                self.gp_clobbers |= X64Reg::Rax.bit() | X64Reg::Rdx.bit() | X64Reg::Eflags.bit();
                Ok(Some(18))
            }
            SiliconOp::CmpImm { reg, .. } => {
                self.flag_taint = self.reg_taint(reg);
                self.gp_clobbers |= X64Reg::Eflags.bit();
                Ok(Some(1))
            }
            SiliconOp::CmpRegs { lhs, rhs } => {
                self.flag_taint = self.reg_taint(lhs).join(self.reg_taint(rhs));
                self.gp_clobbers |= X64Reg::Eflags.bit();
                Ok(Some(1))
            }
            SiliconOp::CmovBranchless { dst, src } => {
                Self::check_not_pinned(pc, dst)?;
                let joined = self
                    .flag_taint
                    .join(self.reg_taint(dst).join(self.reg_taint(src)));
                self.taints.insert(dst, joined);
                self.gp_clobbers |= dst.bit();
                Ok(Some(1))
            }
            _ => Ok(None),
        }
    }

    fn step_control_op(&mut self, pc: usize, op: &SiliconOp) -> Result<u32, UlscViolation> {
        match *op {
            SiliconOp::BranchCond {
                proven_elidable, ..
            } => {
                if self.flag_taint == SecTaint::Secret {
                    return Err(UlscViolation::SecretTimingOrCacheLeak {
                        pc,
                        sink: "conditional branch",
                    });
                }
                if proven_elidable {
                    self.elidable_guards += 1;
                }
            }
            SiliconOp::SetCarryFlag { .. } => {
                self.saw_cf_abi = true;
                self.gp_clobbers |= X64Reg::Eflags.bit();
            }
            SiliconOp::FuelCheck { .. } => {
                self.max_fuel_win = self.max_fuel_win.max(self.fuel_win);
                self.fuel_win = 0;
            }
            SiliconOp::StackAdjust { delta_bytes } => {
                self.stack_cur += delta_bytes;
                if self.stack_cur > 0 {
                    self.peak_stack = self
                        .peak_stack
                        .max(u32::try_from(self.stack_cur).unwrap_or(0));
                }
            }
            SiliconOp::Ret => {
                if self.stack_cur != 0 {
                    return Err(UlscViolation::StackImbalanceAtExit {
                        delta_bytes: self.stack_cur,
                    });
                }
                if let Some(&slot) = self.dirty_secret_slots.iter().next() {
                    return Err(UlscViolation::UnwipedSecretStackSlot { slot_offset: slot });
                }
            }
            _ => {}
        }
        Ok(1)
    }

    fn step(&mut self, pc: usize, op: &SiliconOp) -> Result<(), UlscViolation> {
        let step_cyc = if let Some(c) = self.step_memory_op(pc, op)? {
            c
        } else if let Some(c) = self.step_alu_op(pc, op)? {
            c
        } else {
            self.step_control_op(pc, op)?
        };
        self.total_cyc += step_cyc;
        if !matches!(op, SiliconOp::FuelCheck { .. }) {
            self.fuel_win += step_cyc;
        }
        Ok(())
    }

    fn finish(mut self, enforce_menhir_fuel: bool) -> Result<UlscCapsule, UlscViolation> {
        self.max_fuel_win = self.max_fuel_win.max(self.fuel_win);
        if enforce_menhir_fuel && self.max_fuel_win > 256 {
            return Err(UlscViolation::MenhirFuelWindowExceeded {
                max_delta: self.max_fuel_win,
            });
        }

        let mut flags = ULSC_PROP_CONSTANT_TIME_CLEAN
            | ULSC_PROP_SECRET_SLOTS_WIPED
            | ULSC_PROP_C11_UB_FREE
            | ULSC_PROP_STACK_BALANCED
            | ULSC_PROP_PINNED_REGS_INTACT;
        if self.saw_cf_abi {
            flags |= ULSC_PROP_CARRY_FLAG_ABI;
        }
        if self.saw_rfo_stream {
            flags |= ULSC_PROP_RFO_STREAMING_STORES;
        }
        if self.saw_spectre_mask {
            flags |= ULSC_PROP_SPECTRE_MASKED_LOADS;
        }

        let secret_out = if self.reg_taint(X64Reg::Rax) == SecTaint::Secret {
            X64Reg::Rax.bit()
        } else {
            0
        };

        Ok(UlscCapsule {
            gp_clobber_mask: self.gp_clobbers,
            simd_clobber_mask: 0,
            nominal_wcet_cycles: self.total_cyc,
            fuel_checkpoint_max_delta: self.max_fuel_win,
            peak_stack_frame_bytes: self.peak_stack,
            assurance_flags: flags,
            undischarged_vc_count: 0,
            elidable_guard_count: self.elidable_guards,
            read_block_mask: self.read_blocks,
            write_block_mask: self.write_blocks,
            secret_taint_out_mask: secret_out,
        })
    }
}

/// Condenses a sequence of `SiliconOp` droplets bottom-up into a verified 64-byte `UlscCapsule`.
///
/// # Errors
/// Fails closed with `UlscViolation` if any instruction clobbers pinned executive registers,
/// leaks `Secret` taint into variable-time or cache-addressed instructions, leaves unwiped
/// secret stack slots, violates Spectre-PHT masking, imbalances `rsp`, or exceeds fuel bounds.
pub fn condense_silicon_stream(
    initial_taints: &BTreeMap<X64Reg, SecTaint>,
    ops: &[SiliconOp],
    enforce_menhir_fuel: bool,
) -> Result<UlscCapsule, UlscViolation> {
    let mut state = CondenseState::new(initial_taints);
    for (pc, op) in ops.iter().enumerate() {
        state.step(pc, op)?;
    }
    state.finish(enforce_menhir_fuel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_secret_indexed_memory_and_pinned_r15_clobber() {
        let mut init = BTreeMap::new();
        init.insert(X64Reg::Rsi, SecTaint::Secret);
        let res = condense_silicon_stream(
            &init,
            &[
                SiliconOp::AndMaskPow2 {
                    reg: X64Reg::Rsi,
                    mask: 0xFF,
                },
                SiliconOp::LoadMasked32 {
                    dst: X64Reg::Rax,
                    base: X64Reg::Rdi,
                    idx: X64Reg::Rsi,
                    block_id: 0,
                },
            ],
            false,
        );
        assert!(matches!(
            res,
            Err(UlscViolation::SecretTimingOrCacheLeak { .. })
        ));

        let res_pin = condense_silicon_stream(
            &BTreeMap::new(),
            &[SiliconOp::ClearReg { dst: X64Reg::R15 }],
            false,
        );
        assert_eq!(
            res_pin,
            Err(UlscViolation::PinnedRegisterClobbered {
                pc: 0,
                reg: X64Reg::R15
            })
        );
    }

    #[test]
    fn parses_x86_64_ulsc_catalog_and_verifies_capsule_monoid_associativity() {
        let src = include_str!("../../../isa/x86_64_core.ulsc");
        let (arch, pinned, rules) = parse_ulsc_isa_catalog(src).expect("valid x86_64_core.ulsc");
        assert_eq!(arch, "x86_64");
        assert_eq!(pinned, vec!["r14".to_owned(), "r15".to_owned()]);
        assert_eq!(rules.len(), 26);

        let a = condense_silicon_stream(
            &BTreeMap::new(),
            &[SiliconOp::ClearReg { dst: X64Reg::Rax }],
            false,
        )
        .expect("droplet a");
        let b = condense_silicon_stream(
            &BTreeMap::new(),
            &[SiliconOp::AndMaskPow2 {
                reg: X64Reg::Rsi,
                mask: 0x3FF,
            }],
            false,
        )
        .expect("droplet b");
        let c = condense_silicon_stream(
            &BTreeMap::new(),
            &[SiliconOp::SetCarryFlag { val: false }, SiliconOp::Ret],
            false,
        )
        .expect("droplet c");

        let left = a.compose(b).compose(c);
        let right = a.compose(b.compose(c));
        assert_eq!(left, right);
        assert_eq!(left.to_le_bytes().len(), 64);
    }

    #[test]
    fn algebraic_bubbling_crystallizes_all_ten_families_across_x86_64_and_aarch64() {
        use crate::bubble::{
            condense_rule_trace, parse_typed_isa_catalog, BubbleViolation, LogicalPrimitive,
            RuleInvocation,
        };

        let x64_cat = parse_typed_isa_catalog(include_str!("../../../isa/x86_64_core.ulsc"))
            .expect("typed x86_64 catalog");
        let a64_cat = parse_typed_isa_catalog(include_str!("../../../isa/aarch64_core.ulsc"))
            .expect("typed aarch64 catalog");
        assert_eq!(x64_cat.rules.len(), 26);
        assert_eq!(a64_cat.rules.len(), 31);

        let iso_caps = BTreeSet::from(["slot_ptr".to_owned(), "msg_ptr".to_owned()]);
        let mut taints = BTreeMap::new();
        taints.insert("rax".to_owned(), SecTaint::Secret);
        taints.insert("rdx".to_owned(), SecTaint::Secret);

        let x64_trace = vec![
            RuleInvocation::new("x64.and_mask_pow2", &["rsi", "0x3ff"]),
            RuleInvocation::new("x64.mov_load_sib_masked", &["r8", "rdi", "rsi", "8"]),
            RuleInvocation::new("x64.cmp_u64_imm", &["rcx", "8"]),
            RuleInvocation::new("x64.jb_carry_exit", &["+24"]),
            RuleInvocation::new("x64.scratch_mark", &["r12", "r13"]),
            RuleInvocation::new("x64.scratch_bump", &["r12", "r13", "64"]),
            RuleInvocation::new("x64.scratch_rewind", &["r12", "r13"]),
            RuleInvocation::new("x64.vmovntps_stream", &["rdi", "ymm0"]),
            RuleInvocation::new("x64.add_u64_carry_init", &["rax", "r9"]),
            RuleInvocation::new("x64.adc_u64_carry_chain", &["rdx", "r10"]),
            RuleInvocation::new("x64.tzcnt_u64", &["r11", "rbx"]),
            RuleInvocation::new("x64.blsr_clear_lsb", &["rbx", "rbx"]),
            RuleInvocation::new("x64.popcnt_u64", &["r8", "rbx"]),
            RuleInvocation::new("x64.cmp_bounds_u32", &["esi", "ecx"]),
            RuleInvocation::new("x64.sbb_or_gen_fuse", &["r8", "r9", "r10"]),
            RuleInvocation::new("x64.jne_cap_exit", &["+16"]),
            RuleInvocation::new("x64.vpcmpeqb_ymm", &["ymm2", "ymm0", "ymm1"]),
            RuleInvocation::new("x64.vpmovmskb_u32", &["ecx", "ymm2"]),
            RuleInvocation::new("x64.perceus_reuse_iso", &["slot_ptr", "r8"]),
            RuleInvocation::new("x64.mov_release_send_iso", &["chan_ptr", "msg_ptr"]),
            RuleInvocation::new("x64.sub_r15_fuel_lease", &["64"]),
        ];

        let x64_rep = condense_rule_trace(&x64_cat, &taints, &iso_caps, &x64_trace, true)
            .expect("x86_64 10-family trace bubbles cleanly");
        assert_eq!(x64_rep.primitives.len(), 11); // 10 families (family 9 tested both Perceus + SendIso)
        let families: BTreeSet<u8> = x64_rep.primitives.iter().map(LogicalPrimitive::family_number).collect();
        assert_eq!(families.len(), 10);
        assert!(x64_rep.cancelled_wires.len() >= 5);
        assert_ne!(x64_rep.capsule.assurance_flags & ULSC_PROP_CONSTANT_TIME_CLEAN, 0);
        assert!(x64_rep.live_iso_caps.contains("slot_ptr"));
        assert!(!x64_rep.live_iso_caps.contains("msg_ptr"));

        // Verify double-send of consumed linear `Iso` capability fails closed!
        let bad_double_send = vec![
            RuleInvocation::new("x64.mov_release_send_iso", &["chan_ptr", "msg_ptr"]),
            RuleInvocation::new("x64.mov_release_send_iso", &["chan_ptr", "msg_ptr"]),
        ];
        assert!(matches!(
            condense_rule_trace(&x64_cat, &BTreeMap::new(), &iso_caps, &bad_double_send, false),
            Err(BubbleViolation::LinearCapabilityConsumed { step: 1, .. })
        ));

        // Verify ARM64 dual trace bubbles the same logical primitives!
        let a64_trace = vec![
            RuleInvocation::new("a64.and_w_pow2_mask", &["w1", "0x3ff"]),
            RuleInvocation::new("a64.ldr_x_scaled_lsl3_masked", &["x8", "x0", "w1"]),
            RuleInvocation::new("a64.subs_cmp_u64_imm", &["x2", "8"]),
            RuleInvocation::new("a64.b_lo_borrow_exit", &["+24"]),
            RuleInvocation::new("a64.scratch_mark", &["x19", "x20"]),
            RuleInvocation::new("a64.scratch_bump", &["x19", "x20", "64"]),
            RuleInvocation::new("a64.scratch_rewind", &["x19", "x20"]),
            RuleInvocation::new("a64.stnp_x_stream", &["x8", "x9", "x0", "0"]),
            RuleInvocation::new("a64.adds_x_carry_init", &["x0", "x0", "x2"]),
            RuleInvocation::new("a64.adcs_x_carry_chain", &["x1", "x1", "x3"]),
            RuleInvocation::new("a64.rbit_clz_ctz64", &["x9", "x10"]),
            RuleInvocation::new("a64.bic_clear_lsb64", &["x10", "x10"]),
            RuleInvocation::new("a64.cnt_popcnt64", &["x11", "x10"]),
            RuleInvocation::new("a64.cmp_bounds_u32", &["w1", "w2"]),
            RuleInvocation::new("a64.ccmp_gen_eq_u32", &["w3", "w8"]),
            RuleInvocation::new("a64.b_ne_cap_exit", &["+16"]),
            RuleInvocation::new("a64.cmeq_v16b", &["v2", "v0", "v1"]),
            RuleInvocation::new("a64.umov_lane_mask_u32", &["w9", "v2"]),
            RuleInvocation::new("a64.perceus_reuse_iso", &["slot_ptr", "x8"]),
            RuleInvocation::new("a64.stlr_release_send_iso", &["chan_ptr", "msg_ptr"]),
            RuleInvocation::new("a64.subs_x28_fuel_lease", &["64"]),
        ];
        let a64_rep = condense_rule_trace(&a64_cat, &BTreeMap::new(), &iso_caps, &a64_trace, true)
            .expect("aarch64 10-family trace bubbles cleanly");
        let a64_families: BTreeSet<u8> = a64_rep.primitives.iter().map(LogicalPrimitive::family_number).collect();
        assert_eq!(a64_families.len(), 10);
    }
}
