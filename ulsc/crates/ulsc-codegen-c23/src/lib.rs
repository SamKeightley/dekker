//! Spec 09: Dual-Mode Freestanding C23 Codegen (`ulsc-codegen-c23`).
//!
//! Emits portable or roofline-specialized freestanding ISO C11/C23 from the exact same
//! Plane-0 `UlscArena`, controlled strictly by `PolicySwitches`:
//! - `HandlePolicy::Generational64Recycle` vs `HandlePolicy::MaskedPow2Coord32`
//! - `ErrorAbiPolicy::PortableTaggedStruct` vs `ErrorAbiPolicy::FastRegisterFlagSplit`
//! - `EffectDispatchPolicy::StaticLayerMonomorph` vs `EffectDispatchPolicy::TailEvidenceVTable`
//! - `VerifyAndScratchPolicy::DevRuntimeGuards` vs `ReleaseProofElidedAndS0Rewind`

#![forbid(unsafe_code)]

use ulsc_core::{
    EffectDispatchPolicy, ErrorAbiPolicy, HandlePolicy, PolicySwitches, VerifyAndScratchPolicy,
};

#[must_use]
pub fn emit_pool_handle_prelude_c23(type_name: &str, policy: HandlePolicy) -> String {
    match policy {
        HandlePolicy::Generational64Recycle => format!(
            "typedef struct {{ uint32_t slot; uint32_t gen; }} Handle_{type_name};\n             static inline const Slot_{type_name}* deref_{type_name}(const Pool_{type_name}* restrict p, Handle_{type_name} h) {{\n                 if (__builtin_expect(h.slot >= p->len || p->slots[h.slot].gen != h.gen || h.gen == UINT32_MAX, 0)) __builtin_trap();\n                 return &p->slots[h.slot];\n             }}\n"
        ),
        HandlePolicy::MaskedPow2Coord32 { log2_capacity } => {
            let cap = 1u32 << log2_capacity;
            let mask = cap - 1;
            format!(
                "typedef struct {{ uint32_t coord; }} Handle_{type_name};\n                 static inline const Slot_{type_name}* deref_{type_name}(const Pool_{type_name}* restrict p, Handle_{type_name} h) {{\n                     return &p->slots[h.coord & {mask}u]; /* Branchless Spectre-PHT safe */\n                 }}\n"
            )
        }
    }
}

#[must_use]
pub fn emit_error_signature_c23(
    fn_name: &str,
    ok_c_ty: &str,
    err_c_ty: &str,
    params_c: &str,
    switches: &PolicySwitches,
) -> String {
    let eff_param = match switches.effect_dispatch {
        EffectDispatchPolicy::StaticLayerMonomorph => "LayerState* restrict _layer",
        EffectDispatchPolicy::TailEvidenceVTable | EffectDispatchPolicy::ProfileAdaptiveHybrid => {
            "const ServiceVTable* restrict _vtable"
        }
    };
    let comment = match switches.verify_and_scratch {
        VerifyAndScratchPolicy::DevRuntimeGuards => "/* VerifyMode: DevRuntimeGuards */",
        VerifyAndScratchPolicy::ReleaseProofElidedAndS0Rewind => {
            "/* VerifyMode: QF_LIA Dominator Proof Elision + S0LoopScratch Rewind */"
        }
    };
    match switches.error_abi {
        ErrorAbiPolicy::PortableTaggedStruct => format!(
            "{comment}\nResult_{ok_c_ty}_{err_c_ty} {fn_name}({params_c}, {eff_param})"
        ),
        ErrorAbiPolicy::FastRegisterFlagSplit => format!(
            "{comment}\n{err_c_ty} {fn_name}({params_c}, {eff_param}, {ok_c_ty}* restrict _out_ok)"
        ),
    }
}
