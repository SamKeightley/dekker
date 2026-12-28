#![forbid(unsafe_code)]

//! P2.7 Silicon & Layout Memory Engine DIR analyses:
//! - `M6`: Temporal-phase memory algebra (`phase`, `in Phase.Stage`, cross-phase FK order)
//! - `M7`: Hardware-fused capability memory (`[Mpk]`, `[Mte]`)
//! - `M8`: Whole-pipeline `[Scratch]` physical page overlay interval packing
//! - `M9`: Demand-driven layout polymorphism (`[BitPacked]`, `[PackedBits(W)]`, `[AoSoA(16)]`)
//! - `M10` / `M22`: Persistent & capability-shared regions (`[Persistent]`, `[SharedMem]`, `[SharedCap]`, FNV-1a schema hash)
//! - `M16`: In-RAM columnar compression (`[Compressed]` / `FoR` / `Delta`)
//! - `M20` / `M21` / `M23` / `U7`: Cache coloring, `[PinL2]`, `[Tcm]`, `[Cold]`, `[HugePages]`, `[HardenedGuard]` / `[DeterministicAddr]`
//! - `M24`: Sub-word bitfield column fusion (`[FuseBits(Group)]`)
//! - `U1`: Write-only streaming columns (`WriteMask \ ReadMask`) for dense `foreach` loops
//! - `F17`: Verified live schema evolution (`migrate region Old -> New`)

use std::collections::{BTreeMap, BTreeSet};

use dekker_front::ast::{Attr, FnBody, MigrateClause, Module, RegionMember, Stmt, StmtId, TypeRef};
use dekker_front::diag::{DiagnosticBag, Span};

use crate::comptime::ConstValue;
use crate::refinement::{unwrap_alias_type_ref, ResolvedTypeAlias};
use crate::{
    align_up_u64, collect_stmt_effects, estimate_type_size_bytes, fk_target_region_of_type,
    has_attr, parse_u32_attr_value, resolve_region_name, ColumnAccess, ColumnEffect, CompressMode,
    DirColumn, DirFn, DirMigration, DirPipeline, DirPolicy, DirRegion, EffectCtx, FusedBitSlot,
    FusedWordGroup, GuardMode, OverlayAliasGroup, TypeSizeCtx,
};

const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a_byte(h: u64, b: u8) -> u64 {
    (h ^ u64::from(b)).wrapping_mul(FNV1A_PRIME)
}

fn fnv1a_bytes(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h = fnv1a_byte(h, b);
    }
    h
}

fn fnv1a_u32(h: u64, v: u32) -> u64 {
    fnv1a_bytes(h, &v.to_le_bytes())
}

fn fnv1a_u64(h: u64, v: u64) -> u64 {
    fnv1a_bytes(h, &v.to_le_bytes())
}

fn fnv1a_str(h: u64, s: &str) -> u64 {
    let h = fnv1a_u64(h, s.len() as u64);
    fnv1a_bytes(h, s.as_bytes())
}

/// Registers `module.phases` into a deterministic `PhaseName -> stages` table (M6).
pub fn collect_phases(module: &Module, diags: &mut DiagnosticBag) -> BTreeMap<String, Vec<String>> {
    let mut phases: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for ph in &module.phases {
        if phases.contains_key(&ph.name) {
            diags.error(
                "DK-E321",
                "phase",
                format!("duplicate `phase` declaration `{}`", ph.name),
                ph.span,
            );
            continue;
        }
        if ph.stages.is_empty() {
            diags.error(
                "DK-E321",
                "phase",
                format!("`phase {}` must declare at least one stage", ph.name),
                ph.span,
            );
            continue;
        }
        let mut seen = BTreeSet::new();
        let mut has_dup = false;
        for stage in &ph.stages {
            if !seen.insert(stage.clone()) {
                diags.error(
                    "DK-E321",
                    "phase",
                    format!("duplicate stage `{}` in `phase {}`", stage, ph.name),
                    ph.span,
                );
                has_dup = true;
            }
        }
        if !has_dup {
            phases.insert(ph.name.clone(), ph.stages.clone());
        }
    }
    phases
}

fn reject_attr_args(
    attrs: &[Attr],
    name: &str,
    code: &str,
    category: &str,
    context: &str,
    diags: &mut DiagnosticBag,
) {
    for attr in attrs.iter().filter(|a| a.name == name) {
        if !attr.args.is_empty() {
            diags.error(
                code,
                category,
                format!("`[{name}]` on {context} does not accept arguments"),
                attr.span,
            );
        }
    }
}

fn int_bit_width(name: &str) -> Option<u8> {
    match name {
        "u8" | "i8" | "byte" => Some(8),
        "u16" | "i16" => Some(16),
        "u32" | "i32" => Some(32),
        "u64" | "i64" => Some(64),
        _ => None,
    }
}

fn is_plain_type(ty: &TypeRef) -> bool {
    !ty.optional && ty.error_ty.is_none()
}

fn is_pointer_free_fixed_size_type(
    ty: &TypeRef,
    module: &Module,
    struct_index: &BTreeMap<String, usize>,
    enum_index: &BTreeMap<String, usize>,
    variant_tag_enums: &BTreeMap<String, Vec<String>>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    visiting: &mut BTreeSet<String>,
) -> bool {
    if let Some(err_ty) = &ty.error_ty {
        let mut ok_part = ty.clone();
        ok_part.error_ty = None;
        return is_pointer_free_fixed_size_type(
            &ok_part,
            module,
            struct_index,
            enum_index,
            variant_tag_enums,
            type_aliases,
            visiting,
        ) && is_pointer_free_fixed_size_type(
            err_ty,
            module,
            struct_index,
            enum_index,
            variant_tag_enums,
            type_aliases,
            visiting,
        );
    }
    let unwrapped = unwrap_alias_type_ref(ty, type_aliases);
    match unwrapped.name.as_str() {
        "bool" | "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64" | "f32" | "f64"
        | "byte" | "Id" | "ProvenId" | "OwnedId" | "TextId" | "SliceRange" => true,
        "str" | "fn" | "Span" | "ReadOnlySpan" | "Region" | "Arena" | "Text" | "ChunkPool"
        | "ChunkRange" | "SliceBuilder" | "OwnedRegion" => false,
        name if enum_index.contains_key(name) || variant_tag_enums.contains_key(name) => true,
        name if struct_index.contains_key(name) => {
            if !visiting.insert(name.to_string()) {
                return true;
            }
            let st = &module.structs[struct_index[name]];
            let ok = st.fields.iter().all(|f| {
                is_pointer_free_fixed_size_type(
                    &f.ty,
                    module,
                    struct_index,
                    enum_index,
                    variant_tag_enums,
                    type_aliases,
                    visiting,
                )
            });
            visiting.remove(name);
            ok
        }
        _ => false,
    }
}

fn collect_region_col_attrs<'a>(
    module: &'a Module,
    reg_idx: usize,
) -> BTreeMap<String, (Vec<Attr>, Span)> {
    let mut map = BTreeMap::new();
    let reg_decl = &module.regions[reg_idx];
    let mut record_member = |member: &'a RegionMember| match member {
        RegionMember::Column(c) => {
            map.entry(c.name.clone())
                .or_insert_with(|| (c.attrs.clone(), c.span));
        }
        RegionMember::Include { schema, span } => {
            if let Some(cols_decl) = module.columns.iter().find(|s| s.name == *schema) {
                for c in &cols_decl.columns {
                    map.entry(c.name.clone())
                        .or_insert_with(|| (c.attrs.clone(), *span));
                }
            }
        }
    };
    for m in &reg_decl.members {
        record_member(m);
    }
    for case_decl in &reg_decl.cases {
        for m in &case_decl.members {
            record_member(m);
        }
    }
    map
}

fn compute_region_schema_hash(
    reg: &DirRegion,
    size_ctx: &TypeSizeCtx<'_>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> u64 {
    let mut h = FNV1A_OFFSET_BASIS;
    h = fnv1a_str(h, "dekker-region-schema-v1");
    h = fnv1a_u32(h, reg.capacity);
    h = fnv1a_byte(h, u8::from(reg.is_variant));
    h = fnv1a_byte(h, u8::from(reg.is_persistent));
    h = fnv1a_byte(h, u8::from(reg.is_shared_mem));
    h = fnv1a_byte(h, u8::from(reg.is_shared_cap));
    h = fnv1a_u32(h, reg.aosoa_tile_width.unwrap_or(0));

    for col in &reg.columns {
        if col.physical_index.is_none() {
            continue;
        }
        let unwrapped = unwrap_alias_type_ref(&col.ty, type_aliases);
        let elem_bytes = estimate_type_size_bytes(&unwrapped, size_ctx, &mut BTreeSet::new());
        h = fnv1a_str(h, &col.name);
        h = fnv1a_str(h, &unwrapped.format_dekker());
        h = fnv1a_u64(h, elem_bytes);
        h = fnv1a_u32(h, col.align);
        h = fnv1a_byte(h, u8::from(col.is_tmr));
        h = fnv1a_byte(h, u8::from(col.is_bitpacked));
        h = fnv1a_byte(h, col.packed_bits.unwrap_or(0));
        let cm = match col.compress_mode {
            None => 0,
            Some(CompressMode::Auto) => 1,
            Some(CompressMode::FoR) => 2,
            Some(CompressMode::Delta) => 3,
        };
        h = fnv1a_byte(h, cm);
        h = fnv1a_u32(h, col.aosoa_tile.unwrap_or(0));
        if let Some(fg) = &col.fuse_group {
            h = fnv1a_byte(h, 1);
            h = fnv1a_str(h, &fg.group);
            h = fnv1a_u64(h, fg.word_phys_idx as u64);
            h = fnv1a_byte(h, fg.bit_offset);
            h = fnv1a_byte(h, fg.bit_width);
        } else {
            h = fnv1a_byte(h, 0);
        }
    }
    h
}

/// Applies all P2.7 silicon, layout, isolation, and phase attributes to `regions`,
/// validates conflicts (`DK-E321`, `DK-E322`, `DK-E324`), computes M24 fused bitfield
/// groups, compacts physical indices for fused words, and computes FNV-1a schema hashes.
#[allow(clippy::too_many_arguments)]
pub fn apply_region_silicon_attributes(
    module: &Module,
    policy: &DirPolicy,
    phases: &BTreeMap<String, Vec<String>>,
    const_values: &BTreeMap<String, ConstValue>,
    region_index: &BTreeMap<String, usize>,
    struct_index: &BTreeMap<String, usize>,
    enum_index: &BTreeMap<String, usize>,
    variant_tag_enums: &BTreeMap<String, Vec<String>>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    regions: &mut [DirRegion],
    diags: &mut DiagnosticBag,
) {
    let size_ctx = TypeSizeCtx {
        module,
        region_index,
        struct_index,
        enum_index,
        type_aliases,
    };

    for (r_idx, reg_decl) in module.regions.iter().enumerate() {
        let col_attrs_map = collect_region_col_attrs(module, r_idx);
        let reg = &mut regions[r_idx];
        let rctx = format!("region `{}`", reg.name);

        // --- M6: Temporal phase binding ---
        if let Some((ref ph_name, ref stage_name)) = reg_decl.phase {
            if let Some(stages) = phases.get(ph_name) {
                if let Some(order) = stages.iter().position(|s| s == stage_name) {
                    reg.phase_decl = Some(ph_name.clone());
                    reg.phase_stage = Some(stage_name.clone());
                    reg.phase_order = Some(order as u32);
                } else {
                    diags.error(
                        "DK-E321",
                        "phase",
                        format!(
                            "unknown stage `{}` in phase `{}` on region `{}`",
                            stage_name, ph_name, reg.name
                        ),
                        reg_decl.span,
                    );
                }
            } else {
                diags.error(
                    "DK-E321",
                    "phase",
                    format!("unknown phase `{}` on region `{}`", ph_name, reg.name),
                    reg_decl.span,
                );
            }
        }

        // --- M7: [Mpk] / [Mte] ---
        let reg_mpk = has_attr(&reg_decl.attrs, "Mpk");
        let reg_mte = has_attr(&reg_decl.attrs, "Mte");
        reject_attr_args(&reg_decl.attrs, "Mpk", "DK-E324", "silicon", &rctx, diags);
        reject_attr_args(&reg_decl.attrs, "Mte", "DK-E324", "silicon", &rctx, diags);
        reg.is_mpk = reg_mpk;
        reg.is_mte = reg_mte;

        // --- M8: [Scratch] ---
        let reg_scratch = has_attr(&reg_decl.attrs, "Scratch");
        reject_attr_args(
            &reg_decl.attrs,
            "Scratch",
            "DK-E324",
            "silicon",
            &rctx,
            diags,
        );

        // --- M9: Region-level [BitPacked] & [AoSoA] ---
        let reg_bitpacked = has_attr(&reg_decl.attrs, "BitPacked");
        reject_attr_args(
            &reg_decl.attrs,
            "BitPacked",
            "DK-E322",
            "layout",
            &rctx,
            diags,
        );
        let aosoa_attr = reg_decl.attrs.iter().find(|a| a.name == "AoSoA");
        if let Some(attr) = aosoa_attr {
            let tile = match attr.args.as_slice() {
                [] => Some(16u32),
                [arg] => {
                    let parsed = parse_u32_attr_value(&arg.value, const_values);
                    match parsed {
                        Some(w) if (2..=64).contains(&w) && w.is_power_of_two() => Some(w),
                        _ => {
                            diags.error(
                                "DK-E322",
                                "layout",
                                format!(
                                    "`[AoSoA]` tile width on region `{}` must be a power of two in 2..=64, found `{}`",
                                    reg.name, arg.value
                                ),
                                attr.span,
                            );
                            None
                        }
                    }
                }
                _ => {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "`[AoSoA]` on region `{}` accepts at most 1 tile width argument",
                            reg.name
                        ),
                        attr.span,
                    );
                    None
                }
            };
            if let Some(w) = tile {
                if reg.is_tmr {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "region `{}` cannot combine `[AoSoA({})]` with `[Tmr]`",
                            reg.name, w
                        ),
                        attr.span,
                    );
                } else if reg.is_append_delta {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "region `{}` cannot combine `[AoSoA({})]` with `[AppendDelta]`",
                            reg.name, w
                        ),
                        attr.span,
                    );
                } else {
                    reg.aosoa_tile_width = Some(w);
                }
            }
        }

        // --- M10 / M22: [Persistent], [SharedMem], [SharedCap] ---
        let is_persistent = has_attr(&reg_decl.attrs, "Persistent");
        let is_shared_cap = has_attr(&reg_decl.attrs, "SharedCap");
        let is_shared_mem = has_attr(&reg_decl.attrs, "SharedMem") || is_shared_cap;
        reject_attr_args(
            &reg_decl.attrs,
            "Persistent",
            "DK-E324",
            "storage",
            &rctx,
            diags,
        );
        reject_attr_args(
            &reg_decl.attrs,
            "SharedMem",
            "DK-E324",
            "storage",
            &rctx,
            diags,
        );
        reject_attr_args(
            &reg_decl.attrs,
            "SharedCap",
            "DK-E324",
            "storage",
            &rctx,
            diags,
        );
        reg.is_persistent = is_persistent;
        reg.is_shared_mem = is_shared_mem;
        reg.is_shared_cap = is_shared_cap;

        // --- M20 / U7: [CacheColor], [PinL2], [Tcm], [HugePages] ---
        if let Some(cc_attr) = reg_decl.attrs.iter().find(|a| a.name == "CacheColor") {
            match cc_attr.args.as_slice() {
                [] => {
                    reg.is_cache_colored = true;
                    reg.cache_color_stride = 3;
                }
                [arg] => {
                    let clean = arg.value.trim().replace('_', "");
                    if clean == "0" {
                        reg.is_cache_colored = false;
                        reg.cache_color_stride = 0;
                    } else if let Some(s) = parse_u32_attr_value(&arg.value, const_values) {
                        reg.is_cache_colored = true;
                        reg.cache_color_stride = s;
                    } else {
                        diags.error(
                            "DK-E322",
                            "layout",
                            format!(
                                "`[CacheColor]` stride on region `{}` must be a non-negative integer, found `{}`",
                                reg.name, arg.value
                            ),
                            cc_attr.span,
                        );
                    }
                }
                _ => {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "`[CacheColor]` on region `{}` accepts at most 1 stride argument",
                            reg.name
                        ),
                        cc_attr.span,
                    );
                }
            }
        }
        let reg_pin_l2 = has_attr(&reg_decl.attrs, "PinL2");
        let reg_tcm = has_attr(&reg_decl.attrs, "Tcm");
        let reg_huge_pages = has_attr(&reg_decl.attrs, "HugePages");
        reject_attr_args(&reg_decl.attrs, "PinL2", "DK-E324", "silicon", &rctx, diags);
        reject_attr_args(&reg_decl.attrs, "Tcm", "DK-E324", "silicon", &rctx, diags);
        reject_attr_args(
            &reg_decl.attrs,
            "HugePages",
            "DK-E324",
            "silicon",
            &rctx,
            diags,
        );
        if reg_tcm && !reg.is_static {
            let tcm_span = reg_decl
                .attrs
                .iter()
                .find(|a| a.name == "Tcm")
                .map_or(reg_decl.span, |a| a.span);
            diags.error(
                "DK-E324",
                "silicon",
                format!(
                    "`[Tcm]` on region `{}` requires `[Static]` (hardware TCM/SRAM scratchpad requires static allocation)",
                    reg.name
                ),
                tcm_span,
            );
        }
        reg.is_pin_l2 = reg_pin_l2;
        reg.is_tcm = reg_tcm && reg.is_static;
        reg.is_huge_pages = reg_huge_pages;

        // --- M23: [HardenedGuard] / [DeterministicAddr] ---
        let hardened_attr = reg_decl.attrs.iter().find(|a| a.name == "HardenedGuard");
        let det_addr_attr = reg_decl
            .attrs
            .iter()
            .find(|a| a.name == "DeterministicAddr");
        reject_attr_args(
            &reg_decl.attrs,
            "HardenedGuard",
            "DK-E324",
            "isolation",
            &rctx,
            diags,
        );
        reject_attr_args(
            &reg_decl.attrs,
            "DeterministicAddr",
            "DK-E324",
            "isolation",
            &rctx,
            diags,
        );
        if let (Some(h_attr), Some(_)) = (hardened_attr, det_addr_attr) {
            diags.error(
                "DK-E324",
                "isolation",
                format!(
                    "region `{}` cannot combine `[HardenedGuard]` with `[DeterministicAddr]`",
                    reg.name
                ),
                h_attr.span,
            );
        } else if let Some(h_attr) = hardened_attr {
            if policy.deterministic {
                diags.error(
                    "DK-E324",
                    "isolation",
                    format!(
                        "`[HardenedGuard]` on region `{}` is forbidden when `[ModulePolicy(Deterministic = true)]`",
                        reg.name
                    ),
                    h_attr.span,
                );
            } else {
                reg.guard_mode = GuardMode::Hardened;
            }
        } else if det_addr_attr.is_some() {
            reg.guard_mode = GuardMode::Deterministic;
        }

        // --- Per-column silicon & layout attributes ---
        let mut fuse_candidates: BTreeMap<String, Vec<(usize, u8, Span)>> = BTreeMap::new();
        let aosoa_tile = reg.aosoa_tile_width;

        for (c_idx, col) in reg.columns.iter_mut().enumerate() {
            let (col_attrs, col_span) = col_attrs_map
                .get(&col.name)
                .cloned()
                .unwrap_or_else(|| (Vec::new(), col.ty.span));
            if col.is_ghost {
                continue;
            }
            let cctx = format!("column `{}.{}`", reg.name, col.name);
            let is_derived = col.is_virtual();
            let unwrapped_ty = unwrap_alias_type_ref(&col.ty, type_aliases);

            // M10 / M22 pointer-free fixed-size enforcement
            if !is_derived && (reg.is_persistent || reg.is_shared_mem || reg.is_shared_cap) {
                let mut visiting = BTreeSet::new();
                if !is_pointer_free_fixed_size_type(
                    &col.ty,
                    module,
                    struct_index,
                    enum_index,
                    variant_tag_enums,
                    type_aliases,
                    &mut visiting,
                ) {
                    diags.error(
                        "DK-E324",
                        "storage",
                        format!(
                            "column `{}.{}` of type `{}` is not pointer-free and fixed-size (required for `[Persistent]`/`[SharedMem]`/`[SharedCap]`)",
                            reg.name,
                            col.name,
                            col.ty.format_dekker()
                        ),
                        col_span,
                    );
                }
            }

            // M7: [Mpk] / [Mte] on column
            let col_mpk = has_attr(&col_attrs, "Mpk");
            let col_mte = has_attr(&col_attrs, "Mte");
            reject_attr_args(&col_attrs, "Mpk", "DK-E324", "silicon", &cctx, diags);
            reject_attr_args(&col_attrs, "Mte", "DK-E324", "silicon", &cctx, diags);
            if is_derived && (col_mpk || col_mte) {
                diags.error(
                    "DK-E324",
                    "silicon",
                    format!(
                        "`[Mpk]`/`[Mte]` cannot be applied to `derived` column `{}.{}`",
                        reg.name, col.name
                    ),
                    col_span,
                );
            } else {
                col.is_mpk_protected = !is_derived && (reg_mpk || col_mpk);
                if col_mpk {
                    reg.is_mpk = true;
                }
                if col_mte {
                    reg.is_mte = true;
                }
            }

            // M8: [Scratch] on column
            let col_scratch = has_attr(&col_attrs, "Scratch");
            reject_attr_args(&col_attrs, "Scratch", "DK-E324", "silicon", &cctx, diags);
            if is_derived && col_scratch {
                diags.error(
                    "DK-E324",
                    "silicon",
                    format!(
                        "`[Scratch]` cannot be applied to `derived` column `{}.{}`",
                        reg.name, col.name
                    ),
                    col_span,
                );
            } else {
                col.is_scratch = !is_derived && (reg_scratch || col_scratch);
            }

            // M20: [PinL2] / [Tcm] on column
            let col_pin_l2 = has_attr(&col_attrs, "PinL2");
            let col_tcm = has_attr(&col_attrs, "Tcm");
            reject_attr_args(&col_attrs, "PinL2", "DK-E324", "silicon", &cctx, diags);
            reject_attr_args(&col_attrs, "Tcm", "DK-E324", "silicon", &cctx, diags);
            if is_derived && (col_pin_l2 || col_tcm) {
                diags.error(
                    "DK-E324",
                    "silicon",
                    format!(
                        "`[PinL2]`/`[Tcm]` cannot be applied to `derived` column `{}.{}`",
                        reg.name, col.name
                    ),
                    col_span,
                );
            } else {
                if col_tcm && !reg.is_static {
                    diags.error(
                        "DK-E324",
                        "silicon",
                        format!(
                            "`[Tcm]` on column `{}.{}` requires `[Static]` on region `{}`",
                            reg.name, col.name, reg.name
                        ),
                        col_span,
                    );
                }
                col.is_pin_l2 = !is_derived && (reg_pin_l2 || col_pin_l2);
                col.is_tcm = !is_derived && reg.is_static && (reg_tcm || col_tcm);
            }

            // M21: [Cold] on column
            let col_cold = has_attr(&col_attrs, "Cold");
            reject_attr_args(&col_attrs, "Cold", "DK-E322", "layout", &cctx, diags);
            if is_derived && col_cold {
                diags.error(
                    "DK-E322",
                    "layout",
                    format!(
                        "`[Cold]` cannot be applied to `derived` column `{}.{}`",
                        reg.name, col.name
                    ),
                    col_span,
                );
            } else {
                col.is_cold = !is_derived && col_cold;
            }

            // M9: [BitPacked] on column (or inherited on bool from region [BitPacked])
            let col_bitpacked_attr = col_attrs.iter().find(|a| a.name == "BitPacked");
            let col_has_fuse = has_attr(&col_attrs, "FuseBits");
            reject_attr_args(&col_attrs, "BitPacked", "DK-E322", "layout", &cctx, diags);
            let is_plain_bool = is_plain_type(&unwrapped_ty) && unwrapped_ty.name == "bool";
            if let Some(bp_attr) = col_bitpacked_attr {
                if is_derived {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "`[BitPacked]` cannot be applied to `derived` column `{}.{}`",
                            reg.name, col.name
                        ),
                        bp_attr.span,
                    );
                } else if !is_plain_bool {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "`[BitPacked]` on `{}.{}` requires `bool`, found `{}`",
                            reg.name,
                            col.name,
                            col.ty.format_dekker()
                        ),
                        bp_attr.span,
                    );
                } else if col.is_tmr {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "column `{}.{}` cannot combine `[BitPacked]` with `[Tmr]`",
                            reg.name, col.name
                        ),
                        bp_attr.span,
                    );
                } else if aosoa_tile.is_some() {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "column `{}.{}` cannot combine `[BitPacked]` with `[AoSoA]`",
                            reg.name, col.name
                        ),
                        bp_attr.span,
                    );
                } else if reg.is_append_delta {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "column `{}.{}` cannot combine `[BitPacked]` with `[AppendDelta]`",
                            reg.name, col.name
                        ),
                        bp_attr.span,
                    );
                } else if col_has_fuse {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "column `{}.{}` cannot combine `[BitPacked]` with `[FuseBits]`",
                            reg.name, col.name
                        ),
                        bp_attr.span,
                    );
                } else {
                    col.is_bitpacked = true;
                }
            } else if !is_derived && reg_bitpacked && is_plain_bool && !col_has_fuse {
                if col.is_tmr || aosoa_tile.is_some() || reg.is_append_delta {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "`[BitPacked]` on region `{}` conflicts with `[Tmr]`/`[AoSoA]`/`[AppendDelta]` on column `{}`",
                            reg.name, col.name
                        ),
                        col_span,
                    );
                } else {
                    col.is_bitpacked = true;
                }
            }

            // M9 / M24: [PackedBits(W)] on column
            if let Some(pb_attr) = col_attrs.iter().find(|a| a.name == "PackedBits") {
                if is_derived {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "`[PackedBits]` cannot be applied to `derived` column `{}.{}`",
                            reg.name, col.name
                        ),
                        pb_attr.span,
                    );
                } else {
                    let parsed_w = match pb_attr.args.as_slice() {
                        [arg] => parse_u32_attr_value(&arg.value, const_values),
                        _ => None,
                    };
                    let type_bits = if is_plain_type(&unwrapped_ty) {
                        int_bit_width(&unwrapped_ty.name)
                    } else {
                        None
                    };
                    match (parsed_w, type_bits) {
                        (None, _) => {
                            diags.error(
                                "DK-E322",
                                "layout",
                                format!(
                                    "`[PackedBits(W)]` on `{}.{}` requires a bit width W in 1..=64",
                                    reg.name, col.name
                                ),
                                pb_attr.span,
                            );
                        }
                        (Some(w), _) if !(1..=64).contains(&w) => {
                            diags.error(
                                "DK-E322",
                                "layout",
                                format!(
                                    "`[PackedBits({})]` on `{}.{}` is out of range (must be 1..=64)",
                                    w, reg.name, col.name
                                ),
                                pb_attr.span,
                            );
                        }
                        (_, None) => {
                            diags.error(
                                "DK-E322",
                                "layout",
                                format!(
                                    "`[PackedBits]` on `{}.{}` requires an integer column type, found `{}`",
                                    reg.name,
                                    col.name,
                                    col.ty.format_dekker()
                                ),
                                pb_attr.span,
                            );
                        }
                        (Some(w), Some(tb)) if w > u32::from(tb) => {
                            diags.error(
                                "DK-E322",
                                "layout",
                                format!(
                                    "`[PackedBits({})]` on `{}.{}` exceeds backing type width `{}` ({} bits)",
                                    w,
                                    reg.name,
                                    col.name,
                                    unwrapped_ty.name,
                                    tb
                                ),
                                pb_attr.span,
                            );
                        }
                        (Some(w), Some(_)) => {
                            if col.is_tmr
                                || col.is_bitpacked
                                || aosoa_tile.is_some()
                                || reg.is_append_delta
                            {
                                diags.error(
                                    "DK-E322",
                                    "layout",
                                    format!(
                                        "`[PackedBits({})]` on `{}.{}` conflicts with `[Tmr]`/`[BitPacked]`/`[AoSoA]`/`[AppendDelta]`",
                                        w, reg.name, col.name
                                    ),
                                    pb_attr.span,
                                );
                            } else {
                                col.packed_bits = Some(w as u8);
                            }
                        }
                    }
                }
            }

            // M16: [Compressed] / [Compressed(FoR)] / [Compressed(Delta)]
            if let Some(comp_attr) = col_attrs.iter().find(|a| a.name == "Compressed") {
                if is_derived {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "`[Compressed]` cannot be applied to `derived` column `{}.{}`",
                            reg.name, col.name
                        ),
                        comp_attr.span,
                    );
                } else {
                    let mode = match comp_attr.args.as_slice() {
                        [] => Some(CompressMode::Auto),
                        [arg] => match arg.value.as_str() {
                            "Auto" => Some(CompressMode::Auto),
                            "FoR" => Some(CompressMode::FoR),
                            "Delta" => Some(CompressMode::Delta),
                            other => {
                                diags.error(
                                    "DK-E322",
                                    "layout",
                                    format!(
                                        "unknown `[Compressed({})]` mode on `{}.{}` (expected `FoR` or `Delta`)",
                                        other, reg.name, col.name
                                    ),
                                    comp_attr.span,
                                );
                                None
                            }
                        },
                        _ => {
                            diags.error(
                                "DK-E322",
                                "layout",
                                format!(
                                    "`[Compressed]` on `{}.{}` accepts at most 1 mode argument",
                                    reg.name, col.name
                                ),
                                comp_attr.span,
                            );
                            None
                        }
                    };
                    let valid_ty = is_plain_type(&unwrapped_ty)
                        && matches!(unwrapped_ty.name.as_str(), "u32" | "i32" | "u64" | "i64");
                    if !valid_ty {
                        diags.error(
                            "DK-E322",
                            "layout",
                            format!(
                                "`[Compressed]` on `{}.{}` requires `u32`, `i32`, `u64`, or `i64`, found `{}`",
                                reg.name,
                                col.name,
                                col.ty.format_dekker()
                            ),
                            comp_attr.span,
                        );
                    } else if col.is_tmr
                        || col.is_bitpacked
                        || col.packed_bits.is_some()
                        || aosoa_tile.is_some()
                        || reg.is_append_delta
                    {
                        diags.error(
                            "DK-E322",
                            "layout",
                            format!(
                                "`[Compressed]` on `{}.{}` conflicts with `[Tmr]`/`[BitPacked]`/`[PackedBits]`/`[AoSoA]`/`[AppendDelta]`",
                                reg.name, col.name
                            ),
                            comp_attr.span,
                        );
                    } else if let Some(m) = mode {
                        col.compress_mode = Some(m);
                    }
                }
            }

            // M9: propagate AoSoA tile width to physical columns
            if !is_derived {
                if let Some(w) = aosoa_tile {
                    if !col.is_tmr
                        && !col.is_bitpacked
                        && col.packed_bits.is_none()
                        && col.compress_mode.is_none()
                    {
                        col.aosoa_tile = Some(w);
                    }
                }
            }

            // M24: [FuseBits(GroupName)]
            if let Some(fuse_attr) = col_attrs.iter().find(|a| a.name == "FuseBits") {
                if is_derived {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "`[FuseBits]` cannot be applied to `derived` column `{}.{}`",
                            reg.name, col.name
                        ),
                        fuse_attr.span,
                    );
                } else if col.is_tmr
                    || col.compress_mode.is_some()
                    || aosoa_tile.is_some()
                    || reg.is_append_delta
                {
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "`[FuseBits]` on `{}.{}` conflicts with `[Tmr]`/`[Compressed]`/`[AoSoA]`/`[AppendDelta]`",
                            reg.name, col.name
                        ),
                        fuse_attr.span,
                    );
                } else {
                    let group_name = match fuse_attr.args.as_slice() {
                        [arg] if !arg.value.trim().is_empty() => Some(arg.value.trim().to_string()),
                        _ => {
                            diags.error(
                                "DK-E322",
                                "layout",
                                format!(
                                    "`[FuseBits(GroupName)]` on `{}.{}` requires a group name argument",
                                    reg.name, col.name
                                ),
                                fuse_attr.span,
                            );
                            None
                        }
                    };
                    if let Some(gname) = group_name {
                        let bits_opt = compute_fuse_bit_width(
                            col,
                            &unwrapped_ty,
                            module,
                            enum_index,
                            variant_tag_enums,
                        );
                        if let Some(bits) = bits_opt {
                            fuse_candidates.entry(gname).or_default().push((
                                c_idx,
                                bits,
                                fuse_attr.span,
                            ));
                        } else {
                            diags.error(
                                "DK-E322",
                                "layout",
                                format!(
                                    "`[FuseBits({})]` on `{}.{}` requires `bool`, integer, or enum column, found `{}`",
                                    gname,
                                    reg.name,
                                    col.name,
                                    col.ty.format_dekker()
                                ),
                                fuse_attr.span,
                            );
                        }
                    }
                }
            }
        }

        // --- M24: Finalize fused 64-bit word groups & compact physical column indices ---
        if !fuse_candidates.is_empty() {
            let mut valid_groups: BTreeMap<String, Vec<(usize, u8)>> = BTreeMap::new();
            for (gname, members) in fuse_candidates {
                let total_bits: u32 = members.iter().map(|(_, w, _)| u32::from(*w)).sum();
                if total_bits > 64 {
                    let span = members.last().map_or(reg_decl.span, |(_, _, s)| *s);
                    diags.error(
                        "DK-E322",
                        "layout",
                        format!(
                            "`[FuseBits({})]` group on region `{}` requires {} bits (exceeds 64-bit word limit)",
                            gname, reg.name, total_bits
                        ),
                        span,
                    );
                } else {
                    let stripped: Vec<(usize, u8)> =
                        members.into_iter().map(|(idx, w, _)| (idx, w)).collect();
                    valid_groups.insert(gname, stripped);
                }
            }

            if !valid_groups.is_empty() {
                // Map each column index to its `(group_name, bit_offset, bit_width)`
                let mut col_to_group: BTreeMap<usize, (String, u8, u8)> = BTreeMap::new();
                for (gname, members) in &valid_groups {
                    let mut offset = 0u8;
                    for &(c_idx, width) in members {
                        col_to_group.insert(c_idx, (gname.clone(), offset, width));
                        offset += width;
                    }
                }

                // Re-index physical columns densely: each fused group consumes ONE physical column slot.
                let mut next_phys: usize = 0;
                let mut group_phys_idx: BTreeMap<String, usize> = BTreeMap::new();
                for (c_idx, col) in reg.columns.iter_mut().enumerate() {
                    if col.is_virtual() {
                        col.physical_index = None;
                        continue;
                    }
                    if let Some((gname, bit_offset, bit_width)) = col_to_group.get(&c_idx) {
                        let word_phys_idx =
                            *group_phys_idx.entry(gname.clone()).or_insert_with(|| {
                                let i = next_phys;
                                next_phys += 1;
                                i
                            });
                        col.physical_index = Some(word_phys_idx);
                        col.fuse_group = Some(FusedBitSlot {
                            group: gname.clone(),
                            word_phys_idx,
                            bit_offset: *bit_offset,
                            bit_width: *bit_width,
                        });
                    } else {
                        col.physical_index = Some(next_phys);
                        next_phys += 1;
                    }
                }

                let mut fused_groups = Vec::with_capacity(valid_groups.len());
                for (gname, members) in valid_groups {
                    let phys_col_idx = group_phys_idx[&gname];
                    let total_bits: u8 = members.iter().map(|(_, w)| *w).sum();
                    let member_names: Vec<String> = members
                        .iter()
                        .map(|&(c_idx, _)| reg.columns[c_idx].name.clone())
                        .collect();
                    fused_groups.push(FusedWordGroup {
                        name: gname,
                        phys_col_idx,
                        total_bits,
                        members: member_names,
                    });
                }
                fused_groups.sort_by_key(|g| g.phys_col_idx);
                reg.fused_word_groups = fused_groups;
            }
        }

        // Exclude P2.7 silicon/isolation/phased/persistent regions from auto-[Resizable]
        let has_explicit_resizable = has_attr(&reg_decl.attrs, "Resizable");
        if !has_explicit_resizable
            && (reg.is_persistent
                || reg.is_shared_mem
                || reg.is_shared_cap
                || reg.is_mpk
                || reg.phase_decl.is_some()
                || reg.guard_mode == GuardMode::Hardened)
        {
            reg.is_resizable = false;
        }

        // M10 / M22 deterministic 64-bit FNV-1a schema hash
        reg.schema_hash_u64 = compute_region_schema_hash(reg, &size_ctx, type_aliases);
    }
}

fn compute_fuse_bit_width(
    col: &DirColumn,
    unwrapped_ty: &TypeRef,
    module: &Module,
    enum_index: &BTreeMap<String, usize>,
    variant_tag_enums: &BTreeMap<String, Vec<String>>,
) -> Option<u8> {
    if !is_plain_type(unwrapped_ty) {
        return None;
    }
    if let Some(w) = col.packed_bits {
        return Some(w);
    }
    if unwrapped_ty.name == "bool" {
        return Some(1);
    }
    if let Some(w) = int_bit_width(&unwrapped_ty.name) {
        return Some(w);
    }
    let variant_count = if let Some(&e_idx) = enum_index.get(&unwrapped_ty.name) {
        Some(module.enums[e_idx].variants.len())
    } else {
        variant_tag_enums.get(&unwrapped_ty.name).map(Vec::len)
    };
    if let Some(n) = variant_count {
        let bits = if n <= 1 {
            1u8
        } else {
            (u32::BITS - (n as u32 - 1).leading_zeros()) as u8
        };
        return Some(bits);
    }
    None
}

/// Validates cross-phase foreign-key columns (`Id<Target>`) on phased regions (M6):
/// when both source and target regions belong to the same `phase` declaration,
/// `order(Target) >= order(Source)` is required (`DK-E321` otherwise).
pub fn validate_cross_phase_fks(
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    diags: &mut DiagnosticBag,
) {
    for src_reg in regions {
        let (Some(src_phase), Some(src_order)) = (&src_reg.phase_decl, src_reg.phase_order) else {
            continue;
        };
        let src_stage = src_reg.phase_stage.as_deref().unwrap_or("");
        for col in &src_reg.columns {
            if col.physical_index.is_none() {
                continue;
            }
            let Some(target_name) = fk_target_region_of_type(&col.ty, &module.type_aliases) else {
                continue;
            };
            let Some(&t_idx) = region_index.get(&target_name) else {
                continue;
            };
            let tgt_reg = &regions[t_idx];
            if tgt_reg.phase_decl.as_deref() == Some(src_phase.as_str()) {
                if let Some(tgt_order) = tgt_reg.phase_order {
                    if tgt_order < src_order {
                        let tgt_stage = tgt_reg.phase_stage.as_deref().unwrap_or("");
                        diags.error(
                            "DK-E321",
                            "phase",
                            format!(
                                "illegal cross-phase handle `{}.{}` (`Id<{}>`): target phase `{}.{}` (order {}) precedes source phase `{}.{}` (order {})",
                                src_reg.name,
                                col.name,
                                tgt_reg.name,
                                src_phase,
                                tgt_stage,
                                tgt_order,
                                src_phase,
                                src_stage,
                                src_order
                            ),
                            col.ty.span,
                        );
                    }
                }
            }
        }
    }
}

/// Validates every `migrate region Old -> New` declaration into `DirMigration` entries (F17).
/// Expression typechecking for `add`/`transform` clauses runs in `check.rs`.
pub fn validate_migrations(
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    diags: &mut DiagnosticBag,
) -> Vec<DirMigration> {
    let mut out = Vec::new();
    let mut seen_pairs: BTreeSet<(String, String)> = BTreeSet::new();

    for (ast_index, mig) in module.migrations.iter().enumerate() {
        let pair = (mig.from_region.clone(), mig.to_region.clone());
        if !seen_pairs.insert(pair) {
            diags.error(
                "DK-E323",
                "migrate",
                format!(
                    "duplicate `migrate region {} -> {}` declaration",
                    mig.from_region, mig.to_region
                ),
                mig.span,
            );
            continue;
        }
        let Some(&from_idx) = region_index.get(&mig.from_region) else {
            diags.error(
                "DK-E323",
                "migrate",
                format!(
                    "unknown source region `{}` in `migrate region {} -> {}`",
                    mig.from_region, mig.from_region, mig.to_region
                ),
                mig.span,
            );
            continue;
        };
        let Some(&to_idx) = region_index.get(&mig.to_region) else {
            diags.error(
                "DK-E323",
                "migrate",
                format!(
                    "unknown target region `{}` in `migrate region {} -> {}`",
                    mig.to_region, mig.from_region, mig.to_region
                ),
                mig.span,
            );
            continue;
        };
        let from_reg = &regions[from_idx];
        let to_reg = &regions[to_idx];
        if !from_reg.is_persistent {
            diags.error(
                "DK-E323",
                "migrate",
                format!(
                    "`migrate region {} -> {}` requires source region `{}` to be `[Persistent]`",
                    mig.from_region, mig.to_region, mig.from_region
                ),
                mig.span,
            );
        }
        if !to_reg.is_persistent {
            diags.error(
                "DK-E323",
                "migrate",
                format!(
                    "`migrate region {} -> {}` requires target region `{}` to be `[Persistent]`",
                    mig.from_region, mig.to_region, mig.to_region
                ),
                mig.span,
            );
        }

        let from_phys: BTreeMap<&str, &DirColumn> = from_reg
            .physical_columns()
            .map(|c| (c.name.as_str(), c))
            .collect();
        let to_phys: BTreeMap<&str, &DirColumn> = to_reg
            .physical_columns()
            .map(|c| (c.name.as_str(), c))
            .collect();

        let mut covered_from: BTreeSet<String> = BTreeSet::new();
        let mut produced_to: BTreeSet<String> = BTreeSet::new();

        for clause in &mig.clauses {
            match clause {
                MigrateClause::Keep { col, span } => {
                    let f_col = from_phys.get(col.as_str());
                    let t_col = to_phys.get(col.as_str());
                    if f_col.is_none() {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "`keep {}` references unknown physical column on source region `{}`",
                                col, mig.from_region
                            ),
                            *span,
                        );
                    } else if !covered_from.insert(col.clone()) {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "source column `{}` is referenced more than once in `migrate region {} -> {}`",
                                col, mig.from_region, mig.to_region
                            ),
                            *span,
                        );
                    }
                    if t_col.is_none() {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "`keep {}` references unknown physical column on target region `{}`",
                                col, mig.to_region
                            ),
                            *span,
                        );
                    } else if !produced_to.insert(col.clone()) {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "target column `{}` is produced more than once in `migrate region {} -> {}`",
                                col, mig.from_region, mig.to_region
                            ),
                            *span,
                        );
                    }
                    if let (Some(fc), Some(tc)) = (f_col, t_col) {
                        let ft = unwrap_alias_type_ref(&fc.ty, type_aliases).format_dekker();
                        let tt = unwrap_alias_type_ref(&tc.ty, type_aliases).format_dekker();
                        if ft != tt {
                            diags.error(
                                "DK-E323",
                                "migrate",
                                format!(
                                    "`keep {}` type mismatch: `{}.{}` has type `{}` but `{}.{}` has type `{}` (use `transform` instead)",
                                    col, mig.from_region, col, ft, mig.to_region, col, tt
                                ),
                                *span,
                            );
                        }
                    }
                }
                MigrateClause::Rename { from, to, span } => {
                    let f_col = from_phys.get(from.as_str());
                    let t_col = to_phys.get(to.as_str());
                    if f_col.is_none() {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "`rename {} -> {}` references unknown physical column `{}` on source region `{}`",
                                from, to, from, mig.from_region
                            ),
                            *span,
                        );
                    } else if !covered_from.insert(from.clone()) {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "source column `{}` is referenced more than once in `migrate region {} -> {}`",
                                from, mig.from_region, mig.to_region
                            ),
                            *span,
                        );
                    }
                    if t_col.is_none() {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "`rename {} -> {}` references unknown physical column `{}` on target region `{}`",
                                from, to, to, mig.to_region
                            ),
                            *span,
                        );
                    } else if !produced_to.insert(to.clone()) {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "target column `{}` is produced more than once in `migrate region {} -> {}`",
                                to, mig.from_region, mig.to_region
                            ),
                            *span,
                        );
                    }
                    if let (Some(fc), Some(tc)) = (f_col, t_col) {
                        let ft = unwrap_alias_type_ref(&fc.ty, type_aliases).format_dekker();
                        let tt = unwrap_alias_type_ref(&tc.ty, type_aliases).format_dekker();
                        if ft != tt {
                            diags.error(
                                "DK-E323",
                                "migrate",
                                format!(
                                    "`rename {} -> {}` type mismatch: `{}.{}` has type `{}` but `{}.{}` has type `{}` (use `transform` instead)",
                                    from, to, mig.from_region, from, ft, mig.to_region, to, tt
                                ),
                                *span,
                            );
                        }
                    }
                }
                MigrateClause::Drop { col, span } => {
                    if !from_phys.contains_key(col.as_str()) {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "`drop {}` references unknown physical column on source region `{}`",
                                col, mig.from_region
                            ),
                            *span,
                        );
                    } else if !covered_from.insert(col.clone()) {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "source column `{}` is referenced more than once in `migrate region {} -> {}`",
                                col, mig.from_region, mig.to_region
                            ),
                            *span,
                        );
                    }
                }
                MigrateClause::Add { col, span, .. } => {
                    if !to_phys.contains_key(col.as_str()) {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "`add {}` references unknown physical column on target region `{}`",
                                col, mig.to_region
                            ),
                            *span,
                        );
                    } else if !produced_to.insert(col.clone()) {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "target column `{}` is produced more than once in `migrate region {} -> {}`",
                                col, mig.from_region, mig.to_region
                            ),
                            *span,
                        );
                    }
                }
                MigrateClause::Transform { from, to, span, .. } => {
                    if !from_phys.contains_key(from.as_str()) {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "`transform {} -> {}` references unknown physical column `{}` on source region `{}`",
                                from, to, from, mig.from_region
                            ),
                            *span,
                        );
                    } else if !covered_from.insert(from.clone()) {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "source column `{}` is referenced more than once in `migrate region {} -> {}`",
                                from, mig.from_region, mig.to_region
                            ),
                            *span,
                        );
                    }
                    if !to_phys.contains_key(to.as_str()) {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "`transform {} -> {}` references unknown physical column `{}` on target region `{}`",
                                from, to, to, mig.to_region
                            ),
                            *span,
                        );
                    } else if !produced_to.insert(to.clone()) {
                        diags.error(
                            "DK-E323",
                            "migrate",
                            format!(
                                "target column `{}` is produced more than once in `migrate region {} -> {}`",
                                to, mig.from_region, mig.to_region
                            ),
                            *span,
                        );
                    }
                }
            }
        }

        for col_name in from_phys.keys() {
            if !covered_from.contains(*col_name) {
                diags.error(
                    "DK-E323",
                    "migrate",
                    format!(
                        "source column `{}.{}` is not covered by any `keep`, `rename`, `drop`, or `transform` clause in `migrate region {} -> {}`",
                        mig.from_region, col_name, mig.from_region, mig.to_region
                    ),
                    mig.span,
                );
            }
        }
        for col_name in to_phys.keys() {
            if !produced_to.contains(*col_name) {
                diags.error(
                    "DK-E323",
                    "migrate",
                    format!(
                        "target column `{}.{}` is not produced by any `keep`, `rename`, `add`, or `transform` clause in `migrate region {} -> {}`",
                        mig.to_region, col_name, mig.from_region, mig.to_region
                    ),
                    mig.span,
                );
            }
        }

        out.push(DirMigration {
            from_region: mig.from_region.clone(),
            to_region: mig.to_region.clone(),
            ast_index,
        });
    }

    out
}

/// Computes dead-after-wave liveness intervals `[first_wave, last_wave]` for `[Scratch]`
/// columns across Kahn pipeline waves and greedily packs strictly non-overlapping intervals
/// (`a.last_wave < b.first_wave`) into `DirPipeline.overlay_groups` (M8).
pub fn compute_pipeline_overlays(
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    struct_index: &BTreeMap<String, usize>,
    enum_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    pipelines: &mut [DirPipeline],
) {
    let size_ctx = TypeSizeCtx {
        module,
        region_index,
        struct_index,
        enum_index,
        type_aliases,
    };

    // Precompute eligible `[Scratch]` columns and their page-aligned byte sizes.
    let mut eligible_cols: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut eligible_by_region: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for reg in regions {
        if reg.is_persistent
            || reg.is_snapshot
            || reg.is_tmr
            || reg.is_mpk
            || reg.is_resizable
            || reg.is_shared_mem
            || reg.is_shared_cap
        {
            continue;
        }
        for col in &reg.columns {
            if !col.is_scratch
                || col.physical_index.is_none()
                || col.is_tmr
                || col.fuse_group.is_some()
            {
                continue;
            }
            let raw_bytes = if col.is_bitpacked {
                u64::from(reg.capacity).div_ceil(64).saturating_mul(8)
            } else if let Some(bits) = col.packed_bits {
                u64::from(reg.capacity)
                    .saturating_mul(u64::from(bits))
                    .div_ceil(64)
                    .saturating_mul(8)
            } else if col.compress_mode.is_some() {
                u64::from(reg.capacity).div_ceil(64).saturating_mul(528)
            } else {
                let elem = estimate_type_size_bytes(&col.ty, &size_ctx, &mut BTreeSet::new());
                u64::from(reg.capacity).saturating_mul(elem)
            };
            let page_bytes = align_up_u64(raw_bytes.max(1), 4096);
            eligible_cols.insert((reg.name.clone(), col.name.clone()), page_bytes);
            eligible_by_region
                .entry(reg.name.clone())
                .or_default()
                .push(col.name.clone());
        }
    }

    if eligible_cols.is_empty() {
        return;
    }

    for pipe in pipelines.iter_mut() {
        // Exclude region types that appear in more than one parameter of this pipeline
        // to avoid same-type parameter aliasing collisions in C23 lowering.
        let mut param_reg_counts: BTreeMap<String, usize> = BTreeMap::new();
        if let Some(pipe_ast) = module.pipelines.get(pipe.ast_index) {
            for p in &pipe_ast.params {
                let rname = unwrap_alias_type_ref(&p.ty, type_aliases).name;
                if region_index.contains_key(&rname) {
                    *param_reg_counts.entry(rname).or_insert(0) += 1;
                }
            }
        }
        let dup_regions: BTreeSet<String> = param_reg_counts
            .into_iter()
            .filter_map(|(rname, count)| (count > 1).then_some(rname))
            .collect();

        let mut liveness: BTreeMap<(String, String), (usize, usize)> = BTreeMap::new();
        for (wave_idx, wave) in pipe.waves.iter().enumerate() {
            for &step_idx in wave {
                for eff in &pipe.step_effects[step_idx] {
                    if dup_regions.contains(&eff.region) {
                        continue;
                    }
                    if eff.column == "*" {
                        if let Some(cols) = eligible_by_region.get(&eff.region) {
                            for col_name in cols {
                                liveness
                                    .entry((eff.region.clone(), col_name.clone()))
                                    .and_modify(|(first, last)| {
                                        *first = (*first).min(wave_idx);
                                        *last = (*last).max(wave_idx);
                                    })
                                    .or_insert((wave_idx, wave_idx));
                            }
                        }
                    } else {
                        let key = (eff.region.clone(), eff.column.clone());
                        if eligible_cols.contains_key(&key) {
                            liveness
                                .entry(key)
                                .and_modify(|(first, last)| {
                                    *first = (*first).min(wave_idx);
                                    *last = (*last).max(wave_idx);
                                })
                                .or_insert((wave_idx, wave_idx));
                        }
                    }
                }
            }
        }

        // Build candidate list sorted deterministically by (first_wave, last_wave, region, col)
        type OverlayCandidate = (String, String, usize, usize, u64);
        let mut candidates: Vec<OverlayCandidate> = liveness
            .into_iter()
            .filter_map(|((rname, cname), (fw, lw))| {
                let bytes = *eligible_cols.get(&(rname.clone(), cname.clone()))?;
                Some((rname, cname, fw, lw, bytes))
            })
            .collect();
        candidates.sort_by(|a, b| (a.2, a.3, &a.0, &a.1).cmp(&(b.2, b.3, &b.0, &b.1)));

        // Greedy interval packing: strictly non-overlapping (`a.last_wave < b.first_wave`)
        let mut raw_groups: Vec<(usize, Vec<OverlayCandidate>)> = Vec::new();
        for item in candidates {
            let first_wave = item.2;
            let last_wave = item.3;
            if let Some(grp) = raw_groups
                .iter_mut()
                .find(|(grp_last, _)| *grp_last < first_wave)
            {
                grp.0 = last_wave;
                grp.1.push(item);
            } else {
                raw_groups.push((last_wave, vec![item]));
            }
        }

        let mut overlay_groups = Vec::new();
        for (_, members) in raw_groups {
            if members.len() < 2 {
                continue;
            }
            let shared_bytes = members.iter().map(|m| m.4).max().unwrap_or(0);
            let total_bytes: u64 = members.iter().map(|m| m.4).sum();
            let saved_bytes = total_bytes.saturating_sub(shared_bytes);
            let group_id = overlay_groups.len();
            overlay_groups.push(OverlayAliasGroup {
                group_id,
                members,
                shared_bytes,
                saved_bytes,
            });
        }
        pipe.overlay_groups = overlay_groups;
    }
}

/// Computes `DirFn.stream_write_cols` for dense `foreach` loops over regions with
/// `capacity >= 4096` (or explicit `[StreamWrite]`) where physical scalar `u32`/`u64`/`f32`/`f64`
/// columns lie in `WriteMask \ ReadMask` across the entire loop body including transitive callees
/// and `derived` column dependencies (U1).
pub fn compute_stream_write_cols(
    module: &Module,
    comptime_branches: &BTreeMap<StmtId, bool>,
    regions: &[DirRegion],
    functions: &mut [DirFn],
    resolved_fn_effects: &BTreeMap<String, BTreeSet<ColumnEffect>>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
) {
    // Precompute explicit `[StreamWrite]` flags on regions and columns.
    let mut region_stream_attr: BTreeSet<String> = BTreeSet::new();
    let mut col_stream_attr: BTreeSet<(String, String)> = BTreeSet::new();
    for (r_idx, reg_decl) in module.regions.iter().enumerate() {
        if has_attr(&reg_decl.attrs, "StreamWrite") {
            region_stream_attr.insert(reg_decl.name.clone());
        }
        let col_attrs = collect_region_col_attrs(module, r_idx);
        for (cname, (attrs, _)) in col_attrs {
            if has_attr(&attrs, "StreamWrite") {
                col_stream_attr.insert((reg_decl.name.clone(), cname));
            }
        }
    }

    for dfn in functions.iter_mut() {
        let func = &module.functions[dfn.ast_index];
        if func.is_ghost {
            continue;
        }
        let FnBody::Block(stmts) = &func.body else {
            continue;
        };
        let fn_has_stream = has_attr(&func.attrs, "StreamWrite");
        let mut local_regions: BTreeMap<String, String> = BTreeMap::new();
        let mut in_params: BTreeSet<String> = BTreeSet::new();
        for p in &func.params {
            if matches!(p.mode, dekker_front::ast::ParamMode::In) {
                in_params.insert(p.name.clone());
            }
            let pname = unwrap_alias_type_ref(&p.ty, type_aliases).name;
            if regions.iter().any(|r| r.name == pname) {
                local_regions.insert(p.name.clone(), pname);
            }
        }
        let mut cursor_regions: BTreeMap<String, String> = BTreeMap::new();
        let mut out: BTreeMap<StmtId, BTreeSet<(String, String)>> = BTreeMap::new();
        let ctx = StreamScanCtx {
            module,
            comptime_branches,
            regions,
            in_params: &in_params,
            resolved_fn_effects,
            type_aliases,
            region_stream_attr: &region_stream_attr,
            col_stream_attr: &col_stream_attr,
            fn_has_stream,
        };
        scan_stmts_for_stream_writes(
            stmts,
            ctx,
            &mut local_regions,
            &mut cursor_regions,
            &mut out,
        );
        dfn.stream_write_cols = out;
    }
}

#[derive(Clone, Copy)]
struct StreamScanCtx<'a> {
    module: &'a Module,
    comptime_branches: &'a BTreeMap<StmtId, bool>,
    regions: &'a [DirRegion],
    in_params: &'a BTreeSet<String>,
    resolved_fn_effects: &'a BTreeMap<String, BTreeSet<ColumnEffect>>,
    type_aliases: &'a BTreeMap<String, ResolvedTypeAlias>,
    region_stream_attr: &'a BTreeSet<String>,
    col_stream_attr: &'a BTreeSet<(String, String)>,
    fn_has_stream: bool,
}

fn scan_stmts_for_stream_writes(
    stmts: &[StmtId],
    ctx: StreamScanCtx<'_>,
    local_regions: &mut BTreeMap<String, String>,
    cursor_regions: &mut BTreeMap<String, String>,
    out: &mut BTreeMap<StmtId, BTreeSet<(String, String)>>,
) {
    let arena = &ctx.module.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { name, init, .. } => {
                if let Some(rname) = crate::extract_region_ctor_name(*init, arena) {
                    let resolved = crate::resolve_region_alias_name(rname, ctx.module);
                    if ctx.regions.iter().any(|r| r.name == resolved) {
                        local_regions.insert(arena.text.resolve(*name).to_string(), resolved);
                    }
                }
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                let target_region = resolve_region_name(*region_expr, arena, local_regions);
                let var_name = arena.text.resolve(*var).to_string();

                if let Some(reg) = ctx.regions.iter().find(|r| r.name == target_region) {
                    let is_dense = reg.is_monotonic || reg.is_frame;
                    let explicit_stream_region =
                        ctx.fn_has_stream || ctx.region_stream_attr.contains(&reg.name);
                    if (is_dense || explicit_stream_region) && !reg.is_append_delta && !reg.is_tmr {
                        let mut body_effects = BTreeSet::new();
                        let mut body_calls = Vec::new();
                        let mut body_regions = local_regions.clone();
                        let mut body_cursors = cursor_regions.clone();
                        body_cursors.insert(var_name.clone(), target_region.clone());
                        let eff_ctx = EffectCtx {
                            module: ctx.module,
                            comptime_branches: ctx.comptime_branches,
                            regions: ctx.regions,
                            in_params: ctx.in_params,
                        };
                        for &b in body {
                            collect_stmt_effects(
                                b,
                                eff_ctx,
                                &mut body_regions,
                                &mut body_cursors,
                                &mut body_effects,
                                &mut body_calls,
                            );
                        }
                        for edge in body_calls {
                            if let Some(callee_effs) = ctx.resolved_fn_effects.get(&edge.callee) {
                                for eff in callee_effs {
                                    let mapped_region = edge
                                        .region_remap
                                        .get(&eff.region)
                                        .cloned()
                                        .unwrap_or_else(|| eff.region.clone());
                                    body_effects.insert(ColumnEffect {
                                        region: mapped_region,
                                        column: eff.column.clone(),
                                        access: eff.access,
                                    });
                                }
                            }
                        }

                        let has_unknown_read = body_effects.iter().any(|e| {
                            (e.region == reg.name || e.region == "<unknown>")
                                && e.column == "*"
                                && e.access == ColumnAccess::Read
                        });
                        if !has_unknown_read {
                            let mut stream_cols = BTreeSet::new();
                            for col in &reg.columns {
                                if col.physical_index.is_none() {
                                    continue;
                                }
                                let col_explicit = ctx
                                    .col_stream_attr
                                    .contains(&(reg.name.clone(), col.name.clone()));
                                let cap_ok =
                                    reg.capacity >= 4096 || explicit_stream_region || col_explicit;
                                if !cap_ok {
                                    continue;
                                }
                                if col.is_tmr
                                    || col.compress_mode.is_some()
                                    || col.is_bitpacked
                                    || col.packed_bits.is_some()
                                    || col.fuse_group.is_some()
                                {
                                    continue;
                                }
                                let unwrapped = unwrap_alias_type_ref(&col.ty, ctx.type_aliases);
                                let is_stream_scalar = is_plain_type(&unwrapped)
                                    && matches!(
                                        unwrapped.name.as_str(),
                                        "i32" | "i64" | "u32" | "u64" | "f32" | "f64"
                                    );
                                if !is_stream_scalar {
                                    continue;
                                }
                                let written = body_effects.contains(&ColumnEffect {
                                    region: reg.name.clone(),
                                    column: col.name.clone(),
                                    access: ColumnAccess::Write,
                                });
                                let read = body_effects.contains(&ColumnEffect {
                                    region: reg.name.clone(),
                                    column: col.name.clone(),
                                    access: ColumnAccess::Read,
                                });
                                if written && !read {
                                    stream_cols.insert((reg.name.clone(), col.name.clone()));
                                }
                            }
                            if !stream_cols.is_empty() {
                                out.insert(sid, stream_cols);
                            }
                        }
                    }
                }

                let mut inner_regions = local_regions.clone();
                let mut inner_cursors = cursor_regions.clone();
                inner_cursors.insert(var_name, target_region);
                scan_stmts_for_stream_writes(
                    body,
                    ctx,
                    &mut inner_regions,
                    &mut inner_cursors,
                    out,
                );
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = ctx.comptime_branches.get(&sid).copied().unwrap_or(false);
                    let mut r = local_regions.clone();
                    let mut c = cursor_regions.clone();
                    scan_stmts_for_stream_writes(
                        if selected { then_body } else { else_body },
                        ctx,
                        &mut r,
                        &mut c,
                        out,
                    );
                } else {
                    let mut rt = local_regions.clone();
                    let mut ct = cursor_regions.clone();
                    scan_stmts_for_stream_writes(then_body, ctx, &mut rt, &mut ct, out);
                    let mut re = local_regions.clone();
                    let mut ce = cursor_regions.clone();
                    scan_stmts_for_stream_writes(else_body, ctx, &mut re, &mut ce, out);
                }
            }
            Stmt::With {
                body, else_body, ..
            } => {
                let mut rb = local_regions.clone();
                let mut cb = cursor_regions.clone();
                scan_stmts_for_stream_writes(body, ctx, &mut rb, &mut cb, out);
                let mut re = local_regions.clone();
                let mut ce = cursor_regions.clone();
                scan_stmts_for_stream_writes(else_body, ctx, &mut re, &mut ce, out);
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    let mut ra = local_regions.clone();
                    let mut ca = cursor_regions.clone();
                    scan_stmts_for_stream_writes(&arm.body, ctx, &mut ra, &mut ca, out);
                }
            }
            Stmt::While { body, .. }
            | Stmt::For { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::Snapshot { body, .. } => {
                let mut rb = local_regions.clone();
                let mut cb = cursor_regions.clone();
                scan_stmts_for_stream_writes(body, ctx, &mut rb, &mut cb, out);
            }
            Stmt::Assign { .. }
            | Stmt::ExprStmt(_)
            | Stmt::GhostBlock(_)
            | Stmt::Return(_)
            | Stmt::Break
            | Stmt::Continue => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    use crate::{lower_to_dir, CompressMode, GuardMode};

    #[test]
    fn m6_registers_phases_and_rejects_backwards_cross_phase_fk() {
        let ok_src = r#"
namespace Phase.Ok;

phase Frame { Init -> Sim -> Output; }
region Inputs[64] in Frame.Init { u32 Val; }
region Outputs[64] in Frame.Output { u32 Res; }
region SimData[64] in Frame.Sim { Id<Outputs> OutRef; }
"#;
        let mut diags = DiagnosticBag::new();
        let m = parse_module(ok_src, &mut diags);
        let dir = lower_to_dir(&m, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ok.dk"));
        assert_eq!(dir.phases["Frame"], vec!["Init", "Sim", "Output"]);
        let sim_idx = dir.region_index["SimData"];
        assert_eq!(dir.regions[sim_idx].phase_decl.as_deref(), Some("Frame"));
        assert_eq!(dir.regions[sim_idx].phase_stage.as_deref(), Some("Sim"));
        assert_eq!(dir.regions[sim_idx].phase_order, Some(1));

        let bad_src = r#"
namespace Phase.Bad;

phase Frame { Early -> Late; }
region EarlyReg[64] in Frame.Early { u32 Val; }
region LateReg[64] in Frame.Late { Id<EarlyReg> BadRef; }
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_m = parse_module(bad_src, &mut bad_diags);
        let _ = lower_to_dir(&bad_m, &mut bad_diags);
        assert!(
            bad_diags.items().iter().any(|d| d.code == "DK-E321"),
            "expected DK-E321 for backwards cross-phase FK:\n{}",
            bad_diags.to_human("bad.dk")
        );
    }

    #[test]
    fn m7_m20_m21_m23_u7_attributes_and_conflicts() {
        let ok_src = r#"
namespace Silicon.Attrs;

[Static, Mpk, Mte, PinL2, Tcm, HugePages, DeterministicAddr, CacheColor(5)]
region Vault[128]
{
    u64 Secret;
    [Cold] u64 AuditLog;
}
"#;
        let mut diags = DiagnosticBag::new();
        let m = parse_module(ok_src, &mut diags);
        let dir = lower_to_dir(&m, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("vault.dk"));
        let r = &dir.regions[0];
        assert!(r.is_mpk && r.is_mte && r.is_pin_l2 && r.is_tcm && r.is_huge_pages);
        assert_eq!(r.guard_mode, GuardMode::Deterministic);
        assert_eq!(r.cache_color_stride, 5);
        assert!(r.columns[0].is_mpk_protected);
        assert!(r.columns[1].is_cold);

        // [Tcm] on non-[Static] -> DK-E324
        let bad_tcm = r#"
namespace Silicon.BadTcm;
[Tcm]
region DynamicReg[64] { u32 X; }
"#;
        let mut d1 = DiagnosticBag::new();
        let m1 = parse_module(bad_tcm, &mut d1);
        let _ = lower_to_dir(&m1, &mut d1);
        assert!(d1.items().iter().any(|d| d.code == "DK-E324"));

        // [HardenedGuard] under Deterministic = true -> DK-E324
        let bad_det = r#"
[ModulePolicy(Deterministic = true)]
namespace Silicon.BadDet;
[HardenedGuard]
region Guarded[64] { u32 X; }
"#;
        let mut d2 = DiagnosticBag::new();
        let m2 = parse_module(bad_det, &mut d2);
        let _ = lower_to_dir(&m2, &mut d2);
        assert!(d2.items().iter().any(|d| d.code == "DK-E324"));
    }

    #[test]
    fn m8_packs_non_overlapping_scratch_columns_in_pipeline() {
        let src = r#"
namespace Overlay.Test;

region Work[1024]
{
    f32 Input;
    [Scratch] f32 TmpA;
    [Scratch] f32 TmpB;
    f32 Output;
}

region Work2[1024]
{
    [Scratch] f32 LateScratch;
    f32 Final;
}

void Stage1(Work w)
{
    foreach (var e in w) { e.TmpA = e.Input * 2.0f; }
}

void Stage2(Work w)
{
    foreach (var e in w) { e.TmpB = e.TmpA + 1.0f; }
}

void Stage3(Work w)
{
    foreach (var e in w) { e.Output = e.TmpB * 3.0f; }
}

void Stage4(Work w)
{
    foreach (var e in w) { e.Output += 1.0f; }
}

void Stage5(in Work w, Work2 w2)
{
    foreach (var e in w) { var x = e.Output; }
    foreach (var e in w2) { e.LateScratch = 1.0f; }
}

void Stage6(Work2 w2)
{
    foreach (var e in w2) { e.Final = e.LateScratch + 2.0f; }
}

pipeline Pipe(Work w, Work2 w2)
{
    Stage1(w);
    Stage2(w);
    Stage3(w);
    Stage4(w);
    Stage5(w, w2);
    Stage6(w2);
}
"#;
        let mut diags = DiagnosticBag::new();
        let m = parse_module(src, &mut diags);
        let dir = lower_to_dir(&m, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("overlay.dk"));
        let pipe = &dir.pipelines[0];
        assert!(
            !pipe.overlay_groups.is_empty(),
            "expected M8 overlay group for disjoint scratch intervals, waves={:?}",
            pipe.waves
        );
        let grp = &pipe.overlay_groups[0];
        assert!(grp.members.len() >= 2);
        assert!(grp.shared_bytes >= 4096);
        assert!(grp.saved_bytes >= 4096);
        // Verify strict non-overlap invariant: a.last_wave < b.first_wave
        for pair in grp.members.windows(2) {
            assert!(pair[0].3 < pair[1].2);
        }
    }

    #[test]
    fn m9_m16_m24_layout_compression_and_bitfield_parallel_race() {
        let ok_src = r#"
namespace Layout.Ok;

enum Team : u8 { Red, Blue, Green, Yellow, }

[BitPacked]
region Units[256]
{
    bool Alive;
    [PackedBits(12)] u16 Health;
    [Compressed(Delta)] u64 Tick;
    [FuseBits(State)] bool Active;
    [FuseBits(State)] bool Visible;
    [FuseBits(State)] Team Side;
}

[AoSoA(16)]
region Tiles[256]
{
    f32 PosX;
    f32 PosY;
}
"#;
        let mut diags = DiagnosticBag::new();
        let m = parse_module(ok_src, &mut diags);
        let dir = lower_to_dir(&m, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("layout.dk"));
        let units = &dir.regions[dir.region_index["Units"]];
        assert!(units.columns[0].is_bitpacked);
        assert_eq!(units.columns[1].packed_bits, Some(12));
        assert_eq!(units.columns[2].compress_mode, Some(CompressMode::Delta));
        assert_eq!(units.fused_word_groups.len(), 1);
        assert_eq!(units.fused_word_groups[0].total_bits, 4); // 1 + 1 + 2
        let tiles = &dir.regions[dir.region_index["Tiles"]];
        assert_eq!(tiles.aosoa_tile_width, Some(16));
        assert_eq!(tiles.columns[0].aosoa_tile, Some(16));

        // M24 soundness: two parallel branches writing distinct fields in SAME [FuseBits] group -> DK-E501
        let race_src = r#"
namespace Fuse.Race;

region Flags[64]
{
    [FuseBits(Bits)] bool A;
    [FuseBits(Bits)] bool B;
}

void WriteA(Flags f) { foreach (var e in f) { e.A = true; } }
void WriteB(Flags f) { foreach (var e in f) { e.B = true; } }

void Bad(Flags f)
{
    parallel
    {
        WriteA(f);
        WriteB(f);
    }
}
"#;
        let mut rdiags = DiagnosticBag::new();
        let rm = parse_module(race_src, &mut rdiags);
        let _ = lower_to_dir(&rm, &mut rdiags);
        assert!(
            rdiags.items().iter().any(|d| d.code == "DK-E501"),
            "expected DK-E501 for parallel writes to same [FuseBits] word:\n{}",
            rdiags.to_human("race.dk")
        );

        // Overflowing > 64 bits in [FuseBits] -> DK-E322
        let over_src = r#"
namespace Fuse.Overflow;
region Big[64]
{
    [FuseBits(W)] u64 A;
    [FuseBits(W)] bool B;
}
"#;
        let mut odiags = DiagnosticBag::new();
        let om = parse_module(over_src, &mut odiags);
        let _ = lower_to_dir(&om, &mut odiags);
        assert!(odiags.items().iter().any(|d| d.code == "DK-E322"));
    }

    #[test]
    fn m10_m22_f17_persistent_hash_and_migration_validation() {
        let ok_src = r#"
namespace Persist.Test;

[Persistent]
region UsersV1[128]
{
    u64 UserId;
    u32 Score;
    u8 Legacy;
}

[Persistent]
region UsersV2[128]
{
    u64 UserId;
    u64 Points;
    u32 Bonus;
}

migrate region UsersV1 -> UsersV2
{
    keep UserId;
    transform Score -> Points = Score.ProvenTo<u64>() * 10;
    drop Legacy;
    add Bonus = 100;
}
"#;
        let mut diags = DiagnosticBag::new();
        let m = parse_module(ok_src, &mut diags);
        let dir = lower_to_dir(&m, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("persist.dk"));
        assert_eq!(dir.migrations.len(), 1);
        assert_ne!(dir.regions[0].schema_hash_u64, 0);
        assert_ne!(
            dir.regions[0].schema_hash_u64,
            dir.regions[1].schema_hash_u64
        );

        // Non-fixed-size str column in [Persistent] -> DK-E324
        let bad_str = r#"
namespace Persist.BadStr;
[Persistent]
region Bad[64] { str Name; }
"#;
        let mut d1 = DiagnosticBag::new();
        let m1 = parse_module(bad_str, &mut d1);
        let _ = lower_to_dir(&m1, &mut d1);
        assert!(d1.items().iter().any(|d| d.code == "DK-E324"));

        // Missing column coverage in migrate -> DK-E323
        let bad_mig = r#"
namespace Persist.BadMig;
[Persistent]
region A[64] { u32 X; u32 Y; }
[Persistent]
region B[64] { u32 X; }
migrate region A -> B { keep X; }
"#;
        let mut d2 = DiagnosticBag::new();
        let m2 = parse_module(bad_mig, &mut d2);
        let _ = lower_to_dir(&m2, &mut d2);
        assert!(d2.items().iter().any(|d| d.code == "DK-E323"));
    }

    #[test]
    fn u1_detects_write_only_streaming_columns() {
        let src = r#"
namespace Stream.Test;

region Particles[4096]
{
    f32 InX;
    f32 OutX;
    f32 Accum;
    derived f32 Sum = InX + OutX;
}

void Update(Particles p)
{
    foreach (var e in p)
    {
        e.OutX = e.InX * 2.0f;
        e.Accum += e.InX;
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let m = parse_module(src, &mut diags);
        let dir = lower_to_dir(&m, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("stream.dk"));
        let f = &dir.functions[dir.fn_index["Update"]];
        assert_eq!(f.stream_write_cols.len(), 1);
        let cols = f.stream_write_cols.values().next().unwrap();
        assert!(cols.contains(&("Particles".to_string(), "OutX".to_string())));
        assert!(!cols.contains(&("Particles".to_string(), "InX".to_string())));
        assert!(!cols.contains(&("Particles".to_string(), "Accum".to_string())));
    }

    #[test]
    fn fix_wave1_append_delta_layout_conflicts_and_snapshot_fuse_mask() {
        let bad_src = r#"
namespace FixWave1.AppendDeltaBad;

[AppendDelta]
region BadA[64]
{
    [BitPacked] bool Flag;
    [PackedBits(12)] u16 Health;
    [Compressed(FoR)] u64 Seq;
    [FuseBits(G)] bool A;
}

[AppendDelta, AoSoA(16)]
region BadB[64]
{
    f32 X;
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_m = parse_module(bad_src, &mut bad_diags);
        let _ = lower_to_dir(&bad_m, &mut bad_diags);
        let e322 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E322")
            .count();
        assert!(
            e322 >= 5,
            "expected >= 5 DK-E322 for [AppendDelta] layout conflicts:\n{}",
            bad_diags.to_human("append_delta_bad.dk")
        );

        let snap_src = r#"
namespace FixWave1.SnapFuse;

[Snapshot]
region State[64]
{
    u32 Plain;
    [FuseBits(Bits)] bool A;
    [FuseBits(Bits)] bool B;
    u32 Tail;
}

void Touch(State s)
{
    snapshot (s)
    {
        foreach (var e in s)
        {
            e.B = true;
        }
    }
}
"#;
        let mut sdiags = DiagnosticBag::new();
        let sm = parse_module(snap_src, &mut sdiags);
        let sdir = lower_to_dir(&sm, &mut sdiags);
        assert!(!sdiags.has_errors(), "{}", sdiags.to_human("snap_fuse.dk"));
        let r = &sdir.regions[sdir.region_index["State"]];
        assert_eq!(r.physical_col_count(), 3);
        let b_slot = r
            .columns
            .iter()
            .find(|c| c.name == "B")
            .and_then(|c| c.fuse_group.as_ref())
            .expect("B must have fuse_group");
        assert_eq!(b_slot.word_phys_idx, 1);
        assert_eq!(sdir.snapshot_write_masks.len(), 1);
        let mask = *sdir.snapshot_write_masks.values().next().unwrap();
        assert_eq!(mask, 1u64 << b_slot.word_phys_idx);
    }

    #[test]
    fn fix_wave1_overlay_excludes_mpk_fuse_and_duplicate_params_and_u1_signed() {
        let src = r#"
namespace FixWave1.OverlayAndStream;

[Mpk]
region MpkReg[1024]
{
    [Scratch] f32 A;
    [Scratch] f32 B;
}

region DupReg[1024]
{
    [Scratch] f32 Tmp1;
    [Scratch] f32 Tmp2;
    f32 Out;
}

region SignedBuf[4096]
{
    i32 InA;
    i32 OutA;
    i64 OutB;
}

void S1(MpkReg m, DupReg d1, DupReg d2)
{
    foreach (var e in m) { e.A = 1.0f; }
    foreach (var e in d1) { e.Tmp1 = 1.0f; }
    foreach (var e in d2) { e.Tmp1 = 2.0f; }
}

void S2(MpkReg m, DupReg d1, DupReg d2)
{
    foreach (var e in m) { e.B = 2.0f; }
    foreach (var e in d1) { e.Tmp2 = 3.0f; }
    foreach (var e in d2) { e.Out = e.Tmp2; }
}

pipeline NoAlias(MpkReg m, DupReg d1, DupReg d2)
{
    S1(m, d1, d2);
    S2(m, d1, d2);
}

void FillSigned(SignedBuf b)
{
    foreach (var e in b)
    {
        e.OutA = e.InA + 1;
        e.OutB = 7;
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let m = parse_module(src, &mut diags);
        let dir = lower_to_dir(&m, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("fix_wave1.dk"));
        assert!(dir.pipelines[0].overlay_groups.is_empty());
        let f = &dir.functions[dir.fn_index["FillSigned"]];
        let cols = f.stream_write_cols.values().next().unwrap();
        assert!(cols.contains(&("SignedBuf".to_string(), "OutA".to_string())));
        assert!(cols.contains(&("SignedBuf".to_string(), "OutB".to_string())));
        assert!(!cols.contains(&("SignedBuf".to_string(), "InA".to_string())));
    }
}
