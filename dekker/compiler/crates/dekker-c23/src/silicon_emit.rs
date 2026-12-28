//! P2.7 Silicon & Layout Memory Engine Tier-2 C11/C23 emission helpers:
//! - `M6` Temporal Phases (`Freeze`, `Reclaim`, `AdvancePhase`)
//! - `M7` Hardware-Fused Capabilities (`[Mpk]` / `[Mte]`, `dk_mpk_protect_region`, `DkMpkScope`)
//! - `M8` Pipeline `[Scratch]` Physical Page Overlays (`dk_region_overlay_bind`/`unbind`)
//! - `M9` Data-Oriented Memory Layouts (1-bit `[BitPacked]`, `[PackedBits(W)]`, `[AoSoA(16)]`)
//! - `M10` / `M22` Persistent & Shared Regions (`OpenPersistent`, `OpenShared`, `Sync`, `Commit`)
//! - `M16` In-RAM Columnar Compression (`[Compressed]`, `DkForBlock64`)
//! - `M20` / `M21` / `M23` / `U7` Guard Modes, Cache Coloring, `[Cold]`, `[PinL2]`, `[Tcm]`, `[HugePages]`
//! - `M24` Sub-Word Bit-Field Column Fusion (`[FuseBits(Group)]`, `dk_subword_get`/`set`)
//! - `U1` Write-Only Streaming Stores (`dk_stream_store_*` + `dk_stream_fence`)
//! - `F17` Verified Live Schema Evolution (`migrate region Old -> New`, `MigrateTo`)

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use dekker_dir::{
    ColumnAccess, ColumnEffect, CompressMode, DirColumn, DirFn, DirModule, DirPipeline, DirRegion,
    GuardMode,
};
use dekker_front::ast::{
    AstArena, ContractKind, Expr, ExprId, FnDecl, InterpPart, LambdaBody, MigrateClause, Module,
    ParamMode, PipelineDecl, Stmt, StmtId, SwitchPattern, TypeRef,
};
use dekker_front::diag::DiagnosticBag;
use dekker_front::parser::parse_standalone_expr;

use super::{
    c_type_of, emit_expr, emit_expr_as, hoist_switch_exprs, insert_coalesce_temps,
    is_linear_region, lookup_implement_method, module_const_types, unwrap_grouped_expr_arena,
    FnGenCtx, ScopeCleanup,
};

/// Returns `true` if the module needs `#include "dekker_compress.h"`.
pub(crate) fn module_needs_compress_header(dir: &DirModule) -> bool {
    dir.regions.iter().any(|r| {
        r.aosoa_tile_width.is_some()
            || !r.fused_word_groups.is_empty()
            || r.columns.iter().any(|c| {
                c.compress_mode.is_some()
                    || c.fuse_group.is_some()
                    || c.packed_bits.is_some()
                    || c.aosoa_tile.is_some()
            })
    })
}

/// Returns `true` if the module needs `#include "dekker_silicon.h"`.
pub(crate) fn module_needs_silicon_header(dir: &DirModule) -> bool {
    dir.regions
        .iter()
        .any(|r| r.is_mpk || r.is_mte || r.is_shared_cap)
        || dir.pipelines.iter().any(|p| !p.overlay_groups.is_empty())
}

/// Returns `true` if `plane` explicitly opted into `[CacheColor]` (or a custom non-default
/// coloring stride), keeping baseline default regions untouched for M13 stack promotion & fixpoint.
fn region_has_explicit_cache_color(plane: &DirRegion, module: &Module) -> bool {
    plane.is_cache_colored
        && (plane.cache_color_stride != 3
            || module
                .regions
                .iter()
                .any(|r| r.name == plane.name && r.attrs.iter().any(|a| a.name == "CacheColor")))
}

/// Returns `true` if `plane` uses P2.7 silicon/layout features that require a real VM-backed
/// `DkRegion` (cannot be promoted to `StackArrays` or `StackDkRegion`).
pub(crate) fn region_forbids_stack_promotion(plane: &DirRegion, module: &Module) -> bool {
    plane.phase_decl.is_some()
        || plane.is_persistent
        || plane.is_shared_mem
        || plane.is_shared_cap
        || plane.is_mpk
        || plane.is_mte
        || plane.guard_mode != GuardMode::Default
        || plane.is_huge_pages
        || region_has_explicit_cache_color(plane, module)
        || !plane.fused_word_groups.is_empty()
        || plane.aosoa_tile_width.is_some()
        || plane.columns.iter().any(|c| {
            c.is_cold
                || c.is_bitpacked
                || c.packed_bits.is_some()
                || c.compress_mode.is_some()
                || c.fuse_group.is_some()
                || c.aosoa_tile.is_some()
                || c.is_scratch
                || c.is_pin_l2
                || c.is_tcm
                || c.is_mpk_protected
        })
}

/// Returns `true` if `col` is a flat contiguous SoA column eligible for raw `col_<Name>` pointer
/// hoisting in `foreach` / `query` loops.
pub(crate) fn col_supports_raw_hoist(plane: &DirRegion, col: &DirColumn) -> bool {
    !plane.is_mte
        && col.physical_index.is_some()
        && !col.is_virtual()
        && !col.is_bitpacked
        && col.packed_bits.is_none()
        && col.compress_mode.is_none()
        && col.fuse_group.is_none()
        && col.aosoa_tile.is_none()
}

/// Returns `true` if `plane` has sub-byte/packed/compressed columns that cannot be zeroed with
/// per-slot raw byte `memset` in `dk_region_try_spawn_default`.
pub(crate) fn region_needs_custom_spawn_default(plane: &DirRegion) -> bool {
    plane
        .columns
        .iter()
        .any(|c| c.is_bitpacked || c.packed_bits.is_some() || c.compress_mode.is_some())
}

/// Physical `DkColMapping` entry for a region: either a regular column or a fused 64-bit word.
enum PhysColEntry<'a> {
    Regular(&'a DirColumn),
    Fused {
        name: String,
        members: Vec<&'a DirColumn>,
    },
}

/// Builds the sorted physical column table (`0..NCOLS`) deduplicating `[FuseBits]` groups into
/// one `uint64_t` physical column per `FusedWordGroup`.
fn build_physical_col_slots(plane: &DirRegion) -> Vec<(usize, PhysColEntry<'_>)> {
    let mut slots: BTreeMap<usize, PhysColEntry<'_>> = BTreeMap::new();
    for col in &plane.columns {
        if col.is_virtual() || col.fuse_group.is_some() {
            continue;
        }
        if let Some(phys_idx) = col.physical_index {
            slots.insert(phys_idx, PhysColEntry::Regular(col));
        }
    }
    for grp in &plane.fused_word_groups {
        let members: Vec<&DirColumn> = plane
            .columns
            .iter()
            .filter(|c| {
                c.fuse_group
                    .as_ref()
                    .is_some_and(|slot| slot.group == grp.name)
                    || grp.members.iter().any(|m| m == &c.name)
            })
            .collect();
        slots.insert(
            grp.phys_col_idx,
            PhysColEntry::Fused {
                name: grp.name.clone(),
                members,
            },
        );
    }
    // Defensive fallback if any column carries `fuse_group` without a matching `fused_word_groups` entry.
    for col in &plane.columns {
        let Some(ref slot) = col.fuse_group else {
            continue;
        };
        if slots.contains_key(&slot.word_phys_idx) {
            continue;
        }
        let members: Vec<&DirColumn> = plane
            .columns
            .iter()
            .filter(|c| {
                c.fuse_group
                    .as_ref()
                    .is_some_and(|s| s.word_phys_idx == slot.word_phys_idx)
            })
            .collect();
        slots.insert(
            slot.word_phys_idx,
            PhysColEntry::Fused {
                name: slot.group.clone(),
                members,
            },
        );
    }
    slots.into_iter().collect()
}

/// Returns the true physical `DkColMapping` column count for `plane`.
pub(crate) fn physical_col_slot_count(plane: &DirRegion) -> usize {
    if plane.fused_word_groups.is_empty() && plane.columns.iter().all(|c| c.fuse_group.is_none()) {
        return plane.physical_col_count();
    }
    build_physical_col_slots(plane).len()
}

/// Emits the C `enum { DK_<R>_COL_* = ..., DK_<R>_NCOLS = ... };` block for a region.
pub(crate) fn emit_region_col_enum(plane: &DirRegion, out: &mut String) {
    let upper = plane.name.to_ascii_uppercase();
    let phys_slots = build_physical_col_slots(plane);
    out.push_str("enum {\n");
    for (phys_idx, entry) in &phys_slots {
        match entry {
            PhysColEntry::Regular(col) => {
                let _ = writeln!(
                    out,
                    "    DK_{}_COL_{} = {},",
                    upper,
                    col.name.to_ascii_uppercase(),
                    phys_idx
                );
            }
            PhysColEntry::Fused { name, .. } => {
                let _ = writeln!(
                    out,
                    "    DK_{}_FUSED_{} = {},",
                    upper,
                    name.to_ascii_uppercase(),
                    phys_idx
                );
            }
        }
    }
    let _ = writeln!(out, "    DK_{}_NCOLS = {}", upper, phys_slots.len());
    out.push_str("};\n");
}

/// Formats the `DkColFlags` bitmask expression for a regular physical column.
fn col_flags_c_expr(plane: &DirRegion, col: &DirColumn, module: &Module) -> String {
    let mut flags: Vec<String> = Vec::new();
    if col.is_tmr {
        flags.push("DK_COL_TMR".to_string());
    }
    if col.is_bitpacked {
        flags.push("DK_COL_BITPACKED".to_string());
    }
    if let Some(w) = col.packed_bits {
        if col.fuse_group.is_none() {
            flags.push(format!("DK_COL_PACKED_BITS_W({}u)", w));
        }
    }
    if col.is_cold {
        flags.push("DK_COL_COLD".to_string());
    }
    if col.is_pin_l2 || plane.is_pin_l2 {
        flags.push("DK_COL_PIN_L2".to_string());
    }
    if col.is_tcm || plane.is_tcm {
        flags.push("DK_COL_TCM".to_string());
    }
    if col.is_mpk_protected || plane.is_mpk {
        flags.push("DK_COL_MPK".to_string());
    }
    if col.compress_mode.is_some() {
        flags.push("DK_COL_COMPRESSED".to_string());
    }
    if col.aosoa_tile.is_some() {
        flags.push("DK_COL_AOSOA16".to_string());
    }
    if col.fuse_group.is_some() {
        flags.push("DK_COL_FUSED_BITS".to_string());
    }
    if region_has_explicit_cache_color(plane, module) {
        let stride = plane.cache_color_stride.clamp(1, 127);
        flags.push(format!("DK_COL_COLOR_STRIDE({}u)", stride));
    }
    if flags.is_empty() {
        "DK_COL_NORMAL".to_string()
    } else {
        flags.join(" | ")
    }
}

/// Formats the `DkColFlags` bitmask expression for a fused 64-bit word column group.
fn fused_group_flags_c_expr(plane: &DirRegion, members: &[&DirColumn], module: &Module) -> String {
    let mut flags: Vec<String> = vec!["DK_COL_FUSED_BITS".to_string()];
    if members.iter().any(|c| c.is_cold) {
        flags.push("DK_COL_COLD".to_string());
    }
    if plane.is_pin_l2 || members.iter().any(|c| c.is_pin_l2) {
        flags.push("DK_COL_PIN_L2".to_string());
    }
    if plane.is_tcm || members.iter().any(|c| c.is_tcm) {
        flags.push("DK_COL_TCM".to_string());
    }
    if plane.is_mpk || members.iter().any(|c| c.is_mpk_protected) {
        flags.push("DK_COL_MPK".to_string());
    }
    if region_has_explicit_cache_color(plane, module) {
        let stride = plane.cache_color_stride.clamp(1, 127);
        flags.push(format!("DK_COL_COLOR_STRIDE({}u)", stride));
    }
    flags.join(" | ")
}

/// Formats the `elem_size` expression for a regular physical column in `DkColSpec`.
fn col_elem_size_c_expr(col: &DirColumn, module: &Module) -> String {
    if col.compress_mode.is_some() {
        "sizeof(DkForBlock64)".to_string()
    } else if col.is_bitpacked || col.packed_bits.is_some() {
        "sizeof(uint64_t)".to_string()
    } else {
        format!("sizeof({})", c_type_of(&col.ty, module))
    }
}

/// Emits `const DkColSpec specs[...]` for a region's physical columns.
pub(crate) fn emit_col_specs_array(plane: &DirRegion, module: &Module, out: &mut String) {
    let upper = plane.name.to_ascii_uppercase();
    let phys_slots = build_physical_col_slots(plane);
    if phys_slots.is_empty() {
        out.push_str("    const DkColSpec specs[1] = { { 1u, DK_COL_NORMAL } };\n");
        return;
    }
    let _ = writeln!(out, "    const DkColSpec specs[DK_{}_NCOLS] = {{", upper);
    for (i, (_, entry)) in phys_slots.iter().enumerate() {
        let comma = if i + 1 < phys_slots.len() { "," } else { "" };
        match entry {
            PhysColEntry::Regular(col) => {
                let sz = col_elem_size_c_expr(col, module);
                let flag = col_flags_c_expr(plane, col, module);
                let _ = writeln!(out, "        {{ {}, {} }}{}", sz, flag, comma);
            }
            PhysColEntry::Fused { members, .. } => {
                let flag = fused_group_flags_c_expr(plane, members, module);
                let _ = writeln!(out, "        {{ sizeof(uint64_t), {} }}{}", flag, comma);
            }
        }
    }
    out.push_str("    };\n");
}

/// Builds the `dk_region_init*` call string, selecting `*_layout` variants when `guard_mode`
/// is explicitly `[HardenedGuard]` or `[DeterministicAddr]` while keeping baseline calls intact.
pub(crate) fn build_region_init_call(
    plane: &DirRegion,
    linear: bool,
    is_mono: bool,
    is_frame: bool,
) -> String {
    let upper = plane.name.to_ascii_uppercase();
    match plane.guard_mode {
        GuardMode::Default => {
            if plane.is_resizable {
                let max_cap = plane.resizable_max_capacity.unwrap_or(0);
                format!(
                    "dk_region_init_resizable(p, {}u, {}u, specs, DK_{}_NCOLS, eager_commit, {}, {})",
                    plane.capacity,
                    max_cap,
                    upper,
                    if is_mono { "true" } else { "false" },
                    if is_frame { "true" } else { "false" },
                )
            } else if is_frame {
                format!(
                    "dk_region_init_frame(p, {}u, specs, DK_{}_NCOLS, eager_commit)",
                    plane.capacity, upper
                )
            } else if linear {
                format!(
                    "dk_region_init_monotonic(p, {}u, specs, DK_{}_NCOLS, eager_commit)",
                    plane.capacity, upper
                )
            } else {
                format!(
                    "dk_region_init(p, {}u, specs, DK_{}_NCOLS, eager_commit)",
                    plane.capacity, upper
                )
            }
        }
        GuardMode::Hardened | GuardMode::Deterministic => {
            let layout = if plane.guard_mode == GuardMode::Hardened {
                "DK_REGION_HARDENED"
            } else {
                "DK_REGION_DETERMINISTIC"
            };
            if plane.is_resizable {
                let max_cap = plane.resizable_max_capacity.unwrap_or(0);
                format!(
                    "dk_region_init_resizable_layout(p, {}u, {}u, specs, DK_{}_NCOLS, eager_commit, {}, {}, {})",
                    plane.capacity,
                    max_cap,
                    upper,
                    if is_mono { "true" } else { "false" },
                    if is_frame { "true" } else { "false" },
                    layout
                )
            } else if is_frame {
                format!(
                    "dk_region_init_linear_layout(p, {}u, {}u, specs, DK_{}_NCOLS, eager_commit, true, false, {})",
                    plane.capacity, plane.capacity, upper, layout
                )
            } else if linear {
                format!(
                    "dk_region_init_linear_layout(p, {}u, {}u, specs, DK_{}_NCOLS, eager_commit, false, false, {})",
                    plane.capacity, plane.capacity, upper, layout
                )
            } else {
                format!(
                    "dk_region_init_layout(p, {}u, specs, DK_{}_NCOLS, eager_commit, {})",
                    plane.capacity, upper, layout
                )
            }
        }
    }
}

/// Returns `true` if `dk_init_<R>` must execute P2.7 post-init hints/protections.
pub(crate) fn region_has_p27_post_init(plane: &DirRegion) -> bool {
    plane.is_huge_pages
        || plane.is_mpk
        || plane.is_mte
        || plane.columns.iter().any(|c| c.is_cold && !c.is_virtual())
}

/// Emits P2.7 post-init steps inside `dk_init_<R>` (hugepage advice, `[Cold]` column advice,
/// `[Mte]` deterministic tag seed, and `[Mpk]` region protection).
pub(crate) fn emit_region_p27_post_init(plane: &DirRegion, out: &mut String) {
    let upper = plane.name.to_ascii_uppercase();
    if plane.is_huge_pages {
        out.push_str("    (void)dk_region_advise_hugepages(p);\n");
    }
    for (_, entry) in build_physical_col_slots(plane) {
        match entry {
            PhysColEntry::Regular(col) if col.is_cold => {
                let _ = writeln!(
                    out,
                    "    (void)dk_region_advise_cold(p, (uint32_t)DK_{}_COL_{});",
                    upper,
                    col.name.to_ascii_uppercase()
                );
            }
            PhysColEntry::Fused { name, members } if members.iter().any(|c| c.is_cold) => {
                let _ = writeln!(
                    out,
                    "    (void)dk_region_advise_cold(p, (uint32_t)DK_{}_FUSED_{});",
                    upper,
                    name.to_ascii_uppercase()
                );
            }
            _ => {}
        }
    }
    if plane.is_mte {
        let _ = writeln!(
            out,
            "    p->mte_tag_seed = (uint32_t)((UINT64_C(0x{0:016x}) ^ (UINT64_C(0x{0:016x}) >> 32)) | UINT64_C(1));",
            plane.schema_hash_u64
        );
    }
    if plane.is_mpk {
        out.push_str("    (void)dk_mpk_protect_region(p);\n");
    }
}

/// Emits deterministic MTE slot tag verification inside `[Mte]` region column accessors.
pub(crate) fn emit_mte_slot_verify(plane: &DirRegion, out: &mut String) {
    if plane.is_mte {
        out.push_str(
            "    dk_assert(dk_mte_verify_slot(p, slot, dk_mte_tag_slot(p->mte_tag_seed, slot)), \"mte slot tag verify\");\n",
        );
    }
}

/// Computes the physical column bitmask covering all physical columns of `plane`.
fn all_phys_col_mask(plane: &DirRegion) -> u64 {
    let phys_count = physical_col_slot_count(plane);
    if phys_count >= 64 {
        u64::MAX
    } else if phys_count == 0 {
        0u64
    } else {
        (1u64 << phys_count) - 1u64
    }
}

/// Emits `dk_open_persistent_<R>` (`M10`), `dk_open_shared_<R>` (`M22`), and
/// `dk_<R>_delegate_cap` (`M22` `[SharedCap]`).
#[inline(never)]
pub(crate) fn emit_persistent_and_shared_openers(
    plane: &DirRegion,
    module: &Module,
    library_mode: bool,
    out: &mut String,
) {
    let upper = plane.name.to_ascii_uppercase();
    let linkage = if library_mode {
        "bool"
    } else {
        "DK_MAYBE_UNUSED static inline bool"
    };
    if plane.is_persistent {
        let _ = writeln!(
            out,
            "{} dk_open_persistent_{}(DkRegion *p, const char *path) {{",
            linkage, plane.name
        );
        emit_col_specs_array(plane, module, out);
        out.push_str("    bool created = false;\n");
        let call = format!(
            "dk_region_open_persistent(p, path, UINT64_C(0x{:016x}), {}u, specs, DK_{}_NCOLS, &created)",
            plane.schema_hash_u64, plane.capacity, upper
        );
        if region_has_p27_post_init(plane) {
            let _ = writeln!(out, "    if (!({})) {{ return false; }}", call);
            emit_region_p27_post_init(plane, out);
            out.push_str("    return true;\n");
        } else {
            let _ = writeln!(out, "    return {};", call);
        }
        out.push_str("}\n\n");
    }
    if plane.is_shared_mem || plane.is_shared_cap {
        let _ = writeln!(
            out,
            "{} dk_open_shared_{}(DkRegion *p, const char *name) {{",
            linkage, plane.name
        );
        emit_col_specs_array(plane, module, out);
        out.push_str("    bool created = false;\n");
        let call = format!(
            "dk_region_open_shared(p, name, {}u, specs, DK_{}_NCOLS, UINT64_C(0x{:016x}), &created)",
            plane.capacity, upper, plane.schema_hash_u64
        );
        if region_has_p27_post_init(plane) {
            let _ = writeln!(out, "    if (!({})) {{ return false; }}", call);
            emit_region_p27_post_init(plane, out);
            out.push_str("    return true;\n");
        } else {
            let _ = writeln!(out, "    return {};", call);
        }
        out.push_str("}\n\n");
    }
    if plane.is_shared_cap {
        let all_mask = all_phys_col_mask(plane);
        let _ = writeln!(
            out,
            "{} dk_{}_delegate_cap(const DkRegion *p, bool allow_write) {{",
            linkage, plane.name
        );
        out.push_str("    if (!p || !p->vm_base) { return false; }\n");
        out.push_str("    DkSharedCapGrant grant;\n");
        let _ = writeln!(
            out,
            "    if (!dk_shared_cap_export(p, UINT64_C(0x{0:x}), allow_write ? UINT64_C(0x{0:x}) : UINT64_C(0), &grant)) {{ return false; }}",
            all_mask
        );
        out.push_str("    return grant.valid;\n");
        out.push_str("}\n\n");
    }
}

fn is_signed_int_dekker_ty(ty_name: &str) -> bool {
    matches!(ty_name, "i8" | "i16" | "i32" | "i64")
}

fn emit_u64_to_subword_return(cty: &str, ty_name: &str, width: u8, raw_expr: &str) -> String {
    if ty_name == "bool" {
        format!("({}) != 0ULL", raw_expr)
    } else if is_signed_int_dekker_ty(ty_name) {
        format!("({})dk_sign_extend_i({}, {}u)", cty, raw_expr, width)
    } else {
        format!("({})({})", cty, raw_expr)
    }
}

fn emit_subword_val_to_u64(ty_name: &str, val_expr: &str) -> String {
    if ty_name == "bool" {
        format!("(({}) ? 1ULL : 0ULL)", val_expr)
    } else if is_signed_int_dekker_ty(ty_name) {
        format!("(uint64_t)(int64_t)({})", val_expr)
    } else {
        format!("(uint64_t)({})", val_expr)
    }
}

/// Emits P2.7 specialized column getters/setters (`[FuseBits]`, `[Compressed]`, `[BitPacked]`,
/// `[PackedBits(W)]`, `[AoSoA(16)]`). Returns `true` if emitted; `false` to fall through.
#[inline(never)]
pub(crate) fn try_emit_p27_col_accessors(
    plane: &DirRegion,
    col: &DirColumn,
    module: &Module,
    out: &mut String,
) -> bool {
    let upper = plane.name.to_ascii_uppercase();
    let col_upper = col.name.to_ascii_uppercase();
    let cty = c_type_of(&col.ty, module);

    // 1. M24 `[FuseBits(Group)]`
    if let Some(ref slot) = col.fuse_group {
        let grp_upper = slot.group.to_ascii_uppercase();
        let ret_expr = emit_u64_to_subword_return(&cty, &col.ty.name, slot.bit_width, "dk_raw");
        let val_u64 = emit_subword_val_to_u64(&col.ty.name, "val");

        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline {} dk_{}_get_{}(const DkRegion * restrict p, uint32_t slot) {{",
            cty, plane.name, col.name
        );
        emit_mte_slot_verify(plane, out);
        let _ = writeln!(
            out,
            "    uint64_t dk_word = ((const uint64_t *)dk_region_col_ptr(p, DK_{}_FUSED_{}))[slot];",
            upper, grp_upper
        );
        let _ = writeln!(
            out,
            "    uint64_t dk_raw = dk_subword_get(dk_word, {}u, {}u);",
            slot.bit_offset, slot.bit_width
        );
        let _ = writeln!(out, "    return {};", ret_expr);
        out.push_str("}\n");

        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline void dk_{}_set_{}(DkRegion * restrict p, uint32_t slot, {} val) {{",
            plane.name, col.name, cty
        );
        emit_mte_slot_verify(plane, out);
        let _ = writeln!(
            out,
            "    uint64_t *dk_words = (uint64_t *)dk_region_col_ptr(p, DK_{}_FUSED_{});",
            upper, grp_upper
        );
        let _ = writeln!(
            out,
            "    dk_words[slot] = dk_subword_set(dk_words[slot], {}u, {}u, {});",
            slot.bit_offset, slot.bit_width, val_u64
        );
        out.push_str("}\n\n");
        return true;
    }

    // 2. M16 `[Compressed]`
    if let Some(mode) = col.compress_mode {
        let encode_fn = match mode {
            CompressMode::Delta => "dk_for64_encode_delta",
            CompressMode::Auto | CompressMode::FoR => "dk_for64_encode",
        };
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline {} dk_{}_get_{}(const DkRegion * restrict p, uint32_t slot) {{",
            cty, plane.name, col.name
        );
        emit_mte_slot_verify(plane, out);
        let _ = writeln!(
            out,
            "    const DkForBlock64 *dk_blk = &((const DkForBlock64 *)dk_region_col_ptr(p, DK_{}_COL_{}))[slot >> 6];",
            upper, col_upper
        );
        out.push_str("    uint64_t dk_vals[DK_FOR_BLOCK_ELEMS];\n");
        out.push_str("    dk_for64_decode(dk_blk, dk_vals);\n");
        out.push_str("    uint64_t dk_raw = dk_vals[slot & 63u];\n");
        match col.ty.name.as_str() {
            "bool" => out.push_str("    return dk_raw != 0ULL;\n"),
            "f32" => {
                out.push_str("    uint32_t dk_bits = (uint32_t)dk_raw;\n");
                out.push_str("    float dk_out = 0.0f;\n");
                out.push_str("    memcpy(&dk_out, &dk_bits, sizeof(dk_out));\n");
                out.push_str("    return dk_out;\n");
            }
            "f64" => {
                out.push_str("    double dk_out = 0.0;\n");
                out.push_str("    memcpy(&dk_out, &dk_raw, sizeof(dk_out));\n");
                out.push_str("    return dk_out;\n");
            }
            t if is_signed_int_dekker_ty(t) => {
                out.push_str(
                    "    uint64_t dk_unzz = (dk_raw >> 1) ^ (uint64_t)(0ULL - (dk_raw & 1ULL));\n",
                );
                let _ = writeln!(out, "    return ({})dk_sign_extend_i(dk_unzz, 64u);", cty);
            }
            _ => {
                let _ = writeln!(out, "    return ({})dk_raw;", cty);
            }
        }
        out.push_str("}\n");

        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline void dk_{}_set_{}(DkRegion * restrict p, uint32_t slot, {} val) {{",
            plane.name, col.name, cty
        );
        emit_mte_slot_verify(plane, out);
        let _ = writeln!(
            out,
            "    DkForBlock64 *dk_blk = &((DkForBlock64 *)dk_region_col_ptr(p, DK_{}_COL_{}))[slot >> 6];",
            upper, col_upper
        );
        out.push_str("    uint64_t dk_vals[DK_FOR_BLOCK_ELEMS];\n");
        out.push_str("    dk_for64_decode(dk_blk, dk_vals);\n");
        match col.ty.name.as_str() {
            "bool" => out.push_str("    dk_vals[slot & 63u] = val ? 1ULL : 0ULL;\n"),
            "f32" => {
                out.push_str("    uint32_t dk_bits = 0u;\n");
                out.push_str("    memcpy(&dk_bits, &val, sizeof(dk_bits));\n");
                out.push_str("    dk_vals[slot & 63u] = (uint64_t)dk_bits;\n");
            }
            "f64" => {
                out.push_str("    uint64_t dk_bits = 0ULL;\n");
                out.push_str("    memcpy(&dk_bits, &val, sizeof(dk_bits));\n");
                out.push_str("    dk_vals[slot & 63u] = dk_bits;\n");
            }
            t if is_signed_int_dekker_ty(t) => {
                out.push_str("    uint64_t dk_u = (uint64_t)(int64_t)val;\n");
                out.push_str(
                    "    dk_vals[slot & 63u] = (dk_u << 1) ^ (uint64_t)(0ULL - (dk_u >> 63));\n",
                );
            }
            _ => {
                out.push_str("    dk_vals[slot & 63u] = (uint64_t)val;\n");
            }
        }
        let _ = writeln!(out, "    {}(dk_vals, dk_blk);", encode_fn);
        out.push_str("}\n\n");
        return true;
    }

    // 3. M9 1-bit `[BitPacked]` bool
    if col.is_bitpacked {
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline bool dk_{}_get_{}(const DkRegion * restrict p, uint32_t slot) {{",
            plane.name, col.name
        );
        emit_mte_slot_verify(plane, out);
        let _ = writeln!(
            out,
            "    return dk_bitcol_get((const uint64_t *)dk_region_col_ptr(p, DK_{}_COL_{}), slot);",
            upper, col_upper
        );
        out.push_str("}\n");

        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline void dk_{}_set_{}(DkRegion * restrict p, uint32_t slot, bool val) {{",
            plane.name, col.name
        );
        emit_mte_slot_verify(plane, out);
        let _ = writeln!(
            out,
            "    dk_bitcol_set((uint64_t *)dk_region_col_ptr(p, DK_{}_COL_{}), slot, val);",
            upper, col_upper
        );
        out.push_str("}\n\n");
        return true;
    }

    // 4. M9 standalone `[PackedBits(W)]`
    if let Some(width) = col.packed_bits {
        let ret_expr = emit_u64_to_subword_return(&cty, &col.ty.name, width, "dk_raw");
        let val_u64 = emit_subword_val_to_u64(&col.ty.name, "val");

        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline {} dk_{}_get_{}(const DkRegion * restrict p, uint32_t slot) {{",
            cty, plane.name, col.name
        );
        emit_mte_slot_verify(plane, out);
        let _ = writeln!(
            out,
            "    uint64_t dk_raw = dk_packed_bits_get_u64((const uint64_t *)dk_region_col_ptr(p, DK_{}_COL_{}), slot, {}u);",
            upper, col_upper, width
        );
        let _ = writeln!(out, "    return {};", ret_expr);
        out.push_str("}\n");

        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline void dk_{}_set_{}(DkRegion * restrict p, uint32_t slot, {} val) {{",
            plane.name, col.name, cty
        );
        emit_mte_slot_verify(plane, out);
        let _ = writeln!(
            out,
            "    dk_packed_bits_set_u64((uint64_t *)dk_region_col_ptr(p, DK_{}_COL_{}), slot, {}u, {});",
            upper, col_upper, width, val_u64
        );
        out.push_str("}\n\n");
        return true;
    }

    // 5. M9 `[AoSoA(16)]`
    if let Some(tile_w) = col.aosoa_tile {
        let tile_ty = format!("DkAoSoA16_{}_{}", plane.name, col.name);
        let (tile_expr, lane_expr) = if tile_w == 16 {
            (
                "DK_AOSOA16_TILE(slot)".to_string(),
                "DK_AOSOA16_LANE(slot)".to_string(),
            )
        } else {
            (
                format!("(slot / {}u)", tile_w),
                format!("(slot % {}u)", tile_w),
            )
        };
        let _ = writeln!(
            out,
            "typedef struct {0} {{ {1} lanes[{2}]; }} {0};",
            tile_ty, cty, tile_w
        );
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline {} dk_{}_get_{}(const DkRegion * restrict p, uint32_t slot) {{",
            cty, plane.name, col.name
        );
        emit_mte_slot_verify(plane, out);
        let _ = writeln!(
            out,
            "    const {} * restrict dk_tiles = (const {} *)dk_region_col_ptr(p, DK_{}_COL_{});",
            tile_ty, tile_ty, upper, col_upper
        );
        let _ = writeln!(
            out,
            "    return dk_tiles[{}].lanes[{}];",
            tile_expr, lane_expr
        );
        out.push_str("}\n");

        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline void dk_{}_set_{}(DkRegion * restrict p, uint32_t slot, {} val) {{",
            plane.name, col.name, cty
        );
        emit_mte_slot_verify(plane, out);
        let _ = writeln!(
            out,
            "    {} * restrict dk_tiles = ({} *)dk_region_col_ptr(p, DK_{}_COL_{});",
            tile_ty, tile_ty, upper, col_upper
        );
        let _ = writeln!(
            out,
            "    dk_tiles[{}].lanes[{}] = val;",
            tile_expr, lane_expr
        );
        out.push_str("}\n\n");
        return true;
    }

    false
}

/// Emits typed per-region `dk_<R>_try_spawn_default` / `dk_<R>_spawn_default` for regions with
/// bitpacked/packed/compressed columns so zeroing respects sub-word & compressed block storage.
#[inline(never)]
pub(crate) fn emit_custom_spawn_default_helpers(
    plane: &DirRegion,
    module: &Module,
    out: &mut String,
) {
    if !region_needs_custom_spawn_default(plane) {
        return;
    }
    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline DkId dk_{}_try_spawn_default(DkRegion * restrict p) {{",
        plane.name
    );
    out.push_str("    DkId id = dk_region_try_spawn(p);\n");
    out.push_str("    if (id == DK_ID_NONE) { return DK_ID_NONE; }\n");
    out.push_str("    uint32_t slot = (p->is_monotonic || p->is_frame) ? dk_id_slot_monotonic(id) : dk_id_slot(id);\n");
    for col in plane.columns.iter().filter(|c| !c.is_virtual()) {
        let cty = c_type_of(&col.ty, module);
        let _ = writeln!(
            out,
            "    {{ {} dk_zero; memset(&dk_zero, 0, sizeof(dk_zero)); dk_{}_set_{}(p, slot, dk_zero); }}",
            cty, plane.name, col.name
        );
    }
    out.push_str("    return id;\n");
    out.push_str("}\n");
    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline DkId dk_{}_spawn_default(DkRegion * restrict p) {{",
        plane.name
    );
    let _ = writeln!(
        out,
        "    return dk_spawn_or_trap(dk_{}_try_spawn_default(p));",
        plane.name
    );
    out.push_str("}\n\n");
}

/// Matches `R.OpenPersistent(path)` or `R.OpenShared(name)` -> `(region_name, is_shared, arg_expr)`.
fn match_region_open(expr_id: ExprId, ctx: &FnGenCtx<'_>) -> Option<(String, bool, ExprId)> {
    let arena = &ctx.module.arena;
    let Expr::Call { callee, args } = arena.expr(unwrap_grouped_expr_arena(expr_id, arena)) else {
        return None;
    };
    if args.len() != 1 {
        return None;
    }
    let Expr::Field { base, field } = arena.expr(*callee) else {
        return None;
    };
    let is_shared = match arena.text.resolve(*field) {
        "OpenPersistent" => false,
        "OpenShared" => true,
        _ => return None,
    };
    let Expr::Ident(pl_sym) = arena.expr(unwrap_grouped_expr_arena(*base, arena)) else {
        return None;
    };
    let name = arena.text.resolve(*pl_sym);
    if ctx.dir.region_index.contains_key(name) {
        Some((name.to_string(), is_shared, args[0]))
    } else {
        None
    }
}

/// Lowers `using var r = R.OpenPersistent(path);` and `using var r = R.OpenShared(name);`.
#[inline(never)]
pub(crate) fn try_emit_p27_region_open_var_decl(
    is_using: bool,
    vname: &str,
    init: ExprId,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> bool {
    let Some((region_name, is_shared, arg_expr)) = match_region_open(init, ctx) else {
        return false;
    };
    let p_idx = ctx.dir.region_index[&region_name];
    let plane = &ctx.dir.regions[p_idx];
    hoist_switch_exprs(arg_expr, None, ctx, indent, out);
    let arg_c = emit_expr(arg_expr, ctx);
    let _ = writeln!(out, "{}DkRegion {};", indent, vname);
    if is_shared {
        let _ = writeln!(
            out,
            "{}dk_assert(dk_open_shared_{}(&{}, {}), \"{}.OpenShared(...)\");",
            indent, plane.name, vname, arg_c, plane.name
        );
    } else {
        let _ = writeln!(
            out,
            "{}dk_assert(dk_open_persistent_{}(&{}, {}), \"{}.OpenPersistent(...)\");",
            indent, plane.name, vname, arg_c, plane.name
        );
    }
    ctx.region_vars.insert(vname.to_string(), (plane, false));
    ctx.stack_array_vars.remove(vname);
    ctx.ref_vars.remove(vname);
    ctx.phase_frozen_vars.remove(vname);
    if is_using {
        if is_shared {
            ctx.scope_cleanups
                .push(ScopeCleanup::CloseSharedRegion(vname.to_string()));
        } else {
            ctx.scope_cleanups
                .push(ScopeCleanup::FreeRegion(vname.to_string()));
        }
    }
    emit_mpk_local_scope(plane, vname, ctx, indent, out);
    true
}

/// Returns `Some(region_var_name)` if `expr_id` is a 0-arg `<r>.Freeze()` or `<r>.AdvancePhase()`
/// call on a known region variable, so `lib.rs` can record `r` in `ctx.phase_frozen_vars`.
pub(crate) fn match_phase_freeze_stmt(expr_id: ExprId, ctx: &FnGenCtx<'_>) -> Option<String> {
    let arena = &ctx.module.arena;
    let Expr::Call { callee, args } = arena.expr(unwrap_grouped_expr_arena(expr_id, arena)) else {
        return None;
    };
    if !args.is_empty() {
        return None;
    }
    let Expr::Field { base, field } = arena.expr(*callee) else {
        return None;
    };
    if !matches!(arena.text.resolve(*field), "Freeze" | "AdvancePhase") {
        return None;
    }
    let Expr::Ident(sym) = arena.expr(unwrap_grouped_expr_arena(*base, arena)) else {
        return None;
    };
    let name = arena.text.resolve(*sym);
    ctx.region_vars.contains_key(name).then(|| name.to_string())
}

/// Lowers P2.7 region method calls:
/// - `M6`: `r.Freeze()`, `r.Reclaim()`, `r.AdvancePhase()`
/// - `M10` / `M22`: `r.Sync()`, `r.Commit()`, `r.DelegateCap(...)`
/// - `M21`: `r.AdviseCold(Col)`
/// - `F17`: `oldR.MigrateTo(newR)` / `oldR.MigrateTo(ref newR)`
#[inline(never)]
pub(crate) fn try_emit_p27_region_call(
    base_name: &str,
    plane: &DirRegion,
    ptr_expr: &str,
    method: &str,
    args: &[ExprId],
    ctx: &FnGenCtx<'_>,
) -> Option<String> {
    let arena = &ctx.module.arena;
    match method {
        "Freeze" if args.is_empty() => Some(format!(
            "dk_assert(dk_region_phase_freeze({}), \"phase freeze\")",
            ptr_expr
        )),
        "Reclaim" if args.is_empty() => Some(format!("dk_region_phase_reclaim({})", ptr_expr)),
        "AdvancePhase" if args.is_empty() => Some(format!(
            "((({})->phase_state == (uint32_t)DK_PHASE_ACTIVE) ? dk_assert(dk_region_phase_freeze({}), \"phase freeze\") : dk_region_phase_reclaim({}))",
            ptr_expr, ptr_expr, ptr_expr
        )),
        "Sync" if args.is_empty() => Some(format!("dk_region_sync_persistent({})", ptr_expr)),
        "Commit" if args.is_empty() => Some(format!("dk_region_persist_commit({})", ptr_expr)),
        "DelegateCap" if args.len() <= 1 && plane.is_shared_cap => {
            let is_readonly_recv =
                ctx.const_regions.contains(base_name) || ctx.phase_frozen_vars.contains(base_name);
            if let Some(&arg0) = args.first() {
                let arg_u = unwrap_grouped_expr_arena(arg0, arena);
                match arena.expr(arg_u) {
                    Expr::BoolLit(b) => {
                        if *b && is_readonly_recv {
                            return Some("false".to_string());
                        }
                        let flag = if *b { "true" } else { "false" };
                        Some(format!(
                            "dk_{}_delegate_cap({}, {})",
                            plane.name, ptr_expr, flag
                        ))
                    }
                    Expr::Ident(sym)
                        if arena.text.resolve(*sym) == "Read"
                            && !ctx.var_c_types.contains_key("Read")
                            && !ctx.const_env.contains_key("Read") =>
                    {
                        Some(format!("dk_{}_delegate_cap({}, false)", plane.name, ptr_expr))
                    }
                    Expr::Ident(sym)
                        if arena.text.resolve(*sym) == "Write"
                            && !ctx.var_c_types.contains_key("Write")
                            && !ctx.const_env.contains_key("Write") =>
                    {
                        if is_readonly_recv {
                            return Some("false".to_string());
                        }
                        Some(format!("dk_{}_delegate_cap({}, true)", plane.name, ptr_expr))
                    }
                    _ => {
                        let expr_c = emit_expr(arg0, ctx);
                        if is_readonly_recv {
                            Some(format!(
                                "(!({}) && dk_{}_delegate_cap({}, false))",
                                expr_c, plane.name, ptr_expr
                            ))
                        } else {
                            Some(format!(
                                "dk_{}_delegate_cap({}, ({}))",
                                plane.name, ptr_expr, expr_c
                            ))
                        }
                    }
                }
            } else {
                Some(format!("dk_{}_delegate_cap({}, false)", plane.name, ptr_expr))
            }
        }
        "AdviseCold" if args.len() == 1 => {
            let arg_u = unwrap_grouped_expr_arena(args[0], arena);
            if let Expr::Ident(col_sym) = arena.expr(arg_u) {
                let col_name = arena.text.resolve(*col_sym);
                if let Some(col) = plane.columns.iter().find(|c| c.name == col_name) {
                    let upper = plane.name.to_ascii_uppercase();
                    let col_const = if let Some(ref slot) = col.fuse_group {
                        format!("DK_{}_FUSED_{}", upper, slot.group.to_ascii_uppercase())
                    } else {
                        format!("DK_{}_COL_{}", upper, col.name.to_ascii_uppercase())
                    };
                    return Some(format!(
                        "dk_region_advise_cold({}, (uint32_t){})",
                        ptr_expr, col_const
                    ));
                }
            }
            None
        }
        "MigrateTo" if args.len() == 1 => {
            let mut arg_u = unwrap_grouped_expr_arena(args[0], arena);
            while let Expr::Ref(inner) = arena.expr(arg_u) {
                arg_u = unwrap_grouped_expr_arena(*inner, arena);
            }
            if let Expr::Ident(dst_sym) = arena.expr(arg_u) {
                let dst_name = arena.text.resolve(*dst_sym);
                if let Some((dst_plane, dst_ptr)) = ctx.region_ptr_expr(dst_name) {
                    return Some(format!(
                        "dk_migrate_{}_to_{}({}, {})",
                        plane.name, dst_plane.name, ptr_expr, dst_ptr
                    ));
                }
            }
            None
        }
        _ => None,
    }
}

/// Computes the physical column write bitmask for `plane` from a function's inferred effects.
fn compute_mpk_write_mask(
    plane: &DirRegion,
    raw_ty_name: &str,
    effects: &BTreeSet<dekker_dir::ColumnEffect>,
) -> u64 {
    let phys_count = physical_col_slot_count(plane);
    let all_mask: u64 = if phys_count >= 64 {
        u64::MAX
    } else if phys_count == 0 {
        0u64
    } else {
        (1u64 << phys_count) - 1u64
    };
    let mut mask = 0u64;
    for eff in effects {
        if eff.region != plane.name && eff.region != raw_ty_name {
            continue;
        }
        match eff.access {
            ColumnAccess::Read => {}
            ColumnAccess::Spawn | ColumnAccess::Destroy => {
                mask |= all_mask;
            }
            ColumnAccess::Write => {
                if eff.column == "*" {
                    mask |= all_mask;
                } else if let Some(col) = plane.columns.iter().find(|c| c.name == eff.column) {
                    if let Some(ref slot) = col.fuse_group {
                        if slot.word_phys_idx < 64 {
                            mask |= 1u64 << slot.word_phys_idx;
                        }
                    } else if let Some(phys_idx) = col.physical_index {
                        if phys_idx < 64 {
                            mask |= 1u64 << phys_idx;
                        }
                    }
                }
            }
        }
    }
    mask
}

/// Emits `DkMpkScope` entry guards (and pushes `ScopeCleanup::ExitMpkScope`) for mutable `[Mpk]`
/// region parameters of a concrete function.
#[inline(never)]
pub(crate) fn emit_mpk_param_scopes(
    f: &FnDecl,
    dfn: Option<&DirFn>,
    type_subst: &BTreeMap<String, String>,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) {
    let Some(dfn) = dfn else {
        return;
    };
    for param in &f.params {
        if matches!(param.mode, ParamMode::In) {
            continue;
        }
        let resolved_ty = type_subst
            .get(&param.ty.name)
            .map_or(param.ty.name.as_str(), String::as_str);
        let Some(&p_idx) = ctx.dir.region_index.get(resolved_ty) else {
            continue;
        };
        let plane = &ctx.dir.regions[p_idx];
        if !plane.is_mpk {
            continue;
        }
        let write_mask = compute_mpk_write_mask(plane, &param.ty.name, &dfn.inferred_effects);
        if write_mask == 0 {
            continue;
        }
        let mpk_var = ctx.next_tmp("mpk");
        let ptr_expr = if matches!(param.mode, ParamMode::Move) {
            format!("&{}", param.name)
        } else {
            param.name.clone()
        };
        let _ = writeln!(
            out,
            "{}DkMpkScope {} = dk_mpk_scope_enter({}, UINT64_C(0x{:x}));",
            indent, mpk_var, ptr_expr, write_mask
        );
        let _ = writeln!(
            out,
            "{}dk_assert({}.active, \"mpk scope enter\");",
            indent, mpk_var
        );
        if matches!(param.mode, ParamMode::Move) {
            ctx.local_mpk_scopes
                .insert(param.name.clone(), mpk_var.clone());
        }
        ctx.scope_cleanups.push(ScopeCleanup::ExitMpkScope(mpk_var));
    }
}

/// Emits `DkMpkScope` entry guards for `implement Interface for Region` methods touching `[Mpk]`
/// regions (either `self` or mutable region parameters).
#[inline(never)]
pub(crate) fn emit_mpk_impl_scopes(
    target_ty: &str,
    method: &FnDecl,
    effects: Option<&BTreeSet<ColumnEffect>>,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) {
    let Some(effects) = effects else {
        return;
    };
    if let Some(&p_idx) = ctx.dir.region_index.get(target_ty) {
        let plane = &ctx.dir.regions[p_idx];
        if plane.is_mpk {
            let write_mask = compute_mpk_write_mask(plane, target_ty, effects);
            if write_mask != 0 {
                let mpk_var = ctx.next_tmp("mpk");
                let _ = writeln!(
                    out,
                    "{}DkMpkScope {} = dk_mpk_scope_enter(self, UINT64_C(0x{:x}));",
                    indent, mpk_var, write_mask
                );
                let _ = writeln!(
                    out,
                    "{}dk_assert({}.active, \"mpk scope enter\");",
                    indent, mpk_var
                );
                ctx.scope_cleanups.push(ScopeCleanup::ExitMpkScope(mpk_var));
            }
        }
    }
    for param in &method.params {
        if matches!(param.mode, ParamMode::In) {
            continue;
        }
        let Some(&p_idx) = ctx.dir.region_index.get(&param.ty.name) else {
            continue;
        };
        let plane = &ctx.dir.regions[p_idx];
        if !plane.is_mpk {
            continue;
        }
        let write_mask = compute_mpk_write_mask(plane, &param.ty.name, effects);
        if write_mask == 0 {
            continue;
        }
        let mpk_var = ctx.next_tmp("mpk");
        let ptr_expr = if matches!(param.mode, ParamMode::Move) {
            format!("&{}", param.name)
        } else {
            param.name.clone()
        };
        let _ = writeln!(
            out,
            "{}DkMpkScope {} = dk_mpk_scope_enter({}, UINT64_C(0x{:x}));",
            indent, mpk_var, ptr_expr, write_mask
        );
        let _ = writeln!(
            out,
            "{}dk_assert({}.active, \"mpk scope enter\");",
            indent, mpk_var
        );
        if matches!(param.mode, ParamMode::Move) {
            ctx.local_mpk_scopes
                .insert(param.name.clone(), mpk_var.clone());
        }
        ctx.scope_cleanups.push(ScopeCleanup::ExitMpkScope(mpk_var));
    }
}

/// Emits `DkMpkScope` entry guards for mutable `[Mpk]` parameters of a `pipeline` function.
#[inline(never)]
pub(crate) fn emit_mpk_pipeline_scopes(
    pipe: &DirPipeline,
    p_ast: &PipelineDecl,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) {
    let mut all_effects: BTreeSet<ColumnEffect> = BTreeSet::new();
    for step_eff in &pipe.step_effects {
        all_effects.extend(step_eff.iter().cloned());
    }
    for param in &p_ast.params {
        if matches!(param.mode, ParamMode::In) {
            continue;
        }
        let Some(&p_idx) = ctx.dir.region_index.get(&param.ty.name) else {
            continue;
        };
        let plane = &ctx.dir.regions[p_idx];
        if !plane.is_mpk {
            continue;
        }
        let write_mask = compute_mpk_write_mask(plane, &param.ty.name, &all_effects);
        if write_mask == 0 {
            continue;
        }
        let mpk_var = ctx.next_tmp("mpk");
        let ptr_expr = if matches!(param.mode, ParamMode::Move) {
            format!("&{}", param.name)
        } else {
            param.name.clone()
        };
        let _ = writeln!(
            out,
            "{}DkMpkScope {} = dk_mpk_scope_enter({}, UINT64_C(0x{:x}));",
            indent, mpk_var, ptr_expr, write_mask
        );
        let _ = writeln!(
            out,
            "{}dk_assert({}.active, \"mpk scope enter\");",
            indent, mpk_var
        );
        if matches!(param.mode, ParamMode::Move) {
            ctx.local_mpk_scopes
                .insert(param.name.clone(), mpk_var.clone());
        }
        ctx.scope_cleanups.push(ScopeCleanup::ExitMpkScope(mpk_var));
    }
}

/// Emits a `DkMpkScope` entry guard (and pushes `ScopeCleanup::ExitMpkScope` AFTER any
/// `FreeRegion`/`CloseSharedRegion` so LIFO cleanup exits the MPK scope before freeing)
/// for a locally-bound `[Mpk]` region when the enclosing function writes to it.
#[inline(never)]
pub(crate) fn emit_mpk_local_scope(
    plane: &DirRegion,
    vname: &str,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) {
    if !plane.is_mpk {
        return;
    }
    let Some(effects) = ctx.fn_inferred_effects else {
        return;
    };
    let write_mask = compute_mpk_write_mask(plane, &plane.name, effects);
    if write_mask == 0 {
        return;
    }
    let mpk_var = ctx.next_tmp("mpk");
    let _ = writeln!(
        out,
        "{}DkMpkScope {} = dk_mpk_scope_enter(&{}, UINT64_C(0x{:x}));",
        indent, mpk_var, vname, write_mask
    );
    let _ = writeln!(
        out,
        "{}dk_assert({}.active, \"mpk scope enter\");",
        indent, mpk_var
    );
    ctx.local_mpk_scopes
        .insert(vname.to_string(), mpk_var.clone());
    ctx.scope_cleanups.push(ScopeCleanup::ExitMpkScope(mpk_var));
}

/// Emits `dk_mpk_scope_exit(&mpk_var);` for a specific local `[Mpk]` variable if active.
pub(crate) fn emit_mpk_exit_for_var(
    var_name: &str,
    ctx: &FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) {
    if let Some(mpk_var) = ctx.local_mpk_scopes.get(var_name) {
        let _ = writeln!(out, "{}dk_mpk_scope_exit(&{});", indent, mpk_var);
    }
}

/// Scans `expr_id` for any region move (`move v`, bare region ident in move context,
/// `dst.PageFlip(move v)`, `v.Drop()`, or `move`-mode call argument) targeting a variable in
/// `ctx.local_mpk_scopes`, and emits `dk_mpk_scope_exit(&mpk_var);` BEFORE the move executes.
#[inline(never)]
pub(crate) fn emit_mpk_exit_before_move_in_expr(
    expr_id: ExprId,
    is_move_ctx: bool,
    ctx: &FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) {
    if ctx.local_mpk_scopes.is_empty() {
        return;
    }
    let arena = &ctx.module.arena;
    match arena.expr(expr_id) {
        Expr::Grouped(inner) | Expr::Try(inner) | Expr::OkVal(Some(inner)) => {
            emit_mpk_exit_before_move_in_expr(*inner, is_move_ctx, ctx, indent, out);
        }
        Expr::Move(inner) => {
            emit_mpk_exit_before_move_in_expr(*inner, true, ctx, indent, out);
        }
        Expr::Ident(sym) if is_move_ctx => {
            emit_mpk_exit_for_var(arena.text.resolve(*sym), ctx, indent, out);
        }
        Expr::Call { callee, args } => match arena.expr(*callee) {
            Expr::Field { base, field } => {
                let method = arena.text.resolve(*field);
                if method == "PageFlip" && args.len() == 1 {
                    emit_mpk_exit_before_move_in_expr(args[0], true, ctx, indent, out);
                    return;
                }
                if method == "Drop" && args.is_empty() {
                    emit_mpk_exit_before_move_in_expr(*base, true, ctx, indent, out);
                    return;
                }
                let impl_method = match arena.expr(unwrap_grouped_expr_arena(*base, arena)) {
                    Expr::Ident(bsym) => ctx
                        .region_vars
                        .get(arena.text.resolve(*bsym))
                        .and_then(|(pl, _)| lookup_implement_method(ctx.module, &pl.name, method)),
                    _ => None,
                };
                for (i, &arg) in args.iter().enumerate() {
                    let arg_move = impl_method.is_some_and(|m| {
                        m.params
                            .get(i)
                            .is_some_and(|p| matches!(p.mode, ParamMode::Move))
                    });
                    emit_mpk_exit_before_move_in_expr(arg, arg_move, ctx, indent, out);
                }
            }
            Expr::Ident(fn_sym) | Expr::GenericInst { name: fn_sym, .. } => {
                let fname = arena.text.resolve(*fn_sym);
                let fdecl = ctx.module.functions.iter().find(|f| f.name == fname);
                for (i, &arg) in args.iter().enumerate() {
                    let arg_move = fdecl.is_some_and(|f| {
                        f.params
                            .get(i)
                            .is_some_and(|p| matches!(p.mode, ParamMode::Move))
                    });
                    emit_mpk_exit_before_move_in_expr(arg, arg_move, ctx, indent, out);
                }
            }
            _ => {
                for &arg in args {
                    emit_mpk_exit_before_move_in_expr(arg, false, ctx, indent, out);
                }
            }
        },
        Expr::Binary { lhs, rhs, .. } => {
            emit_mpk_exit_before_move_in_expr(*lhs, false, ctx, indent, out);
            emit_mpk_exit_before_move_in_expr(*rhs, false, ctx, indent, out);
        }
        Expr::Unary { rhs, .. } | Expr::Ref(rhs) | Expr::ErrVal(rhs) => {
            emit_mpk_exit_before_move_in_expr(*rhs, false, ctx, indent, out);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, val) in fields {
                emit_mpk_exit_before_move_in_expr(val, false, ctx, indent, out);
            }
        }
        Expr::Switch { scrutinee, .. } => {
            emit_mpk_exit_before_move_in_expr(*scrutinee, false, ctx, indent, out);
        }
        _ => {}
    }
}

/// Collects the set of hoisted scalar column names eligible for U1 non-temporal streaming stores
/// (`dk_stream_store_{u32,u64,f32,f64}`) inside `stmt_id`'s `foreach` loop.
pub(crate) fn collect_foreach_stream_cols(
    stmt_id: StmtId,
    plane: &DirRegion,
    hoisted_cols: &BTreeSet<String>,
    fn_stream_cols: Option<&BTreeMap<StmtId, BTreeSet<(String, String)>>>,
    module: &Module,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Some(pairs) = fn_stream_cols.and_then(|m| m.get(&stmt_id)) else {
        return out;
    };
    for col in &plane.columns {
        if col.is_tmr || !hoisted_cols.contains(&col.name) {
            continue;
        }
        if !pairs.contains(&(plane.name.clone(), col.name.clone())) {
            continue;
        }
        let cty = c_type_of(&col.ty, module);
        if matches!(
            cty.as_str(),
            "uint32_t" | "int32_t" | "uint64_t" | "int64_t" | "float" | "double"
        ) {
            out.insert(col.name.clone());
        }
    }
    out
}

/// Emits a U1 non-temporal streaming store for a hoisted scalar column.
pub(crate) fn emit_stream_store_stmt(
    col: &DirColumn,
    slot_var: &str,
    rhs_c: &str,
    module: &Module,
    indent: &str,
    out: &mut String,
) {
    let cty = c_type_of(&col.ty, module);
    match cty.as_str() {
        "uint32_t" => {
            let _ = writeln!(
                out,
                "{}dk_stream_store_u32(&col_{}[{}], (uint32_t)({}));",
                indent, col.name, slot_var, rhs_c
            );
        }
        "int32_t" => {
            let _ = writeln!(
                out,
                "{}dk_stream_store_u32((uint32_t *)&col_{}[{}], (uint32_t)(int32_t)({}));",
                indent, col.name, slot_var, rhs_c
            );
        }
        "uint64_t" => {
            let _ = writeln!(
                out,
                "{}dk_stream_store_u64(&col_{}[{}], (uint64_t)({}));",
                indent, col.name, slot_var, rhs_c
            );
        }
        "int64_t" => {
            let _ = writeln!(
                out,
                "{}dk_stream_store_u64((uint64_t *)&col_{}[{}], (uint64_t)(int64_t)({}));",
                indent, col.name, slot_var, rhs_c
            );
        }
        "float" => {
            let _ = writeln!(
                out,
                "{}dk_stream_store_f32(&col_{}[{}], (float)({}));",
                indent, col.name, slot_var, rhs_c
            );
        }
        "double" => {
            let _ = writeln!(
                out,
                "{}dk_stream_store_f64(&col_{}[{}], (double)({}));",
                indent, col.name, slot_var, rhs_c
            );
        }
        _ => {
            let _ = writeln!(out, "{}col_{}[{}] = {};", indent, col.name, slot_var, rhs_c);
        }
    }
}

/// Active M8 pipeline scratch overlay binding metadata.
struct OverlayBindingPlan {
    group_idx: usize,
    member_idx: usize,
    param_ptr: String,
    col_const: String,
    first_wave: usize,
    last_wave: usize,
}

/// Planned M8 VM-backed overlay buffers and bind/unbind schedule for a pipeline function.
pub(crate) struct PipelineOverlayPlan {
    groups: Vec<usize>,
    bindings: Vec<OverlayBindingPlan>,
}

/// Allocates VM-backed shared overlay buffers for `M8` `[Scratch]` alias groups before wave 0.
#[inline(never)]
pub(crate) fn emit_pipeline_overlay_prelude(
    pipe: &DirPipeline,
    p_ast: &PipelineDecl,
    ctx: &FnGenCtx<'_>,
    out: &mut String,
) -> PipelineOverlayPlan {
    let mut plan = PipelineOverlayPlan {
        groups: Vec::new(),
        bindings: Vec::new(),
    };
    if pipe.overlay_groups.is_empty() {
        return plan;
    }

    // Count all pipeline parameters per region type so we only overlay regions that appear
    // uniquely and mutably among pipeline parameters (zero aliasing ambiguity).
    let mut region_param_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut region_param_ptrs: BTreeMap<String, (&DirRegion, String)> = BTreeMap::new();
    for param in &p_ast.params {
        if let Some((plane, ptr_expr)) = ctx.region_ptr_expr(&param.name) {
            *region_param_counts.entry(plane.name.clone()).or_insert(0) += 1;
            if !matches!(param.mode, ParamMode::In) {
                region_param_ptrs.insert(plane.name.clone(), (plane, ptr_expr));
            }
        }
    }
    region_param_ptrs.retain(|reg_name, _| region_param_counts.get(reg_name).copied() == Some(1));

    for (g_idx, grp) in pipe.overlay_groups.iter().enumerate() {
        let mut grp_bindings = Vec::new();
        let mut all_members_resolved = true;
        for (m_idx, (reg_name, col_name, first_wave, last_wave, _byte_size)) in
            grp.members.iter().enumerate()
        {
            let Some((plane, param_ptr)) = region_param_ptrs.get(reg_name) else {
                all_members_resolved = false;
                break;
            };
            let Some(col) = plane.columns.iter().find(|c| c.name == *col_name) else {
                all_members_resolved = false;
                break;
            };
            let upper = plane.name.to_ascii_uppercase();
            let col_const = if let Some(ref slot) = col.fuse_group {
                format!("DK_{}_FUSED_{}", upper, slot.group.to_ascii_uppercase())
            } else if col.physical_index.is_some() {
                format!("DK_{}_COL_{}", upper, col.name.to_ascii_uppercase())
            } else {
                all_members_resolved = false;
                break;
            };
            grp_bindings.push(OverlayBindingPlan {
                group_idx: g_idx,
                member_idx: m_idx,
                param_ptr: param_ptr.clone(),
                col_const,
                first_wave: *first_wave,
                last_wave: *last_wave,
            });
        }
        if !all_members_resolved || grp_bindings.len() < 2 {
            continue;
        }
        let raw_bytes = grp.shared_bytes.max(1u64);
        let _ = writeln!(
            out,
            "    /* M8 Scratch Overlay Group {}: shared {} bytes, saves {} bytes */",
            grp.group_id, grp.shared_bytes, grp.saved_bytes
        );
        let _ = writeln!(
            out,
            "    size_t dk_ov_need_{0} = (size_t)UINT64_C({1});",
            g_idx, raw_bytes
        );
        for b in &grp_bindings {
            let _ = writeln!(
                out,
                "    {{ const DkColMapping *dk_oc = &({})->cols[(uint32_t){}]; size_t dk_req = dk_oc->bank_committed_bytes ? dk_oc->bank_committed_bytes : (size_t)({})->capacity * dk_oc->elem_size; if (dk_req > dk_ov_need_{}) {{ dk_ov_need_{} = dk_req; }} }}",
                b.param_ptr, b.col_const, b.param_ptr, g_idx, g_idx
            );
        }
        let _ = writeln!(
            out,
            "    size_t dk_ov_bytes_{0} = dk_align_up(dk_ov_need_{0}, dk_os_page_granularity());",
            g_idx
        );
        let _ = writeln!(
            out,
            "    uint8_t *dk_ov_buf_{0} = (uint8_t *)dk_vm_reserve(dk_ov_bytes_{0});",
            g_idx
        );
        let _ = writeln!(
            out,
            "    dk_assert(dk_ov_buf_{0} != NULL && dk_vm_commit(dk_ov_buf_{0}, dk_ov_bytes_{0}), \"pipeline scratch overlay commit\");",
            g_idx
        );
        for b in &grp_bindings {
            let _ = writeln!(
                out,
                "    DkOverlayBackup dk_ov_bk_{}_{} = {{0}};",
                b.group_idx, b.member_idx
            );
            let _ = writeln!(
                out,
                "    bool dk_ov_bound_{}_{} = false;",
                b.group_idx, b.member_idx
            );
        }
        plan.groups.push(g_idx);
        plan.bindings.extend(grp_bindings);
    }

    plan
}

/// Binds `[Scratch]` columns whose live range begins at `wave_idx`.
#[inline(never)]
pub(crate) fn emit_pipeline_overlay_pre_wave(
    plan: &PipelineOverlayPlan,
    wave_idx: usize,
    out: &mut String,
) {
    for b in &plan.bindings {
        if b.first_wave == wave_idx {
            let _ = writeln!(
                out,
                "    dk_assert(dk_region_overlay_bind({}, (uint32_t){}, dk_ov_buf_{}, dk_ov_bytes_{}, &dk_ov_bk_{}_{}), \"overlay bind\");",
                b.param_ptr, b.col_const, b.group_idx, b.group_idx, b.group_idx, b.member_idx
            );
            let _ = writeln!(
                out,
                "    dk_ov_bound_{}_{} = true;",
                b.group_idx, b.member_idx
            );
        }
    }
}

/// Unbinds `[Scratch]` columns whose live range ends at `wave_idx`.
#[inline(never)]
pub(crate) fn emit_pipeline_overlay_post_wave(
    plan: &PipelineOverlayPlan,
    wave_idx: usize,
    out: &mut String,
) {
    for b in &plan.bindings {
        if b.last_wave == wave_idx {
            let _ = writeln!(
                out,
                "    if (dk_ov_bound_{0}_{1}) {{ dk_region_overlay_unbind({2}, &dk_ov_bk_{0}_{1}); dk_ov_bound_{0}_{1} = false; }}",
                b.group_idx, b.member_idx, b.param_ptr
            );
        }
    }
}

/// Unbinds any remaining active scratch overlays and releases VM overlay buffers before exit.
#[inline(never)]
pub(crate) fn emit_pipeline_overlay_epilogue(plan: &PipelineOverlayPlan, out: &mut String) {
    for b in &plan.bindings {
        let _ = writeln!(
            out,
            "    if (dk_ov_bound_{0}_{1}) {{ dk_region_overlay_unbind({2}, &dk_ov_bk_{0}_{1}); dk_ov_bound_{0}_{1} = false; }}",
            b.group_idx, b.member_idx, b.param_ptr
        );
    }
    for &g_idx in &plan.groups {
        let _ = writeln!(
            out,
            "    dk_vm_release(dk_ov_buf_{0}, dk_ov_bytes_{0});",
            g_idx
        );
    }
}

/// Collects AST indices of validated migrations to emit (prefers `dir.migrations`, falls back to
/// `module.migrations` if `dir.migrations` was empty).
fn migration_ast_indices(module: &Module, dir: &DirModule) -> Vec<usize> {
    if !dir.migrations.is_empty() {
        dir.migrations.iter().map(|m| m.ast_index).collect()
    } else {
        (0..module.migrations.len()).collect()
    }
}

/// Emits C header declarations for `F17` `migrate region Old -> New` in `--emit=c-lib` mode.
pub(crate) fn emit_migration_header_decls(module: &Module, dir: &DirModule, out: &mut String) {
    let indices = migration_ast_indices(module, dir);
    if indices.is_empty() {
        return;
    }
    for ast_idx in indices {
        let mig = &module.migrations[ast_idx];
        let _ = writeln!(
            out,
            "bool dk_migrate_{}_to_{}(const DkRegion * restrict src, DkRegion * restrict dst);",
            mig.from_region, mig.to_region
        );
    }
    out.push('\n');
}

/// Returns `true` if `expr_id` references any `ghost` column of `src_plane` or any `ghost`
/// function/method in `module`, meaning the clause is specification-only and must not be
/// lowered into a runtime C `dk_assert`.
fn migration_expr_references_ghost(
    expr_id: ExprId,
    arena: &AstArena,
    src_plane: &DirRegion,
    module: &Module,
) -> bool {
    let is_ghost_ident = |name: &str| {
        src_plane
            .columns
            .iter()
            .any(|c| c.name == name && c.is_ghost)
            || module
                .functions
                .iter()
                .any(|f| f.is_ghost && f.name == name)
    };
    let is_ghost_member = |name: &str| {
        src_plane
            .columns
            .iter()
            .any(|c| c.name == name && c.is_ghost)
            || module
                .implements
                .iter()
                .any(|imp| imp.methods.iter().any(|m| m.is_ghost && m.name == name))
    };
    match arena.expr(expr_id) {
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::OutVar(_)
        | Expr::OkVal(None) => false,
        Expr::Ident(sym) | Expr::GenericInst { name: sym, .. } => {
            is_ghost_ident(arena.text.resolve(*sym))
        }
        Expr::InterpStr(parts) => parts.iter().any(|part| match part {
            InterpPart::Literal(_) => false,
            InterpPart::Expr(e) => migration_expr_references_ghost(*e, arena, src_plane, module),
        }),
        Expr::Field { base, field } | Expr::OptionalField { base, field } => {
            is_ghost_member(arena.text.resolve(*field))
                || migration_expr_references_ghost(*base, arena, src_plane, module)
        }
        Expr::NumericConversion { receiver: base, .. }
        | Expr::Grouped(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        }
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base) => migration_expr_references_ghost(*base, arena, src_plane, module),
        Expr::BitIndex { base, bit } => {
            migration_expr_references_ghost(*base, arena, src_plane, module)
                || migration_expr_references_ghost(*bit, arena, src_plane, module)
        }
        Expr::BitSlice { base, hi, lo } => {
            migration_expr_references_ghost(*base, arena, src_plane, module)
                || migration_expr_references_ghost(*hi, arena, src_plane, module)
                || migration_expr_references_ghost(*lo, arena, src_plane, module)
        }
        Expr::Binary { lhs, rhs, .. } => {
            migration_expr_references_ghost(*lhs, arena, src_plane, module)
                || migration_expr_references_ghost(*rhs, arena, src_plane, module)
        }
        Expr::Call { callee, args } => {
            migration_expr_references_ghost(*callee, arena, src_plane, module)
                || args
                    .iter()
                    .any(|&a| migration_expr_references_ghost(a, arena, src_plane, module))
        }
        Expr::StructLit { fields, .. } => fields
            .iter()
            .any(|&(_, v)| migration_expr_references_ghost(v, arena, src_plane, module)),
        Expr::Switch { scrutinee, arms } => {
            migration_expr_references_ghost(*scrutinee, arena, src_plane, module)
                || arms.iter().any(|arm| {
                    let pat_ghost = matches!(arm.pattern, SwitchPattern::Expr(p) if migration_expr_references_ghost(p, arena, src_plane, module));
                    pat_ghost
                        || migration_expr_references_ghost(arm.value, arena, src_plane, module)
                })
        }
        Expr::Query { source, stages } => {
            migration_expr_references_ghost(*source, arena, src_plane, module)
                || stages.iter().any(|st| {
                    st.rhs_region.is_some_and(|rhs| {
                        migration_expr_references_ghost(rhs, arena, src_plane, module)
                    }) || migration_expr_references_ghost(st.lambda_body, arena, src_plane, module)
                })
        }
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(e) => migration_expr_references_ghost(*e, arena, src_plane, module),
            LambdaBody::Block(stmts) => {
                migration_stmts_reference_ghost(stmts, arena, src_plane, module)
            }
        },
    }
}

fn migration_stmts_reference_ghost(
    stmts: &[StmtId],
    arena: &AstArena,
    src_plane: &DirRegion,
    module: &Module,
) -> bool {
    stmts.iter().any(|&sid| {
        if arena.ghost_stmts.contains(&sid) {
            return true;
        }
        match arena.stmt(sid) {
            Stmt::GhostBlock(_) => true,
            Stmt::VarDecl { init, .. } | Stmt::ExprStmt(init) | Stmt::Return(Some(init)) => {
                migration_expr_references_ghost(*init, arena, src_plane, module)
            }
            Stmt::Assign { target, value, .. } => {
                migration_expr_references_ghost(*target, arena, src_plane, module)
                    || migration_expr_references_ghost(*value, arena, src_plane, module)
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                migration_expr_references_ghost(*cond, arena, src_plane, module)
                    || migration_stmts_reference_ghost(then_body, arena, src_plane, module)
                    || migration_stmts_reference_ghost(else_body, arena, src_plane, module)
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                migration_expr_references_ghost(*init, arena, src_plane, module)
                    || migration_stmts_reference_ghost(body, arena, src_plane, module)
                    || migration_stmts_reference_ghost(else_body, arena, src_plane, module)
            }
            Stmt::Switch { scrutinee, arms } => {
                migration_expr_references_ghost(*scrutinee, arena, src_plane, module)
                    || arms.iter().any(|arm| {
                        let pat_ghost = matches!(arm.pattern, SwitchPattern::Expr(p) if migration_expr_references_ghost(p, arena, src_plane, module));
                        pat_ghost
                            || migration_stmts_reference_ghost(&arm.body, arena, src_plane, module)
                    })
            }
            Stmt::While { cond, body } => {
                migration_expr_references_ghost(*cond, arena, src_plane, module)
                    || migration_stmts_reference_ghost(body, arena, src_plane, module)
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                init.is_some_and(|i| {
                    migration_stmts_reference_ghost(&[i], arena, src_plane, module)
                }) || cond
                    .is_some_and(|c| migration_expr_references_ghost(c, arena, src_plane, module))
                    || step.is_some_and(|s| {
                        migration_stmts_reference_ghost(&[s], arena, src_plane, module)
                    })
                    || migration_stmts_reference_ghost(body, arena, src_plane, module)
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                migration_expr_references_ghost(*start, arena, src_plane, module)
                    || migration_expr_references_ghost(*end, arena, src_plane, module)
                    || migration_stmts_reference_ghost(body, arena, src_plane, module)
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                migration_stmts_reference_ghost(body, arena, src_plane, module)
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                migration_expr_references_ghost(*region_expr, arena, src_plane, module)
                    || migration_stmts_reference_ghost(body, arena, src_plane, module)
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => false,
        }
    })
}

/// Emits `F17` live schema evolution functions `dk_migrate_<Old>_to_<New>`.
#[inline(never)]
pub(crate) fn emit_migration_fns(
    module: &Module,
    dir: &DirModule,
    fn_ret_types: &BTreeMap<String, &TypeRef>,
    library_mode: bool,
    out: &mut String,
) {
    let indices = migration_ast_indices(module, dir);
    if indices.is_empty() {
        return;
    }

    let linkage = if library_mode {
        "bool"
    } else {
        "DK_MAYBE_UNUSED static inline bool"
    };

    for ast_idx in indices {
        let mig = &module.migrations[ast_idx];
        let (Some(&src_idx), Some(&dst_idx)) = (
            dir.region_index.get(&mig.from_region),
            dir.region_index.get(&mig.to_region),
        ) else {
            continue;
        };
        let src_plane = &dir.regions[src_idx];
        let dst_plane = &dir.regions[dst_idx];
        let src_linear = is_linear_region(src_plane, module, library_mode);

        let mut base_var_types: BTreeMap<String, String> = BTreeMap::new();
        let mut base_opt_vars: BTreeSet<String> = BTreeSet::new();
        for col in &src_plane.columns {
            base_var_types.insert(col.name.clone(), c_type_of(&col.ty, module));
            if col.ty.optional && col.ty.error_ty.is_none() {
                base_opt_vars.insert(col.name.clone());
            }
        }
        let bool_ty = TypeRef {
            name: "bool".to_string(),
            unit: None,
            optional: false,
            refinement: None,
            error_ty: None,
            span: mig.span,
        };
        let mut ctx = FnGenCtx {
            module,
            dir,
            ret_ty: bool_ty,
            fn_ret_types,
            region_vars: BTreeMap::new(),
            stack_array_vars: BTreeMap::new(),
            handle_var_regions: BTreeMap::new(),
            library_mode,
            text_vars: BTreeMap::new(),
            arena_vars: BTreeMap::new(),
            chunk_pool_vars: BTreeMap::new(),
            const_chunk_pools: BTreeSet::new(),
            slice_builder_vars: BTreeMap::new(),
            const_slice_builders: BTreeSet::new(),
            channel_vars: BTreeMap::new(),
            const_channels: BTreeSet::new(),
            chunk_range_regions: BTreeMap::new(),
            active_snapshots: Vec::new(),
            derived_col_env: Some((src_plane, false)),
            fn_stream_write_cols: None,
            fn_vectorizable_loops: None,
            fn_inferred_effects: None,
            scope_cleanups: Vec::new(),
            loop_marks: Vec::new(),
            cursors: BTreeMap::new(),
            const_regions: BTreeSet::new(),
            const_arenas: BTreeSet::new(),
            var_c_types: base_var_types,
            fn_vars: BTreeMap::new(),
            ref_vars: BTreeSet::new(),
            const_env: dir.const_values.clone(),
            const_types: module_const_types(module),
            optional_vars: base_opt_vars,
            hoisted_exprs: BTreeMap::new(),
            wire_out_vars: BTreeMap::new(),
            coalesce_temps: RefCell::new(BTreeMap::new()),
            frozen_regions: BTreeSet::new(),
            phase_frozen_vars: BTreeSet::new(),
            local_mpk_scopes: BTreeMap::new(),
            reassigned_vars: BTreeSet::new(),
            verified_handles: BTreeMap::new(),
            source_file: None,
            last_emitted_line: 0,
            in_macro_arg: false,
            tmp_counter: 0,
            par_next_id: 0,
            par_types: String::new(),
            par_protos: String::new(),
            par_helpers: String::new(),
        };
        for c in &src_plane.columns {
            ctx.const_env.remove(&c.name);
            ctx.const_types.remove(&c.name);
        }

        let _ = writeln!(
            out,
            "{} dk_migrate_{}_to_{}(const DkRegion * restrict src, DkRegion * restrict dst) {{",
            linkage, src_plane.name, dst_plane.name
        );
        let locals_pos = out.len();
        out.push_str("    if (!src || !dst || !src->vm_base || !dst->vm_base) { return false; }\n");
        if dst_plane.is_mpk {
            let dst_all_mask = all_phys_col_mask(dst_plane);
            let _ = writeln!(
                out,
                "    DkMpkScope dk_mig_mpk = dk_mpk_scope_enter(dst, UINT64_C(0x{:x}));",
                dst_all_mask
            );
            out.push_str("    dk_assert(dk_mig_mpk.active, \"mpk scope enter\");\n");
        }
        out.push_str("    const DkRegion * restrict p = src;\n");
        out.push_str("    (void)p;\n");

        let body_indent = if src_linear {
            out.push_str("    for (uint32_t slot = 0u; slot < src->live_count; slot++) {\n");
            "        "
        } else {
            out.push_str("    for (uint32_t dk_w = 0u; dk_w < src->high_water_word; dk_w++) {\n");
            out.push_str("        uint64_t dk_word = src->liveness[dk_w];\n");
            out.push_str("        while (dk_word != 0ULL) {\n");
            out.push_str("            uint32_t slot = (dk_w << 6) | dk_ctz64(dk_word);\n");
            out.push_str("            dk_word &= (dk_word - 1ULL);\n");
            "            "
        };

        // Emit per-row `requires(P)` runtime checks evaluated over source columns.
        for contract in &mig.contracts {
            if contract.kind != ContractKind::Requires {
                continue;
            }
            if let Some(req_expr) = contract.expr {
                if migration_expr_references_ghost(req_expr, &module.arena, src_plane, module) {
                    continue;
                }
                hoist_switch_exprs(req_expr, None, &mut ctx, body_indent, out);
                let cond_c = emit_expr(req_expr, &ctx);
                let _ = writeln!(
                    out,
                    "{}dk_assert(({}), \"migrate requires\");",
                    body_indent, cond_c
                );
            } else {
                let mut req_diags = DiagnosticBag::new();
                if let Some((req_arena, req_expr)) =
                    parse_standalone_expr(&contract.expr_text, &mut req_diags)
                {
                    if !req_diags.has_errors()
                        && !migration_expr_references_ghost(req_expr, &req_arena, src_plane, module)
                    {
                        let mut req_mod = module.clone();
                        req_mod.arena = req_arena;
                        let req_ctx = FnGenCtx {
                            module: &req_mod,
                            dir,
                            ret_ty: ctx.ret_ty.clone(),
                            fn_ret_types,
                            region_vars: BTreeMap::new(),
                            stack_array_vars: BTreeMap::new(),
                            handle_var_regions: BTreeMap::new(),
                            library_mode,
                            text_vars: BTreeMap::new(),
                            arena_vars: BTreeMap::new(),
                            chunk_pool_vars: BTreeMap::new(),
                            const_chunk_pools: BTreeSet::new(),
                            slice_builder_vars: BTreeMap::new(),
                            const_slice_builders: BTreeSet::new(),
                            channel_vars: BTreeMap::new(),
                            const_channels: BTreeSet::new(),
                            chunk_range_regions: BTreeMap::new(),
                            active_snapshots: Vec::new(),
                            derived_col_env: Some((src_plane, false)),
                            fn_stream_write_cols: None,
                            fn_vectorizable_loops: None,
                            fn_inferred_effects: None,
                            scope_cleanups: Vec::new(),
                            loop_marks: Vec::new(),
                            cursors: BTreeMap::new(),
                            const_regions: BTreeSet::new(),
                            const_arenas: BTreeSet::new(),
                            var_c_types: ctx.var_c_types.clone(),
                            fn_vars: BTreeMap::new(),
                            ref_vars: BTreeSet::new(),
                            const_env: ctx.const_env.clone(),
                            const_types: ctx.const_types.clone(),
                            optional_vars: ctx.optional_vars.clone(),
                            hoisted_exprs: BTreeMap::new(),
                            wire_out_vars: BTreeMap::new(),
                            coalesce_temps: RefCell::new(BTreeMap::new()),
                            frozen_regions: BTreeSet::new(),
                            phase_frozen_vars: BTreeSet::new(),
                            local_mpk_scopes: BTreeMap::new(),
                            reassigned_vars: BTreeSet::new(),
                            verified_handles: BTreeMap::new(),
                            source_file: None,
                            last_emitted_line: 0,
                            in_macro_arg: false,
                            tmp_counter: 0,
                            par_next_id: 0,
                            par_types: String::new(),
                            par_protos: String::new(),
                            par_helpers: String::new(),
                        };
                        let cond_c = emit_expr(req_expr, &req_ctx);
                        let _ = writeln!(
                            out,
                            "{}dk_assert(({}), \"migrate requires\");",
                            body_indent, cond_c
                        );
                    }
                }
            }
        }

        let _ = writeln!(
            out,
            "{}DkId dk_dst_id = dk_region_try_spawn(dst);",
            body_indent
        );
        if dst_plane.is_mpk {
            let _ = writeln!(
                out,
                "{}if (dk_dst_id == DK_ID_NONE) {{ dk_mpk_scope_exit(&dk_mig_mpk); return false; }}",
                body_indent
            );
        } else {
            let _ = writeln!(
                out,
                "{}if (dk_dst_id == DK_ID_NONE) {{ return false; }}",
                body_indent
            );
        }
        let _ = writeln!(
            out,
            "{}uint32_t dk_d = (dst->is_monotonic || dst->is_frame) ? dk_id_slot_monotonic(dk_dst_id) : dk_id_slot(dk_dst_id);",
            body_indent
        );
        let _ = writeln!(out, "{}(void)slot;", body_indent);
        let _ = writeln!(out, "{}(void)dk_d;", body_indent);

        for clause in &mig.clauses {
            match clause {
                MigrateClause::Drop { .. } => {}
                MigrateClause::Keep { col, .. } => {
                    if dst_plane
                        .columns
                        .iter()
                        .any(|c| c.name == *col && c.is_virtual())
                    {
                        continue;
                    }
                    let _ = writeln!(
                        out,
                        "{}dk_{}_set_{}(dst, dk_d, dk_{}_get_{}(src, slot));",
                        body_indent, dst_plane.name, col, src_plane.name, col
                    );
                }
                MigrateClause::Rename { from, to, .. } => {
                    if dst_plane
                        .columns
                        .iter()
                        .any(|c| c.name == *to && c.is_virtual())
                    {
                        continue;
                    }
                    let _ = writeln!(
                        out,
                        "{}dk_{}_set_{}(dst, dk_d, dk_{}_get_{}(src, slot));",
                        body_indent, dst_plane.name, to, src_plane.name, from
                    );
                }
                MigrateClause::Add { col, expr, .. } => {
                    if let Some(dst_col) = dst_plane
                        .columns
                        .iter()
                        .find(|c| c.name == *col && !c.is_virtual())
                    {
                        hoist_switch_exprs(*expr, Some(&dst_col.ty), &mut ctx, body_indent, out);
                        let val_c = emit_expr_as(*expr, &dst_col.ty, &ctx);
                        let _ = writeln!(
                            out,
                            "{}dk_{}_set_{}(dst, dk_d, {});",
                            body_indent, dst_plane.name, col, val_c
                        );
                    }
                }
                MigrateClause::Transform { to, expr, .. } => {
                    if let Some(dst_col) = dst_plane
                        .columns
                        .iter()
                        .find(|c| c.name == *to && !c.is_virtual())
                    {
                        hoist_switch_exprs(*expr, Some(&dst_col.ty), &mut ctx, body_indent, out);
                        let val_c = emit_expr_as(*expr, &dst_col.ty, &ctx);
                        let _ = writeln!(
                            out,
                            "{}dk_{}_set_{}(dst, dk_d, {});",
                            body_indent, dst_plane.name, to, val_c
                        );
                    }
                }
            }
        }

        if src_linear {
            out.push_str("    }\n");
        } else {
            out.push_str("        }\n");
            out.push_str("    }\n");
        }
        if dst_plane.is_mpk {
            out.push_str("    dk_mpk_scope_exit(&dk_mig_mpk);\n");
        }
        out.push_str("    return true;\n");
        insert_coalesce_temps(out, locals_pos, &ctx);
        out.push_str("}\n\n");
    }
}
