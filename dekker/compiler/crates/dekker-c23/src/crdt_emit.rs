#![forbid(unsafe_code)]

//! P2.9 Shard E (`dekker-c23`):
//! - `F22` CRDT `[Replicated]` Region `Merge` & Top-Level `lattice` Join Function Emission

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use dekker_dir::{DirColumn, DirModule, DirRegion};
use dekker_front::ast::{Expr, ExprId, FnBody, LatticeColSpec, Module, Stmt, StmtId, TypeRef};

use super::{
    c_type_of, emit_concrete_fn, emit_expr, unwrap_grouped_expr_arena, C23EmitOptions, FnGenCtx,
};

fn extract_lww_arg<'a>(spec: &'a LatticeColSpec, key_name: &str) -> Option<&'a str> {
    for arg in &spec.args {
        if arg.key.as_deref() == Some(key_name) {
            let v = arg.value.trim();
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    None
}

fn is_direct_ordered_c_scalar(ty: &TypeRef, module: &Module) -> bool {
    if ty.optional || ty.error_ty.is_some() {
        return false;
    }
    matches!(
        ty.name.as_str(),
        "u8" | "byte"
            | "char"
            | "u16"
            | "u32"
            | "u64"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "f32"
            | "f64"
            | "TextId"
            | "Id"
            | "ProvenId"
            | "OwnedId"
    ) || module.enums.iter().any(|e| e.name == ty.name)
}

pub(crate) fn emit_lattice_protos(
    _module: &Module,
    dir: &DirModule,
    options: &C23EmitOptions,
    out: &mut String,
) {
    // Note: `dekker-c23/src/lib.rs` already emits external-linkage forward prototypes for
    // `module.lattices`. Here we emit forward prototypes for `[Replicated]` region merge helpers.
    let linkage = if options.library_mode {
        ""
    } else {
        "DK_MAYBE_UNUSED static inline "
    };
    for plane in &dir.regions {
        if !plane.is_replicated {
            continue;
        }
        let _ = writeln!(
            out,
            "{}void dk_crdt_merge_{}(DkRegion * restrict dst, const DkRegion * restrict src);",
            linkage, plane.name
        );
    }
}

fn emit_slot_verbatim_copy(
    plane: &DirRegion,
    phys_cols: &[&DirColumn],
    indent: &str,
    out: &mut String,
) {
    if phys_cols.is_empty() {
        let _ = writeln!(out, "{indent}(void)dk_slot;");
        return;
    }
    for &col in phys_cols {
        let _ = writeln!(
            out,
            "{indent}dk_{0}_set_{1}(dst, dk_slot, dk_{0}_get_{1}(src, dk_slot));",
            plane.name, col.name
        );
    }
}

fn emit_slot_join_merge(
    plane: &DirRegion,
    phys_cols: &[&DirColumn],
    col_names: &BTreeSet<&str>,
    module: &Module,
    indent: &str,
    out: &mut String,
) {
    if phys_cols.is_empty() {
        let _ = writeln!(out, "{indent}(void)dk_slot;");
        return;
    }

    let _ = writeln!(out, "{indent}{{");
    let inner = format!("{indent}    ");

    // 1. Snapshot all pre-merge `dst` and `src` column values at `dk_slot` before writing
    //    anything back so multiple `LWW` columns sharing a `clock` / `replica` column
    //    compare against the unclobbered destination timestamp.
    for &col in phys_cols {
        let cty = c_type_of(&col.ty, module);
        let _ = writeln!(
            out,
            "{inner}{cty} dk_d_{1} = dk_{0}_get_{1}(dst, dk_slot);",
            plane.name, col.name
        );
        let _ = writeln!(
            out,
            "{inner}{cty} dk_s_{1} = dk_{0}_get_{1}(src, dk_slot);",
            plane.name, col.name
        );
        let _ = writeln!(out, "{inner}{cty} dk_n_{0} = dk_d_{0};", col.name);
        let _ = writeln!(out, "{inner}(void)dk_s_{0};", col.name);
    }

    // 2. Compute join-semilattice merged values for every column with `lattice_spec`.
    for &col in phys_cols {
        let Some(spec) = &col.lattice_spec else {
            continue;
        };
        let cty = c_type_of(&col.ty, module);
        let cname = col.name.as_str();
        match spec.kind.as_str() {
            "Max" | "GCounter" => {
                let _ = writeln!(
                    out,
                    "{inner}if (dk_s_{cname} > dk_n_{cname}) {{ dk_n_{cname} = dk_s_{cname}; }}"
                );
            }
            "Min" => {
                let _ = writeln!(
                    out,
                    "{inner}if (dk_s_{cname} < dk_n_{cname}) {{ dk_n_{cname} = dk_s_{cname}; }}"
                );
            }
            "BitOr" | "ORSet" | "OrSet" => {
                if !col.ty.optional && col.ty.error_ty.is_none() && col.ty.name == "bool" {
                    let _ = writeln!(
                        out,
                        "{inner}dk_n_{cname} = (bool)(dk_n_{cname} || dk_s_{cname});"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "{inner}dk_n_{cname} = ({cty})(dk_n_{cname} | dk_s_{cname});"
                    );
                }
            }
            "BitAnd" => {
                if !col.ty.optional && col.ty.error_ty.is_none() && col.ty.name == "bool" {
                    let _ = writeln!(
                        out,
                        "{inner}dk_n_{cname} = (bool)(dk_n_{cname} && dk_s_{cname});"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "{inner}dk_n_{cname} = ({cty})(dk_n_{cname} & dk_s_{cname});"
                    );
                }
            }
            "LWW" | "Lww" => {
                let Some(clk) = extract_lww_arg(spec, "clock").filter(|c| col_names.contains(c))
                else {
                    continue;
                };
                let rep_opt = extract_lww_arg(spec, "replica").filter(|r| col_names.contains(r));
                if let Some(rep) = rep_opt {
                    let _ = writeln!(
                        out,
                        "{inner}if ((dk_s_{clk} > dk_d_{clk}) || (dk_s_{clk} == dk_d_{clk} && dk_s_{rep} > dk_d_{rep})) {{"
                    );
                    let _ = writeln!(out, "{inner}    dk_n_{cname} = dk_s_{cname};");
                    let _ = writeln!(
                        out,
                        "{inner}    if ((dk_s_{clk} > dk_n_{clk}) || (dk_s_{clk} == dk_n_{clk} && dk_s_{rep} > dk_n_{rep})) {{"
                    );
                    let _ = writeln!(out, "{inner}        dk_n_{clk} = dk_s_{clk};");
                    let _ = writeln!(out, "{inner}        dk_n_{rep} = dk_s_{rep};");
                    let _ = writeln!(out, "{inner}    }}");
                    let _ = writeln!(out, "{inner}}}");
                } else {
                    let tie_expr = if !col.ty.optional
                        && col.ty.error_ty.is_none()
                        && col.ty.name == "bool"
                    {
                        format!("((int)dk_s_{cname} > (int)dk_d_{cname})")
                    } else if is_direct_ordered_c_scalar(&col.ty, module) {
                        format!("(dk_s_{cname} > dk_d_{cname})")
                    } else {
                        format!("(memcmp(&dk_s_{cname}, &dk_d_{cname}, sizeof(dk_d_{cname})) > 0)")
                    };
                    let _ = writeln!(
                        out,
                        "{inner}if ((dk_s_{clk} > dk_d_{clk}) || (dk_s_{clk} == dk_d_{clk} && {tie_expr})) {{"
                    );
                    let _ = writeln!(out, "{inner}    dk_n_{cname} = dk_s_{cname};");
                    let _ = writeln!(
                        out,
                        "{inner}    if (dk_s_{clk} > dk_n_{clk}) {{ dk_n_{clk} = dk_s_{clk}; }}"
                    );
                    let _ = writeln!(out, "{inner}}}");
                }
            }
            custom_fn => {
                let _ = writeln!(
                    out,
                    "{inner}dk_n_{cname} = dk_{custom_fn}(dk_n_{cname}, dk_s_{cname});"
                );
            }
        }
    }

    // 3. Write back all merged column values at `dk_slot`.
    for &col in phys_cols {
        let _ = writeln!(
            out,
            "{inner}dk_{0}_set_{1}(dst, dk_slot, dk_n_{1});",
            plane.name, col.name
        );
    }

    let _ = writeln!(out, "{indent}}}");
}

fn emit_replicated_merge_fn(
    plane: &DirRegion,
    module: &Module,
    options: &C23EmitOptions,
    out: &mut String,
) {
    let phys_cols: Vec<&DirColumn> = plane
        .physical_columns()
        .filter(|c| c.is_synthesized_grad_for.is_none())
        .collect();
    let col_names: BTreeSet<&str> = phys_cols.iter().map(|c| c.name.as_str()).collect();

    let linkage = if options.library_mode {
        ""
    } else {
        "DK_MAYBE_UNUSED static inline "
    };
    let _ = writeln!(
        out,
        "{}void dk_crdt_merge_{}(DkRegion * restrict dst, const DkRegion * restrict src) {{",
        linkage, plane.name
    );
    out.push_str(
        "    if (!dst || !src || dst == src || !dst->vm_base || !src->vm_base) { return; }\n",
    );

    // Fast dense path for linear (`[Monotonic]` / `[Static]` / `[Frame]`) regions (`0..live_count`).
    out.push_str("    if (dst->is_monotonic || dst->is_frame) {\n");
    out.push_str("        uint32_t dk_src_n = src->live_count;\n");
    out.push_str("        while (dk_src_n > dst->capacity && dst->is_resizable) {\n");
    out.push_str("            if (!dk_region_grow_linear(dst)) { break; }\n");
    out.push_str("        }\n");
    out.push_str(
        "        dk_assert(dk_src_n <= dst->capacity, \"crdt merge exceeds destination capacity\");\n",
    );
    out.push_str("        if (dk_src_n > dst->committed_slots) {\n");
    out.push_str(
        "            dk_assert(dk_region_commit_slots(dst, dk_src_n), \"crdt merge commit failed\");\n",
    );
    out.push_str("        }\n");
    out.push_str("        uint32_t dk_dst_n = dst->live_count;\n");
    out.push_str("        uint32_t dk_common = dk_dst_n < dk_src_n ? dk_dst_n : dk_src_n;\n");
    out.push_str("        for (uint32_t dk_slot = 0u; dk_slot < dk_common; dk_slot++) {\n");
    emit_slot_join_merge(plane, &phys_cols, &col_names, module, "            ", out);
    out.push_str("        }\n");
    out.push_str("        for (uint32_t dk_slot = dk_common; dk_slot < dk_src_n; dk_slot++) {\n");
    emit_slot_verbatim_copy(plane, &phys_cols, "            ", out);
    out.push_str("        }\n");
    out.push_str("        if (dk_src_n > dst->live_count) {\n");
    out.push_str("            dst->live_count = dk_src_n;\n");
    out.push_str("            uint32_t dk_hw = (dk_src_n + 63u) >> 6;\n");
    out.push_str(
        "            if (dk_hw > dst->high_water_word) { dst->high_water_word = dk_hw; }\n",
    );
    out.push_str("        }\n");
    out.push_str("        dk_region_persist_counts(dst);\n");
    out.push_str("        return;\n");
    out.push_str("    }\n");

    // General epoch-tracked / sparse `liveness`-bitset path.
    out.push_str("    for (uint32_t dk_w = 0u; dk_w < src->high_water_word; dk_w++) {\n");
    out.push_str("        uint64_t dk_src_bits = src->liveness[dk_w];\n");
    out.push_str("        if (dk_src_bits == 0ULL) { continue; }\n");
    out.push_str("        while (dk_w >= dst->liveness_words && dst->is_resizable) {\n");
    out.push_str("            if (!dk_region_grow_epoch_capacity(dst)) { break; }\n");
    out.push_str("        }\n");
    out.push_str(
        "        dk_assert(dk_w < dst->liveness_words, \"crdt merge exceeds destination liveness words\");\n",
    );
    out.push_str("        uint64_t dk_dst_bits = dst->liveness[dk_w];\n");
    out.push_str("        uint64_t dk_both = dk_src_bits & dk_dst_bits;\n");
    out.push_str("        while (dk_both != 0ULL) {\n");
    out.push_str("            uint32_t dk_b = dk_ctz64(dk_both);\n");
    out.push_str("            dk_both &= (dk_both - 1ULL);\n");
    out.push_str("            uint32_t dk_slot = (dk_w << 6) | dk_b;\n");
    emit_slot_join_merge(plane, &phys_cols, &col_names, module, "            ", out);
    out.push_str("        }\n");

    out.push_str("        uint64_t dk_only_src = dk_src_bits & ~dk_dst_bits;\n");
    out.push_str("        while (dk_only_src != 0ULL) {\n");
    out.push_str("            uint32_t dk_b = dk_ctz64(dk_only_src);\n");
    out.push_str("            dk_only_src &= (dk_only_src - 1ULL);\n");
    out.push_str("            uint32_t dk_slot = (dk_w << 6) | dk_b;\n");
    out.push_str("            while (dk_slot >= dst->capacity && dst->is_resizable) {\n");
    out.push_str("                if (!dk_region_grow_epoch_capacity(dst)) { break; }\n");
    out.push_str("            }\n");
    out.push_str(
        "            dk_assert(dk_slot < dst->capacity, \"crdt merge slot exceeds destination capacity\");\n",
    );
    out.push_str(
        "            dk_assert(((dst->retired[dk_w] >> dk_b) & 1ULL) == 0ULL, \"crdt merge into retired slot\");\n",
    );
    out.push_str("            if (dk_slot >= dst->committed_slots) {\n");
    out.push_str(
        "                dk_assert(dk_region_commit_slots(dst, dk_slot + 1u), \"crdt merge commit failed\");\n",
    );
    out.push_str("            }\n");
    out.push_str("            dst->liveness[dk_w] |= (1ULL << dk_b);\n");
    out.push_str("            if ((dst->liveness[dk_w] | dst->retired[dk_w]) == ~0ULL) {\n");
    out.push_str("                uint32_t dk_w1 = dk_w >> 6;\n");
    out.push_str("                uint32_t dk_b1 = dk_w & 63u;\n");
    out.push_str("                dst->summary_l1[dk_w1] &= ~(1ULL << dk_b1);\n");
    out.push_str("                if (dst->summary_l1[dk_w1] == 0ULL) {\n");
    out.push_str("                    dst->summary_l2[dk_w1 >> 6] &= ~(1ULL << (dk_w1 & 63u));\n");
    out.push_str("                }\n");
    out.push_str("            }\n");
    out.push_str(
        "            if (src->generations && dst->generations && src->generations[dk_slot] > dst->generations[dk_slot]) {\n",
    );
    out.push_str("                dst->generations[dk_slot] = src->generations[dk_slot];\n");
    out.push_str("            }\n");
    out.push_str("            dst->live_count++;\n");
    out.push_str("            if (dk_w + 1u > dst->high_water_word) {\n");
    out.push_str("                dst->high_water_word = dk_w + 1u;\n");
    out.push_str("            }\n");
    emit_slot_verbatim_copy(plane, &phys_cols, "            ", out);
    out.push_str("        }\n");
    out.push_str("    }\n");
    out.push_str("    dk_region_persist_counts(dst);\n");
    out.push_str("}\n\n");
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_lattice_and_merge_fns(
    module: &Module,
    dir: &DirModule,
    fn_ret_types: &BTreeMap<String, &TypeRef>,
    options: &C23EmitOptions,
    par_next_id: &mut u32,
    par_types: &mut String,
    par_protos: &mut String,
    par_helpers: &mut String,
    out: &mut String,
) {
    let empty_subst = BTreeMap::new();
    let empty_frozen = BTreeSet::new();
    for lat in &module.lattices {
        if matches!(lat.body, FnBody::Todo) {
            continue;
        }
        // Only export external C ABI linkage when compiling a library and the lattice is `pub`;
        // otherwise emit `DK_MAYBE_UNUSED static inline` matching forward prototypes.
        let lat_opts = C23EmitOptions {
            library_mode: options.library_mode && lat.is_pub,
            ..options.clone()
        };
        emit_concrete_fn(
            module,
            dir,
            lat,
            None,
            &empty_subst,
            &lat.name,
            fn_ret_types,
            &empty_frozen,
            &lat_opts,
            par_next_id,
            par_types,
            par_protos,
            par_helpers,
            out,
        );
    }

    for plane in &dir.regions {
        if plane.is_replicated {
            emit_replicated_merge_fn(plane, module, options, out);
        }
    }
}

fn resolve_region_ptr_arg<'a>(arg: ExprId, ctx: &FnGenCtx<'a>) -> Option<(&'a DirRegion, String)> {
    let arena = &ctx.module.arena;
    let mut inner = unwrap_grouped_expr_arena(arg, arena);
    while let Expr::Ref(sub) = arena.expr(inner) {
        inner = unwrap_grouped_expr_arena(*sub, arena);
    }
    if let Expr::Ident(sym) = arena.expr(inner) {
        let name = arena.text.resolve(*sym);
        return ctx.region_ptr_expr(name);
    }
    None
}

pub(crate) fn try_emit_crdt_stmt(
    stmt_id: StmtId,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> bool {
    let module = ctx.module;
    let arena = &module.arena;
    let Stmt::ExprStmt(eid) = arena.stmt(stmt_id) else {
        return false;
    };
    let inner = unwrap_grouped_expr_arena(*eid, arena);
    let Expr::Call { callee, args } = arena.expr(inner) else {
        return false;
    };
    let c_inner = unwrap_grouped_expr_arena(*callee, arena);
    match arena.expr(c_inner) {
        Expr::Field { base, field } => {
            let method = arena.text.resolve(*field);
            if matches!(method, "Merge" | "MergeFrom") && args.len() == 1 {
                let (Some((plane, dst_ptr)), arg0) = (resolve_region_ptr_arg(*base, ctx), args[0])
                else {
                    return false;
                };
                if !plane.is_replicated {
                    return false;
                }
                let reg_name = plane.name.clone();
                if let Some((_, src_ptr)) = resolve_region_ptr_arg(arg0, ctx) {
                    let _ = writeln!(
                        out,
                        "{indent}dk_crdt_merge_{reg_name}({dst_ptr}, {src_ptr});"
                    );
                } else {
                    let src_val = emit_expr(arg0, ctx);
                    let tmp = ctx.next_tmp("crdt_src");
                    let _ = writeln!(out, "{indent}{{");
                    let _ = writeln!(out, "{indent}    DkRegion {tmp} = {src_val};");
                    let _ = writeln!(
                        out,
                        "{indent}    dk_crdt_merge_{reg_name}({dst_ptr}, &{tmp});"
                    );
                    let _ = writeln!(out, "{indent}    dk_region_free(&{tmp});");
                    let _ = writeln!(out, "{indent}}}");
                }
                return true;
            }
        }
        Expr::Ident(sym) if arena.text.resolve(*sym) == "Merge" && args.len() == 2 => {
            if let (Some((dst_plane, dst_ptr)), Some((src_plane, src_ptr))) = (
                resolve_region_ptr_arg(args[0], ctx),
                resolve_region_ptr_arg(args[1], ctx),
            ) {
                if dst_plane.is_replicated && dst_plane.name == src_plane.name {
                    let _ = writeln!(
                        out,
                        "{indent}dk_crdt_merge_{}({dst_ptr}, {src_ptr});",
                        dst_plane.name
                    );
                    return true;
                }
            }
        }
        _ => {}
    }
    false
}

pub(crate) fn try_emit_crdt_region_call(
    _base_name: &str,
    plane: &DirRegion,
    ptr_expr: &str,
    method: &str,
    args: &[ExprId],
    ctx: &FnGenCtx<'_>,
) -> Option<String> {
    if !plane.is_replicated || !matches!(method, "Merge" | "MergeFrom") || args.len() != 1 {
        return None;
    }
    let src_ptr = resolve_region_ptr_arg(args[0], ctx)
        .map(|(_, p)| p)
        .unwrap_or_else(|| format!("&({})", emit_expr(args[0], ctx)));
    Some(format!(
        "dk_crdt_merge_{}({}, {})",
        plane.name, ptr_expr, src_ptr
    ))
}

pub(crate) fn try_emit_crdt_call(
    _expr_id: ExprId,
    callee: ExprId,
    args: &[ExprId],
    ctx: &FnGenCtx<'_>,
) -> Option<String> {
    let arena = &ctx.module.arena;
    let c_inner = unwrap_grouped_expr_arena(callee, arena);
    match arena.expr(c_inner) {
        Expr::Field { base, field } => {
            let method = arena.text.resolve(*field);
            if !matches!(method, "Merge" | "MergeFrom") || args.len() != 1 {
                return None;
            }
            let (plane, dst_ptr) = resolve_region_ptr_arg(*base, ctx)?;
            if !plane.is_replicated {
                return None;
            }
            let src_ptr = resolve_region_ptr_arg(args[0], ctx)
                .map(|(_, p)| p)
                .unwrap_or_else(|| format!("&({})", emit_expr(args[0], ctx)));
            Some(format!(
                "dk_crdt_merge_{}({}, {})",
                plane.name, dst_ptr, src_ptr
            ))
        }
        Expr::Ident(sym) => {
            if arena.text.resolve(*sym) != "Merge" || args.len() != 2 {
                return None;
            }
            let (dst_plane, dst_ptr) = resolve_region_ptr_arg(args[0], ctx)?;
            let (src_plane, src_ptr) = resolve_region_ptr_arg(args[1], ctx)?;
            if !dst_plane.is_replicated || dst_plane.name != src_plane.name {
                return None;
            }
            Some(format!(
                "dk_crdt_merge_{}({}, {})",
                dst_plane.name, dst_ptr, src_ptr
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{emit_c23, emit_c23_with_options, C23EmitOptions};
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    #[test]
    fn f22_emits_crdt_merge_helpers_shared_clock_lww_and_custom_lattice_calls() {
        let src = r#"
namespace Test.CrdtEmit;

pub lattice u64 MaxJoin(u64 a, u64 b) {
    if (a >= b) {
        return a;
    }
    return b;
}

lattice u64 PrivJoin(u64 a, u64 b) {
    return a | b;
}

[Replicated]
pub region ClusterState[64] {
    lattice(MaxJoin) u64 Score;
    lattice(PrivJoin) u64 PrivMask;
    lattice(GCounter) u64 Hits;
    lattice(Min) i32 MinRtt;
    lattice(ORSet) u32 Mask;
    lattice(BitAnd) bool Healthy;
    lattice(LWW, clock = Ts, replica = NodeId) u64 PayloadA;
    lattice(LWW, clock = Ts, replica = NodeId) u64 PayloadB;
    u64 Ts;
    u32 NodeId;
}

pub void Reconcile(ClusterState dst, in ClusterState src) {
    dst.Merge(src);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected errors:\n{}",
            diags.to_human("crdt_emit.dk")
        );

        let c_code = emit_c23(&module, &dir);
        assert!(
            c_code.contains(
                "DK_MAYBE_UNUSED static inline void dk_crdt_merge_ClusterState(DkRegion * restrict dst, const DkRegion * restrict src)"
            ),
            "missing dk_crdt_merge_ClusterState helper in:\n{c_code}"
        );
        assert!(
            c_code.contains(
                "DK_MAYBE_UNUSED static inline uint64_t dk_MaxJoin(uint64_t a, uint64_t b) {"
            ),
            "standalone mode must emit static inline dk_MaxJoin:\n{c_code}"
        );
        assert!(
            c_code.contains(
                "DK_MAYBE_UNUSED static inline uint64_t dk_PrivJoin(uint64_t a, uint64_t b) {"
            ),
            "standalone mode must emit static inline dk_PrivJoin:\n{c_code}"
        );
        assert!(
            c_code.contains("dk_n_Score = dk_MaxJoin(dk_n_Score, dk_s_Score);"),
            "missing custom lattice call in merge body:\n{c_code}"
        );
        assert!(
            c_code.contains(
                "if ((dk_s_Ts > dk_d_Ts) || (dk_s_Ts == dk_d_Ts && dk_s_NodeId > dk_d_NodeId))"
            ),
            "missing unclobbered LWW (clock, replica) comparison in merge body:\n{c_code}"
        );
        assert!(
            c_code.contains("dk_crdt_merge_ClusterState(dst, src);"),
            "missing dst.Merge(src) call lowering:\n{c_code}"
        );
        assert!(
            !c_code.contains("malloc("),
            "emitted C23 must be zero-malloc:\n{c_code}"
        );

        let lib_code = emit_c23_with_options(
            &module,
            &dir,
            &C23EmitOptions {
                library_mode: true,
                ..C23EmitOptions::default()
            },
        );
        assert!(
            lib_code.contains("\nuint64_t dk_MaxJoin(uint64_t a, uint64_t b) {"),
            "library mode must emit external linkage for pub lattice MaxJoin:\n{lib_code}"
        );
        assert!(
            lib_code.contains(
                "DK_MAYBE_UNUSED static inline uint64_t dk_PrivJoin(uint64_t a, uint64_t b) {"
            ),
            "library mode must keep private lattice PrivJoin static inline:\n{lib_code}"
        );
    }
}
