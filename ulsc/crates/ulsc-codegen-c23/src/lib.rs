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
            "typedef struct {{ uint32_t slot; uint32_t gen; }} Handle_{type_name};
             static inline const Slot_{type_name}* deref_{type_name}(const Pool_{type_name}* restrict p, Handle_{type_name} h) {{
                 if (__builtin_expect(h.slot >= p->len || p->slots[h.slot].gen != h.gen || h.gen == UINT32_MAX, 0)) __builtin_trap();
                 return &p->slots[h.slot];
             }}
"
        ),
        HandlePolicy::MaskedPow2Coord32 { log2_capacity } => {
            let cap = 1u32 << log2_capacity;
            let mask = cap - 1;
            format!(
                "typedef struct {{ uint32_t coord; }} Handle_{type_name};
                 static inline const Slot_{type_name}* deref_{type_name}(const Pool_{type_name}* restrict p, Handle_{type_name} h) {{
                     return &p->slots[h.coord & {mask}u]; /* Branchless Spectre-PHT safe */
                 }}
"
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
            "{comment}
Result_{ok_c_ty}_{err_c_ty} {fn_name}({params_c}, {eff_param})"
        ),
        ErrorAbiPolicy::FastRegisterFlagSplit => format!(
            "{comment}
{err_c_ty} {fn_name}({params_c}, {eff_param}, {ok_c_ty}* restrict _out_ok)"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_both_portable_baseline_and_roofline_c23_modes() {
        let base = PolicySwitches::portable_baseline();
        let roof = PolicySwitches::bare_metal_roofline();

        let p_base = emit_pool_handle_prelude_c23("PacketNode", base.handles);
        let p_roof = emit_pool_handle_prelude_c23("PacketNode", roof.handles);
        assert!(p_base.contains("uint32_t gen;"));
        assert!(p_roof.contains("Branchless Spectre-PHT safe"));

        let sig_base =
            emit_error_signature_c23("extract", "uint32_t", "WireErr", "size_t n", &base);
        let sig_roof =
            emit_error_signature_c23("extract", "uint32_t", "WireErr", "size_t n", &roof);
        assert!(sig_base.contains("Result_uint32_t_WireErr"));
        assert!(sig_roof.contains("uint32_t* restrict _out_ok"));
    }
}
