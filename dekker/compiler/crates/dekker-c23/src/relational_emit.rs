//! P2.6 relational memory primitives Tier-2 C11/C23 emission helpers:
//! - `M3` `[CascadeFrom(Parent)]` orphan sweep helpers
//! - `M4` `[Snapshot]` & `snapshot (r) { ... }` scoped CoW transactions
//! - `M5` `ChunkPool<R>`, `ChunkRange<R>`, `SliceBuilder<R>` & `foreach` loops
//! - `M14` `[Interned]` UB-free content-addressed hash/eq/find/intern helpers
//! - `M15` `derived` zero-storage virtual column accessors (region + `StackArrays`)
//! - `M18` `[AppendDelta]` immutable-base + delta-overlay typed accessors
//! - `r.Sum(Col)` numeric column sum helpers (including `derived` & `[AppendDelta]`)

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use dekker_dir::{DirColumn, DirModule, DirRegion};
use dekker_front::ast::{AstArena, Expr, ExprId, Module, StmtId, TypeRef};

use super::{
    c_type_arith_kind, c_type_of, emit_expr, emit_expr_as, emit_scoped_stmts,
    emit_stack_array_col_read, hoist_switch_exprs, insert_coalesce_temps, is_id_optional,
    is_linear_region, module_const_types, resolve_c23_alias_type_ref, resolve_cursor_column,
    resolve_region_direct_index, stmt_body_terminates, unwrap_grouped_expr_arena, ArithKind,
    FnGenCtx, ScopeCleanup,
};

/// Emits small strict-C11 optional-returning wrappers for M5 `ChunkPool.Get` and
/// `SliceBuilder.Get` (`DK_ID_NONE` sentinel for `Id<R>?`).
pub(crate) fn emit_m5_runtime_helpers(out: &mut String) {
    out.push_str(
        "DK_MAYBE_UNUSED static inline DkId dk_chunk_get_opt(const DkChunkPool *pool, DkChunkRange range, uint32_t idx) {\n",
    );
    out.push_str("    uint32_t out = DK_ID_NONE;\n");
    out.push_str("    return dk_chunk_get(pool, &range, idx, &out) ? (DkId)out : DK_ID_NONE;\n");
    out.push_str("}\n\n");

    out.push_str(
        "DK_MAYBE_UNUSED static inline DkId dk_slice_builder_get_opt(const DkSliceBuilder *sb, uint32_t idx) {\n",
    );
    out.push_str("    DkId out = DK_ID_NONE;\n");
    out.push_str("    return dk_slice_builder_get(sb, idx, &out) ? out : DK_ID_NONE;\n");
    out.push_str("}\n\n");
}

/// Collects column names targeted by `r.Sum(Col)` calls across the module.
pub(crate) fn collect_sum_col_names(module: &Module) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for expr in &module.arena.exprs {
        if let Expr::Call { callee, args } = expr {
            if args.len() == 1 {
                if let Expr::Field { field, .. } = module.arena.expr(*callee) {
                    if module.arena.text.resolve(*field) == "Sum" {
                        if let Expr::Ident(col_sym) = module
                            .arena
                            .expr(unwrap_grouped_expr_arena(args[0], &module.arena))
                        {
                            out.insert(module.arena.text.resolve(*col_sym).to_string());
                        }
                    }
                }
            }
        }
    }
    out
}

/// Emits `M3` multi-column `dk_<Child>_sweep_orphans_<Parent>` helpers for any
/// region declaring >1 `[CascadeFrom(Parent)]` physical columns targeting the same parent.
pub(crate) fn emit_cascade_sweep_helpers(plane: &DirRegion, out: &mut String) {
    if !plane.has_cascade_cols {
        return;
    }
    let upper = plane.name.to_ascii_uppercase();
    let mut by_parent: BTreeMap<&str, Vec<&DirColumn>> = BTreeMap::new();
    for col in plane.physical_columns() {
        if let Some(ref parent) = col.cascade_from {
            by_parent.entry(parent.as_str()).or_default().push(col);
        }
    }
    for (parent, cols) in by_parent {
        if cols.len() <= 1 {
            continue;
        }
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline uint32_t dk_{}_sweep_orphans_{}(DkRegion *child, const DkRegion *parent) {{",
            plane.name, parent
        );
        out.push_str("    uint32_t total = 0u;\n");
        for col in cols {
            let _ = writeln!(
                out,
                "    total += dk_region_cascade_sweep(child, (uint32_t)DK_{}_COL_{}, parent);",
                upper,
                col.name.to_ascii_uppercase()
            );
        }
        out.push_str("    return total;\n");
        out.push_str("}\n\n");
    }
}

/// Emits `M18` `[AppendDelta]` typed delta-overlay read/write inline helpers for a physical
/// column, and routes `dk_<R>_get_<Col>` / `dk_<R>_set_<Col>` through them.
pub(crate) fn emit_append_delta_col_helpers(
    plane: &DirRegion,
    col: &DirColumn,
    module: &Module,
    out: &mut String,
) {
    let upper = plane.name.to_ascii_uppercase();
    let col_upper = col.name.to_ascii_uppercase();
    let cty = c_type_of(&col.ty, module);

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {} dk_{}_delta_read_{}(const DkRegion * restrict p, uint32_t slot) {{",
        cty, plane.name, col.name
    );
    out.push_str("    if (dk_region_delta_count(p) == 0u) {\n");
    if col.is_tmr {
        if col.ty.name == "f32" {
            let _ = writeln!(
                out,
                "        return dk_tmr_read_f32((const uint32_t *)dk_region_tmr_bank(p, DK_{}_COL_{}, 0u), (const uint32_t *)dk_region_tmr_bank(p, DK_{}_COL_{}, 1u), (const uint32_t *)dk_region_tmr_bank(p, DK_{}_COL_{}, 2u), slot);",
                upper, col_upper, upper, col_upper, upper, col_upper
            );
        } else if matches!(col.ty.name.as_str(), "u64" | "i64") {
            let _ = writeln!(
                out,
                "        const uint64_t * restrict a = (const uint64_t *)dk_region_tmr_bank(p, DK_{}_COL_{}, 0u);",
                upper, col_upper
            );
            let _ = writeln!(
                out,
                "        const uint64_t * restrict b = (const uint64_t *)dk_region_tmr_bank(p, DK_{}_COL_{}, 1u);",
                upper, col_upper
            );
            let _ = writeln!(
                out,
                "        const uint64_t * restrict c = (const uint64_t *)dk_region_tmr_bank(p, DK_{}_COL_{}, 2u);",
                upper, col_upper
            );
            let _ = writeln!(
                out,
                "        return ({})dk_tmr_vote_u64(a[slot], b[slot], c[slot]);",
                cty
            );
        } else {
            let _ = writeln!(
                out,
                "        const uint32_t * restrict a = (const uint32_t *)dk_region_tmr_bank(p, DK_{}_COL_{}, 0u);",
                upper, col_upper
            );
            let _ = writeln!(
                out,
                "        const uint32_t * restrict b = (const uint32_t *)dk_region_tmr_bank(p, DK_{}_COL_{}, 1u);",
                upper, col_upper
            );
            let _ = writeln!(
                out,
                "        const uint32_t * restrict c = (const uint32_t *)dk_region_tmr_bank(p, DK_{}_COL_{}, 2u);",
                upper, col_upper
            );
            let _ = writeln!(
                out,
                "        return ({})dk_tmr_vote_u32(a[slot], b[slot], c[slot]);",
                cty
            );
        }
    } else {
        let const_ptr = super::span_const_ptr_decl(&cty);
        let _ = writeln!(
            out,
            "        return (({})dk_region_col_ptr(p, DK_{}_COL_{}))[slot];",
            const_ptr.trim_end(),
            upper,
            col_upper
        );
    }
    out.push_str("    }\n");
    let _ = writeln!(out, "    {} out;", cty);
    out.push_str("    memset(&out, 0, sizeof(out));\n");
    let _ = writeln!(
        out,
        "    dk_assert(dk_region_delta_read(p, (uint32_t)DK_{}_COL_{}, slot, &out, sizeof(out)), \"append-delta read failed\");",
        upper, col_upper
    );
    out.push_str("    return out;\n");
    out.push_str("}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline void dk_{}_delta_write_{}(DkRegion * restrict p, uint32_t slot, {} val) {{",
        plane.name, col.name, cty
    );
    let _ = writeln!(
        out,
        "    dk_assert(dk_region_delta_write(p, (uint32_t)DK_{}_COL_{}, slot, &val, sizeof(val)), \"append-delta write failed\");",
        upper, col_upper
    );
    out.push_str("}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {} dk_{}_get_{}(const DkRegion * restrict p, uint32_t slot) {{",
        cty, plane.name, col.name
    );
    let _ = writeln!(
        out,
        "    return dk_{}_delta_read_{}(p, slot);",
        plane.name, col.name
    );
    out.push_str("}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline void dk_{}_set_{}(DkRegion * restrict p, uint32_t slot, {} val) {{",
        plane.name, col.name, cty
    );
    let _ = writeln!(
        out,
        "    dk_{}_delta_write_{}(p, slot, val);",
        plane.name, col.name
    );
    out.push_str("}\n\n");
}

/// Emits `M15` zero-storage `derived` virtual column getters (`dk_<R>_get_<Col>` and,
/// when `needs_stack_arrays`, `dk_stack_<R>_get_<Col>`).
pub(crate) fn emit_derived_col_helpers(
    plane: &DirRegion,
    module: &Module,
    dir: &DirModule,
    library_mode: bool,
    needs_stack_arrays: bool,
    out: &mut String,
) {
    let derived_cols: Vec<&DirColumn> = plane
        .columns
        .iter()
        .filter(|c| c.derived_expr.is_some())
        .collect();
    if derived_cols.is_empty() {
        return;
    }

    // Forward prototypes allow arbitrary declaration order among derived columns.
    for col in &derived_cols {
        let cty = c_type_of(&col.ty, module);
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline {} dk_{}_get_{}(const DkRegion * restrict p, uint32_t slot);",
            cty, plane.name, col.name
        );
        if needs_stack_arrays {
            let _ = writeln!(
                out,
                "DK_MAYBE_UNUSED static inline {} dk_stack_{}_get_{}(const DkStack_{} * restrict p, uint32_t slot);",
                cty, plane.name, col.name, plane.name
            );
        }
    }
    out.push('\n');

    let empty_fn_rets: BTreeMap<String, &TypeRef> = BTreeMap::new();
    let mut base_var_types: BTreeMap<String, String> = BTreeMap::new();
    let mut base_opt_vars: BTreeSet<String> = BTreeSet::new();
    for col in &plane.columns {
        base_var_types.insert(col.name.clone(), c_type_of(&col.ty, module));
        if col.ty.optional && col.ty.error_ty.is_none() {
            base_opt_vars.insert(col.name.clone());
        }
    }

    for is_stack in [false, true] {
        if is_stack && !needs_stack_arrays {
            continue;
        }
        for col in &derived_cols {
            let expr_id = col.derived_expr.unwrap();
            let cty = c_type_of(&col.ty, module);
            let mut ctx = FnGenCtx {
                module,
                dir,
                ret_ty: col.ty.clone(),
                fn_ret_types: &empty_fn_rets,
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
                derived_col_env: Some((plane, is_stack)),
                fn_stream_write_cols: None,
                fn_vectorizable_loops: None,
                fn_inferred_effects: None,
                scope_cleanups: Vec::new(),
                loop_marks: Vec::new(),
                cursors: BTreeMap::new(),
                const_regions: BTreeSet::new(),
                const_arenas: BTreeSet::new(),
                var_c_types: base_var_types.clone(),
                fn_vars: BTreeMap::new(),
                ref_vars: BTreeSet::new(),
                const_env: dir.const_values.clone(),
                const_types: module_const_types(module),
                optional_vars: base_opt_vars.clone(),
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
            for c in &plane.columns {
                ctx.const_env.remove(&c.name);
                ctx.const_types.remove(&c.name);
            }

            if is_stack {
                let _ = writeln!(
                    out,
                    "DK_MAYBE_UNUSED static inline {} dk_stack_{}_get_{}(const DkStack_{} * restrict p, uint32_t slot) {{",
                    cty, plane.name, col.name, plane.name
                );
            } else {
                let _ = writeln!(
                    out,
                    "DK_MAYBE_UNUSED static inline {} dk_{}_get_{}(const DkRegion * restrict p, uint32_t slot) {{",
                    cty, plane.name, col.name
                );
            }
            let locals_pos = out.len();
            out.push_str("    (void)p;\n");
            out.push_str("    (void)slot;\n");
            hoist_switch_exprs(expr_id, Some(&col.ty), &mut ctx, "    ", out);
            let val_c = emit_expr_as(expr_id, &col.ty, &ctx);
            if c_type_arith_kind(&cty).is_some() {
                let _ = writeln!(out, "    return ({})({});", cty, val_c);
            } else {
                let _ = writeln!(out, "    return {};", val_c);
            }
            insert_coalesce_temps(out, locals_pos, &ctx);
            out.push_str("}\n\n");
        }
    }
}

/// Emits `r.Sum(Col)` inline helpers for numeric columns (physical, TMR, derived, `[AppendDelta]`).
pub(crate) fn emit_sum_col_helpers(
    plane: &DirRegion,
    module: &Module,
    library_mode: bool,
    needs_stack_arrays: bool,
    sum_col_names: &BTreeSet<String>,
    out: &mut String,
) {
    if sum_col_names.is_empty() {
        return;
    }
    let linear = is_linear_region(plane, module, library_mode);
    for col in &plane.columns {
        if col.is_ghost || !sum_col_names.contains(&col.name) {
            continue;
        }
        let cty = c_type_of(&col.ty, module);
        let Some(kind) = c_type_arith_kind(&cty) else {
            continue;
        };
        let init_zero = match kind {
            ArithKind::Float => {
                if cty == "double" {
                    "0.0"
                } else {
                    "0.0f"
                }
            }
            ArithKind::Unsigned { .. } => "0u",
            ArithKind::Signed { .. } => "0",
        };
        let emit_acc_update = |val_expr: &str, indent: &str, buf: &mut String| match kind {
            ArithKind::Float => {
                let _ = writeln!(buf, "{}dk_acc += {};", indent, val_expr);
            }
            ArithKind::Unsigned { bits } => {
                let _ = writeln!(
                    buf,
                    "{}dk_acc = ({})dk_add_trap_u((uint64_t)dk_acc, (uint64_t)({}), {}u);",
                    indent, cty, val_expr, bits
                );
            }
            ArithKind::Signed { bits } => {
                let _ = writeln!(
                    buf,
                    "{}dk_acc = ({})dk_add_trap_i((int64_t)dk_acc, (int64_t)({}), {}u);",
                    indent, cty, val_expr, bits
                );
            }
        };

        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline {} dk_{}_sum_{}(const DkRegion * restrict p) {{",
            cty, plane.name, col.name
        );
        let _ = writeln!(out, "    {} dk_acc = {};", cty, init_zero);
        let val_expr = format!("dk_{}_get_{}(p, dk_slot)", plane.name, col.name);
        if linear {
            out.push_str("    uint32_t dk_n = p->live_count;\n");
            out.push_str("    for (uint32_t dk_slot = 0u; dk_slot < dk_n; dk_slot++) {\n");
            emit_acc_update(&val_expr, "        ", out);
            out.push_str("    }\n");
        } else {
            out.push_str("    for (uint32_t dk_w = 0u; dk_w < p->high_water_word; dk_w++) {\n");
            out.push_str("        uint64_t dk_word = p->liveness[dk_w];\n");
            out.push_str("        while (dk_word != 0ULL) {\n");
            out.push_str("            uint32_t dk_slot = (dk_w << 6) | dk_ctz64(dk_word);\n");
            out.push_str("            dk_word &= (dk_word - 1ULL);\n");
            emit_acc_update(&val_expr, "            ", out);
            out.push_str("        }\n");
            out.push_str("    }\n");
        }
        out.push_str("    return dk_acc;\n");
        out.push_str("}\n\n");

        if needs_stack_arrays {
            let _ = writeln!(
                out,
                "DK_MAYBE_UNUSED static inline {} dk_stack_{}_sum_{}(const DkStack_{} * restrict p) {{",
                cty, plane.name, col.name, plane.name
            );
            let _ = writeln!(out, "    {} dk_acc = {};", cty, init_zero);
            out.push_str("    for (uint32_t dk_slot = 0u; dk_slot < p->live_count; dk_slot++) {\n");
            let s_val = if col.derived_expr.is_some() {
                format!("dk_stack_{}_get_{}(p, dk_slot)", plane.name, col.name)
            } else {
                emit_stack_array_col_read("p->", col, "dk_slot")
            };
            emit_acc_update(&s_val, "        ", out);
            out.push_str("    }\n");
            out.push_str("    return dk_acc;\n");
            out.push_str("}\n\n");
        }
    }
}

/// Recursively emits strict UB-free FNV-1a/avalanche hashing statements for a value of Dekker type `ty`:
/// - `f32`/`f64`: bitwise `memcpy` into `uint32_t`/`uint64_t`
/// - `str`: byte hash via `strlen` + length mix
/// - `struct`: field-by-field (never hashes struct padding bytes)
/// - `T?` (`DkOpt_*`): presence byte + conditional payload hash
/// - `SliceRange`/`ChunkRange`: field-by-field
/// - scalars/enums/`DkId`: byte hash of typed local
fn emit_intern_hash_val(
    ty: &TypeRef,
    expr: &str,
    indent: &str,
    module: &Module,
    tmp_id: &mut u32,
    out: &mut String,
) {
    let resolved = resolve_c23_alias_type_ref(ty, module);
    let id = *tmp_id;
    *tmp_id += 1;

    if resolved.optional && !is_id_optional(&resolved) {
        let opt_cty = c_type_of(&resolved, module);
        let inner_ty = TypeRef {
            optional: false,
            ..resolved.clone()
        };
        let _ = writeln!(out, "{}{{", indent);
        let pad = format!("{}    ", indent);
        let _ = writeln!(out, "{}const {} dk_ov_{} = ({});", pad, opt_cty, id, expr);
        let _ = writeln!(
            out,
            "{}uint8_t dk_os_{} = dk_ov_{}.is_some ? 1u : 0u;",
            pad, id, id
        );
        let _ = writeln!(
            out,
            "{}h = dk_intern_hash_bytes(h, &dk_os_{}, sizeof(dk_os_{}));",
            pad, id, id
        );
        let _ = writeln!(out, "{}if (dk_ov_{}.is_some) {{", pad, id);
        let ip = format!("{}    ", pad);
        emit_intern_hash_val(
            &inner_ty,
            &format!("dk_ov_{}.val", id),
            &ip,
            module,
            tmp_id,
            out,
        );
        let _ = writeln!(out, "{}}}", pad);
        let _ = writeln!(out, "{}}}", indent);
        return;
    }

    match resolved.name.as_str() {
        "f32" => {
            let _ = writeln!(
                out,
                "{indent}{{ float dk_fv_{id} = ({expr}); uint32_t dk_fb_{id} = 0u; memcpy(&dk_fb_{id}, &dk_fv_{id}, sizeof(dk_fb_{id})); h = dk_intern_hash_bytes(h, &dk_fb_{id}, sizeof(dk_fb_{id})); }}"
            );
        }
        "f64" => {
            let _ = writeln!(
                out,
                "{indent}{{ double dk_fv_{id} = ({expr}); uint64_t dk_fb_{id} = 0ULL; memcpy(&dk_fb_{id}, &dk_fv_{id}, sizeof(dk_fb_{id})); h = dk_intern_hash_bytes(h, &dk_fb_{id}, sizeof(dk_fb_{id})); }}"
            );
        }
        "str" => {
            let _ = writeln!(
                out,
                "{indent}{{ const char *dk_sv_{id} = ({expr}); size_t dk_sl_{id} = dk_sv_{id} ? strlen(dk_sv_{id}) : 0u; h = dk_intern_hash_bytes(h, dk_sv_{id} ? dk_sv_{id} : \"\", dk_sl_{id}); h = dk_intern_hash_bytes(h, &dk_sl_{id}, sizeof(dk_sl_{id})); }}"
            );
        }
        "bool" => {
            let _ = writeln!(
                out,
                "{indent}{{ uint8_t dk_bv_{id} = ({expr}) ? 1u : 0u; h = dk_intern_hash_bytes(h, &dk_bv_{id}, sizeof(dk_bv_{id})); }}"
            );
        }
        "SliceRange" => {
            let _ = writeln!(
                out,
                "{indent}{{ DkSliceRange dk_sr_{id} = ({expr}); h = dk_intern_hash_bytes(h, &dk_sr_{id}.Offset, sizeof(dk_sr_{id}.Offset)); h = dk_intern_hash_bytes(h, &dk_sr_{id}.Len, sizeof(dk_sr_{id}.Len)); }}"
            );
        }
        "ChunkRange" => {
            let _ = writeln!(
                out,
                "{indent}{{ DkChunkRange dk_cr_{id} = ({expr}); h = dk_intern_hash_bytes(h, &dk_cr_{id}.head, sizeof(dk_cr_{id}.head)); h = dk_intern_hash_bytes(h, &dk_cr_{id}.tail, sizeof(dk_cr_{id}.tail)); h = dk_intern_hash_bytes(h, &dk_cr_{id}.len, sizeof(dk_cr_{id}.len)); }}"
            );
        }
        other => {
            if let Some(st) = module.structs.iter().find(|s| s.name == other) {
                let _ = writeln!(out, "{indent}{{");
                let pad = format!("{indent}    ");
                let st_name = &st.name;
                let _ = writeln!(out, "{pad}const {st_name} dk_st_{id} = ({expr});");
                for f in &st.fields {
                    emit_intern_hash_val(
                        &f.ty,
                        &format!("dk_st_{id}.{}", f.name),
                        &pad,
                        module,
                        tmp_id,
                        out,
                    );
                }
                let _ = writeln!(out, "{indent}}}");
            } else {
                let cty = c_type_of(&resolved, module);
                let _ = writeln!(
                    out,
                    "{indent}{{ {cty} dk_iv_{id} = ({expr}); h = dk_intern_hash_bytes(h, &dk_iv_{id}, sizeof(dk_iv_{id})); }}"
                );
            }
        }
    }
}

/// Recursively emits strict UB-free equality checks returning `false` on any mismatch:
/// - `f32`/`f64`: bitwise `memcpy` comparison
/// - `str`: `dk_str_eq` (`strcmp`)
/// - `struct`: field-by-field (never `memcmp` on padded structs)
/// - `T?` (`DkOpt_*`): `is_some` check + conditional payload compare
fn emit_intern_eq_val(
    ty: &TypeRef,
    lhs: &str,
    rhs: &str,
    indent: &str,
    module: &Module,
    tmp_id: &mut u32,
    out: &mut String,
) {
    let resolved = resolve_c23_alias_type_ref(ty, module);
    let id = *tmp_id;
    *tmp_id += 1;

    if resolved.optional && !is_id_optional(&resolved) {
        let opt_cty = c_type_of(&resolved, module);
        let inner_ty = TypeRef {
            optional: false,
            ..resolved.clone()
        };
        let _ = writeln!(out, "{indent}{{");
        let pad = format!("{indent}    ");
        let _ = writeln!(out, "{pad}const {opt_cty} dk_oa_{id} = ({lhs});");
        let _ = writeln!(out, "{pad}const {opt_cty} dk_ob_{id} = ({rhs});");
        let _ = writeln!(
            out,
            "{pad}if (dk_oa_{id}.is_some != dk_ob_{id}.is_some) {{ return false; }}"
        );
        let _ = writeln!(out, "{pad}if (dk_oa_{id}.is_some) {{");
        let ip = format!("{pad}    ");
        emit_intern_eq_val(
            &inner_ty,
            &format!("dk_oa_{id}.val"),
            &format!("dk_ob_{id}.val"),
            &ip,
            module,
            tmp_id,
            out,
        );
        let _ = writeln!(out, "{pad}}}");
        let _ = writeln!(out, "{indent}}}");
        return;
    }

    match resolved.name.as_str() {
        "f32" => {
            let _ = writeln!(
                out,
                "{indent}{{ float dk_va_{id} = ({lhs}); float dk_vb_{id} = ({rhs}); uint32_t dk_fa_{id} = 0u, dk_fb_{id} = 0u; memcpy(&dk_fa_{id}, &dk_va_{id}, sizeof(dk_fa_{id})); memcpy(&dk_fb_{id}, &dk_vb_{id}, sizeof(dk_fb_{id})); if (dk_fa_{id} != dk_fb_{id}) {{ return false; }} }}"
            );
        }
        "f64" => {
            let _ = writeln!(
                out,
                "{indent}{{ double dk_va_{id} = ({lhs}); double dk_vb_{id} = ({rhs}); uint64_t dk_fa_{id} = 0ULL, dk_fb_{id} = 0ULL; memcpy(&dk_fa_{id}, &dk_va_{id}, sizeof(dk_fa_{id})); memcpy(&dk_fb_{id}, &dk_vb_{id}, sizeof(dk_fb_{id})); if (dk_fa_{id} != dk_fb_{id}) {{ return false; }} }}"
            );
        }
        "str" => {
            let _ = writeln!(
                out,
                "{indent}if (!dk_str_eq(({lhs}), ({rhs}))) {{ return false; }}"
            );
        }
        "bool" => {
            let _ = writeln!(
                out,
                "{indent}if (((({lhs})) ? true : false) != ((({rhs})) ? true : false)) {{ return false; }}"
            );
        }
        "SliceRange" => {
            let _ = writeln!(
                out,
                "{indent}{{ DkSliceRange dk_sa_{id} = ({lhs}); DkSliceRange dk_sb_{id} = ({rhs}); if (dk_sa_{id}.Offset != dk_sb_{id}.Offset || dk_sa_{id}.Len != dk_sb_{id}.Len) {{ return false; }} }}"
            );
        }
        "ChunkRange" => {
            let _ = writeln!(
                out,
                "{indent}{{ DkChunkRange dk_ca_{id} = ({lhs}); DkChunkRange dk_cb_{id} = ({rhs}); if (dk_ca_{id}.head != dk_cb_{id}.head || dk_ca_{id}.tail != dk_cb_{id}.tail || dk_ca_{id}.len != dk_cb_{id}.len) {{ return false; }} }}"
            );
        }
        other => {
            if let Some(st) = module.structs.iter().find(|s| s.name == other) {
                let _ = writeln!(out, "{indent}{{");
                let pad = format!("{indent}    ");
                let st_name = &st.name;
                let _ = writeln!(out, "{pad}const {st_name} dk_sa_{id} = ({lhs});");
                let _ = writeln!(out, "{pad}const {st_name} dk_sb_{id} = ({rhs});");
                for f in &st.fields {
                    emit_intern_eq_val(
                        &f.ty,
                        &format!("dk_sa_{id}.{}", f.name),
                        &format!("dk_sb_{id}.{}", f.name),
                        &pad,
                        module,
                        tmp_id,
                        out,
                    );
                }
                let _ = writeln!(out, "{indent}}}");
            } else {
                let _ = writeln!(out, "{indent}if (({lhs}) != ({rhs})) {{ return false; }}");
            }
        }
    }
}

/// Emits `M14` `[Interned]` per-region helpers: `dk_<R>_row_hash`, `dk_<R>_row_eq`,
/// `dk_<R>_find`, `dk_<R>_try_intern`, and `dk_<R>_intern`.
pub(crate) fn emit_interned_helpers(plane: &DirRegion, module: &Module, out: &mut String) {
    if !plane.is_interned {
        return;
    }
    let phys_cols: Vec<&DirColumn> = plane.physical_columns().collect();
    let param_decls: Vec<String> = phys_cols
        .iter()
        .map(|c| format!("{} arg_{}", c_type_of(&c.ty, module), c.name))
        .collect();
    let param_names: Vec<String> = phys_cols
        .iter()
        .map(|c| format!("arg_{}", c.name))
        .collect();

    let hash_sig = if param_decls.is_empty() {
        "void".to_string()
    } else {
        param_decls.join(", ")
    };
    let tail_decls = if param_decls.is_empty() {
        String::new()
    } else {
        format!(", {}", param_decls.join(", "))
    };
    let hash_call_args = param_names.join(", ");
    let tail_call_args = if param_names.is_empty() {
        String::new()
    } else {
        format!(", {}", param_names.join(", "))
    };

    // 1. dk_<R>_row_hash
    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline uint64_t dk_{}_row_hash({}) {{",
        plane.name, hash_sig
    );
    out.push_str("    uint64_t h = dk_intern_hash_init();\n");
    let mut tmp_id = 0u32;
    for col in &phys_cols {
        emit_intern_hash_val(
            &col.ty,
            &format!("arg_{}", col.name),
            "    ",
            module,
            &mut tmp_id,
            out,
        );
    }
    out.push_str("    return h;\n");
    out.push_str("}\n\n");

    // 2. dk_<R>_row_eq
    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline bool dk_{}_row_eq(const DkRegion * restrict p, uint32_t slot{}) {{",
        plane.name, tail_decls
    );
    out.push_str("    (void)p;\n");
    out.push_str("    (void)slot;\n");
    for col in &phys_cols {
        let lhs = format!("dk_{}_get_{}(p, slot)", plane.name, col.name);
        let rhs = format!("arg_{}", col.name);
        emit_intern_eq_val(&col.ty, &lhs, &rhs, "    ", module, &mut tmp_id, out);
    }
    out.push_str("    return true;\n");
    out.push_str("}\n\n");

    // 3. dk_<R>_find
    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline DkId dk_{}_find(const DkRegion * restrict p{}) {{",
        plane.name, tail_decls
    );
    out.push_str("    if (!p || !p->intern_state) { return DK_ID_NONE; }\n");
    out.push_str(
        "    const DkRegionInternIndex *idx = (const DkRegionInternIndex *)p->intern_state;\n",
    );
    let _ = writeln!(
        out,
        "    uint64_t h = dk_{}_row_hash({});",
        plane.name, hash_call_args
    );
    out.push_str("    uint32_t pos = (uint32_t)h & idx->bucket_mask;\n");
    out.push_str("    for (uint32_t probe = 0u; probe < idx->bucket_cap; probe++) {\n");
    out.push_str(
        "        const DkRegionInternBucket *b = &idx->buckets[(pos + probe) & idx->bucket_mask];\n",
    );
    out.push_str("        if (!b->occupied) { return DK_ID_NONE; }\n");
    let _ = writeln!(
        out,
        "        if (b->hash == h && dk_{}_row_eq(p, b->slot{})) {{",
        plane.name, tail_call_args
    );
    out.push_str("            return dk_id_pack_monotonic(b->slot);\n");
    out.push_str("        }\n");
    out.push_str("    }\n");
    out.push_str("    return DK_ID_NONE;\n");
    out.push_str("}\n\n");

    // 4. dk_<R>_try_intern
    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline DkId dk_{}_try_intern(DkRegion * restrict p{}) {{",
        plane.name, tail_decls
    );
    out.push_str("    if (!p || !p->intern_state) { return DK_ID_NONE; }\n");
    out.push_str(
        "    const DkRegionInternIndex *idx = (const DkRegionInternIndex *)p->intern_state;\n",
    );
    let _ = writeln!(
        out,
        "    uint64_t h = dk_{}_row_hash({});",
        plane.name, hash_call_args
    );
    out.push_str("    uint32_t pos = (uint32_t)h & idx->bucket_mask;\n");
    out.push_str("    for (uint32_t probe = 0u; probe < idx->bucket_cap; probe++) {\n");
    out.push_str(
        "        const DkRegionInternBucket *b = &idx->buckets[(pos + probe) & idx->bucket_mask];\n",
    );
    out.push_str("        if (!b->occupied) { break; }\n");
    let _ = writeln!(
        out,
        "        if (b->hash == h && dk_{}_row_eq(p, b->slot{})) {{",
        plane.name, tail_call_args
    );
    out.push_str("            return dk_id_pack_monotonic(b->slot);\n");
    out.push_str("        }\n");
    out.push_str("    }\n");
    out.push_str("    DkId id = dk_region_try_spawn_monotonic(p);\n");
    out.push_str("    if (id == DK_ID_NONE) { return DK_ID_NONE; }\n");
    out.push_str("    uint32_t slot = dk_id_slot_monotonic(id);\n");
    for col in &phys_cols {
        let _ = writeln!(
            out,
            "    dk_{}_set_{}(p, slot, arg_{});",
            plane.name, col.name, col.name
        );
    }
    out.push_str("    dk_region_intern_insert_slot(p, h, slot);\n");
    out.push_str("    return id;\n");
    out.push_str("}\n\n");

    // 5. dk_<R>_intern
    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline DkId dk_{}_intern(DkRegion * restrict p{}) {{",
        plane.name, tail_decls
    );
    let _ = writeln!(
        out,
        "    return dk_spawn_or_trap(dk_{}_try_intern(p{}));",
        plane.name, tail_call_args
    );
    out.push_str("}\n\n");
}

/// Lowers `Stmt::Snapshot { region_expr, body }` (`M4`) with `#[inline(never)]` to keep
/// `emit_stmt`'s debug stack frame compact.
#[inline(never)]
pub(crate) fn emit_snapshot_stmt(
    stmt_id: StmtId,
    region_expr: ExprId,
    body: &[StmtId],
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) {
    let arena = &ctx.module.arena;
    let reg_u = unwrap_grouped_expr_arena(region_expr, arena);
    let region_var = match arena.expr(reg_u) {
        Expr::Ident(sym) => arena.text.resolve(*sym).to_string(),
        _ => String::new(),
    };
    let Some((plane, region_ptr_expr)) = ctx.region_ptr_expr(&region_var) else {
        let _ = writeln!(
            out,
            "{}/* unresolved snapshot target `{}` */",
            indent, region_var
        );
        emit_scoped_stmts(body, ctx, indent, out);
        return;
    };

    let phys_count = super::silicon_emit::physical_col_slot_count(plane);
    let all_phys_mask: u64 = if phys_count >= 64 {
        u64::MAX
    } else if phys_count == 0 {
        0u64
    } else {
        (1u64 << phys_count) - 1u64
    };
    let raw_mask = ctx
        .dir
        .snapshot_write_masks
        .get(&stmt_id)
        .copied()
        .unwrap_or(all_phys_mask);
    let write_mask = if (raw_mask & !all_phys_mask) != 0 {
        all_phys_mask
    } else {
        raw_mask & all_phys_mask
    };

    let snap_var = ctx.next_tmp("snap");
    let _ = writeln!(out, "{}{{", indent);
    let inner = format!("{}    ", indent);
    let _ = writeln!(out, "{}DkRegionSnapshot {} = {{0}};", inner, snap_var);
    let _ = writeln!(
        out,
        "{}dk_assert(dk_region_snapshot_begin({}, UINT64_C(0x{:x}), &{}), \"snapshot begin\");",
        inner, region_ptr_expr, write_mask, snap_var
    );

    let snap_mark = ctx.scope_mark();
    ctx.scope_cleanups
        .push(ScopeCleanup::SnapshotCommit(snap_var.clone()));
    ctx.active_snapshots.push((region_var, snap_var));

    emit_scoped_stmts(body, ctx, &inner, out);

    let body_terminates = stmt_body_terminates(body, &ctx.module.arena, ctx.dir);
    ctx.active_snapshots.pop();
    ctx.pop_scope(snap_mark, !body_terminates, &inner, out);
    let _ = writeln!(out, "{}}}", indent);
}

/// Matches `ChunkPool<R>.Init(max)` -> `(region_name, max_expr)`.
pub(crate) fn match_chunk_pool_init(
    expr_id: ExprId,
    ty: Option<&TypeRef>,
    arena: &AstArena,
) -> Option<(String, ExprId)> {
    let Expr::Call { callee, args } = arena.expr(unwrap_grouped_expr_arena(expr_id, arena)) else {
        return None;
    };
    if args.len() != 1 {
        return None;
    }
    let Expr::Field { base, field } = arena.expr(*callee) else {
        return None;
    };
    if arena.text.resolve(*field) != "Init" {
        return None;
    }
    match arena.expr(unwrap_grouped_expr_arena(*base, arena)) {
        Expr::GenericInst { name, type_args }
            if arena.text.resolve(*name) == "ChunkPool" && type_args.len() == 1 =>
        {
            Some((type_args[0].trim().to_string(), args[0]))
        }
        Expr::Ident(name) if arena.text.resolve(*name) == "ChunkPool" => {
            let reg = ty
                .and_then(|t| t.split_chunk_or_slice_region())
                .map(|(_, r)| r.to_string())
                .unwrap_or_default();
            Some((reg, args[0]))
        }
        _ => None,
    }
}

/// Matches `SliceBuilder<R>.Init(cap)` -> `(region_name, cap_expr)`.
pub(crate) fn match_slice_builder_init(
    expr_id: ExprId,
    ty: Option<&TypeRef>,
    arena: &AstArena,
) -> Option<(String, ExprId)> {
    let Expr::Call { callee, args } = arena.expr(unwrap_grouped_expr_arena(expr_id, arena)) else {
        return None;
    };
    if args.len() != 1 {
        return None;
    }
    let Expr::Field { base, field } = arena.expr(*callee) else {
        return None;
    };
    if arena.text.resolve(*field) != "Init" {
        return None;
    }
    match arena.expr(unwrap_grouped_expr_arena(*base, arena)) {
        Expr::GenericInst { name, type_args }
            if arena.text.resolve(*name) == "SliceBuilder" && type_args.len() == 1 =>
        {
            Some((type_args[0].trim().to_string(), args[0]))
        }
        Expr::Ident(name) if arena.text.resolve(*name) == "SliceBuilder" => {
            let reg = ty
                .and_then(|t| t.split_chunk_or_slice_region())
                .map(|(_, r)| r.to_string())
                .unwrap_or_default();
            Some((reg, args[0]))
        }
        _ => None,
    }
}

/// Matches `ChunkRange<R>.Empty()` -> `region_name`.
pub(crate) fn match_chunk_range_empty(expr_id: ExprId, arena: &AstArena) -> Option<String> {
    let Expr::Call { callee, args } = arena.expr(unwrap_grouped_expr_arena(expr_id, arena)) else {
        return None;
    };
    if !args.is_empty() {
        return None;
    }
    let Expr::Field { base, field } = arena.expr(*callee) else {
        return None;
    };
    if arena.text.resolve(*field) != "Empty" {
        return None;
    }
    match arena.expr(unwrap_grouped_expr_arena(*base, arena)) {
        Expr::GenericInst { name, type_args }
            if arena.text.resolve(*name) == "ChunkRange" && type_args.len() == 1 =>
        {
            Some(type_args[0].trim().to_string())
        }
        Expr::Ident(name) if arena.text.resolve(*name) == "ChunkRange" => Some(String::new()),
        _ => None,
    }
}

/// Lowers `using var pool = ChunkPool<R>.Init(max);` and `using var sb = SliceBuilder<R>.Init(cap);`.
#[inline(never)]
pub(crate) fn try_emit_m5_var_decl(
    is_using: bool,
    ty: Option<&TypeRef>,
    vname: &str,
    init: ExprId,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> bool {
    let arena = &ctx.module.arena;
    if let Some((reg_name, max_expr)) = match_chunk_pool_init(init, ty, arena) {
        hoist_switch_exprs(max_expr, None, ctx, indent, out);
        let max_c = emit_expr(max_expr, ctx);
        let _ = writeln!(out, "{}DkChunkPool {} = {{0}};", indent, vname);
        let _ = writeln!(
            out,
            "{}dk_assert(dk_chunk_pool_init(&{}, (uint32_t)({})), \"ChunkPool.Init\");",
            indent, vname, max_c
        );
        ctx.chunk_pool_vars
            .insert(vname.to_string(), (reg_name, false));
        ctx.ref_vars.remove(vname);
        if is_using {
            ctx.scope_cleanups
                .push(ScopeCleanup::FreeChunkPool(vname.to_string()));
        }
        return true;
    }
    if let Some((reg_name, cap_expr)) = match_slice_builder_init(init, ty, arena) {
        hoist_switch_exprs(cap_expr, None, ctx, indent, out);
        let cap_c = emit_expr(cap_expr, ctx);
        let _ = writeln!(out, "{}DkSliceBuilder {} = {{0}};", indent, vname);
        let _ = writeln!(
            out,
            "{}dk_assert(dk_slice_builder_init(&{}, (uint32_t)({})), \"SliceBuilder.Init\");",
            indent, vname, cap_c
        );
        ctx.slice_builder_vars
            .insert(vname.to_string(), (reg_name, false));
        ctx.ref_vars.remove(vname);
        if is_using {
            ctx.scope_cleanups
                .push(ScopeCleanup::FreeSliceBuilder(vname.to_string()));
        }
        return true;
    }
    false
}

/// Lowers `foreach (var id in pool.Iter(range))` and `foreach (var id in sb)` (`M5`).
/// Uses plain C loops (no macro) so commas/declarations inside `body`, `break`, and `continue`
/// all work cleanly in strict ISO C11.
#[inline(never)]
pub(crate) fn try_emit_m5_foreach(
    var_name: &str,
    region_expr: ExprId,
    body: &[StmtId],
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> bool {
    let arena = &ctx.module.arena;
    let inner_expr = unwrap_grouped_expr_arena(region_expr, arena);

    // Case 1: `foreach (var id in pool.Iter(range))`
    if let Expr::Call { callee, args } = arena.expr(inner_expr) {
        if args.len() == 1 {
            if let Expr::Field { base, field } = arena.expr(*callee) {
                if arena.text.resolve(*field) == "Iter" {
                    let base_u = unwrap_grouped_expr_arena(*base, arena);
                    if let Expr::Ident(pool_sym) = arena.expr(base_u) {
                        let pool_name = arena.text.resolve(*pool_sym);
                        if let Some((reg_name, pool_ptr)) = ctx.chunk_pool_ptr_expr(pool_name) {
                            let range_expr = args[0];
                            hoist_switch_exprs(range_expr, None, ctx, indent, out);
                            let range_c = emit_expr(range_expr, ctx);
                            let cp_var = ctx.next_tmp("cp");
                            let cr_var = ctx.next_tmp("cr");
                            let cnodes_var = ctx.next_tmp("cnodes");
                            let cid_var = ctx.next_tmp("cid");
                            let ci_var = ctx.next_tmp("ci");
                            let cnode_var = ctx.next_tmp("cnode");

                            let _ = writeln!(out, "{}{{", indent);
                            let blk = format!("{}    ", indent);
                            let loop_pad = format!("{}    ", blk);
                            let _ = writeln!(
                                out,
                                "{}const DkChunkPool *{} = {};",
                                blk, cp_var, pool_ptr
                            );
                            let _ = writeln!(out, "{}DkChunkRange {} = {};", blk, cr_var, range_c);
                            let _ = writeln!(
                                out,
                                "{}const DkChunkNode *{} = (const DkChunkNode *)dk_region_col_ptr(&{}->plane, 0u);",
                                blk, cnodes_var, cp_var
                            );
                            let _ = writeln!(out, "{}DkId {} = {}.head;", blk, cid_var, cr_var);
                            let _ = writeln!(out, "{}uint32_t {} = 0u;", blk, ci_var);
                            let _ = writeln!(out, "{}while ({} != DK_ID_NONE) {{", blk, cid_var);
                            let _ = writeln!(
                                out,
                                "{}const DkChunkNode *{} = &{}[dk_id_slot({})];",
                                loop_pad, cnode_var, cnodes_var, cid_var
                            );
                            let _ = writeln!(
                                out,
                                "{}if ({} >= {}->count) {{ {} = {}->next; {} = 0u; continue; }}",
                                loop_pad, ci_var, cnode_var, cid_var, cnode_var, ci_var
                            );
                            let _ = writeln!(
                                out,
                                "{}DK_MAYBE_UNUSED DkId {} = (DkId){}->items[{}++];",
                                loop_pad, var_name, cnode_var, ci_var
                            );

                            let saved_vars = ctx.var_c_types.clone();
                            let saved_opts = ctx.optional_vars.clone();
                            let saved_refs = ctx.ref_vars.clone();
                            let saved_handles = ctx.handle_var_regions.clone();
                            let saved_consts = ctx.const_env.clone();
                            let saved_const_types = ctx.const_types.clone();
                            ctx.var_c_types
                                .insert(var_name.to_string(), "DkId".to_string());
                            ctx.optional_vars.remove(var_name);
                            ctx.ref_vars.remove(var_name);
                            ctx.const_env.remove(var_name);
                            ctx.const_types.remove(var_name);
                            if !reg_name.is_empty() {
                                ctx.handle_var_regions
                                    .insert(var_name.to_string(), reg_name);
                            } else {
                                ctx.handle_var_regions.remove(var_name);
                            }

                            let loop_mark = ctx.scope_mark();
                            ctx.loop_marks.push(loop_mark);
                            emit_scoped_stmts(body, ctx, &loop_pad, out);
                            ctx.loop_marks.pop();

                            ctx.var_c_types = saved_vars;
                            ctx.optional_vars = saved_opts;
                            ctx.ref_vars = saved_refs;
                            ctx.handle_var_regions = saved_handles;
                            ctx.const_env = saved_consts;
                            ctx.const_types = saved_const_types;

                            let _ = writeln!(out, "{}}}", blk);
                            let _ = writeln!(out, "{}}}", indent);
                            return true;
                        }
                    }
                }
            }
        }
    }

    // Case 2: `foreach (var id in sb)` where `sb` is a `SliceBuilder<R>`
    if let Expr::Ident(sb_sym) = arena.expr(inner_expr) {
        let sb_name = arena.text.resolve(*sb_sym);
        if let Some((reg_name, sb_ptr)) = ctx.slice_builder_ptr_expr(sb_name) {
            let sb_tmp = ctx.next_tmp("sb");
            let si_tmp = ctx.next_tmp("si");
            let _ = writeln!(out, "{}{{", indent);
            let blk = format!("{}    ", indent);
            let loop_pad = format!("{}    ", blk);
            let _ = writeln!(out, "{}const DkSliceBuilder *{} = {};", blk, sb_tmp, sb_ptr);
            let _ = writeln!(
                out,
                "{0}for (uint32_t {1} = 0u; {1} < {2}->len; {1}++) {{",
                blk, si_tmp, sb_tmp
            );
            let _ = writeln!(
                out,
                "{}DK_MAYBE_UNUSED DkId {} = {}->items[{}];",
                loop_pad, var_name, sb_tmp, si_tmp
            );

            let saved_vars = ctx.var_c_types.clone();
            let saved_opts = ctx.optional_vars.clone();
            let saved_refs = ctx.ref_vars.clone();
            let saved_handles = ctx.handle_var_regions.clone();
            let saved_consts = ctx.const_env.clone();
            let saved_const_types = ctx.const_types.clone();
            ctx.var_c_types
                .insert(var_name.to_string(), "DkId".to_string());
            ctx.optional_vars.remove(var_name);
            ctx.ref_vars.remove(var_name);
            ctx.const_env.remove(var_name);
            ctx.const_types.remove(var_name);
            if !reg_name.is_empty() {
                ctx.handle_var_regions
                    .insert(var_name.to_string(), reg_name);
            } else {
                ctx.handle_var_regions.remove(var_name);
            }

            let loop_mark = ctx.scope_mark();
            ctx.loop_marks.push(loop_mark);
            emit_scoped_stmts(body, ctx, &loop_pad, out);
            ctx.loop_marks.pop();

            ctx.var_c_types = saved_vars;
            ctx.optional_vars = saved_opts;
            ctx.ref_vars = saved_refs;
            ctx.handle_var_regions = saved_handles;
            ctx.const_env = saved_consts;
            ctx.const_types = saved_const_types;

            let _ = writeln!(out, "{}}}", blk);
            let _ = writeln!(out, "{}}}", indent);
            return true;
        }
    }

    false
}

/// Emits a `DkChunkRange *` pointer expression for a `ref ChunkRange<R>` argument.
/// Supports local variables, `ref` parameters, struct fields, cursor columns (`e.Children`),
/// and direct-indexed region columns (`nodes[id].Children`).
pub(crate) fn emit_chunk_range_ptr_expr(arg: ExprId, ctx: &FnGenCtx<'_>) -> String {
    let arena = &ctx.module.arena;
    let inner = unwrap_grouped_expr_arena(arg, arena);

    if let Expr::Ident(sym) = arena.expr(inner) {
        let name = arena.text.resolve(*sym);
        if ctx.ref_vars.contains(name) {
            return name.to_string();
        }
        return format!("&{}", name);
    }

    if let Some((cursor, col)) = resolve_cursor_column(inner, ctx) {
        if let Some(ref sa_prefix) = cursor.stack_array_access {
            return format!("&({}col_{}[{}])", sa_prefix, col.name, cursor.slot_var);
        }
        if cursor.hoisted_foreach && cursor.hoisted_cols.contains(&col.name) {
            return format!("&(col_{}[{}])", col.name, cursor.slot_var);
        }
        let upper = cursor.plane.name.to_ascii_uppercase();
        let col_upper = col.name.to_ascii_uppercase();
        return format!(
            "&(((DkChunkRange *)dk_region_col_ptr({}, DK_{}_COL_{}))[{}])",
            cursor.region_ptr_expr, upper, col_upper, cursor.slot_var
        );
    }

    if let Some((plane, region_var, region_ptr_expr, id_expr, col_name)) =
        resolve_region_direct_index(inner, ctx)
    {
        let id_c = emit_expr(id_expr, ctx);
        if let Some(sa_prefix) = ctx.stack_array_access(&region_var) {
            return format!(
                "&({}col_{}[dk_id_slot_monotonic({})])",
                sa_prefix, col_name, id_c
            );
        }
        let upper = plane.name.to_ascii_uppercase();
        let col_upper = col_name.to_ascii_uppercase();
        let slot_fn = if is_linear_region(plane, ctx.module, ctx.library_mode) {
            "dk_id_slot_monotonic"
        } else {
            "dk_id_slot"
        };
        return format!(
            "&(((DkChunkRange *)dk_region_col_ptr({}, DK_{}_COL_{}))[{}({})])",
            region_ptr_expr, upper, col_upper, slot_fn, id_c
        );
    }

    format!("&({})", emit_expr(inner, ctx))
}

/// Lowers M5 method calls on `ChunkPool<R>`, `SliceBuilder<R>`, and `ChunkRange<R>.Empty()`.
pub(crate) fn try_emit_m5_call(
    callee: ExprId,
    args: &[ExprId],
    ctx: &FnGenCtx<'_>,
) -> Option<String> {
    let arena = &ctx.module.arena;
    let Expr::Field { base, field } = arena.expr(callee) else {
        return None;
    };
    let method = arena.text.resolve(*field);
    let base_u = unwrap_grouped_expr_arena(*base, arena);

    if method == "Empty" && args.is_empty() {
        let is_chunk_range = match arena.expr(base_u) {
            Expr::GenericInst { name, .. } | Expr::Ident(name) => {
                arena.text.resolve(*name) == "ChunkRange"
            }
            _ => false,
        };
        if is_chunk_range {
            return Some("((DkChunkRange){ DK_ID_NONE, DK_ID_NONE, 0u })".to_string());
        }
    }

    if let Expr::Ident(bsym) = arena.expr(base_u) {
        let bname = arena.text.resolve(*bsym);
        if let Some((_, pool_ptr)) = ctx.chunk_pool_ptr_expr(bname) {
            match method {
                "Push" if args.len() == 2 => {
                    return Some(format!(
                        "dk_chunk_push({}, {}, {})",
                        pool_ptr,
                        emit_chunk_range_ptr_expr(args[0], ctx),
                        emit_expr(args[1], ctx)
                    ));
                }
                "Get" if args.len() == 2 => {
                    return Some(format!(
                        "dk_chunk_get_opt({}, {}, (uint32_t)({}))",
                        pool_ptr,
                        emit_expr(args[0], ctx),
                        emit_expr(args[1], ctx)
                    ));
                }
                "Clear" if args.len() == 1 => {
                    return Some(format!(
                        "dk_chunk_clear({}, {})",
                        pool_ptr,
                        emit_chunk_range_ptr_expr(args[0], ctx)
                    ));
                }
                _ => {}
            }
        }
        if let Some((_, sb_ptr)) = ctx.slice_builder_ptr_expr(bname) {
            match method {
                "Push" if args.len() == 1 => {
                    return Some(format!(
                        "dk_slice_builder_push({}, {})",
                        sb_ptr,
                        emit_expr(args[0], ctx)
                    ));
                }
                "Get" if args.len() == 1 => {
                    return Some(format!(
                        "dk_slice_builder_get_opt({}, (uint32_t)({}))",
                        sb_ptr,
                        emit_expr(args[0], ctx)
                    ));
                }
                "Reset" if args.is_empty() => {
                    return Some(format!("dk_slice_builder_reset({})", sb_ptr));
                }
                "AsSliceRange" if args.len() <= 1 => {
                    let off_c = args
                        .first()
                        .map(|&a| emit_expr(a, ctx))
                        .unwrap_or_else(|| "0u".to_string());
                    return Some(format!(
                        "((DkSliceRange){{ (uint32_t)({}), ({})->len }})",
                        off_c, sb_ptr
                    ));
                }
                _ => {}
            }
        }
    }

    None
}

/// Lowers P2.6 region method calls:
/// - `M3`: `child.SweepOrphans(parent)`
/// - `M4`: `r.Rollback()`
/// - `M14`: `r.Intern(...)`, `r.TryIntern(...)`, `r.Find(...)`
/// - `M15`: `r.Sum(Col)`
/// - `M18`: `r.FreezeBase()`, `r.FlushDeltas()`, `r.DiscardDeltas()`, `r.DeltaCount()`
pub(crate) fn try_emit_p26_region_call(
    base_name: &str,
    plane: &DirRegion,
    ptr_expr: &str,
    method: &str,
    args: &[ExprId],
    ctx: &FnGenCtx<'_>,
) -> Option<String> {
    let arena = &ctx.module.arena;
    match method {
        "SweepOrphans" if args.len() == 1 => {
            let parent_u = unwrap_grouped_expr_arena(args[0], arena);
            if let Expr::Ident(psym) = arena.expr(parent_u) {
                let pname = arena.text.resolve(*psym);
                if let Some((parent_plane, parent_ptr)) = ctx.region_ptr_expr(pname) {
                    let fk_cols: Vec<&DirColumn> = plane
                        .physical_columns()
                        .filter(|c| c.cascade_from.as_deref() == Some(parent_plane.name.as_str()))
                        .collect();
                    if fk_cols.is_empty() {
                        return Some("0u".to_string());
                    }
                    if fk_cols.len() == 1 {
                        let upper = plane.name.to_ascii_uppercase();
                        let col_upper = fk_cols[0].name.to_ascii_uppercase();
                        return Some(format!(
                            "dk_region_cascade_sweep({}, (uint32_t)DK_{}_COL_{}, {})",
                            ptr_expr, upper, col_upper, parent_ptr
                        ));
                    }
                    return Some(format!(
                        "dk_{}_sweep_orphans_{}({}, {})",
                        plane.name, parent_plane.name, ptr_expr, parent_ptr
                    ));
                }
            }
            None
        }
        "Rollback" if args.is_empty() => {
            let snap_var = ctx
                .active_snapshots
                .iter()
                .rev()
                .find(|(r, _)| r == base_name)
                .map(|(_, s)| s.as_str())?;
            Some(format!(
                "dk_assert(dk_region_snapshot_restore(&{}), \"snapshot rollback\")",
                snap_var
            ))
        }
        "Intern" | "TryIntern" | "Find" if plane.is_interned => {
            let helper = match method {
                "Intern" => "intern",
                "TryIntern" => "try_intern",
                _ => "find",
            };
            let phys_cols: Vec<&DirColumn> = plane.physical_columns().collect();
            let mut call_args = vec![ptr_expr.to_string()];
            for (i, &a) in args.iter().enumerate() {
                if let Some(col) = phys_cols.get(i) {
                    call_args.push(emit_expr_as(a, &col.ty, ctx));
                } else {
                    call_args.push(emit_expr(a, ctx));
                }
            }
            Some(format!(
                "dk_{}_{}({})",
                plane.name,
                helper,
                call_args.join(", ")
            ))
        }
        "FreezeBase" if args.is_empty() => Some(format!(
            "dk_assert(dk_region_delta_freeze_base({}), \"FreezeBase\")",
            ptr_expr
        )),
        "FlushDeltas" if args.is_empty() => Some(format!("dk_region_delta_flush({})", ptr_expr)),
        "DiscardDeltas" if args.is_empty() => {
            Some(format!("dk_region_delta_discard({})", ptr_expr))
        }
        "DeltaCount" if args.is_empty() => Some(format!("dk_region_delta_count({})", ptr_expr)),
        "Sum" if args.len() == 1 => {
            let arg_u = unwrap_grouped_expr_arena(args[0], arena);
            if let Expr::Ident(col_sym) = arena.expr(arg_u) {
                let col_name = arena.text.resolve(*col_sym);
                if plane
                    .columns
                    .iter()
                    .any(|c| c.name == col_name && !c.is_ghost)
                {
                    if ctx.stack_array_access(base_name).is_some() {
                        return Some(format!(
                            "dk_stack_{}_sum_{}({})",
                            plane.name, col_name, ptr_expr
                        ));
                    }
                    return Some(format!("dk_{}_sum_{}({})", plane.name, col_name, ptr_expr));
                }
            }
            None
        }
        _ => None,
    }
}
