//! Spec 10: Direct-to-Machine-Code x86-64 Emitter & Zero-Linker ELF64 Builder (`ulsc-codegen-native`).
//!
//! Lowers verified Plane-0 `UlscArena` functions straight into position-independent x86-64
//! machine bytes in memory—spawning zero external `as` or `ld` subprocesses—while simultaneously:
//!   1. Bubbling Stratum-0 `SiliconOp` droplets through `ulsc_condense::condense_silicon_stream`
//!      into a 64-byte `UlscCapsule` capsule (`gp_clobber_mask`, `wcet`, `CF=1` ABI).
//!   2. Projecting "Skin `-1`" (Bidirectional Intel-syntax Assembly + Hex Byte Lens).
//!   3. Packaging deterministic, zero-timestamp standalone Linux x86-64 `ELF64` binaries.

#![forbid(unsafe_code)]

pub mod aarch64;
pub mod lift;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use ulsc_condense::bubble::{
    condense_rule_trace, parse_typed_isa_catalog, BubbledTraceReport, BubbleViolation,
    RuleInvocation,
};
use ulsc_condense::{condense_silicon_stream, SiliconOp, UlscCapsule, UlscViolation, X64Reg};

/// Function-granular compiled machine-code thunk stored in `DkStore` / `.bcast` cache.
#[derive(Debug, Clone)]
pub struct NativeThunk {
    pub symbol_name: String,
    pub code_bytes: Vec<u8>,
    pub asm_lens_lines: Vec<String>,
    pub ulsc_capsule: UlscCapsule,
    pub bubbled_trace: Option<BubbledTraceReport>,
}

/// Direct x86-64 binary opcode encoder paired 1:1 with `ULSC` silicon droplets.
#[derive(Debug, Default)]
pub struct X64DirectEmitter {
    bytes: Vec<u8>,
    asm_lines: Vec<String>,
    silicon_ops: Vec<SiliconOp>,
}

impl X64DirectEmitter {
    fn push_inst(&mut self, raw: &[u8], mnemonic: impl Into<String>, op: SiliconOp) {
        let off = self.bytes.len();
        self.bytes.extend_from_slice(raw);
        let mut hex = String::with_capacity(raw.len() * 2);
        for b in raw {
            let _ = write!(hex, "{b:02x}");
        }
        self.asm_lines
            .push(format!("0x{off:02x}: {hex:<14} {}", mnemonic.into()));
        self.silicon_ops.push(op);
    }

    pub fn xor_eax_eax(&mut self) {
        self.push_inst(
            &[0x31, 0xC0],
            "xor eax, eax",
            SiliconOp::ClearReg { dst: X64Reg::Rax },
        );
    }

    pub fn xor_ecx_ecx(&mut self) {
        self.push_inst(
            &[0x31, 0xC9],
            "xor ecx, ecx",
            SiliconOp::ClearReg { dst: X64Reg::Rcx },
        );
    }

    pub fn and_esi_mask(&mut self, mask: u32) {
        let mut raw = vec![0x81, 0xE6];
        raw.extend_from_slice(&mask.to_le_bytes());
        self.push_inst(
            &raw,
            format!("and esi, 0x{mask:x}"),
            SiliconOp::AndMaskPow2 {
                reg: X64Reg::Rsi,
                mask,
            },
        );
    }

    pub fn mov_r8d_sib_rdi_rsi_scale8(&mut self, block_id: u8) {
        self.push_inst(
            &[0x44, 0x8B, 0x04, 0xF7],
            "mov r8d, dword ptr [rdi + rsi*8]",
            SiliconOp::LoadMasked32 {
                dst: X64Reg::R8,
                base: X64Reg::Rdi,
                idx: X64Reg::Rsi,
                block_id,
            },
        );
    }

    pub fn mov_esi_sib_rdi_rsi_scale8_disp4(&mut self, block_id: u8) {
        self.push_inst(
            &[0x8B, 0x74, 0xF7, 0x04],
            "mov esi, dword ptr [rdi + rsi*8 + 4]",
            SiliconOp::LoadMasked32 {
                dst: X64Reg::Rsi,
                base: X64Reg::Rdi,
                idx: X64Reg::Rsi,
                block_id,
            },
        );
    }

    pub fn add_rax_r8(&mut self) {
        self.push_inst(
            &[0x4C, 0x01, 0xC0],
            "add rax, r8",
            SiliconOp::AluChecked {
                dst: X64Reg::Rax,
                src: X64Reg::R8,
                cyc: 1,
                sets_ovf: true,
            },
        );
    }

    pub fn cmp_rsi_imm8(&mut self, imm: u8) {
        self.push_inst(
            &[0x48, 0x83, 0xFE, imm],
            format!("cmp rsi, 0x{imm:x}"),
            SiliconOp::CmpImm {
                reg: X64Reg::Rsi,
                imm: i32::from(imm),
            },
        );
    }

    pub fn jb_rel8(&mut self, rel8: i8, proven_elidable: bool) {
        self.push_inst(
            &[0x72, rel8.to_le_bytes()[0]],
            format!("jb {rel8:+}"),
            SiliconOp::BranchCond {
                uses_cf: true,
                uses_of: false,
                proven_elidable,
            },
        );
    }

    pub fn clc_ok(&mut self) {
        self.push_inst(&[0xF8], "clc", SiliconOp::SetCarryFlag { val: false });
    }

    pub fn stc_fail(&mut self) {
        self.push_inst(&[0xF9], "stc", SiliconOp::SetCarryFlag { val: true });
    }

    pub fn ret(&mut self) {
        self.push_inst(&[0xC3], "ret", SiliconOp::Ret);
    }

    /// Condenses the emitted silicon instruction stream and seals the `NativeThunk`.
    ///
    /// # Errors
    /// Propagates any `UlscViolation` detected by `condense_silicon_stream`.
    pub fn finalize_thunk(
        self,
        symbol_name: impl Into<String>,
        enforce_menhir_fuel: bool,
    ) -> Result<NativeThunk, UlscViolation> {
        let ulsc_capsule =
            condense_silicon_stream(&BTreeMap::new(), &self.silicon_ops, enforce_menhir_fuel)?;
        Ok(NativeThunk {
            symbol_name: symbol_name.into(),
            code_bytes: self.bytes,
            asm_lens_lines: self.asm_lines,
            ulsc_capsule,
            bubbled_trace: None,
        })
    }
}

/// Emits a deterministic, zero-timestamp, zero-libc standalone Linux x86-64 `ELF64` executable
/// (`120`-byte combined `Elf64_Ehdr` + `Elf64_Phdr` + raw `.text`/`.rodata` bytes).
/// Emits a standalone zero-linker Linux x86-64 `ELF64` binary image.
///
/// # Panics
/// Panics only if `120 + machine_payload.len()` overflows `usize`.
#[must_use]
pub fn emit_standalone_linux_elf64(machine_payload: &[u8]) -> Vec<u8> {
    const BASE_VADDR: u64 = 0x0040_0000;
    const HDR_LEN: u64 = 64 + 56;
    let entry_vaddr = BASE_VADDR + HDR_LEN;
    let total_size = HDR_LEN + (machine_payload.len() as u64);

    let mut out = Vec::with_capacity(usize::try_from(total_size).expect("binary size fits usize"));

    // 64-byte `Elf64_Ehdr`
    out.extend_from_slice(b"\x7FELF");
    out.extend_from_slice(&[2, 1, 1, 0]); // 64-bit, little-endian, v1, SYSV
    out.extend_from_slice(&[0u8; 8]); // S4 reproducible zero pad
    out.extend_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    out.extend_from_slice(&0x3Eu16.to_le_bytes()); // EM_X86_64
    out.extend_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    out.extend_from_slice(&entry_vaddr.to_le_bytes());
    out.extend_from_slice(&64u64.to_le_bytes()); // e_phoff
    out.extend_from_slice(&0u64.to_le_bytes()); // e_shoff = 0 (zero bloat!)
    out.extend_from_slice(&0u32.to_le_bytes()); // e_flags
    out.extend_from_slice(&64u16.to_le_bytes()); // e_ehsize
    out.extend_from_slice(&56u16.to_le_bytes()); // e_phentsize
    out.extend_from_slice(&1u16.to_le_bytes()); // e_phnum = 1 PT_LOAD
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());

    // 56-byte `Elf64_Phdr` (`PT_LOAD`, `PF_R | PF_X`)
    out.extend_from_slice(&1u32.to_le_bytes()); // PT_LOAD
    out.extend_from_slice(&5u32.to_le_bytes()); // PF_R | PF_X
    out.extend_from_slice(&0u64.to_le_bytes()); // p_offset
    out.extend_from_slice(&BASE_VADDR.to_le_bytes());
    out.extend_from_slice(&BASE_VADDR.to_le_bytes());
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&0x1000u64.to_le_bytes()); // 4 KiB page align

    out.extend_from_slice(machine_payload);
    out
}

/// Compiles the Spectre-masked `sum_graph_hops` inner kernel into a verified `NativeThunk`.
///
/// # Errors
/// Returns `UlscViolation` if any Stratum-0 hardware safety invariant fails.
pub fn build_sum_graph_hops_thunk() -> Result<NativeThunk, UlscViolation> {
    let mut em = X64DirectEmitter::default();
    em.xor_eax_eax();
    em.xor_ecx_ecx();
    em.and_esi_mask(0x3FF);
    em.mov_r8d_sib_rdi_rsi_scale8(0);
    em.mov_esi_sib_rdi_rsi_scale8_disp4(0);
    em.add_rax_r8();
    em.clc_ok();
    em.ret();
    em.finalize_thunk("net.wire_graph::sum_graph_hops", true)
}

/// Emits and algebraically bubbles a composite x86-64 kernel combining:
///   1. Constant-time 128-bit Carry-Chain Exact Addition (`add rax, rdx` -> `adc rcx, r8`),
///   2. Sparse Bitset Active-Element Pop & Clear (`tzcnt r9, rsi` -> `blsr rsi, rsi` -> `popcnt r10, rsi`),
///   3. Menhir Pass-5 Cycle-Fuel Lease (`sub r15, 16; jle`) and Carry-Flag `clc` return.
///
/// # Errors
/// Fails closed with `BubbleViolation` if any `.ulsc` Separation-Logic law fails.
pub fn build_bubbled_x64_primitives_showcase_thunk() -> Result<NativeThunk, BubbleViolation> {
    let cat = parse_typed_isa_catalog(include_str!("../../../isa/x86_64_core.ulsc"))
        .map_err(|e| BubbleViolation::UnknownRule { step: 0, rule: e })?;

    let insts: &[(&[u8], &str, RuleInvocation)] = &[
        (
            &[0x48, 0x01, 0xD0],
            "add rax, rdx",
            RuleInvocation::new("x64.add_u64_carry_init", &["rax", "rdx"]),
        ),
        (
            &[0x4C, 0x11, 0xC1],
            "adc rcx, r8",
            RuleInvocation::new("x64.adc_u64_carry_chain", &["rcx", "r8"]),
        ),
        (
            &[0xF3, 0x4C, 0x0F, 0xBC, 0xCE],
            "tzcnt r9, rsi",
            RuleInvocation::new("x64.tzcnt_u64", &["r9", "rsi"]),
        ),
        (
            &[0xC4, 0xE2, 0x48, 0xF3, 0xDE],
            "blsr rsi, rsi",
            RuleInvocation::new("x64.blsr_clear_lsb", &["rsi", "rsi"]),
        ),
        (
            &[0xF3, 0x4C, 0x0F, 0xB8, 0xD6],
            "popcnt r10, rsi",
            RuleInvocation::new("x64.popcnt_u64", &["r10", "rsi"]),
        ),
        (
            &[0x49, 0x83, 0xEF, 0x10],
            "sub r15, 0x10 // Menhir fuel lease",
            RuleInvocation::new("x64.sub_r15_fuel_lease", &["16"]),
        ),
        (
            &[0xF8],
            "clc",
            RuleInvocation::new("x64.clc_ok", &[]),
        ),
    ];

    let mut code_bytes = Vec::new();
    let mut asm_lens_lines = Vec::new();
    let mut trace = Vec::with_capacity(insts.len());

    for (raw, mnem, call) in insts {
        let off = code_bytes.len();
        code_bytes.extend_from_slice(raw);
        let mut hex = String::with_capacity(raw.len() * 2);
        for b in *raw {
            let _ = write!(hex, "{b:02x}");
        }
        asm_lens_lines.push(format!("0x{off:02x}: {hex:<14} {mnem}"));
        trace.push(call.clone());
    }
    let ret_off = code_bytes.len();
    code_bytes.push(0xC3);
    asm_lens_lines.push(format!("0x{ret_off:02x}: {:<14} ret", "c3"));

    let report = condense_rule_trace(&cat, &BTreeMap::new(), &BTreeSet::new(), &trace, true)?;
    let ulsc_capsule = report.capsule;
    Ok(NativeThunk {
        symbol_name: "ulsc.primitives::wide_add_and_sparse_pop [x86_64]".to_owned(),
        code_bytes,
        asm_lens_lines,
        ulsc_capsule,
        bubbled_trace: Some(report),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulsc_condense::{
        ULSC_PROP_CARRY_FLAG_ABI, ULSC_PROP_PINNED_REGS_INTACT, ULSC_PROP_SPECTRE_MASKED_LOADS,
    };

    #[test]
    fn emits_verified_spectre_masked_thunk_and_elf64_image() {
        let thunk = build_sum_graph_hops_thunk().expect("valid Ulsc silicon condensation");
        assert_ne!(
            thunk.ulsc_capsule.assurance_flags & ULSC_PROP_SPECTRE_MASKED_LOADS,
            0
        );
        assert_ne!(
            thunk.ulsc_capsule.assurance_flags & ULSC_PROP_CARRY_FLAG_ABI,
            0
        );
        assert_ne!(
            thunk.ulsc_capsule.assurance_flags & ULSC_PROP_PINNED_REGS_INTACT,
            0
        );
        assert!(thunk.ulsc_capsule.fuel_checkpoint_max_delta <= 256);

        let elf = emit_standalone_linux_elf64(&thunk.code_bytes);
        assert_eq!(&elf[0..4], b"\x7FELF");
        assert_eq!(elf.len(), 120 + thunk.code_bytes.len());
    }
}
