//! Milestone 2: 4-Skin Bidirectional Lens Engine & `.ulsci` Markov Cone Slicer (`ulsc-lens` v0.2).

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use ulsc_core::{CasingStyle, HeaderGeometryPolicy, SymId, WordInterner};
use ulsc_infer::InferDiag;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkinId {
    /// Skin `-1`: Direct Machine-Byte + Intel Assembly + `ULSC` Silicon Physics Lens (`.s` / `.ulsc`)
    UlscAsmLens,
    /// Strict k=1 LL(1) Clean C-Brace (`.bck` Freeze 0.1/0.2: `[T]`, `:=`, `<-`, `@label`, zero `;`)
    BckCleanLl1,
    /// Flagship C#-ergonomic / `<T>` Brace skin (`.dek`)
    DekBrace,
    /// Pythonic significant-indentation skin (`.pyk`)
    PykIndent,
    /// Rust / ML expression-oriented systems skin (`.rsk`)
    RskSystems,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewMode {
    LogicClean,
    AuditOverlay,
}

/// Schema definition summary for `MinEntropyConeSlice` (`.ulsci`) pruning.
#[derive(Debug, Clone)]
pub struct SchemaFieldDecl {
    pub name: SymId,
    pub ty_repr: String,
}

#[derive(Debug, Clone)]
pub struct FunctionContractSummary {
    pub fn_name: SymId,
    pub schema_name: SymId,
    pub all_schema_fields: Vec<SchemaFieldDecl>,
    pub accessed_fields: BTreeSet<SymId>,
    pub inferred_effects: Vec<SymId>,
    pub header_policy: HeaderGeometryPolicy,
}

/// Implements `MinEntropyConeSlice`:
/// 1. Prunes unread sibling schema fields (`pick` dataflow auto-slicing).
/// 2. Always expands inferred per-function `using [...]` effects even when source uses module ceilings.
#[must_use]
pub fn emit_markov_cone_csci(summary: &FunctionContractSummary, symbols: &WordInterner) -> String {
    let fn_s = symbols
        .resolve(summary.fn_name)
        .format(CasingStyle::SnakeCase);
    let sch_s = symbols
        .resolve(summary.schema_name)
        .format(CasingStyle::PascalCase);

    let kept_fields: Vec<String> = summary
        .all_schema_fields
        .iter()
        .filter(|f| summary.accessed_fields.contains(&f.name))
        .map(|f| {
            format!(
                "{} : {}",
                symbols.resolve(f.name).format(CasingStyle::SnakeCase),
                f.ty_repr
            )
        })
        .collect();
    let pruned_cnt = summary
        .all_schema_fields
        .len()
        .saturating_sub(kept_fields.len());

    let eff_list: Vec<String> = summary
        .inferred_effects
        .iter()
        .map(|&e| symbols.resolve(e).format(CasingStyle::PascalCase))
        .collect();

    format!(
        "// .ulsci Markov Cone (pruned {pruned_cnt} cold fields)
schema {sch_s}[@G] {{ {} }}
pub fn {fn_s}(...) using [{}]",
        kept_fields.join(", "),
        eff_list.join(", ")
    )
}

#[must_use]
pub fn render_infer_diagnostic(diag: &InferDiag, skin: SkinId, symbols: &WordInterner) -> String {
    match diag {
        InferDiag::InferredRegionEscape {
            temp_sym,
            escaping_container,
        } => {
            let temp_wv = symbols.resolve(*temp_sym);
            let cont_wv = symbols.resolve(*escaping_container);
            match skin {
                SkinId::UlscAsmLens | SkinId::BckCleanLl1 => format!(
                    "[ULSC-E014 RegionEscape (.bck)] S0 loop-scratch `{}` cannot escape into `iso` `{}`.
  -> Fix-It: `{}.extract_payload_iso()`",
                    temp_wv.format(CasingStyle::SnakeCase),
                    cont_wv.format(CasingStyle::SnakeCase),
                    temp_wv.format(CasingStyle::SnakeCase),
                ),
                SkinId::DekBrace => format!(
                    "[ULSC-E014 RegionEscape (.dek)] Loop-temporary `{}` (S0 scratch) cannot escape into `Iso` `{}`.
  -> Fix-It: `{}.ExtractPayloadIso()`",
                    temp_wv.format(CasingStyle::CamelCase),
                    cont_wv.format(CasingStyle::CamelCase),
                    temp_wv.format(CasingStyle::CamelCase),
                ),
                SkinId::PykIndent => format!(
                    "[ULSC-E014 RegionEscape (.pyk)] Loop-temporary `{}` (S0 scratch) cannot escape into `iso` `{}`.
  -> Fix-It: `{}.extract_payload_iso()`",
                    temp_wv.format(CasingStyle::SnakeCase),
                    cont_wv.format(CasingStyle::SnakeCase),
                    temp_wv.format(CasingStyle::SnakeCase),
                ),
                SkinId::RskSystems => format!(
                    "[ULSC-E014 RegionEscape (.rsk)] `{}` lives in S0 scratch and cannot escape into `iso` `{}`.
  -> Fix-It: `{}.extract_payload_iso()`",
                    temp_wv.format(CasingStyle::SnakeCase),
                    cont_wv.format(CasingStyle::SnakeCase),
                    temp_wv.format(CasingStyle::SnakeCase),
                ),
            }
        }
    }
}

/// Renders "Skin `-1`" (Glass-Elevator Assembly + 64-Byte `UlscCapsule` Physics Overlay).
#[must_use]
pub fn render_skin_minus_one_asm(thunk: &ulsc_codegen_native::NativeThunk) -> String {
    let s = &thunk.ulsc_capsule;
    let mut out = Vec::new();
    out.push(format!(
        "; === Skin -1 (Assembly & ULSC Silicon Capsule) for `{}` ===",
        thunk.symbol_name
    ));
    out.push(format!(
        "; CodeSize={}B | NominalWCET={} cyc | MaxFuelWindow={} cyc | PeakStack={}B | GPClobberMask=0x{:05x} | Flags=0x{:04x}",
        thunk.code_bytes.len(),
        s.nominal_wcet_cycles,
        s.fuel_checkpoint_max_delta,
        s.peak_stack_frame_bytes,
        s.gp_clobber_mask,
        s.assurance_flags
    ));
    if let Some(rep) = &thunk.bubbled_trace {
        for cw in &rep.cancelled_wires {
            out.push(format!(
                ";   [wire-cancelled step {}->{}] {} := {}",
                cw.producer_step, cw.consumer_step, cw.wire, cw.cancelled_expr
            ));
        }
        for prim in &rep.primitives {
            out.push(format!(
                ";   [bubbled-primitive F{:02}] {:?} => {}",
                prim.family_number(),
                prim,
                prim.plane0_target()
            ));
        }
    }
    for ln in &thunk.asm_lens_lines {
        out.push(format!("  {ln}"));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markov_cone_prunes_cold_fields_and_renders_skin_diagnostics() {
        let mut syms = WordInterner::default();
        let fn_name = syms.intern("sum_graph_hops");
        let sch = syms.intern("PacketNode");
        let f_hot = syms.intern("payload_len");
        let f_cold = syms.intern("debug_trace_tag");
        let cone = emit_markov_cone_csci(
            &FunctionContractSummary {
                fn_name,
                schema_name: sch,
                all_schema_fields: vec![
                    SchemaFieldDecl {
                        name: f_hot,
                        ty_repr: "u32".to_owned(),
                    },
                    SchemaFieldDecl {
                        name: f_cold,
                        ty_repr: "u64".to_owned(),
                    },
                ],
                accessed_fields: BTreeSet::from([f_hot]),
                inferred_effects: Vec::new(),
                header_policy: HeaderGeometryPolicy::Line1ContractSpine,
            },
            &syms,
        );
        assert!(cone.contains("pruned 1 cold fields"));
        assert!(cone.contains("payload_len : u32"));
        assert!(!cone.contains("debug_trace_tag"));

        let diag = InferDiag::InferredRegionEscape {
            temp_sym: syms.intern("frame_header"),
            escaping_container: syms.intern("packet_batch"),
        };
        assert!(
            render_infer_diagnostic(&diag, SkinId::DekBrace, &syms).contains("ExtractPayloadIso")
        );
        assert!(render_infer_diagnostic(&diag, SkinId::PykIndent, &syms)
            .contains("extract_payload_iso"));
    }
}
