//! Direct ARM64 (`aarch64` / ARMv8-A A64) 32-Bit Machine-Code Emitter & Zero-Linker `ELF64` Writer.
//!
//! Emits exact 32-bit little-endian ARMv8-A A64 instruction words paired 1:1 with
//! `ulsc_condense::aarch64::SiliconOpA64` droplets, condensing into the exact same
//! 64-byte `UlscCapsule` used by x86-64.

use std::collections::{BTreeMap, BTreeSet};
use ulsc_condense::aarch64::{condense_aarch64_stream, A64Reg, A64Violation, SiliconOpA64};
use ulsc_condense::bubble::{
    condense_rule_trace, parse_typed_isa_catalog, BubbleViolation, RuleInvocation,
};
use crate::NativeThunk;

pub const A64_COND_EQ: u32 = 0x0;
pub const A64_COND_NE: u32 = 0x1;
pub const A64_COND_CS: u32 = 0x2; // C == 1 (ULSC Error exit flag)
pub const A64_COND_LO: u32 = 0x3; // C == 0 (Unsigned borrow)
pub const A64_COND_VS: u32 = 0x6; // V == 1 (Signed 32-bit C11 overflow)

#[derive(Debug, Default)]
pub struct A64DirectEmitter {
    bytes: Vec<u8>,
    asm_lines: Vec<String>,
    ops: Vec<SiliconOpA64>,
}

fn hex4(le: [u8; 4]) -> String {
    format!("{:02x}{:02x}{:02x}{:02x}", le[0], le[1], le[2], le[3])
}

impl A64DirectEmitter {
    fn push_word(&mut self, word: u32, mnemonic: impl Into<String>, op: SiliconOpA64) {
        let off = self.bytes.len();
        let le = word.to_le_bytes();
        self.bytes.extend_from_slice(&le);
        let hex = hex4(le);
        self.asm_lines.push(format!("0x{off:02x}: {hex}  {}", mnemonic.into()));
        self.ops.push(op);
    }

    pub fn movz_w(&mut self, dst: A64Reg, imm16: u16) {
        let rd = dst as u32;
        let w = 0x5280_0000 | (u32::from(imm16) << 5) | (rd & 31);
        self.push_word(w, format!("movz w{rd}, #0x{imm16:x}"), SiliconOpA64::MovImm { dst });
    }

    pub fn and_w_pow2_mask(&mut self, dst: A64Reg, src: A64Reg, k_bits: u8) {
        let rd = dst as u32;
        let rn = src as u32;
        let imms = u32::from(k_bits.saturating_sub(1));
        let mask_val = (1u32 << k_bits) - 1;
        let w = 0x1200_0000 | (imms << 10) | ((rn & 31) << 5) | (rd & 31);
        self.push_word(
            w,
            format!("and w{rd}, w{rn}, #0x{mask_val:x}"),
            SiliconOpA64::AndMaskPow2 { dst, src, k_bits },
        );
    }

    pub fn ldr_x_scaled_lsl3(&mut self, dst: A64Reg, base: A64Reg, idx: A64Reg, block_id: u8) {
        let rt = dst as u32;
        let rn = base as u32;
        let rm = idx as u32;
        let w = 0xF860_7800 | ((rm & 31) << 16) | ((rn & 31) << 5) | (rt & 31);
        self.push_word(
            w,
            format!("ldr x{rt}, [x{rn}, x{rm}, lsl #3]"),
            SiliconOpA64::LdrScaledMasked64 { dst, base, idx, block_id },
        );
    }

    pub fn ldr_w_uoff(&mut self, dst: A64Reg, base: A64Reg, byte_off: u16, block_id: u8) {
        let rt = dst as u32;
        let rn = base as u32;
        let scaled = u32::from(byte_off / 4) & 0xFFF;
        let w = 0xB940_0000 | (scaled << 10) | ((rn & 31) << 5) | (rt & 31);
        self.push_word(
            w,
            format!("ldr w{rt}, [x{rn}, #{byte_off}]"),
            SiliconOpA64::LdrImmOffset { dst, base, block_id },
        );
    }

    pub fn str_w_uoff(&mut self, src: A64Reg, base: A64Reg, byte_off: u16, block_id: u8) {
        let rt = src as u32;
        let rn = base as u32;
        let scaled = u32::from(byte_off / 4) & 0xFFF;
        let w = 0xB900_0000 | (scaled << 10) | ((rn & 31) << 5) | (rt & 31);
        self.push_word(
            w,
            format!("str w{rt}, [x{rn}, #{byte_off}]"),
            SiliconOpA64::StrImmOffset { src, base, block_id, non_temporal: false },
        );
    }

    pub fn adds_w_checked(&mut self, dst: A64Reg, lhs: A64Reg, rhs: A64Reg, ovf_proven_false: bool) {
        let rd = dst as u32;
        let rn = lhs as u32;
        let rm = rhs as u32;
        let w = 0x2B00_0000 | ((rm & 31) << 16) | ((rn & 31) << 5) | (rd & 31);
        self.push_word(
            w,
            format!("adds w{rd}, w{rn}, w{rm}"),
            SiliconOpA64::AddsChecked32 { dst, lhs, rhs, ovf_proven_false },
        );
    }

    pub fn add_x_reg(&mut self, dst: A64Reg, lhs: A64Reg, rhs: A64Reg) {
        let rd = dst as u32;
        let rn = lhs as u32;
        let rm = rhs as u32;
        let w = 0x8B00_0000 | ((rm & 31) << 16) | ((rn & 31) << 5) | (rd & 31);
        self.push_word(w, format!("add x{rd}, x{rn}, x{rm}"), SiliconOpA64::AluPure { dst, lhs, rhs });
    }

    pub fn lsr_x_32(&mut self, dst: A64Reg, src: A64Reg) {
        let rd = dst as u32;
        let rn = src as u32;
        let w = 0xD360_FC00 | ((rn & 31) << 5) | (rd & 31);
        self.push_word(w, format!("lsr x{rd}, x{rn}, #32"), SiliconOpA64::MovReg { dst, src });
    }

    pub fn mov_w(&mut self, dst: A64Reg, src: A64Reg) {
        let rd = dst as u32;
        let rm = src as u32;
        let w = 0x2A00_03E0 | ((rm & 31) << 16) | (rd & 31);
        self.push_word(w, format!("mov w{rd}, w{rm}"), SiliconOpA64::MovReg { dst, src });
    }

    pub fn b_vs_ovf_trap(&mut self, inst_offset: i32, proven_elidable: bool) {
        let imm19 = u32::from_ne_bytes(inst_offset.to_ne_bytes()) & 0x7_FFFF;
        let w = 0x5400_0000 | (imm19 << 5) | A64_COND_VS;
        self.push_word(
            w,
            format!("b.vs {:+}", inst_offset * 4),
            SiliconOpA64::BranchCondA64 { is_overflow_trap: true, proven_elidable },
        );
    }

    /// Sets `NZCV.C = 0` (`Ok` under ULSC Carry-Flag Error ABI) without modifying `W0`.
    pub fn cmn_wzr_clc_ok(&mut self) {
        self.push_word(0x2B1F_03FF, "cmn wzr, wzr // C=0 (Ok)", SiliconOpA64::SetCarryFlagA64 { c_val: false });
    }

    /// Sets `NZCV.C = 1` (`Fail` under ULSC Carry-Flag Error ABI) without modifying `W0`.
    pub fn cmp_wzr_stc_err(&mut self) {
        self.push_word(0x6B1F_03FF, "cmp wzr, wzr // C=1 (Err)", SiliconOpA64::SetCarryFlagA64 { c_val: true });
    }

    pub fn ret(&mut self) {
        self.push_word(0xD65F_03C0, "ret", SiliconOpA64::Ret);
    }

    /// Condenses emitted ARM64 A64 instructions into a verified `NativeThunk`.
    ///
    /// # Errors
    /// Propagates any `A64Violation` from `condense_aarch64_stream`.
    pub fn finalize_thunk(
        self,
        symbol_name: impl Into<String>,
        enforce_menhir_fuel: bool,
    ) -> Result<NativeThunk, A64Violation> {
        let ulsc_capsule = condense_aarch64_stream(&BTreeMap::new(), &self.ops, enforce_menhir_fuel)?;
        Ok(NativeThunk {
            symbol_name: symbol_name.into(),
            code_bytes: self.bytes,
            asm_lens_lines: self.asm_lines,
            ulsc_capsule,
            bubbled_trace: None,
        })
    }
}

/// Emits a standalone deterministic Linux ARM64 (`EM_AARCH64 = 0xB7`) `ELF64` executable.
///
/// # Panics
/// Panics only if `120 + machine_payload.len()` overflows `usize`.
#[must_use]
pub fn emit_standalone_linux_elf64_aarch64(machine_payload: &[u8]) -> Vec<u8> {
    const BASE_VADDR: u64 = 0x0040_0000;
    const HDR_LEN: u64 = 64 + 56;
    let entry_vaddr = BASE_VADDR + HDR_LEN;
    let total_size = HDR_LEN + (machine_payload.len() as u64);

    let mut out = Vec::with_capacity(usize::try_from(total_size).expect("fits usize"));
    out.extend_from_slice(&[0x7F, b'E', b'L', b'F', 2, 1, 1, 0]);
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(&2u16.to_le_bytes());      // ET_EXEC
    out.extend_from_slice(&0x00B7u16.to_le_bytes()); // EM_AARCH64 (183)
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&entry_vaddr.to_le_bytes());
    out.extend_from_slice(&64u64.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&64u16.to_le_bytes());
    out.extend_from_slice(&56u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());

    out.extend_from_slice(&1u32.to_le_bytes());      // PT_LOAD
    out.extend_from_slice(&5u32.to_le_bytes());      // PF_R | PF_X
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&BASE_VADDR.to_le_bytes());
    out.extend_from_slice(&BASE_VADDR.to_le_bytes());
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&0x1_0000u64.to_le_bytes()); // 64 KiB ARM64 page alignment

    out.extend_from_slice(machine_payload);
    out
}

/// Compiles the Spectre-masked `sum_graph_hops` fused 64-bit load kernel to ARM64 A64 bytes.
///
/// # Errors
/// Propagates any `A64Violation` from Stratum-0 condensation.
pub fn build_a64_sum_graph_hops_thunk() -> Result<NativeThunk, A64Violation> {
    let mut em = A64DirectEmitter::default();
    em.movz_w(A64Reg::X9, 0);
    em.and_w_pow2_mask(A64Reg::X1, A64Reg::X1, 10);
    em.ldr_x_scaled_lsl3(A64Reg::X8, A64Reg::X0, A64Reg::X1, 0);
    em.mov_w(A64Reg::X10, A64Reg::X8);
    em.add_x_reg(A64Reg::X9, A64Reg::X9, A64Reg::X10);
    em.lsr_x_32(A64Reg::X1, A64Reg::X8);
    em.add_x_reg(A64Reg::X0, A64Reg::X9, A64Reg::Xzr);
    em.cmn_wzr_clc_ok();
    em.ret();
    em.finalize_thunk("net.wire_graph::sum_graph_hops [aarch64]", true)
}

/// Compiles docked ISO C11 `step_counter(int * restrict counter, int delta)` to ARM64 A64 bytes,
/// demonstrating `U5` overflow-branch deletion when caller bounds discharge C11 signed overflow.
///
/// # Errors
/// Propagates any `A64Violation` from Stratum-0 condensation.
pub fn build_a64_c11_step_counter_thunk(ovf_proven_false: bool) -> Result<NativeThunk, A64Violation> {
    let mut em = A64DirectEmitter::default();
    em.ldr_w_uoff(A64Reg::X8, A64Reg::X0, 0, 0);
    em.adds_w_checked(A64Reg::X8, A64Reg::X8, A64Reg::X1, ovf_proven_false);
    if !ovf_proven_false {
        em.b_vs_ovf_trap(5, false);
    }
    em.str_w_uoff(A64Reg::X8, A64Reg::X0, 0, 1);
    em.mov_w(A64Reg::X0, A64Reg::X8);
    em.cmn_wzr_clc_ok();
    em.ret();
    if !ovf_proven_false {
        em.movz_w(A64Reg::X0, 0x0E11);
        em.cmp_wzr_stc_err();
        em.ret();
    }
    em.finalize_thunk("c11::step_counter [aarch64]", true)
}

/// Emits and algebraically bubbles a composite ARM64 A64 kernel combining:
///   1. Constant-time 128-bit Carry-Chain Exact Addition (`adds x0, x0, x2` -> `adcs x1, x1, x3`),
///   2. Fused 1-Branch Spatial + Temporal Generational Guard (`cmp w4, w5` -> `ccmp w6, w7, #0, hs` -> `b.ne`),
///   3. Menhir Pass-5 Cycle-Fuel Lease (`subs x28, x28, #16`) and `cmn wzr, wzr` (`C=0` Ok) return.
///
/// # Errors
/// Fails closed with `BubbleViolation` if any `.ulsc` Separation-Logic law fails.
pub fn build_bubbled_a64_primitives_showcase_thunk() -> Result<NativeThunk, BubbleViolation> {
    let cat = parse_typed_isa_catalog(include_str!("../../../isa/aarch64_core.ulsc"))
        .map_err(|e| BubbleViolation::UnknownRule { step: 0, rule: e })?;

    let words: &[(u32, &str, RuleInvocation)] = &[
        (
            0xAB02_0000,
            "adds x0, x0, x2",
            RuleInvocation::new("a64.adds_x_carry_init", &["x0", "x0", "x2"]),
        ),
        (
            0xBA03_0021,
            "adcs x1, x1, x3",
            RuleInvocation::new("a64.adcs_x_carry_chain", &["x1", "x1", "x3"]),
        ),
        (
            0x6B05_009F,
            "cmp w4, w5",
            RuleInvocation::new("a64.cmp_bounds_u32", &["w4", "w5"]),
        ),
        (
            0x7A47_20C0,
            "ccmp w6, w7, #0x0, hs // fused bounds && gen",
            RuleInvocation::new("a64.ccmp_gen_eq_u32", &["w6", "w7"]),
        ),
        (
            0x5400_0081,
            "b.ne +16",
            RuleInvocation::new("a64.b_ne_cap_exit", &["+16"]),
        ),
        (
            0xF100_439C,
            "subs x28, x28, #0x10 // Menhir fuel lease",
            RuleInvocation::new("a64.subs_x28_fuel_lease", &["16"]),
        ),
        (
            0x2B1F_03FF,
            "cmn wzr, wzr // C=0 (Ok)",
            RuleInvocation::new("a64.cmn_wzr_clc_ok", &[]),
        ),
    ];

    let mut code_bytes = Vec::with_capacity((words.len() + 1) * 4);
    let mut asm_lens_lines = Vec::with_capacity(words.len() + 1);
    let mut trace = Vec::with_capacity(words.len());

    for (w, mnem, call) in words {
        let off = code_bytes.len();
        let le = w.to_le_bytes();
        code_bytes.extend_from_slice(&le);
        let hex = hex4(le);
        asm_lens_lines.push(format!("0x{off:02x}: {hex}  {mnem}"));
        trace.push(call.clone());
    }
    let ret_off = code_bytes.len();
    let ret_le = 0xD65F_03C0u32.to_le_bytes();
    code_bytes.extend_from_slice(&ret_le);
    let ret_hex = hex4(ret_le);
    asm_lens_lines.push(format!("0x{ret_off:02x}: {ret_hex}  ret"));

    let report = condense_rule_trace(&cat, &BTreeMap::new(), &BTreeSet::new(), &trace, true)?;
    let ulsc_capsule = report.capsule;
    Ok(NativeThunk {
        symbol_name: "ulsc.primitives::wide_add_and_fused_cap [aarch64]".to_owned(),
        code_bytes,
        asm_lens_lines,
        ulsc_capsule,
        bubbled_trace: Some(report),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulsc_condense::{ULSC_PROP_C11_UB_FREE, ULSC_PROP_CARRY_FLAG_ABI, ULSC_PROP_SPECTRE_MASKED_LOADS};

    #[test]
    fn a64_thunks_and_c11_u5_elision_verify_cleanly() {
        let hops = build_a64_sum_graph_hops_thunk().expect("A64 hops condensed");
        assert_ne!(hops.ulsc_capsule.assurance_flags & ULSC_PROP_SPECTRE_MASKED_LOADS, 0);
        assert_ne!(hops.ulsc_capsule.assurance_flags & ULSC_PROP_CARRY_FLAG_ABI, 0);

        let c_dev = build_a64_c11_step_counter_thunk(false).expect("C11 dev thunk");
        let c_rel = build_a64_c11_step_counter_thunk(true).expect("C11 U5 elided thunk");
        assert_eq!(c_dev.code_bytes.len(), 40);
        assert_eq!(c_rel.code_bytes.len(), 24);
        assert_ne!(c_rel.ulsc_capsule.assurance_flags & ULSC_PROP_C11_UB_FREE, 0);

        let elf = emit_standalone_linux_elf64_aarch64(&hops.code_bytes);
        assert_eq!(&elf[0..4], &[0x7F, b'E', b'L', b'F']);
        assert_eq!(u16::from_le_bytes([elf[18], elf[19]]), 0x00B7);
    }
}
