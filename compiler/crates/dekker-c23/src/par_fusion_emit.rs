#![forbid(unsafe_code)]

//! P2.9 Shard C (`dekker-c23`):
//! - `F2`/`U3` Cross-Function Polyhedral Fused Pipeline Waves (`DirPipeline.fused_wave_groups`)
//! - `F7` Zero-`malloc` Multi-Region `query |>` (`join`, `semi_join`, `where`, `map`, `group_by`, `sum`, `min`, `max`, `count`)

use std::collections::BTreeSet;
use std::fmt::Write;

use dekker_dir::fusion_query::{
    ExtraSemiJoinPlan, MultiRegionQueryPlan, QueryGroupStrategy, QueryJoinKind, QueryJoinPlan,
};
use dekker_dir::{DirModule, DirPipeline, DirRegion};
use dekker_front::ast::{
    AssignOp, AstArena, BinaryOp, Expr, ExprId, FnBody, Module, ParamDecl, PipelineDecl,
    QueryStage, Stmt, StmtId, TypeRef, UnaryOp,
};

use super::{
    c_scalar_type, c_type_arith_kind, c_type_of, collect_referenced_cols_stmts, emit_expr,
    emit_expr_as, emit_none_c, emit_scoped_stmts, emit_some_c, emit_stack_array_col_read,
    expr_is_optional, expr_needs_hoisting, hoist_switch_exprs, infer_expr_c_type, is_linear_region,
    resolve_c23_alias_type_ref, result_struct_name, silicon_emit, span_const_ptr_decl,
    type_ref_handle_region, unwrap_grouped_expr_arena, ArithKind, CursorBinding, FnGenCtx,
};

fn join_plan_uses_hash(plan: &QueryJoinPlan) -> bool {
    matches!(plan, QueryJoinPlan::HashEquiJoin { .. })
}

fn join_plan_needs_vm_slab(plan: &QueryJoinPlan, rhs_region_name: &str, dir: &DirModule) -> bool {
    if !matches!(plan, QueryJoinPlan::HashEquiJoin { .. }) {
        return false;
    }
    dir.region_index
        .get(rhs_region_name)
        .map(|&i| &dir.regions[i])
        .is_none_or(|r| r.is_resizable || r.capacity > 1024)
}

pub(crate) fn emit_module_helpers(_module: &Module, dir: &DirModule, out: &mut String) {
    let needs_simd_pragma = dir
        .pipelines
        .iter()
        .any(|p| !p.fused_wave_groups.is_empty());
    if needs_simd_pragma {
        out.push_str(
            "#ifndef DK_SIMD_LOOP_PRAGMA\n\
             #if defined(__clang__)\n\
             #define DK_SIMD_LOOP_PRAGMA _Pragma(\"clang loop vectorize(enable)\")\n\
             #elif defined(__GNUC__)\n\
             #define DK_SIMD_LOOP_PRAGMA _Pragma(\"GCC ivdep\")\n\
             #elif defined(_MSC_VER)\n\
             #define DK_SIMD_LOOP_PRAGMA __pragma(loop(ivdep))\n\
             #else\n\
             #define DK_SIMD_LOOP_PRAGMA\n\
             #endif\n\
             #endif\n\n",
        );
    }

    let needs_query_hash = dir.multi_query_plans.values().any(|plan| {
        matches!(
            plan.group_strategy,
            QueryGroupStrategy::OpenAddressing { .. }
        ) || join_plan_uses_hash(&plan.join_plan)
            || plan
                .pre_semi_joins
                .iter()
                .any(|s| join_plan_uses_hash(&s.join_plan))
            || plan
                .post_semi_joins
                .iter()
                .any(|s| join_plan_uses_hash(&s.join_plan))
    });
    if needs_query_hash {
        out.push_str(
            "DK_MAYBE_UNUSED static inline uint32_t dk_query_hash_u64(uint64_t k) {\n\
             \x20   k ^= k >> 33;\n\
             \x20   k *= UINT64_C(0xff51afd7ed558ccd);\n\
             \x20   k ^= k >> 33;\n\
             \x20   k *= UINT64_C(0xc4ceb9fe1a85ec53);\n\
             \x20   k ^= k >> 33;\n\
             \x20   return (uint32_t)k;\n\
             }\n\n",
        );
    }

    let needs_vm_slab = dir.multi_query_plans.values().any(|plan| {
        matches!(
            plan.group_strategy,
            QueryGroupStrategy::OpenAddressing {
                use_vm_slab: true,
                ..
            }
        ) || plan
            .joined_region
            .as_deref()
            .is_some_and(|r| join_plan_needs_vm_slab(&plan.join_plan, r, dir))
            || plan
                .pre_semi_joins
                .iter()
                .any(|s| join_plan_needs_vm_slab(&s.join_plan, &s.rhs_region, dir))
            || plan
                .post_semi_joins
                .iter()
                .any(|s| join_plan_needs_vm_slab(&s.join_plan, &s.rhs_region, dir))
    });
    if needs_vm_slab {
        out.push_str(
            "DK_MAYBE_UNUSED static inline uint32_t dk_query_next_pow2_u32(uint32_t n) {\n\
             \x20   uint32_t p = 16u;\n\
             \x20   while (p < n && p < (1u << 30)) {\n\
             \x20       p <<= 1;\n\
             \x20   }\n\
             \x20   return p;\n\
             }\n\
             DK_MAYBE_UNUSED static inline size_t dk_query_align64(size_t n) {\n\
             \x20   return (n + (size_t)63u) & ~(size_t)63u;\n\
             }\n\
             DK_MAYBE_UNUSED static inline size_t dk_query_align_page(size_t n) {\n\
             \x20   size_t g = dk_os_page_granularity();\n\
             \x20   return (n + (g - (size_t)1u)) & ~(g - (size_t)1u);\n\
             }\n\n",
        );
    }
}

// ============================================================================
// `F2` / `U3` Polyhedral Fused Pipeline Wave Codegen
// ============================================================================

struct FusedStageDesc<'a> {
    cursor_var: String,
    body: &'a [StmtId],
    extra_params: Vec<(&'a ParamDecl, ExprId)>,
}

fn collect_active_stmts(
    stmts: &[StmtId],
    arena: &AstArena,
    dir: &DirModule,
    out: &mut Vec<StmtId>,
) {
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) || matches!(arena.stmt(sid), Stmt::GhostBlock(_)) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::If {
                then_body,
                else_body,
                ..
            } if arena.comptime_if_stmts.contains(&sid) => {
                let branch = dir.comptime_branches.get(&sid).copied().unwrap_or(false);
                let chosen = if branch { then_body } else { else_body };
                collect_active_stmts(chosen, arena, dir, out);
            }
            _ => out.push(sid),
        }
    }
}

fn expr_is_float_valued(
    expr_id: ExprId,
    arena: &AstArena,
    cursor_var: &str,
    plane: &DirRegion,
    param_float_names: &BTreeSet<String>,
    dir: &DirModule,
) -> bool {
    if dir.expr_types.get(&expr_id).is_some_and(|ty| {
        matches!(ty.name.as_str(), "f32" | "f64") && !ty.optional && ty.error_ty.is_none()
    }) {
        return true;
    }
    let u = unwrap_grouped_expr_arena(expr_id, arena);
    match arena.expr(u) {
        Expr::FloatLit(_) => true,
        Expr::Ident(sym) => param_float_names.contains(arena.text.resolve(*sym)),
        Expr::Field { base, field } => {
            let bu = unwrap_grouped_expr_arena(*base, arena);
            let col_name = arena.text.resolve(*field);
            matches!(arena.expr(bu), Expr::Ident(bsym) if arena.text.resolve(*bsym) == cursor_var)
                && plane
                    .columns
                    .iter()
                    .any(|c| c.name == col_name && matches!(c.ty.name.as_str(), "f32" | "f64"))
        }
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => expr_is_float_valued(*rhs, arena, cursor_var, plane, param_float_names, dir),
        Expr::Binary {
            op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div,
            lhs,
            rhs,
        } => {
            expr_is_float_valued(*lhs, arena, cursor_var, plane, param_float_names, dir)
                || expr_is_float_valued(*rhs, arena, cursor_var, plane, param_float_names, dir)
        }
        _ => false,
    }
}

/// Returns `true` if `expr_id` lowers to strictly trap-free, branchless C operations
/// (guaranteeing Clang `#pragma clang loop vectorize(enable)` never triggers `-Wpass-failed`
/// due to `abort()` calls inside checked integer overflow/division helpers).
fn expr_is_simd_trap_free(
    expr_id: ExprId,
    arena: &AstArena,
    cursor_var: &str,
    plane: &DirRegion,
    hoisted_cols: &BTreeSet<String>,
    param_float_names: &BTreeSet<String>,
    dir: &DirModule,
) -> bool {
    match arena.expr(expr_id) {
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::Ident(_) => true,
        Expr::Grouped(inner) => expr_is_simd_trap_free(
            *inner,
            arena,
            cursor_var,
            plane,
            hoisted_cols,
            param_float_names,
            dir,
        ),
        Expr::Unary { op, rhs } => {
            let ok_op = match op {
                UnaryOp::Not => true,
                UnaryOp::Neg => {
                    expr_is_float_valued(*rhs, arena, cursor_var, plane, param_float_names, dir)
                }
            };
            ok_op
                && expr_is_simd_trap_free(
                    *rhs,
                    arena,
                    cursor_var,
                    plane,
                    hoisted_cols,
                    param_float_names,
                    dir,
                )
        }
        Expr::Field { base, field } => {
            let bu = unwrap_grouped_expr_arena(*base, arena);
            let col_name = arena.text.resolve(*field);
            matches!(arena.expr(bu), Expr::Ident(bsym) if arena.text.resolve(*bsym) == cursor_var)
                && hoisted_cols.contains(col_name)
                && plane
                    .columns
                    .iter()
                    .any(|c| c.name == col_name && !c.is_tmr)
        }
        Expr::Binary { op, lhs, rhs } => {
            let operands_ok = expr_is_simd_trap_free(
                *lhs,
                arena,
                cursor_var,
                plane,
                hoisted_cols,
                param_float_names,
                dir,
            ) && expr_is_simd_trap_free(
                *rhs,
                arena,
                cursor_var,
                plane,
                hoisted_cols,
                param_float_names,
                dir,
            );
            if !operands_ok {
                return false;
            }
            match op {
                BinaryOp::AddWrap
                | BinaryOp::SubWrap
                | BinaryOp::MulWrap
                | BinaryOp::AddSat
                | BinaryOp::SubSat
                | BinaryOp::MulSat
                | BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::Eq
                | BinaryOp::Ne
                | BinaryOp::Lt
                | BinaryOp::Le
                | BinaryOp::Gt
                | BinaryOp::Ge => true,
                BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => {
                    expr_is_float_valued(*lhs, arena, cursor_var, plane, param_float_names, dir)
                        || expr_is_float_valued(
                            *rhs,
                            arena,
                            cursor_var,
                            plane,
                            param_float_names,
                            dir,
                        )
                }
                _ => false,
            }
        }
        _ => false,
    }
}

fn stage_is_simd_pure(
    stage: &FusedStageDesc<'_>,
    arena: &AstArena,
    plane: &DirRegion,
    hoisted_cols: &BTreeSet<String>,
    dir: &DirModule,
) -> bool {
    let mut float_names: BTreeSet<String> = stage
        .extra_params
        .iter()
        .filter(|(p, _)| matches!(p.ty.name.as_str(), "f32" | "f64"))
        .map(|(p, _)| p.name.clone())
        .collect();
    let mut active = Vec::new();
    collect_active_stmts(stage.body, arena, dir, &mut active);
    for sid in active {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl {
                is_using: false,
                ty,
                name,
                init,
            } => {
                if !expr_is_simd_trap_free(
                    *init,
                    arena,
                    &stage.cursor_var,
                    plane,
                    hoisted_cols,
                    &float_names,
                    dir,
                ) {
                    return false;
                }
                let is_flt = ty
                    .as_ref()
                    .is_some_and(|t| matches!(t.name.as_str(), "f32" | "f64"))
                    || expr_is_float_valued(
                        *init,
                        arena,
                        &stage.cursor_var,
                        plane,
                        &float_names,
                        dir,
                    );
                if is_flt {
                    float_names.insert(arena.text.resolve(*name).to_string());
                }
            }
            Stmt::Assign { target, op, value } => {
                if !expr_is_simd_trap_free(
                    *target,
                    arena,
                    &stage.cursor_var,
                    plane,
                    hoisted_cols,
                    &float_names,
                    dir,
                ) || !expr_is_simd_trap_free(
                    *value,
                    arena,
                    &stage.cursor_var,
                    plane,
                    hoisted_cols,
                    &float_names,
                    dir,
                ) {
                    return false;
                }
                if !matches!(op, AssignOp::Assign)
                    && !expr_is_float_valued(
                        *target,
                        arena,
                        &stage.cursor_var,
                        plane,
                        &float_names,
                        dir,
                    )
                {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

pub(crate) fn try_emit_fused_wave_at<'a>(
    pipe: &DirPipeline,
    _p_ast: &PipelineDecl,
    wave_idx: usize,
    ctx: &mut FnGenCtx<'a>,
    indent: &str,
    out: &mut String,
) -> Option<usize> {
    let fg = pipe
        .fused_wave_groups
        .iter()
        .find(|g| g.start_wave == wave_idx)?;
    let (plane, region_ptr_expr) = ctx.region_ptr_expr(&fg.pipeline_region_param)?;
    let sa_access = ctx.stack_array_access(&fg.pipeline_region_param);

    let module = ctx.module;
    let arena = &module.arena;

    let mut stages: Vec<FusedStageDesc<'_>> = Vec::with_capacity(fg.stage_calls.len());
    let mut all_used_cols: BTreeSet<String> = BTreeSet::new();
    for &call_expr_id in &fg.stage_calls {
        let Expr::Call { callee, args } = arena.expr(call_expr_id) else {
            return None;
        };
        let Expr::Ident(fn_sym) = arena.expr(unwrap_grouped_expr_arena(*callee, arena)) else {
            return None;
        };
        let fn_name = arena.text.resolve(*fn_sym);
        let &fn_idx = ctx.dir.fn_index.get(fn_name)?;
        let dfn = &ctx.dir.functions[fn_idx];
        let f_ast = module.functions.get(dfn.ast_index)?;
        let FnBody::Block(raw_stmts) = &f_ast.body else {
            return None;
        };
        if f_ast.params.len() != args.len() {
            return None;
        }
        let mut active = Vec::new();
        collect_active_stmts(raw_stmts, arena, ctx.dir, &mut active);
        if active.len() != 1 {
            return None;
        }
        let Stmt::Foreach {
            var,
            region_expr,
            body,
            ..
        } = arena.stmt(active[0])
        else {
            return None;
        };
        let Expr::Ident(fn_r_sym) = arena.expr(unwrap_grouped_expr_arena(*region_expr, arena))
        else {
            return None;
        };
        let fn_r_name = arena.text.resolve(*fn_r_sym);
        let cursor_var = arena.text.resolve(*var).to_string();

        let mut extra_params = Vec::new();
        for (p, &a) in f_ast.params.iter().zip(args.iter()) {
            if p.name != fn_r_name {
                extra_params.push((p, a));
            }
        }
        collect_referenced_cols_stmts(body, arena, &cursor_var, &mut all_used_cols);
        stages.push(FusedStageDesc {
            cursor_var,
            body: body.as_slice(),
            extra_params,
        });
    }

    let _ = writeln!(
        out,
        "{}/* F2/U3 polyhedral fused pipeline pass: waves {}..={} on {} */",
        indent, fg.start_wave, fg.end_wave, fg.pipeline_region_param
    );
    let _ = writeln!(out, "{}{{", indent);
    let blk_indent = format!("{}    ", indent);

    // 1. Bind scalar/value call arguments ONCE before the fused loop into unique const locals.
    let mut stage_arg_temps: Vec<Vec<(String, TypeRef, String)>> = Vec::with_capacity(stages.len());
    for (s_idx, st) in stages.iter().enumerate() {
        let mut bound = Vec::with_capacity(st.extra_params.len());
        for (p_idx, &(param, arg_expr)) in st.extra_params.iter().enumerate() {
            hoist_switch_exprs(arg_expr, Some(&param.ty), ctx, &blk_indent, out);
            let cty = c_type_of(&param.ty, ctx.module);
            let arg_c = emit_expr_as(arg_expr, &param.ty, ctx);
            let tmp = ctx.next_tmp(&format!("farg_s{}_p{}", s_idx, p_idx));
            let _ = writeln!(
                out,
                "{}DK_MAYBE_UNUSED const {} {} = ({});",
                blk_indent, cty, tmp, arg_c
            );
            bound.push((param.name.clone(), param.ty.clone(), tmp));
        }
        stage_arg_temps.push(bound);
    }

    // 2. Bind target region pointer into a unique local (preventing stage param shadowing) & hoist column pointers.
    let region_is_const = ctx.const_regions.contains(&fg.pipeline_region_param);
    let freg_ptr = if sa_access.is_some() {
        region_ptr_expr.clone()
    } else {
        let rvar = ctx.next_tmp("freg");
        let rqual = if region_is_const {
            "const DkRegion * restrict"
        } else {
            "DkRegion * restrict"
        };
        let _ = writeln!(
            out,
            "{}DK_MAYBE_UNUSED {} {} = {};",
            blk_indent, rqual, rvar, region_ptr_expr
        );
        rvar
    };

    let upper = plane.name.to_ascii_uppercase();
    let hoist_cols = sa_access.is_none() && !plane.is_append_delta;
    let mut hoisted_cols = BTreeSet::new();
    if hoist_cols {
        for col in plane.physical_columns() {
            if !all_used_cols.contains(&col.name)
                || !silicon_emit::col_supports_raw_hoist(plane, col)
            {
                continue;
            }
            hoisted_cols.insert(col.name.clone());
            let col_upper = col.name.to_ascii_uppercase();
            if col.is_tmr {
                let bank_ty = if matches!(col.ty.name.as_str(), "u64" | "i64") {
                    "uint64_t"
                } else {
                    "uint32_t"
                };
                for (b_idx, suffix) in [(0u32, "a"), (1u32, "b"), (2u32, "c")] {
                    if region_is_const {
                        let _ = writeln!(
                            out,
                            "{}const {} * restrict col_{}_{} = (const {} *)dk_region_tmr_bank({}, DK_{}_COL_{}, {}u);",
                            blk_indent, bank_ty, col.name, suffix, bank_ty, freg_ptr, upper, col_upper, b_idx
                        );
                    } else {
                        let _ = writeln!(
                            out,
                            "{}{} * restrict col_{}_{} = ({} *)dk_region_tmr_bank({}, DK_{}_COL_{}, {}u);",
                            blk_indent, bank_ty, col.name, suffix, bank_ty, freg_ptr, upper, col_upper, b_idx
                        );
                    }
                }
            } else {
                let cty = c_type_of(&col.ty, ctx.module);
                if region_is_const {
                    let const_ptr = span_const_ptr_decl(&cty);
                    let _ = writeln!(
                        out,
                        "{}{} restrict col_{} = ({})dk_region_col_ptr({}, DK_{}_COL_{});",
                        blk_indent,
                        const_ptr.trim_end(),
                        col.name,
                        const_ptr.trim_end(),
                        freg_ptr,
                        upper,
                        col_upper
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "{}{} * restrict col_{} = ({} *)dk_region_col_ptr({}, DK_{}_COL_{});",
                        blk_indent, cty, col.name, cty, freg_ptr, upper, col_upper
                    );
                }
            }
        }
    }

    let simd_pure = sa_access.is_none()
        && !hoisted_cols.is_empty()
        && all_used_cols.iter().all(|c| hoisted_cols.contains(c))
        && stages
            .iter()
            .all(|st| stage_is_simd_pure(st, arena, plane, &hoisted_cols, ctx.dir));

    let emit_all_stages = |slot_pad: &str, ctx: &mut FnGenCtx<'a>, buf: &mut String| {
        let _ = writeln!(buf, "{}(void)dk_slot;", slot_pad);
        for (st, arg_temps) in stages.iter().zip(stage_arg_temps.iter()) {
            let _ = writeln!(buf, "{}{{", slot_pad);
            let st_pad = format!("{}    ", slot_pad);

            let saved_var_c_types = ctx.var_c_types.clone();
            let saved_optional_vars = ctx.optional_vars.clone();
            let saved_ref_vars = ctx.ref_vars.clone();
            let saved_const_env = ctx.const_env.clone();
            let saved_const_types = ctx.const_types.clone();
            let saved_handle_regions = ctx.handle_var_regions.clone();
            let saved_stream_cols = ctx.fn_stream_write_cols;
            ctx.fn_stream_write_cols = None;

            for (pname, pty, tmp_name) in arg_temps {
                let cty = c_type_of(pty, ctx.module);
                let _ = writeln!(
                    buf,
                    "{}DK_MAYBE_UNUSED const {} {} = {};",
                    st_pad, cty, pname, tmp_name
                );
                ctx.var_c_types.insert(pname.clone(), cty);
                ctx.ref_vars.remove(pname);
                ctx.const_env.remove(pname);
                ctx.const_types.remove(pname);
                if pty.optional && pty.error_ty.is_none() {
                    ctx.optional_vars.insert(pname.clone());
                } else {
                    ctx.optional_vars.remove(pname);
                }
                if let Some(reg) = type_ref_handle_region(pty) {
                    ctx.handle_var_regions
                        .insert(pname.clone(), reg.to_string());
                } else {
                    ctx.handle_var_regions.remove(pname);
                }
            }

            let binding = CursorBinding {
                plane,
                region_ptr_expr: freg_ptr.clone(),
                slot_var: "dk_slot".to_string(),
                hoisted_foreach: !hoisted_cols.is_empty(),
                hoisted_cols: hoisted_cols.clone(),
                stream_write_cols: BTreeSet::new(),
                stack_array_access: sa_access.clone(),
            };
            let prev_cursor = ctx.cursors.insert(st.cursor_var.clone(), binding);
            let loop_mark = ctx.scope_mark();
            ctx.loop_marks.push(loop_mark);
            emit_scoped_stmts(st.body, ctx, &st_pad, buf);
            ctx.loop_marks.pop();
            if let Some(old) = prev_cursor {
                ctx.cursors.insert(st.cursor_var.clone(), old);
            } else {
                ctx.cursors.remove(&st.cursor_var);
            }

            ctx.fn_stream_write_cols = saved_stream_cols;
            ctx.var_c_types = saved_var_c_types;
            ctx.optional_vars = saved_optional_vars;
            ctx.ref_vars = saved_ref_vars;
            ctx.const_env = saved_const_env;
            ctx.const_types = saved_const_types;
            ctx.handle_var_regions = saved_handle_regions;

            let _ = writeln!(buf, "{}}}", slot_pad);
        }
    };

    // 3. Emit one single cache-resident 64-slot word pass over live slots `dk_slot`.
    let linear = sa_access.is_some() || is_linear_region(plane, ctx.module, ctx.library_mode);
    if let Some(ref sa_prefix) = sa_access {
        let _ = writeln!(
            out,
            "{}for (uint32_t dk_slot = 0u; dk_slot < {}live_count; dk_slot++) {{",
            blk_indent, sa_prefix
        );
        let body_pad = format!("{}    ", blk_indent);
        emit_all_stages(&body_pad, ctx, out);
        let _ = writeln!(out, "{}}}", blk_indent);
    } else if linear {
        let n_var = ctx.next_tmp("fused_n");
        let _ = writeln!(
            out,
            "{}const uint32_t {} = {}->live_count;",
            blk_indent, n_var, freg_ptr
        );
        if simd_pure {
            let _ = writeln!(out, "{}DK_SIMD_LOOP_PRAGMA", blk_indent);
        }
        let _ = writeln!(
            out,
            "{}for (uint32_t dk_slot = 0u; dk_slot < {}; dk_slot++) {{",
            blk_indent, n_var
        );
        let body_pad = format!("{}    ", blk_indent);
        emit_all_stages(&body_pad, ctx, out);
        let _ = writeln!(out, "{}}}", blk_indent);
    } else {
        let liv_var = ctx.next_tmp("fliv");
        let hw_var = ctx.next_tmp("fhw");
        let w_var = ctx.next_tmp("fw");
        let word_var = ctx.next_tmp("fword");
        let base_var = ctx.next_tmp("fbase");
        let _ = writeln!(
            out,
            "{}const uint64_t * DK_RESTRICT {} = {}->liveness;",
            blk_indent, liv_var, freg_ptr
        );
        let _ = writeln!(
            out,
            "{}const uint32_t {} = {}->high_water_word;",
            blk_indent, hw_var, freg_ptr
        );
        let _ = writeln!(
            out,
            "{0}for (uint32_t {1} = 0u; {1} < {2}; {1}++) {{",
            blk_indent, w_var, hw_var
        );
        let _ = writeln!(
            out,
            "{}    uint64_t {} = {}[{}];",
            blk_indent, word_var, liv_var, w_var
        );
        let _ = writeln!(
            out,
            "{}    if ({} == 0ULL) {{ continue; }}",
            blk_indent, word_var
        );
        let _ = writeln!(
            out,
            "{}    const uint32_t {} = {} << 6;",
            blk_indent, base_var, w_var
        );
        let _ = writeln!(out, "{}    if ({} == ~0ULL) {{", blk_indent, word_var);
        if simd_pure {
            let _ = writeln!(out, "{}        DK_SIMD_LOOP_PRAGMA", blk_indent);
        }
        let _ = writeln!(
            out,
            "{}        for (uint32_t dk_fi = 0u; dk_fi < 64u; dk_fi++) {{",
            blk_indent
        );
        let _ = writeln!(
            out,
            "{}            const uint32_t dk_slot = {} + dk_fi;",
            blk_indent, base_var
        );
        let dense_pad = format!("{}            ", blk_indent);
        emit_all_stages(&dense_pad, ctx, out);
        let _ = writeln!(out, "{}        }}", blk_indent);
        let _ = writeln!(out, "{}    }} else {{", blk_indent);
        let _ = writeln!(out, "{}        while ({} != 0ULL) {{", blk_indent, word_var);
        let _ = writeln!(
            out,
            "{}            const uint32_t dk_fbit = dk_ctz64({});",
            blk_indent, word_var
        );
        let _ = writeln!(
            out,
            "{0}            {1} &= ({1} - 1ULL);",
            blk_indent, word_var
        );
        let _ = writeln!(
            out,
            "{}            const uint32_t dk_slot = {} + dk_fbit;",
            blk_indent, base_var
        );
        let sparse_pad = format!("{}            ", blk_indent);
        emit_all_stages(&sparse_pad, ctx, out);
        let _ = writeln!(out, "{}        }}", blk_indent);
        let _ = writeln!(out, "{}    }}", blk_indent);
        let _ = writeln!(out, "{}}}", blk_indent);
    }

    let _ = writeln!(out, "{}}}", indent);
    Some(fg.end_wave)
}

// ============================================================================
// `F7` Zero-`malloc` Multi-Region Query Lowering
// ============================================================================

pub(crate) fn expr_needs_multi_query_hoist(
    expr_id: ExprId,
    _arena: &AstArena,
    dir: &DirModule,
) -> bool {
    dir.multi_query_plans.contains_key(&expr_id)
}

pub(crate) fn try_emit_multi_query_expr(expr_id: ExprId, ctx: &FnGenCtx<'_>) -> Option<String> {
    ctx.hoisted_exprs.get(&expr_id).cloned()
}

fn find_parent_coalesce(query_expr_id: ExprId, arena: &AstArena) -> Option<(ExprId, ExprId)> {
    for (idx, expr) in arena.exprs.iter().enumerate() {
        match expr {
            Expr::Binary {
                op: BinaryOp::Coalesce,
                lhs,
                rhs,
            } if unwrap_grouped_expr_arena(*lhs, arena) == query_expr_id => {
                return Some((ExprId(idx as u32), *rhs));
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn try_hoist_multi_query_expr(
    expr_id: ExprId,
    expected_ty: Option<&TypeRef>,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> bool {
    let Some(plan) = ctx.dir.multi_query_plans.get(&expr_id).cloned() else {
        return false;
    };
    let tmp_var = ctx.next_tmp("mq");
    let Some(spec) = emit_multi_query_body(
        expr_id,
        &plan,
        MultiQuerySink::HoistVar {
            var_name: &tmp_var,
            expected_ty,
        },
        ctx,
        indent,
        out,
    ) else {
        return false;
    };
    ctx.hoisted_exprs.insert(expr_id, tmp_var.clone());

    // When this optional query is the LHS of a `?? fallback` expression (e.g.
    // `u64 total = (query(...) |> join(...) |> sum(...)) ?? 0;`), hoist the coalesced
    // result directly so `emit_binary_expr(BinaryOp::Coalesce)` does not rely on
    // `infer_expr_c_type(Expr::Query)`.
    // When `rhs` itself needs hoisting (e.g. `switch`), `emit_short_circuit_hoist` in
    // `dekker-c23/src/lib.rs` handles short-circuit `??` and expects `lhs` to remain `DkOpt_*`.
    if matches!(plan.terminal_op.as_str(), "count" | "any") {
        return true;
    }
    let Some((coal_eid, rhs_eid)) = find_parent_coalesce(expr_id, &ctx.module.arena) else {
        return true;
    };
    if expr_needs_hoisting(rhs_eid, &ctx.module.arena, ctx.dir) {
        return true;
    }
    let res_is_opt = ctx
        .dir
        .expr_types
        .get(&coal_eid)
        .map(|t| resolve_c23_alias_type_ref(t, ctx.module).optional)
        .unwrap_or_else(|| expr_is_optional(rhs_eid, ctx));
    let mut res_ty = if res_is_opt {
        spec.opt_ty.clone()
    } else {
        spec.scalar_ty.clone()
    };
    res_ty.optional = res_is_opt;
    let res_c_ty = c_type_of(&res_ty, ctx.module);
    let coal_tmp = ctx.next_tmp("mqc");
    let inner_pad = format!("{}    ", indent);

    if spec.hoist_c_ty == "DkId" {
        let _ = writeln!(out, "{}DkId {} = {};", indent, coal_tmp, tmp_var);
        let _ = writeln!(out, "{}if ({} == DK_ID_NONE) {{", indent, coal_tmp);
        let rhs_c = emit_expr_as(rhs_eid, &res_ty, ctx);
        let _ = writeln!(out, "{}{} = ({});", inner_pad, coal_tmp, rhs_c);
        let _ = writeln!(out, "{}}}", indent);
    } else {
        let _ = writeln!(out, "{}{} {};", indent, res_c_ty, coal_tmp);
        let _ = writeln!(out, "{}if ({}.is_some) {{", indent, tmp_var);
        if res_is_opt {
            let _ = writeln!(out, "{}{} = {};", inner_pad, coal_tmp, tmp_var);
        } else {
            let _ = writeln!(out, "{}{} = {}.val;", inner_pad, coal_tmp, tmp_var);
        }
        let _ = writeln!(out, "{}}} else {{", indent);
        let rhs_c = emit_expr_as(rhs_eid, &res_ty, ctx);
        let _ = writeln!(out, "{}{} = ({});", inner_pad, coal_tmp, rhs_c);
        let _ = writeln!(out, "{}}}", indent);
    }

    ctx.hoisted_exprs.insert(coal_eid, coal_tmp);

    true
}

pub(crate) fn try_emit_multi_query_return(
    query_expr_id: ExprId,
    fallback: Option<ExprId>,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> bool {
    let Some(plan) = ctx.dir.multi_query_plans.get(&query_expr_id).cloned() else {
        return false;
    };
    emit_multi_query_body(
        query_expr_id,
        &plan,
        MultiQuerySink::Return { fallback },
        ctx,
        indent,
        out,
    )
    .is_some()
}

enum MultiQuerySink<'a> {
    HoistVar {
        var_name: &'a str,
        expected_ty: Option<&'a TypeRef>,
    },
    Return {
        fallback: Option<ExprId>,
    },
}

#[derive(Clone)]
struct RegionScanTarget<'a> {
    plane: &'a DirRegion,
    ptr_expr: String,
    sa_access: Option<String>,
    linear: bool,
}

fn resolve_scan_target<'a>(expr_id: ExprId, ctx: &FnGenCtx<'a>) -> Option<RegionScanTarget<'a>> {
    let arena = &ctx.module.arena;
    let u = unwrap_grouped_expr_arena(expr_id, arena);
    let Expr::Ident(sym) = arena.expr(u) else {
        return None;
    };
    let var_name = arena.text.resolve(*sym);
    let (plane, ptr_expr) = ctx.region_ptr_expr(var_name)?;
    let sa_access = ctx.stack_array_access(var_name);
    let linear = sa_access.is_some() || is_linear_region(plane, ctx.module, ctx.library_mode);
    Some(RegionScanTarget {
        plane,
        ptr_expr,
        sa_access,
        linear,
    })
}

fn bind_isolated_scan_target<'a>(
    mut target: RegionScanTarget<'a>,
    ptr_var_name: &str,
    indent: &str,
    out: &mut String,
) -> RegionScanTarget<'a> {
    if target.sa_access.is_none() {
        let _ = writeln!(
            out,
            "{}DK_MAYBE_UNUSED const DkRegion * restrict {} = {};",
            indent, ptr_var_name, target.ptr_expr
        );
        target.ptr_expr = ptr_var_name.to_string();
    }
    target
}

fn pack_cursor_id_c(cursor: &CursorBinding<'_>, ctx: &FnGenCtx<'_>) -> String {
    if cursor.stack_array_access.is_some()
        || is_linear_region(cursor.plane, ctx.module, ctx.library_mode)
    {
        format!("dk_id_pack_monotonic({})", cursor.slot_var)
    } else {
        format!(
            "dk_id_pack({}, ({})->generations[{}])",
            cursor.slot_var, cursor.region_ptr_expr, cursor.slot_var
        )
    }
}

/// Returns `Some(c_expr)` if `expr_id` is a bare `<cursor>` handle or synthetic `<cursor>.Id` / `<cursor>.Slot`.
fn try_emit_synthetic_cursor_ref(expr_id: ExprId, ctx: &FnGenCtx<'_>) -> Option<String> {
    let arena = &ctx.module.arena;
    match arena.expr(expr_id) {
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            let cursor = ctx.cursors.get(name)?;
            Some(pack_cursor_id_c(cursor, ctx))
        }
        Expr::Field { base, field } => {
            let field_name = arena.text.resolve(*field);
            if !matches!(field_name, "Id" | "Slot") {
                return None;
            }
            let bu = unwrap_grouped_expr_arena(*base, arena);
            let Expr::Ident(bsym) = arena.expr(bu) else {
                return None;
            };
            let bname = arena.text.resolve(*bsym);
            let cursor = ctx.cursors.get(bname)?;
            if cursor.plane.columns.iter().any(|c| c.name == field_name) {
                return None;
            }
            if field_name == "Slot" {
                Some(cursor.slot_var.clone())
            } else {
                Some(pack_cursor_id_c(cursor, ctx))
            }
        }
        _ => None,
    }
}

fn expr_contains_synthetic_cursor_ref(expr_id: ExprId, ctx: &FnGenCtx<'_>) -> bool {
    if try_emit_synthetic_cursor_ref(expr_id, ctx).is_some() {
        return true;
    }
    let arena = &ctx.module.arena;
    match arena.expr(expr_id) {
        Expr::Field { base, .. } => {
            // Do NOT treat `<cursor>` when it is the direct base of `<cursor>.<Col>` as a bare cursor handle!
            let bu = unwrap_grouped_expr_arena(*base, arena);
            if matches!(arena.expr(bu), Expr::Ident(bsym) if ctx.cursors.contains_key(arena.text.resolve(*bsym)))
            {
                return false;
            }
            expr_contains_synthetic_cursor_ref(*base, ctx)
        }
        Expr::Grouped(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Ref(inner)
        | Expr::NumericConversion {
            receiver: inner, ..
        } => expr_contains_synthetic_cursor_ref(*inner, ctx),
        Expr::Binary { lhs, rhs, .. } => {
            expr_contains_synthetic_cursor_ref(*lhs, ctx)
                || expr_contains_synthetic_cursor_ref(*rhs, ctx)
        }
        Expr::BitIndex { base, bit } => {
            expr_contains_synthetic_cursor_ref(*base, ctx)
                || expr_contains_synthetic_cursor_ref(*bit, ctx)
        }
        Expr::BitSlice { base, hi, lo } => {
            expr_contains_synthetic_cursor_ref(*base, ctx)
                || expr_contains_synthetic_cursor_ref(*hi, ctx)
                || expr_contains_synthetic_cursor_ref(*lo, ctx)
        }
        _ => false,
    }
}

fn emit_query_expr_c(expr_id: ExprId, ctx: &FnGenCtx<'_>) -> String {
    if !expr_contains_synthetic_cursor_ref(expr_id, ctx) {
        return emit_expr(expr_id, ctx);
    }
    if let Some(synth) = try_emit_synthetic_cursor_ref(expr_id, ctx) {
        return synth;
    }
    let arena = &ctx.module.arena;
    match arena.expr(expr_id) {
        Expr::Grouped(inner) => format!("({})", emit_query_expr_c(*inner, ctx)),
        Expr::Unary { op, rhs } => {
            let r = emit_query_expr_c(*rhs, ctx);
            match op {
                UnaryOp::Not => format!("(!({}))", r),
                UnaryOp::Neg => format!("(-({}))", r),
            }
        }
        Expr::Binary { op, lhs, rhs } => {
            let l = emit_query_expr_c(*lhs, ctx);
            let r = emit_query_expr_c(*rhs, ctx);
            if matches!(op, BinaryOp::Implies) {
                return format!("((!({})) || ({}))", l, r);
            }
            let sym = match op {
                BinaryOp::Eq => "==",
                BinaryOp::Ne => "!=",
                BinaryOp::Lt => "<",
                BinaryOp::Le => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::Ge => ">=",
                BinaryOp::And => "&&",
                BinaryOp::Or => "||",
                _ => return emit_expr(expr_id, ctx),
            };
            format!("(({}) {} ({}))", l, sym, r)
        }
        _ => emit_expr(expr_id, ctx),
    }
}

fn emit_key_as_u64(expr_id: ExprId, ctx: &FnGenCtx<'_>) -> String {
    let val_c = emit_query_expr_c(expr_id, ctx);
    let cty = ctx
        .dir
        .expr_types
        .get(&expr_id)
        .map(|t| {
            c_scalar_type(
                &resolve_c23_alias_type_ref(t, ctx.module).name,
                Some(ctx.module),
            )
        })
        .unwrap_or_else(|| infer_expr_c_type(expr_id, ctx));
    match cty.as_str() {
        "int8_t" | "int16_t" | "int32_t" | "int64_t" => format!("(uint64_t)(int64_t)({})", val_c),
        "bool" => format!("(uint64_t)(({}) ? 1u : 0u)", val_c),
        _ => format!("(uint64_t)({})", val_c),
    }
}

fn emit_read_fk_col_expr(target: &RegionScanTarget<'_>, fk_col: &str, slot_var: &str) -> String {
    if let Some(ref sa_prefix) = target.sa_access {
        if let Some(col) = target.plane.columns.iter().find(|c| c.name == fk_col) {
            return emit_stack_array_col_read(sa_prefix, col, slot_var);
        }
        format!("{}col_{}[{}]", sa_prefix, fk_col, slot_var)
    } else {
        format!(
            "dk_{}_get_{}({}, {})",
            target.plane.name, fk_col, target.ptr_expr, slot_var
        )
    }
}

fn is_int_c_type(cty: &str) -> bool {
    matches!(
        cty,
        "uint64_t"
            | "int64_t"
            | "uint32_t"
            | "int32_t"
            | "uint16_t"
            | "int16_t"
            | "uint8_t"
            | "int8_t"
    )
}

fn init_val_for_agg(c_ty: &str, agg_op: &str) -> String {
    if is_int_c_type(c_ty) {
        "0".to_string()
    } else if c_ty == "double" {
        match agg_op {
            "max" => "-DBL_MAX",
            "min" => "DBL_MAX",
            _ => "0.0",
        }
        .to_string()
    } else if c_ty == "float" {
        match agg_op {
            "max" => "-FLT_MAX",
            "min" => "FLT_MAX",
            _ => "0.0f",
        }
        .to_string()
    } else if c_ty == "bool" {
        "false".to_string()
    } else if c_ty == "DkId" {
        "DK_ID_NONE".to_string()
    } else {
        format!("({}){{ 0 }}", c_ty)
    }
}

fn emit_sum_update_stmt(dst: &str, val: &str, c_ty: &str, indent: &str, out: &mut String) {
    if is_int_c_type(c_ty) {
        let bits = match c_type_arith_kind(c_ty) {
            Some(ArithKind::Unsigned { bits }) | Some(ArithKind::Signed { bits }) => bits,
            _ => 64u32,
        };
        if c_ty.starts_with('u') {
            let _ = writeln!(
                out,
                "{}{} = ({})dk_add_trap_u((uint64_t)({}), (uint64_t)({}), {}u);",
                indent, dst, c_ty, dst, val, bits
            );
        } else {
            let _ = writeln!(
                out,
                "{}{} = ({})dk_add_trap_i((int64_t)({}), (int64_t)({}), {}u);",
                indent, dst, c_ty, dst, val, bits
            );
        }
    } else {
        let _ = writeln!(out, "{}{} += ({});", indent, dst, val);
    }
}

fn region_live_count_expr(target: &RegionScanTarget<'_>) -> String {
    if let Some(ref sa_prefix) = target.sa_access {
        format!("{}live_count", sa_prefix)
    } else {
        format!("({})->live_count", target.ptr_expr)
    }
}

/// Emits the opening lines of a live-slot scan over `target`, returning `(body_indent, brace_count)`.
/// Always emits `(void)<slot_var>;` so `count()` queries never trigger `-Wunused-variable`.
fn emit_live_scan_open(
    target: &RegionScanTarget<'_>,
    tag: &str,
    slot_var: &str,
    stop_cond: Option<&str>,
    indent: &str,
    out: &mut String,
) -> (String, usize) {
    let stop_suffix = stop_cond
        .map(|c| format!(" && !({})", c))
        .unwrap_or_default();
    if let Some(ref sa_prefix) = target.sa_access {
        let _ = writeln!(
            out,
            "{}for (uint32_t {} = 0u; {} < {}live_count{}; {}++) {{",
            indent, slot_var, slot_var, sa_prefix, stop_suffix, slot_var
        );
        let pad = format!("{}    ", indent);
        let _ = writeln!(out, "{}(void){};", pad, slot_var);
        (pad, 1)
    } else if target.linear {
        let n_var = format!("dk_n_{}", tag);
        let _ = writeln!(
            out,
            "{}const uint32_t {} = ({})->live_count;",
            indent, n_var, target.ptr_expr
        );
        let _ = writeln!(
            out,
            "{}for (uint32_t {} = 0u; {} < {}{}; {}++) {{",
            indent, slot_var, slot_var, n_var, stop_suffix, slot_var
        );
        let pad = format!("{}    ", indent);
        let _ = writeln!(out, "{}(void){};", pad, slot_var);
        (pad, 1)
    } else {
        let liv_var = format!("dk_liv_{}", tag);
        let hw_var = format!("dk_hw_{}", tag);
        let w_var = format!("dk_w_{}", tag);
        let word_var = format!("dk_word_{}", tag);
        let bit_var = format!("dk_bit_{}", tag);
        let _ = writeln!(
            out,
            "{}const uint64_t * DK_RESTRICT {} = ({})->liveness;",
            indent, liv_var, target.ptr_expr
        );
        let _ = writeln!(
            out,
            "{}const uint32_t {} = ({})->high_water_word;",
            indent, hw_var, target.ptr_expr
        );
        let _ = writeln!(
            out,
            "{}for (uint32_t {} = 0u; {} < {}{}; {}++) {{",
            indent, w_var, w_var, hw_var, stop_suffix, w_var
        );
        let _ = writeln!(
            out,
            "{}    uint64_t {} = {}[{}];",
            indent, word_var, liv_var, w_var
        );
        let _ = writeln!(
            out,
            "{}    while ({} != 0ULL{}) {{",
            indent, word_var, stop_suffix
        );
        let _ = writeln!(
            out,
            "{}        const uint32_t {} = dk_ctz64({});",
            indent, bit_var, word_var
        );
        let _ = writeln!(
            out,
            "{}        {} &= ({} - 1ULL);",
            indent, word_var, word_var
        );
        let _ = writeln!(
            out,
            "{}        const uint32_t {} = ({} << 6) + {};",
            indent, slot_var, w_var, bit_var
        );
        let pad = format!("{}        ", indent);
        let _ = writeln!(out, "{}(void){};", pad, slot_var);
        (pad, 2)
    }
}

fn emit_live_scan_close(braces: usize, indent: &str, out: &mut String) {
    for depth in (0..braces).rev() {
        let pad = "    ".repeat(depth);
        let _ = writeln!(out, "{}{}}}", indent, pad);
    }
}

fn make_cursor<'a>(target: &RegionScanTarget<'a>, slot_var: &str) -> CursorBinding<'a> {
    CursorBinding {
        plane: target.plane,
        region_ptr_expr: target.ptr_expr.clone(),
        slot_var: slot_var.to_string(),
        hoisted_foreach: false,
        hoisted_cols: BTreeSet::new(),
        stream_write_cols: BTreeSet::new(),
        stack_array_access: target.sa_access.clone(),
    }
}

#[derive(Clone)]
struct MappedValueBinding {
    c_var: String,
    c_ty: String,
    ty: TypeRef,
}

#[allow(clippy::too_many_arguments)]
fn eval_stage_expr<'a>(
    stage: &QueryStage,
    expr_id: ExprId,
    lhs: &RegionScanTarget<'a>,
    lhs_slot: &str,
    rhs: Option<(&RegionScanTarget<'a>, &str)>,
    mapped: Option<&MappedValueBinding>,
    ctx: &mut FnGenCtx<'a>,
    as_u64_key: bool,
    indent: &str,
    out: &mut String,
) -> String {
    let p1 = ctx
        .module
        .arena
        .text
        .resolve(stage.lambda_param)
        .to_string();

    if let Some(mv) = mapped {
        let out_tmp = ctx.next_tmp(if as_u64_key { "qmk" } else { "qmv" });
        let out_c_ty = if as_u64_key {
            "uint64_t".to_string()
        } else {
            ctx.dir
                .expr_types
                .get(&expr_id)
                .map(|t| c_type_of(t, ctx.module))
                .unwrap_or_else(|| mv.c_ty.clone())
        };
        let _ = writeln!(out, "{}{} {};", indent, out_c_ty, out_tmp);
        let _ = writeln!(out, "{}{{", indent);
        let inner = format!("{}    ", indent);
        let _ = writeln!(
            out,
            "{}DK_MAYBE_UNUSED const {} {} = {};",
            inner, mv.c_ty, p1, mv.c_var
        );

        let saved_var_c_types = ctx.var_c_types.clone();
        let saved_optional_vars = ctx.optional_vars.clone();
        let saved_const_env = ctx.const_env.clone();
        let saved_const_types = ctx.const_types.clone();
        let saved_handle_regions = ctx.handle_var_regions.clone();
        let prev_cursor = ctx.cursors.remove(&p1);

        ctx.var_c_types.insert(p1.clone(), mv.c_ty.clone());
        ctx.const_env.remove(&p1);
        ctx.const_types.remove(&p1);
        if mv.ty.optional && mv.ty.error_ty.is_none() {
            ctx.optional_vars.insert(p1.clone());
        } else {
            ctx.optional_vars.remove(&p1);
        }
        if let Some(reg) = type_ref_handle_region(&mv.ty) {
            ctx.handle_var_regions.insert(p1.clone(), reg.to_string());
        } else {
            ctx.handle_var_regions.remove(&p1);
        }

        let rendered = if as_u64_key {
            emit_key_as_u64(expr_id, ctx)
        } else {
            emit_query_expr_c(expr_id, ctx)
        };
        let _ = writeln!(out, "{}{} = ({});", inner, out_tmp, rendered);
        let _ = writeln!(out, "{}}}", indent);

        if let Some(old_c) = prev_cursor {
            ctx.cursors.insert(p1, old_c);
        }
        ctx.var_c_types = saved_var_c_types;
        ctx.optional_vars = saved_optional_vars;
        ctx.const_env = saved_const_env;
        ctx.const_types = saved_const_types;
        ctx.handle_var_regions = saved_handle_regions;

        return out_tmp;
    }

    let prev1 = ctx.cursors.insert(p1.clone(), make_cursor(lhs, lhs_slot));
    let mut prev2_pair: Option<(String, Option<CursorBinding<'a>>)> = None;
    if let (Some(sp), Some((rhs_t, rhs_slot))) = (stage.second_param, rhs) {
        let p2 = ctx.module.arena.text.resolve(sp).to_string();
        let prev2 = ctx.cursors.insert(p2.clone(), make_cursor(rhs_t, rhs_slot));
        prev2_pair = Some((p2, prev2));
    }

    let rendered = if as_u64_key {
        emit_key_as_u64(expr_id, ctx)
    } else {
        emit_query_expr_c(expr_id, ctx)
    };

    if let Some((p2, prev2)) = prev2_pair {
        if let Some(old) = prev2 {
            ctx.cursors.insert(p2, old);
        } else {
            ctx.cursors.remove(&p2);
        }
    }
    if let Some(old) = prev1 {
        ctx.cursors.insert(p1, old);
    } else {
        ctx.cursors.remove(&p1);
    }
    rendered
}

#[allow(clippy::too_many_arguments)]
fn emit_fk_lookup_open(
    owner: &RegionScanTarget<'_>,
    owner_slot: &str,
    fk_col: &str,
    slot_comparison: bool,
    target: &RegionScanTarget<'_>,
    target_slot_var: &str,
    tag: &str,
    indent: &str,
    out: &mut String,
) -> (String, usize) {
    let fk_var = format!("dk_fk_{}", tag);
    let fk_read = emit_read_fk_col_expr(owner, fk_col, owner_slot);
    let _ = writeln!(out, "{}const DkId {} = {};", indent, fk_var, fk_read);

    if let Some(ref tsa) = target.sa_access {
        let _ = writeln!(out, "{}if ({} != DK_ID_NONE) {{", indent, fk_var);
        let _ = writeln!(
            out,
            "{}    const uint32_t {} = dk_id_slot_monotonic({});",
            indent, target_slot_var, fk_var
        );
        let _ = writeln!(
            out,
            "{}    if ({} < {}live_count) {{",
            indent, target_slot_var, tsa
        );
        let pad = format!("{}        ", indent);
        let _ = writeln!(out, "{}(void){};", pad, target_slot_var);
        (pad, 2)
    } else if slot_comparison {
        let slot_fn = if target.linear {
            "dk_id_slot_monotonic"
        } else {
            "dk_id_slot"
        };
        let _ = writeln!(out, "{}uint32_t {} = 0u;", indent, target_slot_var);
        let _ = writeln!(
            out,
            "{}if ({} != DK_ID_NONE && dk_region_try_get_slot({}, {}({}), &{})) {{",
            indent, fk_var, target.ptr_expr, slot_fn, fk_var, target_slot_var
        );
        let pad = format!("{}    ", indent);
        let _ = writeln!(out, "{}(void){};", pad, target_slot_var);
        (pad, 1)
    } else if target.linear {
        let _ = writeln!(out, "{}uint32_t {} = 0u;", indent, target_slot_var);
        let _ = writeln!(
            out,
            "{}if (dk_region_try_get_monotonic({}, {}, &{})) {{",
            indent, target.ptr_expr, fk_var, target_slot_var
        );
        let pad = format!("{}    ", indent);
        let _ = writeln!(out, "{}(void){};", pad, target_slot_var);
        (pad, 1)
    } else {
        let _ = writeln!(out, "{}uint32_t {} = 0u;", indent, target_slot_var);
        let _ = writeln!(
            out,
            "{}if (dk_region_try_get({}, {}, &{})) {{",
            indent, target.ptr_expr, fk_var, target_slot_var
        );
        let pad = format!("{}    ", indent);
        let _ = writeln!(out, "{}(void){};", pad, target_slot_var);
        (pad, 1)
    }
}

fn close_indent_braces(count: usize, mut cur_pad: String, out: &mut String) {
    for _ in 0..count {
        cur_pad.truncate(cur_pad.len().saturating_sub(4));
        let _ = writeln!(out, "{}}}", cur_pad);
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_extra_preds_open<'a>(
    stage: &QueryStage,
    extra_preds: &[ExprId],
    lhs: &RegionScanTarget<'a>,
    lhs_slot: &str,
    rhs: (&RegionScanTarget<'a>, &str),
    ctx: &mut FnGenCtx<'a>,
    pad: &str,
    out: &mut String,
) -> (String, usize) {
    let mut cur_pad = pad.to_string();
    for &pe in extra_preds {
        let pred_c = eval_stage_expr(
            stage,
            pe,
            lhs,
            lhs_slot,
            Some(rhs),
            None,
            ctx,
            false,
            &cur_pad,
            out,
        );
        let _ = writeln!(out, "{}if ({}) {{", cur_pad, pred_c);
        cur_pad.push_str("    ");
    }
    (cur_pad, extra_preds.len())
}

#[allow(clippy::too_many_arguments)]
fn emit_extra_semi_join_open<'a>(
    semi: &ExtraSemiJoinPlan,
    stages: &[QueryStage],
    lhs: &RegionScanTarget<'a>,
    lhs_slot: &str,
    qid: u32,
    semi_seq: usize,
    ctx: &mut FnGenCtx<'a>,
    pad: &str,
    out: &mut String,
) -> Option<(String, usize)> {
    let sj_stage = stages.get(semi.stage_index)?;
    let rhs_expr = sj_stage.rhs_region?;
    let raw_rhs = resolve_scan_target(rhs_expr, ctx)?;
    let hit_var = format!("dk_sj_hit_{}_{}", qid, semi_seq);
    let _ = writeln!(out, "{}bool {} = false;", pad, hit_var);
    let _ = writeln!(out, "{}{{", pad);
    let blk = format!("{}    ", pad);
    let ptr_var = format!("dk_qsjp_{}_{}", qid, semi_seq);
    let sj_rhs = bind_isolated_scan_target(raw_rhs, &ptr_var, &blk, out);
    let sj_slot = format!("dk_qsjb_{}_{}", qid, semi_seq);

    if let QueryJoinPlan::DirectForeignKey {
        fk_on_lhs: true,
        ref fk_col,
        slot_comparison,
        ref extra_preds,
    } = semi.join_plan
    {
        let tag = format!("sj_{}_{}", qid, semi_seq);
        let (fk_pad, fk_braces) = emit_fk_lookup_open(
            lhs,
            lhs_slot,
            fk_col,
            slot_comparison,
            &sj_rhs,
            &sj_slot,
            &tag,
            &blk,
            out,
        );
        let (ep_pad, ep_cnt) = emit_extra_preds_open(
            sj_stage,
            extra_preds,
            lhs,
            lhs_slot,
            (&sj_rhs, &sj_slot),
            ctx,
            &fk_pad,
            out,
        );
        let _ = writeln!(out, "{}{} = true;", ep_pad, hit_var);
        close_indent_braces(ep_cnt, ep_pad, out);
        close_indent_braces(fk_braces, fk_pad, out);
    } else {
        let tag = format!("sjr_{}_{}", qid, semi_seq);
        let (b_pad, b_braces) =
            emit_live_scan_open(&sj_rhs, &tag, &sj_slot, Some(&hit_var), &blk, out);
        let pred_c = eval_stage_expr(
            sj_stage,
            sj_stage.lambda_body,
            lhs,
            lhs_slot,
            Some((&sj_rhs, &sj_slot)),
            None,
            ctx,
            false,
            &b_pad,
            out,
        );
        let _ = writeln!(out, "{}if ({}) {{ {} = true; }}", b_pad, pred_c, hit_var);
        emit_live_scan_close(b_braces, &blk, out);
    }

    let _ = writeln!(out, "{}}}", pad);
    let _ = writeln!(out, "{}if ({}) {{", pad, hit_var);
    Some((format!("{}    ", pad), 1))
}

struct QueryScalarSpec {
    scalar_ty: TypeRef,
    scalar_c_ty: String,
    opt_ty: TypeRef,
    hoist_c_ty: String,
}

fn resolve_query_scalar_spec(
    query_expr_id: ExprId,
    plan: &MultiRegionQueryPlan,
    terminal_stage: Option<&QueryStage>,
    hint_ty: Option<&TypeRef>,
    ctx: &FnGenCtx<'_>,
) -> QueryScalarSpec {
    let span = ctx.module.arena.expr_span(query_expr_id);
    if plan.terminal_op == "count" {
        let tr = TypeRef {
            name: "u32".to_string(),
            unit: None,
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        };
        return QueryScalarSpec {
            scalar_c_ty: "uint32_t".to_string(),
            hoist_c_ty: "uint32_t".to_string(),
            opt_ty: TypeRef {
                optional: true,
                ..tr.clone()
            },
            scalar_ty: tr,
        };
    }
    if plan.terminal_op == "any" {
        let tr = TypeRef {
            name: "bool".to_string(),
            unit: None,
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        };
        return QueryScalarSpec {
            scalar_c_ty: "bool".to_string(),
            hoist_c_ty: "bool".to_string(),
            opt_ty: TypeRef {
                optional: true,
                ..tr.clone()
            },
            scalar_ty: tr,
        };
    }

    let raw_ty = plan
        .result_ty
        .as_ref()
        .or_else(|| ctx.dir.expr_types.get(&query_expr_id))
        .or(hint_ty)
        .or_else(|| terminal_stage.and_then(|st| ctx.dir.expr_types.get(&st.lambda_body)))
        .cloned()
        .unwrap_or_else(|| TypeRef {
            name: if plan.terminal_op == "where" {
                "bool".to_string()
            } else {
                "u64".to_string()
            },
            unit: None,
            optional: true,
            refinement: None,
            error_ty: None,
            span,
        });
    let resolved = resolve_c23_alias_type_ref(&raw_ty, ctx.module);
    let scalar_ty = TypeRef {
        optional: false,
        error_ty: None,
        ..resolved
    };
    let opt_ty = TypeRef {
        optional: true,
        ..scalar_ty.clone()
    };
    let scalar_c_ty = c_scalar_type(&scalar_ty.name, Some(ctx.module));
    let hoist_c_ty = c_type_of(&opt_ty, ctx.module);
    QueryScalarSpec {
        scalar_ty,
        scalar_c_ty,
        opt_ty,
        hoist_c_ty,
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_multi_query_body<'a>(
    query_expr_id: ExprId,
    plan: &MultiRegionQueryPlan,
    sink: MultiQuerySink<'_>,
    ctx: &mut FnGenCtx<'a>,
    indent: &str,
    out: &mut String,
) -> Option<QueryScalarSpec> {
    let Expr::Query { source, stages } = ctx.module.arena.expr(query_expr_id).clone() else {
        return None;
    };
    let raw_lhs = resolve_scan_target(source, ctx)?;
    let primary_join_idx = plan.primary_join_stage_index;
    let join_stage = primary_join_idx.and_then(|i| stages.get(i));

    let raw_rhs: Option<RegionScanTarget<'a>> = if let Some(js) = join_stage {
        let rhs_expr = js.rhs_region?;
        Some(resolve_scan_target(rhs_expr, ctx)?)
    } else {
        None
    };

    let terminal_stage = stages.last();
    let hint_ty = match sink {
        MultiQuerySink::HoistVar { expected_ty, .. } => expected_ty,
        MultiQuerySink::Return { .. } => Some(&ctx.ret_ty),
    };
    let spec = resolve_query_scalar_spec(query_expr_id, plan, terminal_stage, hint_ty, ctx);
    let term_op = plan.terminal_op.as_str();
    let group_info = match plan.group_strategy {
        QueryGroupStrategy::OpenAddressing {
            use_vm_slab,
            max_groups,
            ..
        } => Some((use_vm_slab, max_groups)),
        QueryGroupStrategy::None => None,
    };
    let has_group_by = group_info.is_some();

    let qid = ctx.tmp_counter;
    ctx.tmp_counter += 1;
    let slot_a = format!("dk_qa_{}", qid);
    let slot_b = format!("dk_qb_{}", qid);
    let cnt_var = format!("dk_qcnt_{}", qid);
    let acc_var = format!("dk_qacc_{}", qid);
    let found_var = format!("dk_qfound_{}", qid);
    let grp_cnt_var = format!("dk_gcnt_{}", qid);
    let grp_cap_var = format!("dk_gcap_{}", qid);
    let grp_max_var = format!("dk_gmax_{}", qid);
    let grp_slot_var = format!("dk_gslot_tab_{}", qid);
    let grp_keys_var = format!("dk_gkeys_tab_{}", qid);
    let grp_vals_var = format!("dk_gvals_tab_{}", qid);
    let grp_slab_var = format!("dk_gslab_{}", qid);
    let grp_slab_bytes_var = format!("dk_gslab_bytes_{}", qid);

    if let MultiQuerySink::HoistVar { var_name, .. } = sink {
        let init_zero = if term_op == "count" {
            "0u".to_string()
        } else if term_op == "any" {
            "false".to_string()
        } else {
            emit_none_c(&spec.opt_ty)
        };
        let _ = writeln!(
            out,
            "{}{} {} = {};",
            indent, spec.hoist_c_ty, var_name, init_zero
        );
    }

    let _ = writeln!(
        out,
        "{}{{ /* F7 query: {} (join={:?}, plan={:?}, op={}) */",
        indent, plan.source_region, plan.join_kind, plan.join_plan, term_op
    );
    let blk = format!("{}    ", indent);

    let ptr_a_var = format!("dk_qpa_{}", qid);
    let lhs_target = bind_isolated_scan_target(raw_lhs, &ptr_a_var, &blk, out);
    let rhs_target = raw_rhs.map(|rt| {
        let ptr_b_var = format!("dk_qpb_{}", qid);
        bind_isolated_scan_target(rt, &ptr_b_var, &blk, out)
    });

    // Partition stages around `primary_join_idx`.
    let pre_end = primary_join_idx.unwrap_or(0);
    let post_start = primary_join_idx.map_or(0, |i| i + 1);
    let terminal_is_dedicated = matches!(term_op, "count" | "sum" | "min" | "max" | "any");
    let post_end = if terminal_is_dedicated {
        stages.len().saturating_sub(1)
    } else {
        stages.len()
    };

    // 1. Declare accumulators or zero-`malloc` group_by open-addressing table.
    let grp_needs_vals = matches!(term_op, "sum" | "min" | "max");
    if let Some((use_vm_slab, static_max_groups)) = group_info {
        let _ = writeln!(out, "{}uint32_t {} = 0u;", blk, grp_cnt_var);
        if term_op == "any" {
            let _ = writeln!(out, "{}bool {} = false;", blk, found_var);
        }
        if !use_vm_slab {
            let max_g = static_max_groups.clamp(1, 1024);
            let cap = (max_g * 2).next_power_of_two().max(16);
            let _ = writeln!(
                out,
                "{}enum {{ {} = {}u, {} = {}u }};",
                blk, grp_cap_var, cap, grp_max_var, max_g
            );
            let _ = writeln!(
                out,
                "{}uint32_t {}[{}] = {{ 0u }};",
                blk, grp_slot_var, grp_cap_var
            );
            let _ = writeln!(
                out,
                "{}uint64_t {}[{}] = {{ 0u }};",
                blk, grp_keys_var, grp_max_var
            );
            if grp_needs_vals {
                let _ = writeln!(
                    out,
                    "{}{} {}[{}] = {{ 0 }};",
                    blk, spec.scalar_c_ty, grp_vals_var, grp_max_var
                );
            }
        } else {
            let lhs_live = region_live_count_expr(&lhs_target);
            let (raw_live_expr, bound_is_resizable) = match (
                plan.join_kind,
                &plan.join_plan,
                &rhs_target,
            ) {
                (
                    QueryJoinKind::InnerJoin,
                    QueryJoinPlan::DirectForeignKey {
                        fk_on_lhs: true, ..
                    },
                    Some(_),
                ) => (lhs_live, lhs_target.plane.is_resizable),
                (
                    QueryJoinKind::InnerJoin,
                    QueryJoinPlan::DirectForeignKey {
                        fk_on_lhs: false, ..
                    },
                    Some(rt),
                ) => (region_live_count_expr(rt), rt.plane.is_resizable),
                (QueryJoinKind::InnerJoin, _, Some(rt)) => {
                    let rhs_live = region_live_count_expr(rt);
                    let prod = format!(
                        "(((uint64_t)({}) * (uint64_t)({}) > UINT32_C(16777216)) ? UINT32_C(16777216) : (uint32_t)((uint64_t)({}) * (uint64_t)({})))",
                        lhs_live, rhs_live, lhs_live, rhs_live
                    );
                    (prod, lhs_target.plane.is_resizable || rt.plane.is_resizable)
                }
                _ => (lhs_live, lhs_target.plane.is_resizable),
            };
            if !bound_is_resizable && static_max_groups > 0 {
                let raw_var = format!("dk_graw_{}", qid);
                let _ = writeln!(
                    out,
                    "{}const uint32_t {} = {};",
                    blk, raw_var, raw_live_expr
                );
                let _ = writeln!(
                    out,
                    "{}const uint32_t {} = ({} > {}u) ? {}u : {};",
                    blk, grp_max_var, raw_var, static_max_groups, static_max_groups, raw_var
                );
            } else {
                let _ = writeln!(
                    out,
                    "{}const uint32_t {} = {};",
                    blk, grp_max_var, raw_live_expr
                );
            }
            let _ = writeln!(
                out,
                "{}const uint32_t {} = ({} > 0u) ? dk_query_next_pow2_u32({} * 2u) : 16u;",
                blk, grp_cap_var, grp_max_var, grp_max_var
            );
            let _ = writeln!(out, "{}uint8_t *{} = NULL;", blk, grp_slab_var);
            let _ = writeln!(out, "{}size_t {} = 0u;", blk, grp_slab_bytes_var);
            let _ = writeln!(out, "{}uint32_t *{} = NULL;", blk, grp_slot_var);
            let _ = writeln!(out, "{}uint64_t *{} = NULL;", blk, grp_keys_var);
            if grp_needs_vals {
                let _ = writeln!(out, "{}{} *{} = NULL;", blk, spec.scalar_c_ty, grp_vals_var);
            }
            let _ = writeln!(out, "{}if ({} > 0u) {{", blk, grp_max_var);
            let _ = writeln!(
                out,
                "{}    const size_t dk_off_k = dk_query_align64((size_t){} * sizeof(uint32_t));",
                blk, grp_cap_var
            );
            let _ = writeln!(
                out,
                "{}    const size_t dk_off_v = dk_off_k + dk_query_align64((size_t){} * sizeof(uint64_t));",
                blk, grp_max_var
            );
            if grp_needs_vals {
                let _ = writeln!(
                    out,
                    "{}    {} = dk_query_align_page(dk_off_v + (size_t){} * sizeof({}));",
                    blk, grp_slab_bytes_var, grp_max_var, spec.scalar_c_ty
                );
            } else {
                let _ = writeln!(
                    out,
                    "{}    {} = dk_query_align_page(dk_off_v);",
                    blk, grp_slab_bytes_var
                );
            }
            let _ = writeln!(
                out,
                "{}    {} = (uint8_t *)dk_vm_reserve({});",
                blk, grp_slab_var, grp_slab_bytes_var
            );
            let _ = writeln!(
                out,
                "{}    dk_assert({} != NULL && dk_vm_commit({}, {}), \"query group_by vm slab\");",
                blk, grp_slab_var, grp_slab_var, grp_slab_bytes_var
            );
            let _ = writeln!(
                out,
                "{}    {} = (uint32_t *)(void *){};",
                blk, grp_slot_var, grp_slab_var
            );
            let _ = writeln!(
                out,
                "{}    {} = (uint64_t *)(void *)({} + dk_off_k);",
                blk, grp_keys_var, grp_slab_var
            );
            if grp_needs_vals {
                let _ = writeln!(
                    out,
                    "{}    {} = ({} *)(void *)({} + dk_off_v);",
                    blk, grp_vals_var, spec.scalar_c_ty, grp_slab_var
                );
            }
            let _ = writeln!(out, "{}}}", blk);
        }
    } else if term_op == "count" {
        let _ = writeln!(out, "{}uint32_t {} = 0u;", blk, cnt_var);
    } else if term_op == "any" {
        let _ = writeln!(out, "{}bool {} = false;", blk, found_var);
    } else {
        let init_v = init_val_for_agg(&spec.scalar_c_ty, term_op);
        let _ = writeln!(out, "{}{} {} = {};", blk, spec.scalar_c_ty, acc_var, init_v);
        let _ = writeln!(out, "{}bool {} = false;", blk, found_var);
    }

    let mut semi_counter = 0usize;

    // Helper closure for pre-join `where` and `semi_join` filters on `slot_a`.
    let emit_pre_filters_open = |pad: &str,
                                 semi_counter: &mut usize,
                                 ctx: &mut FnGenCtx<'a>,
                                 buf: &mut String|
     -> Option<(String, usize)> {
        let mut cur_pad = pad.to_string();
        let mut open_cnt = 0usize;
        for (st_idx, st) in stages.iter().enumerate().take(pre_end) {
            match st.op.as_str() {
                "where" => {
                    let pred_c = eval_stage_expr(
                        st,
                        st.lambda_body,
                        &lhs_target,
                        &slot_a,
                        None,
                        None,
                        ctx,
                        false,
                        &cur_pad,
                        buf,
                    );
                    let _ = writeln!(buf, "{}if ({}) {{", cur_pad, pred_c);
                    cur_pad.push_str("    ");
                    open_cnt += 1;
                }
                "semi_join" => {
                    let semi = plan
                        .pre_semi_joins
                        .iter()
                        .find(|s| s.stage_index == st_idx)?;
                    let seq = *semi_counter;
                    *semi_counter += 1;
                    let (next_pad, added) = emit_extra_semi_join_open(
                        semi,
                        &stages,
                        &lhs_target,
                        &slot_a,
                        qid,
                        seq,
                        ctx,
                        &cur_pad,
                        buf,
                    )?;
                    cur_pad = next_pad;
                    open_cnt += added;
                }
                _ => {}
            }
        }
        Some((cur_pad, open_cnt))
    };

    // Helper closure emitting in-order post-join stages (`where`, `semi_join`, `map`, `group_by`, terminal).
    let emit_post_pipeline = |pad: &str,
                              rhs_binding: Option<(&RegionScanTarget<'a>, &str)>,
                              semi_counter: &mut usize,
                              ctx: &mut FnGenCtx<'a>,
                              buf: &mut String|
     -> bool {
        let mut cur_pad = pad.to_string();
        let mut open_cnt = 0usize;
        let mut current_mapped: Option<MappedValueBinding> = None;
        let mut group_idx_var: Option<(String, Option<String>)> = None;

        for (offset, st) in stages[post_start..post_end].iter().enumerate() {
            let st_idx = post_start + offset;
            match st.op.as_str() {
                "where" => {
                    let pred_c = eval_stage_expr(
                        st,
                        st.lambda_body,
                        &lhs_target,
                        &slot_a,
                        rhs_binding,
                        current_mapped.as_ref(),
                        ctx,
                        false,
                        &cur_pad,
                        buf,
                    );
                    let _ = writeln!(buf, "{}if ({}) {{", cur_pad, pred_c);
                    cur_pad.push_str("    ");
                    open_cnt += 1;
                }
                "semi_join" => {
                    let Some(semi) = plan
                        .post_semi_joins
                        .iter()
                        .find(|s| s.stage_index == st_idx)
                    else {
                        return false;
                    };
                    let seq = *semi_counter;
                    *semi_counter += 1;
                    let Some((next_pad, added)) = emit_extra_semi_join_open(
                        semi,
                        &stages,
                        &lhs_target,
                        &slot_a,
                        qid,
                        seq,
                        ctx,
                        &cur_pad,
                        buf,
                    ) else {
                        return false;
                    };
                    cur_pad = next_pad;
                    open_cnt += added;
                }
                "map" => {
                    let val_c = eval_stage_expr(
                        st,
                        st.lambda_body,
                        &lhs_target,
                        &slot_a,
                        rhs_binding,
                        current_mapped.as_ref(),
                        ctx,
                        false,
                        &cur_pad,
                        buf,
                    );
                    let m_ty = ctx
                        .dir
                        .expr_types
                        .get(&st.lambda_body)
                        .map(|t| resolve_c23_alias_type_ref(t, ctx.module))
                        .unwrap_or_else(|| spec.scalar_ty.clone());
                    let m_c_ty = c_type_of(&m_ty, ctx.module);
                    let m_var = ctx.next_tmp("qmap");
                    let _ = writeln!(
                        buf,
                        "{}const {} {} = ({})({});",
                        cur_pad, m_c_ty, m_var, m_c_ty, val_c
                    );
                    current_mapped = Some(MappedValueBinding {
                        c_var: m_var,
                        c_ty: m_c_ty,
                        ty: m_ty,
                    });
                }
                "group_by" => {
                    let key_u64 = eval_stage_expr(
                        st,
                        st.lambda_body,
                        &lhs_target,
                        &slot_a,
                        rhs_binding,
                        current_mapped.as_ref(),
                        ctx,
                        true,
                        &cur_pad,
                        buf,
                    );
                    let gk = ctx.next_tmp("gk");
                    let gb = ctx.next_tmp("gb");
                    let gidx = ctx.next_tmp("gidx");
                    let gnew = grp_needs_vals.then(|| ctx.next_tmp("gnew"));
                    let _ = writeln!(buf, "{}const uint64_t {} = {};", cur_pad, gk, key_u64);
                    let _ = writeln!(
                        buf,
                        "{}const uint32_t {} = dk_query_hash_u64({}) & ({} - 1u);",
                        cur_pad, gb, gk, grp_cap_var
                    );
                    let _ = writeln!(buf, "{}uint32_t {} = UINT32_MAX;", cur_pad, gidx);
                    if let Some(ref gn) = gnew {
                        let _ = writeln!(buf, "{}bool {} = false;", cur_pad, gn);
                    }
                    let _ = writeln!(
                        buf,
                        "{}for (uint32_t dk_gp = 0u; dk_gp < {}; dk_gp++) {{",
                        cur_pad, grp_cap_var
                    );
                    let _ = writeln!(
                        buf,
                        "{}    const uint32_t dk_gc = ({} + dk_gp) & ({} - 1u);",
                        cur_pad, gb, grp_cap_var
                    );
                    let _ = writeln!(
                        buf,
                        "{}    const uint32_t dk_ge = {}[dk_gc];",
                        cur_pad, grp_slot_var
                    );
                    let _ = writeln!(buf, "{}    if (dk_ge == 0u) {{", cur_pad);
                    let _ = writeln!(
                        buf,
                        "{}        dk_assert({} < {}, \"query group_by capacity exceeded\");",
                        cur_pad, grp_cnt_var, grp_max_var
                    );
                    let _ = writeln!(buf, "{}        {} = {}++;", cur_pad, gidx, grp_cnt_var);
                    let _ = writeln!(
                        buf,
                        "{}        {}[dk_gc] = {} + 1u;",
                        cur_pad, grp_slot_var, gidx
                    );
                    let _ = writeln!(
                        buf,
                        "{}        {}[{}] = {};",
                        cur_pad, grp_keys_var, gidx, gk
                    );
                    if let Some(ref gn) = gnew {
                        let _ = writeln!(buf, "{}        {} = true;", cur_pad, gn);
                    }
                    let _ = writeln!(buf, "{}        break;", cur_pad);
                    let _ = writeln!(buf, "{}    }}", cur_pad);
                    let _ = writeln!(
                        buf,
                        "{}    if ({}[dk_ge - 1u] == {}) {{",
                        cur_pad, grp_keys_var, gk
                    );
                    let _ = writeln!(buf, "{}        {} = dk_ge - 1u;", cur_pad, gidx);
                    let _ = writeln!(buf, "{}        break;", cur_pad);
                    let _ = writeln!(buf, "{}    }}", cur_pad);
                    let _ = writeln!(buf, "{}}}", cur_pad);
                    let _ = writeln!(
                        buf,
                        "{}dk_assert({} != UINT32_MAX, \"query group_by probe\");",
                        cur_pad, gidx
                    );
                    group_idx_var = Some((gidx, gnew));
                }
                _ => {}
            }
        }

        // Terminal update
        if term_op == "any" {
            if let Some(ts) = terminal_stage {
                if ts.is_zero_arg(&ctx.module.arena) {
                    let _ = writeln!(buf, "{}{} = true;", cur_pad, found_var);
                } else {
                    let pred_c = eval_stage_expr(
                        ts,
                        ts.lambda_body,
                        &lhs_target,
                        &slot_a,
                        rhs_binding,
                        current_mapped.as_ref(),
                        ctx,
                        false,
                        &cur_pad,
                        buf,
                    );
                    let _ = writeln!(
                        buf,
                        "{}if ({}) {{ {} = true; }}",
                        cur_pad, pred_c, found_var
                    );
                }
            } else {
                let _ = writeln!(buf, "{}{} = true;", cur_pad, found_var);
            }
        } else if let Some((ref gidx, ref gnew_opt)) = group_idx_var {
            if let (true, Some(ts), Some(gn)) = (grp_needs_vals, terminal_stage, gnew_opt.as_ref())
            {
                let val_c = eval_stage_expr(
                    ts,
                    ts.lambda_body,
                    &lhs_target,
                    &slot_a,
                    rhs_binding,
                    current_mapped.as_ref(),
                    ctx,
                    false,
                    &cur_pad,
                    buf,
                );
                let qv = ctx.next_tmp("qv");
                let _ = writeln!(
                    buf,
                    "{}const {} {} = ({})({});",
                    cur_pad, spec.scalar_c_ty, qv, spec.scalar_c_ty, val_c
                );
                let _ = writeln!(buf, "{}if ({}) {{", cur_pad, gn);
                let _ = writeln!(buf, "{}    {}[{}] = {};", cur_pad, grp_vals_var, gidx, qv);
                let _ = writeln!(buf, "{}}} else {{", cur_pad);
                let dst = format!("{}[{}]", grp_vals_var, gidx);
                let inner_p = format!("{}    ", cur_pad);
                emit_sum_update_stmt(&dst, &qv, &spec.scalar_c_ty, &inner_p, buf);
                let _ = writeln!(buf, "{}}}", cur_pad);
            }
        } else {
            match term_op {
                "count" => {
                    let _ = writeln!(buf, "{}{}++;", cur_pad, cnt_var);
                }
                "sum" | "min" | "max" => {
                    if let Some(ts) = terminal_stage {
                        let val_c = eval_stage_expr(
                            ts,
                            ts.lambda_body,
                            &lhs_target,
                            &slot_a,
                            rhs_binding,
                            current_mapped.as_ref(),
                            ctx,
                            false,
                            &cur_pad,
                            buf,
                        );
                        let qv = ctx.next_tmp("qv");
                        let _ = writeln!(
                            buf,
                            "{}const {} {} = ({})({});",
                            cur_pad, spec.scalar_c_ty, qv, spec.scalar_c_ty, val_c
                        );
                        match term_op {
                            "max" => {
                                let _ = writeln!(
                                    buf,
                                    "{0}if (!{1} || {2} > {3}) {{ {3} = {2}; {1} = true; }}",
                                    cur_pad, found_var, qv, acc_var
                                );
                            }
                            "min" => {
                                let _ = writeln!(
                                    buf,
                                    "{0}if (!{1} || {2} < {3}) {{ {3} = {2}; {1} = true; }}",
                                    cur_pad, found_var, qv, acc_var
                                );
                            }
                            _ => {
                                emit_sum_update_stmt(
                                    &acc_var,
                                    &qv,
                                    &spec.scalar_c_ty,
                                    &cur_pad,
                                    buf,
                                );
                                let _ = writeln!(buf, "{}{} = true;", cur_pad, found_var);
                            }
                        }
                    }
                }
                "map" => {
                    if let Some(ref mv) = current_mapped {
                        let _ = writeln!(
                            buf,
                            "{0}if (!{1}) {{ {2} = ({3})({4}); {1} = true; }}",
                            cur_pad, found_var, acc_var, spec.scalar_c_ty, mv.c_var
                        );
                    }
                }
                _ => {
                    let _ = writeln!(buf, "{}{} = true; {} = true;", cur_pad, acc_var, found_var);
                }
            }
        }

        close_indent_braces(open_cnt, cur_pad, buf);
        true
    };

    let early_stop = (term_op == "any" || (!has_group_by && matches!(term_op, "map" | "where")))
        .then_some(found_var.as_str());
    let can_reorder_outer_scan = !matches!(term_op, "map" | "where")
        && !matches!(spec.scalar_c_ty.as_str(), "float" | "double");

    // 2. Emit scan & join execution according to `plan.join_plan`.
    match (plan.join_kind, &plan.join_plan, join_stage, &rhs_target) {
        // Case A: Single-region query
        (QueryJoinKind::None, _, _, _) | (_, _, None, _) | (_, _, _, None) => {
            let tag_a = format!("a_{}", qid);
            let (a_pad, a_braces) =
                emit_live_scan_open(&lhs_target, &tag_a, &slot_a, early_stop, &blk, out);
            let (pf_pad, pf_cnt) = emit_pre_filters_open(&a_pad, &mut semi_counter, ctx, out)?;
            if !emit_post_pipeline(&pf_pad, None, &mut semi_counter, ctx, out) {
                return None;
            }
            close_indent_braces(pf_cnt, pf_pad, out);
            emit_live_scan_close(a_braces, &blk, out);
        }

        // Case B: O(1) `DirectForeignKey` where LHS holds FK -> RHS (`a.Fk == b` / `a.Fk == b.Id`)
        (
            join_kind,
            QueryJoinPlan::DirectForeignKey {
                fk_on_lhs: true,
                fk_col,
                slot_comparison,
                extra_preds,
            },
            Some(js),
            Some(rhs_t),
        ) => {
            let tag_a = format!("a_{}", qid);
            let (a_pad, a_braces) =
                emit_live_scan_open(&lhs_target, &tag_a, &slot_a, early_stop, &blk, out);
            let (pf_pad, pf_cnt) = emit_pre_filters_open(&a_pad, &mut semi_counter, ctx, out)?;
            let fk_tag = format!("ab_{}", qid);
            let (fk_pad, fk_braces) = emit_fk_lookup_open(
                &lhs_target,
                &slot_a,
                fk_col,
                *slot_comparison,
                rhs_t,
                &slot_b,
                &fk_tag,
                &pf_pad,
                out,
            );
            let (ep_pad, ep_cnt) = emit_extra_preds_open(
                js,
                extra_preds,
                &lhs_target,
                &slot_a,
                (rhs_t, &slot_b),
                ctx,
                &fk_pad,
                out,
            );
            let downstream_rhs =
                (join_kind == QueryJoinKind::InnerJoin).then_some((rhs_t, slot_b.as_str()));
            if !emit_post_pipeline(&ep_pad, downstream_rhs, &mut semi_counter, ctx, out) {
                return None;
            }
            close_indent_braces(ep_cnt, ep_pad, out);
            close_indent_braces(fk_braces, fk_pad, out);
            close_indent_braces(pf_cnt, pf_pad, out);
            emit_live_scan_close(a_braces, &blk, out);
        }

        // Case C: O(1) `DirectForeignKey` where RHS holds FK -> LHS (`b.Fk == a`) on commutative `InnerJoin`
        (
            QueryJoinKind::InnerJoin,
            QueryJoinPlan::DirectForeignKey {
                fk_on_lhs: false,
                fk_col,
                slot_comparison,
                extra_preds,
            },
            Some(js),
            Some(rhs_t),
        ) if can_reorder_outer_scan => {
            let tag_b = format!("b_{}", qid);
            let (b_pad, b_braces) =
                emit_live_scan_open(rhs_t, &tag_b, &slot_b, early_stop, &blk, out);
            let fk_tag = format!("ba_{}", qid);
            let (fk_pad, fk_braces) = emit_fk_lookup_open(
                rhs_t,
                &slot_b,
                fk_col,
                *slot_comparison,
                &lhs_target,
                &slot_a,
                &fk_tag,
                &b_pad,
                out,
            );
            let (pf_pad, pf_cnt) = emit_pre_filters_open(&fk_pad, &mut semi_counter, ctx, out)?;
            let (ep_pad, ep_cnt) = emit_extra_preds_open(
                js,
                extra_preds,
                &lhs_target,
                &slot_a,
                (rhs_t, &slot_b),
                ctx,
                &pf_pad,
                out,
            );
            if !emit_post_pipeline(
                &ep_pad,
                Some((rhs_t, slot_b.as_str())),
                &mut semi_counter,
                ctx,
                out,
            ) {
                return None;
            }
            close_indent_braces(ep_cnt, ep_pad, out);
            close_indent_braces(pf_cnt, pf_pad, out);
            close_indent_braces(fk_braces, fk_pad, out);
            emit_live_scan_close(b_braces, &blk, out);
        }

        // Case D: Zero-`malloc` `HashEquiJoin` (stack table for `<= 1024`, VM slab for `> 1024` / `[Resizable]`)
        (
            join_kind,
            QueryJoinPlan::HashEquiJoin {
                lhs_key_expr,
                rhs_key_expr,
                extra_preds,
            },
            Some(js),
            Some(rhs_t),
        ) => {
            let use_hj_slab = rhs_t.plane.is_resizable || rhs_t.plane.capacity > 1024;
            let hj_bkt = format!("dk_hjbkt_{}", qid);
            let hj_max = format!("dk_hjmax_{}", qid);
            let hj_head = format!("dk_hjhead_{}", qid);
            let hj_tail = format!("dk_hjtail_{}", qid);
            let hj_next = format!("dk_hjnext_{}", qid);
            let hj_keys = format!("dk_hjkeys_{}", qid);
            let hj_slots = format!("dk_hjslots_{}", qid);
            let hj_len = format!("dk_hjlen_{}", qid);
            let hj_slab = format!("dk_hjslab_{}", qid);
            let hj_slab_bytes = format!("dk_hjslab_bytes_{}", qid);

            let run_pad: String;
            if !use_hj_slab {
                let max_n = rhs_t.plane.capacity.clamp(1, 1024);
                let buckets = (max_n * 2).next_power_of_two().max(16);
                let _ = writeln!(
                    out,
                    "{}enum {{ {} = {}u, {} = {}u }};",
                    blk, hj_bkt, buckets, hj_max, max_n
                );
                let _ = writeln!(out, "{}uint32_t {}[{}];", blk, hj_head, hj_bkt);
                let _ = writeln!(out, "{}uint32_t {}[{}];", blk, hj_tail, hj_bkt);
                let _ = writeln!(out, "{}uint32_t {}[{}];", blk, hj_next, hj_max);
                let _ = writeln!(out, "{}uint64_t {}[{}];", blk, hj_keys, hj_max);
                let _ = writeln!(out, "{}uint32_t {}[{}];", blk, hj_slots, hj_max);
                let _ = writeln!(out, "{}uint32_t {} = 0u;", blk, hj_len);
                let _ = writeln!(
                    out,
                    "{0}for (uint32_t dk_hi = 0u; dk_hi < {1}; dk_hi++) {{ {2}[dk_hi] = UINT32_MAX; {3}[dk_hi] = UINT32_MAX; }}",
                    blk, hj_bkt, hj_head, hj_tail
                );
                run_pad = blk.clone();
            } else {
                let rhs_live = region_live_count_expr(rhs_t);
                let _ = writeln!(out, "{}const uint32_t {} = {};", blk, hj_max, rhs_live);
                let _ = writeln!(out, "{}if ({} > 0u) {{", blk, hj_max);
                run_pad = format!("{}    ", blk);
                let _ = writeln!(
                    out,
                    "{}const uint32_t {} = dk_query_next_pow2_u32({} * 2u);",
                    run_pad, hj_bkt, hj_max
                );
                let _ = writeln!(
                    out,
                    "{}const size_t dk_hj_off_tail = dk_query_align64((size_t){} * sizeof(uint32_t));",
                    run_pad, hj_bkt
                );
                let _ = writeln!(
                    out,
                    "{}const size_t dk_hj_off_next = dk_hj_off_tail + dk_query_align64((size_t){} * sizeof(uint32_t));",
                    run_pad, hj_bkt
                );
                let _ = writeln!(
                    out,
                    "{}const size_t dk_hj_off_keys = dk_hj_off_next + dk_query_align64((size_t){} * sizeof(uint32_t));",
                    run_pad, hj_max
                );
                let _ = writeln!(
                    out,
                    "{}const size_t dk_hj_off_slots = dk_hj_off_keys + dk_query_align64((size_t){} * sizeof(uint64_t));",
                    run_pad, hj_max
                );
                let _ = writeln!(
                    out,
                    "{}const size_t {} = dk_query_align_page(dk_hj_off_slots + (size_t){} * sizeof(uint32_t));",
                    run_pad, hj_slab_bytes, hj_max
                );
                let _ = writeln!(
                    out,
                    "{}uint8_t *{} = (uint8_t *)dk_vm_reserve({});",
                    run_pad, hj_slab, hj_slab_bytes
                );
                let _ = writeln!(
                    out,
                    "{}dk_assert({} != NULL && dk_vm_commit({}, {}), \"query hash join vm slab\");",
                    run_pad, hj_slab, hj_slab, hj_slab_bytes
                );
                let _ = writeln!(
                    out,
                    "{}uint32_t *{} = (uint32_t *)(void *){};",
                    run_pad, hj_head, hj_slab
                );
                let _ = writeln!(
                    out,
                    "{}uint32_t *{} = (uint32_t *)(void *)({} + dk_hj_off_tail);",
                    run_pad, hj_tail, hj_slab
                );
                let _ = writeln!(
                    out,
                    "{}uint32_t *{} = (uint32_t *)(void *)({} + dk_hj_off_next);",
                    run_pad, hj_next, hj_slab
                );
                let _ = writeln!(
                    out,
                    "{}uint64_t *{} = (uint64_t *)(void *)({} + dk_hj_off_keys);",
                    run_pad, hj_keys, hj_slab
                );
                let _ = writeln!(
                    out,
                    "{}uint32_t *{} = (uint32_t *)(void *)({} + dk_hj_off_slots);",
                    run_pad, hj_slots, hj_slab
                );
                let _ = writeln!(out, "{}uint32_t {} = 0u;", run_pad, hj_len);
                let _ = writeln!(
                    out,
                    "{0}for (uint32_t dk_hi = 0u; dk_hi < {1}; dk_hi++) {{ {2}[dk_hi] = UINT32_MAX; {3}[dk_hi] = UINT32_MAX; }}",
                    run_pad, hj_bkt, hj_head, hj_tail
                );
            }

            // Build tail-linked bucket chains over RHS in ascending live-slot order.
            let tag_b = format!("hjb_{}", qid);
            let (b_pad, b_braces) =
                emit_live_scan_open(rhs_t, &tag_b, &slot_b, None, &run_pad, out);
            let rhs_key_u64 = eval_stage_expr(
                js,
                *rhs_key_expr,
                &lhs_target,
                "0u",
                Some((rhs_t, &slot_b)),
                None,
                ctx,
                true,
                &b_pad,
                out,
            );
            let _ = writeln!(out, "{}const uint64_t dk_rk = {};", b_pad, rhs_key_u64);
            let _ = writeln!(
                out,
                "{}const uint32_t dk_hb = dk_query_hash_u64(dk_rk) & ({} - 1u);",
                b_pad, hj_bkt
            );
            let _ = writeln!(
                out,
                "{}dk_assert({} < {}, \"query hash join table full\");",
                b_pad, hj_len, hj_max
            );
            let _ = writeln!(out, "{}const uint32_t dk_hn = {}++;", b_pad, hj_len);
            let _ = writeln!(out, "{}{}[dk_hn] = dk_rk;", b_pad, hj_keys);
            let _ = writeln!(out, "{}{}[dk_hn] = {};", b_pad, hj_slots, slot_b);
            let _ = writeln!(out, "{}{}[dk_hn] = UINT32_MAX;", b_pad, hj_next);
            let _ = writeln!(out, "{}if ({}[dk_hb] == UINT32_MAX) {{", b_pad, hj_tail);
            let _ = writeln!(out, "{}    {}[dk_hb] = dk_hn;", b_pad, hj_head);
            let _ = writeln!(out, "{}}} else {{", b_pad);
            let _ = writeln!(out, "{}    {}[{}[dk_hb]] = dk_hn;", b_pad, hj_next, hj_tail);
            let _ = writeln!(out, "{}}}", b_pad);
            let _ = writeln!(out, "{}{}[dk_hb] = dk_hn;", b_pad, hj_tail);
            emit_live_scan_close(b_braces, &run_pad, out);

            // Probe hash table from LHS.
            let tag_a = format!("hja_{}", qid);
            let (a_pad, a_braces) =
                emit_live_scan_open(&lhs_target, &tag_a, &slot_a, early_stop, &run_pad, out);
            let (pf_pad, pf_cnt) = emit_pre_filters_open(&a_pad, &mut semi_counter, ctx, out)?;
            let lhs_key_u64 = eval_stage_expr(
                js,
                *lhs_key_expr,
                &lhs_target,
                &slot_a,
                None,
                None,
                ctx,
                true,
                &pf_pad,
                out,
            );
            let _ = writeln!(out, "{}const uint64_t dk_lk = {};", pf_pad, lhs_key_u64);
            let _ = writeln!(
                out,
                "{}const uint32_t dk_hb = dk_query_hash_u64(dk_lk) & ({} - 1u);",
                pf_pad, hj_bkt
            );
            if join_kind == QueryJoinKind::SemiJoin {
                let semi_hit = format!("dk_semi_hit_{}", qid);
                let _ = writeln!(out, "{}bool {} = false;", pf_pad, semi_hit);
                let _ = writeln!(
                    out,
                    "{}for (uint32_t dk_hn = {}[dk_hb]; dk_hn != UINT32_MAX && !{}; dk_hn = {}[dk_hn]) {{",
                    pf_pad, hj_head, semi_hit, hj_next
                );
                let _ = writeln!(
                    out,
                    "{}    if ({}[dk_hn] != dk_lk) {{ continue; }}",
                    pf_pad, hj_keys
                );
                let _ = writeln!(
                    out,
                    "{}    const uint32_t {} = {}[dk_hn];",
                    pf_pad, slot_b, hj_slots
                );
                let _ = writeln!(out, "{}    (void){};", pf_pad, slot_b);
                let loop_inner = format!("{}    ", pf_pad);
                let (ep_pad, ep_cnt) = emit_extra_preds_open(
                    js,
                    extra_preds,
                    &lhs_target,
                    &slot_a,
                    (rhs_t, &slot_b),
                    ctx,
                    &loop_inner,
                    out,
                );
                let _ = writeln!(out, "{}{} = true;", ep_pad, semi_hit);
                close_indent_braces(ep_cnt, ep_pad, out);
                let _ = writeln!(out, "{}}}", pf_pad);
                let _ = writeln!(out, "{}if ({}) {{", pf_pad, semi_hit);
                let semi_pad = format!("{}    ", pf_pad);
                if !emit_post_pipeline(&semi_pad, None, &mut semi_counter, ctx, out) {
                    return None;
                }
                let _ = writeln!(out, "{}}}", pf_pad);
            } else {
                let stop_probe = early_stop
                    .map(|c| format!(" && !({})", c))
                    .unwrap_or_default();
                let _ = writeln!(
                    out,
                    "{}for (uint32_t dk_hn = {}[dk_hb]; dk_hn != UINT32_MAX{}; dk_hn = {}[dk_hn]) {{",
                    pf_pad, hj_head, stop_probe, hj_next
                );
                let _ = writeln!(
                    out,
                    "{}    if ({}[dk_hn] != dk_lk) {{ continue; }}",
                    pf_pad, hj_keys
                );
                let _ = writeln!(
                    out,
                    "{}    const uint32_t {} = {}[dk_hn];",
                    pf_pad, slot_b, hj_slots
                );
                let _ = writeln!(out, "{}    (void){};", pf_pad, slot_b);
                let loop_inner = format!("{}    ", pf_pad);
                let (ep_pad, ep_cnt) = emit_extra_preds_open(
                    js,
                    extra_preds,
                    &lhs_target,
                    &slot_a,
                    (rhs_t, &slot_b),
                    ctx,
                    &loop_inner,
                    out,
                );
                if !emit_post_pipeline(
                    &ep_pad,
                    Some((rhs_t, slot_b.as_str())),
                    &mut semi_counter,
                    ctx,
                    out,
                ) {
                    return None;
                }
                close_indent_braces(ep_cnt, ep_pad, out);
                let _ = writeln!(out, "{}}}", pf_pad);
            }
            close_indent_braces(pf_cnt, pf_pad, out);
            emit_live_scan_close(a_braces, &run_pad, out);

            if use_hj_slab {
                let _ = writeln!(
                    out,
                    "{}dk_vm_release({}, {});",
                    run_pad, hj_slab, hj_slab_bytes
                );
                let _ = writeln!(out, "{}}}", blk);
            }
        }

        // Case E: Bounded zero-`malloc` 64-slot liveness-word nested scan
        (join_kind, _, Some(js), Some(rhs_t)) => {
            let tag_a = format!("a_{}", qid);
            let tag_b = format!("b_{}", qid);
            let (a_pad, a_braces) =
                emit_live_scan_open(&lhs_target, &tag_a, &slot_a, early_stop, &blk, out);
            let (pf_pad, pf_cnt) = emit_pre_filters_open(&a_pad, &mut semi_counter, ctx, out)?;
            if join_kind == QueryJoinKind::SemiJoin {
                let semi_hit = format!("dk_semi_hit_{}", qid);
                let _ = writeln!(out, "{}bool {} = false;", pf_pad, semi_hit);
                let (b_pad, b_braces) =
                    emit_live_scan_open(rhs_t, &tag_b, &slot_b, Some(&semi_hit), &pf_pad, out);
                let join_pred = eval_stage_expr(
                    js,
                    js.lambda_body,
                    &lhs_target,
                    &slot_a,
                    Some((rhs_t, &slot_b)),
                    None,
                    ctx,
                    false,
                    &b_pad,
                    out,
                );
                let _ = writeln!(
                    out,
                    "{}if ({}) {{ {} = true; }}",
                    b_pad, join_pred, semi_hit
                );
                emit_live_scan_close(b_braces, &pf_pad, out);
                let _ = writeln!(out, "{}if ({}) {{", pf_pad, semi_hit);
                let semi_pad = format!("{}    ", pf_pad);
                if !emit_post_pipeline(&semi_pad, None, &mut semi_counter, ctx, out) {
                    return None;
                }
                let _ = writeln!(out, "{}}}", pf_pad);
            } else {
                let (b_pad, b_braces) =
                    emit_live_scan_open(rhs_t, &tag_b, &slot_b, early_stop, &pf_pad, out);
                let join_pred = eval_stage_expr(
                    js,
                    js.lambda_body,
                    &lhs_target,
                    &slot_a,
                    Some((rhs_t, &slot_b)),
                    None,
                    ctx,
                    false,
                    &b_pad,
                    out,
                );
                let _ = writeln!(out, "{}if ({}) {{", b_pad, join_pred);
                let match_pad = format!("{}    ", b_pad);
                if !emit_post_pipeline(
                    &match_pad,
                    Some((rhs_t, slot_b.as_str())),
                    &mut semi_counter,
                    ctx,
                    out,
                ) {
                    return None;
                }
                let _ = writeln!(out, "{}}}", b_pad);
                emit_live_scan_close(b_braces, &pf_pad, out);
            }
            close_indent_braces(pf_cnt, pf_pad, out);
            emit_live_scan_close(a_braces, &blk, out);
        }
    }

    // 3. Finalize deterministic first-seen group fold & release `group_by` VM slab if used.
    if let Some((use_vm_slab, _)) = group_info {
        if grp_needs_vals {
            let init_v = init_val_for_agg(&spec.scalar_c_ty, term_op);
            let _ = writeln!(out, "{}{} {} = {};", blk, spec.scalar_c_ty, acc_var, init_v);
            let _ = writeln!(
                out,
                "{}const bool {} = ({} > 0u);",
                blk, found_var, grp_cnt_var
            );
            let _ = writeln!(
                out,
                "{}for (uint32_t dk_gi = 0u; dk_gi < {}; dk_gi++) {{",
                blk, grp_cnt_var
            );
            let _ = writeln!(
                out,
                "{}    const {} dk_gv = {}[dk_gi];",
                blk, spec.scalar_c_ty, grp_vals_var
            );
            let _ = writeln!(out, "{}    if (dk_gi == 0u) {{", blk);
            let _ = writeln!(out, "{}        {} = dk_gv;", blk, acc_var);
            let _ = writeln!(out, "{}    }} else {{", blk);
            let fold_pad = format!("{}        ", blk);
            match term_op {
                "max" => {
                    let _ = writeln!(
                        out,
                        "{}if (dk_gv > {}) {{ {} = dk_gv; }}",
                        fold_pad, acc_var, acc_var
                    );
                }
                "min" => {
                    let _ = writeln!(
                        out,
                        "{}if (dk_gv < {}) {{ {} = dk_gv; }}",
                        fold_pad, acc_var, acc_var
                    );
                }
                _ => {
                    emit_sum_update_stmt(&acc_var, "dk_gv", &spec.scalar_c_ty, &fold_pad, out);
                }
            }
            let _ = writeln!(out, "{}    }}", blk);
            let _ = writeln!(out, "{}}}", blk);
        }
        if use_vm_slab {
            let _ = writeln!(
                out,
                "{}if ({} != NULL) {{ dk_vm_release({}, {}); }}",
                blk, grp_slab_var, grp_slab_var, grp_slab_bytes_var
            );
        }
    }

    // 4. Emit hoisted assignment or return statement (with short-circuit fallback & scope cleanup).
    match sink {
        MultiQuerySink::HoistVar { var_name, .. } => {
            let rhs_expr = if term_op == "count" {
                if has_group_by {
                    grp_cnt_var
                } else {
                    cnt_var
                }
            } else if term_op == "any" {
                found_var
            } else {
                let some_c = emit_some_c(&spec.opt_ty, &acc_var);
                let none_c = emit_none_c(&spec.opt_ty);
                format!("{} ? {} : {}", found_var, some_c, none_c)
            };
            let _ = writeln!(out, "{}{} = {};", blk, var_name, rhs_expr);
            let _ = writeln!(out, "{}}}", indent);
        }
        MultiQuerySink::Return { fallback } => {
            let ret_ty = resolve_c23_alias_type_ref(&ctx.ret_ty, ctx.module);
            let wrap_result = |val_c: String| -> String {
                if let Some(ref err_ty) = ret_ty.error_ty {
                    let rname = result_struct_name(&ret_ty.name, &err_ty.name);
                    format!("({}){{ .is_ok = true, .ok = ({}) }}", rname, val_c)
                } else {
                    val_c
                }
            };
            let emit_return_val =
                |val_c: String, pad: &str, ctx: &mut FnGenCtx<'a>, buf: &mut String| {
                    let wrapped = wrap_result(val_c);
                    if ctx.has_owned_resources() {
                        let ret_c_ty = if let Some(ref err_ty) = ret_ty.error_ty {
                            result_struct_name(&ret_ty.name, &err_ty.name)
                        } else {
                            c_type_of(&ret_ty, ctx.module)
                        };
                        let ret_tmp = ctx.next_tmp("qret");
                        let _ =
                            writeln!(buf, "{}const {} {} = {};", pad, ret_c_ty, ret_tmp, wrapped);
                        ctx.emit_cleanup(pad, buf);
                        let _ = writeln!(buf, "{}return {};", pad, ret_tmp);
                    } else {
                        let _ = writeln!(buf, "{}return {};", pad, wrapped);
                    }
                };

            if term_op == "count" {
                let count_val = if has_group_by { grp_cnt_var } else { cnt_var };
                let ok_ty = TypeRef {
                    error_ty: None,
                    ..ret_ty.clone()
                };
                let val_c = if ok_ty.optional {
                    emit_some_c(&ok_ty, &count_val)
                } else {
                    count_val
                };
                emit_return_val(val_c, &blk, ctx, out);
            } else if term_op == "any" {
                let ok_ty = TypeRef {
                    error_ty: None,
                    ..ret_ty.clone()
                };
                let val_c = if ok_ty.optional {
                    emit_some_c(&ok_ty, &found_var)
                } else {
                    found_var
                };
                emit_return_val(val_c, &blk, ctx, out);
            } else {
                let ok_ty = TypeRef {
                    error_ty: None,
                    ..ret_ty.clone()
                };
                let _ = writeln!(out, "{}if ({}) {{", blk, found_var);
                let then_pad = format!("{}    ", blk);
                let some_val = if ok_ty.optional {
                    emit_some_c(&ok_ty, &acc_var)
                } else {
                    acc_var
                };
                emit_return_val(some_val, &then_pad, ctx, out);
                let _ = writeln!(out, "{}}} else {{", blk);
                let else_pad = format!("{}    ", blk);
                let none_val = match fallback {
                    Some(fb_eid) => {
                        hoist_switch_exprs(fb_eid, Some(&ok_ty), ctx, &else_pad, out);
                        emit_expr_as(fb_eid, &ok_ty, ctx)
                    }
                    None if ok_ty.optional => emit_none_c(&ok_ty),
                    None => init_val_for_agg(&spec.scalar_c_ty, "sum"),
                };
                emit_return_val(none_val, &else_pad, ctx, out);
                let _ = writeln!(out, "{}}}", blk);
            }
            let _ = writeln!(out, "{}}}", indent);
        }
    }

    Some(spec)
}

#[cfg(test)]
mod tests {
    use super::super::emit_c23;
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    fn emit_ok(src: &str) -> String {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(
            !diags.has_errors(),
            "parse errors:\n{}",
            diags.to_human("test.dk")
        );
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "DIR errors:\n{}",
            diags.to_human("test.dk")
        );
        emit_c23(&module, &dir)
    }

    fn assert_strict_c11(c23: &str) {
        use std::io::Write as _;
        use std::path::PathBuf;
        use std::process::{Command, Stdio};

        let poc_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("poc");
        let Ok(mut cc) = Command::new("clang")
            .args([
                "-std=c11",
                "-O2",
                "-Wall",
                "-Wextra",
                "-Wpedantic",
                "-Wtype-limits",
                "-Werror",
                "-I",
                poc_dir.to_str().unwrap(),
                "-x",
                "c",
                "-fsyntax-only",
                "-",
            ])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        else {
            return;
        };
        cc.stdin.take().unwrap().write_all(c23.as_bytes()).unwrap();
        let output = cc.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "clang strict C11 failed:\n{}\n--- C23 ---\n{}",
            String::from_utf8_lossy(&output.stderr),
            c23
        );
    }

    #[test]
    fn f2_emits_single_fused_loop_with_simd_pragma_for_linear_and_epoch_pipelines() {
        let c_lin = emit_ok(
            r#"
namespace Test.F2LinearEmit;

[Monotonic]
region Bodies[64] {
    f32 Pos;
    f32 Vel;
    f32 Acc;
}

void ApplyGravity(Bodies b, f32 g) {
    foreach (var e in b) { e.Acc = g; }
}

void IntegrateVel(Bodies b, f32 dt) {
    foreach (var e in b) { e.Vel = e.Vel + e.Acc * dt; }
}

void IntegratePos(Bodies b, f32 dt) {
    parallel foreach (var e in b) { e.Pos = e.Pos + e.Vel * dt; }
}

pipeline Step(Bodies b, f32 dt) {
    ApplyGravity(b, -9.81f);
    IntegrateVel(b, dt);
    IntegratePos(b, dt);
}

i32 Main() {
    using var b = Bodies.Init();
    var id = b.SpawnDefault();
    b[id].Vel = 1.0f;
    Step(b, 0.5f);
    return 0;
}
"#,
        );
        assert!(
            c_lin.contains("/* F2/U3 polyhedral fused pipeline pass: waves 0..=2 on b */"),
            "expected fused comment in C23:\n{c_lin}"
        );
        assert!(
            c_lin.contains("DK_SIMD_LOOP_PRAGMA") && c_lin.contains("clang loop vectorize(enable)"),
            "pure float fused loop should emit DK_SIMD_LOOP_PRAGMA:\n{c_lin}"
        );
        let step_start = c_lin.rfind("void dk_Step(").expect("dk_Step definition");
        let step_body = &c_lin[step_start..];
        let step_end = step_body.find("\n}\n").unwrap_or(step_body.len());
        let step_fn = &step_body[..step_end];
        assert!(
            !step_fn.contains("dk_ApplyGravity(")
                && !step_fn.contains("dk_IntegrateVel(")
                && !step_fn.contains("dk_IntegratePos("),
            "fused pipeline should inline stage loops instead of calling separate functions:\n{step_fn}"
        );
        assert!(
            step_fn.contains("col_Pos")
                && step_fn.contains("col_Vel")
                && step_fn.contains("col_Acc"),
            "fused loop must hoist column pointers once across all stages:\n{step_fn}"
        );
        assert_strict_c11(&c_lin);

        let c_epoch = emit_ok(
            r#"
namespace Test.F2EpochEmit;

[StrictEpoch]
region Items[128] {
    u32 A;
    u32 B;
}

void S1(Items r, u32 scale) {
    foreach (var e in r) { e.A = e.A +% scale; }
}

void S2(Items r, u32 scale) {
    foreach (var e in r) { e.B = e.A +% scale; }
}

pipeline Pipe(Items r, u32 scale) {
    S1(r, scale);
    S2(r, 1);
}

i32 Main() {
    using var r = Items.Init();
    var id = r.SpawnDefault();
    r[id].A = 5;
    Pipe(r, 3);
    Assert(r[id].B == 9);
    return 0;
}
"#,
        );
        assert!(
            c_epoch.contains("/* F2/U3 polyhedral fused pipeline pass: waves 0..=1 on r */")
                && c_epoch.contains("== ~0ULL")
                && c_epoch.contains("dk_ctz64("),
            "epoch-tracked fused pipeline should emit 64-slot dense + TZCNT scan:\n{c_epoch}"
        );
        assert_strict_c11(&c_epoch);
    }

    #[test]
    fn f7_emits_zero_malloc_fk_join_hash_join_semi_join_map_group_by_vm_slab_and_coalesce() {
        let c23 = emit_ok(
            r#"
namespace Test.F7Emit;

[StrictEpoch]
region Users[64] {
    u32 Dept;
    u32 Tier;
    bool Active;
}

region Orders[128] {
    Id<Users> UserId;
    u32 Dept;
    u64 Amount;
}

region BigLogs[2048] {
    u32 Category;
    u64 Bytes;
}

u64? TotalActiveBareFk(in Orders orders, in Users users) {
    return query(orders)
        |> join(users, (o, u) => o.UserId == u && u.Active)
        |> sum((o, u) => o.Amount);
}

u32 CountHashEqui(in Orders orders, in Users users) {
    return query(orders)
        |> join(users, (o, u) => o.Dept == u.Dept)
        |> count();
}

u32 CountSemi(in Orders orders, in Users users) {
    return query(orders)
        |> semi_join(users, (o, u) => o.UserId == u)
        |> where(o => o.Amount > 10)
        |> count();
}

u64? MaxDeptPayroll(in Orders orders) {
    return query(orders)
        |> group_by(o => o.Dept)
        |> max(o => o.Amount);
}

u64? BigCategoryMax(in BigLogs logs) {
    return query(logs)
        |> group_by(l => l.Category)
        |> max(l => l.Bytes);
}

i32 Main() {
    using var users = Users.Init();
    using var orders = Orders.Init();
    using var logs = BigLogs.Init();
    var u1 = users.SpawnDefault();
    users[u1].Dept = 1;
    users[u1].Tier = 5;
    users[u1].Active = true;
    var o1 = orders.SpawnDefault();
    orders[o1].UserId = u1;
    orders[o1].Dept = 1;
    orders[o1].Amount = 20;
    var o2 = orders.SpawnDefault();
    orders[o2].UserId = u1;
    orders[o2].Dept = 1;
    orders[o2].Amount = 22;

    var cUsers = query(users) |> count();
    var cOrders = query(orders) |> count();
    var distinctDepts = query(orders) |> group_by(o => o.Dept) |> count();
    u64 inlineJoined = (query(orders)
        |> join(users, (o, u) => o.UserId == u)
        |> sum((o, u) => o.Amount))
        ?? 0;
    u64 inlineMapped = (query(orders)
        |> where(o => o.Amount > 0)
        |> map(o => o.Amount * 2)
        |> sum(v => v))
        ?? 0;
    u64 fkTotal = TotalActiveBareFk(orders, users) ?? 0;
    u32 eqCnt = CountHashEqui(orders, users);
    u32 semiCnt = CountSemi(orders, users);
    u64 maxDept = MaxDeptPayroll(orders) ?? 0;
    u64 bigMax = BigCategoryMax(logs) ?? 0;
    Assert(cUsers == 1 && cOrders == 2 && distinctDepts == 1);
    Assert(inlineJoined == 42 && inlineMapped == 84 && fkTotal == 42);
    Assert(eqCnt == 2 && semiCnt == 2 && maxDept == 42 && bigMax == 0);
    return 0;
}
"#,
        );
        assert!(
            !c23.contains("malloc(") && !c23.contains("calloc(") && !c23.contains("realloc("),
            "F7 query codegen must remain strictly zero-malloc:\n{c23}"
        );
        assert!(
            c23.contains("dk_region_try_get("),
            "FK join on StrictEpoch Users should emit O(1) dk_region_try_get:\n{c23}"
        );
        assert!(
            c23.contains("dk_query_hash_u64("),
            "equi-join and group_by should emit zero-malloc hash helper:\n{c23}"
        );
        assert!(
            c23.contains("dk_vm_reserve(") && c23.contains("dk_vm_release("),
            "group_by on BigLogs[2048] (> 1024) should use dk_vm_reserve/dk_vm_release slab:\n{c23}"
        );
        assert_strict_c11(&c23);
    }

    #[test]
    fn wave2_mpk_no_fuse_any_short_circuit_switch_coalesce_page_gran_and_fk_slab_cap() {
        // 1. [HIGH-5] `[Mpk]` region must not fuse pipeline waves
        let c_mpk = emit_ok(
            r#"
namespace Test.Wave2MpkEmit;

[Mpk]
region Vault[64] {
    u32 A;
    u32 B;
}

void S1(Vault r) { foreach (var e in r) { e.A = e.A +% 1; } }
void S2(Vault r) { foreach (var e in r) { e.B = e.A +% 2; } }

pipeline Pipe(Vault r) {
    S1(r);
    S2(r);
}
"#,
        );
        assert!(
            !c_mpk.contains("F2/U3 polyhedral fused pipeline pass"),
            "[Mpk] pipeline must not emit fused pass:\n{c_mpk}"
        );
        assert_strict_c11(&c_mpk);

        // 2. [MED-2] + [C4] + [H4] + [M6]:
        //    - `any(pred)` over joined + VM-slab hash join (short-circuits and releases VM slab)
        //    - `(query(orders) |> sum(o => o.Amount)) ?? switch (flag) { case true: 1; default: 2; }`
        //    - `dk_query_align_page` uses `dk_os_page_granularity()` (never hardcoded `4095u`)
        //    - `DirectForeignKey` + `group_by` VM slab caps by `lhs_live` & `static_max_groups`, NOT `lhs * rhs`
        let c_w2 = emit_ok(
            r#"
namespace Test.Wave2QueryFixes;

region BigUsers[2048] {
    u32 Dept;
    bool Active;
}

region BigOrders[2048] {
    Id<BigUsers> UserId;
    u32 Dept;
    u64 Amount;
}

bool HasActiveFk(in BigOrders orders, in BigUsers users) {
    return query(orders)
        |> join(users, (o, u) => o.UserId == u)
        |> any((o, u) => u.Active && o.Amount > 50);
}

bool HasHashMatch(in BigOrders orders, in BigUsers users) {
    return query(orders)
        |> join(users, (o, u) => o.Dept == u.Dept)
        |> any((o, u) => o.Amount > 10);
}

u64? BigFkGroupedMax(in BigOrders orders, in BigUsers users) {
    return query(orders)
        |> join(users, (o, u) => o.UserId == u)
        |> group_by((o, u) => o.Dept)
        |> max((o, u) => o.Amount);
}

u64 SwitchFallbackCoalesce(in BigOrders orders, bool flag) {
    u64 val = (query(orders) |> sum(o => o.Amount)) ?? (switch (flag) { case true: 1; default: 2; });
    return val;
}

i32 Main() {
    using var users = BigUsers.Init();
    using var orders = BigOrders.Init();
    var u1 = users.SpawnDefault();
    users[u1].Dept = 3;
    users[u1].Active = true;
    var o1 = orders.SpawnDefault();
    orders[o1].UserId = u1;
    orders[o1].Dept = 3;
    orders[o1].Amount = 75;

    bool a1 = HasActiveFk(orders, users);
    bool a2 = HasHashMatch(orders, users);
    bool a3 = query(orders) |> where(o => o.Amount > 0) |> any(o => o.Amount == 75);
    u64 g1 = BigFkGroupedMax(orders, users) ?? 0;
    u64 c1 = SwitchFallbackCoalesce(orders, true);
    Assert(a1 && a2 && a3 && g1 == 75 && c1 == 75);
    return 0;
}
"#,
        );
        assert!(
            c_w2.contains("dk_os_page_granularity()") && !c_w2.contains("4095u"),
            "dk_query_align_page must use dk_os_page_granularity() instead of 4095u:\n{c_w2}"
        );
        // Verify BigFkGroupedMax uses lhs_live capped to 2048u (NOT lhs * rhs multiplication)
        let grp_start = c_w2
            .find("DkOpt_u64 dk_BigFkGroupedMax(")
            .and_then(|pos| {
                c_w2[pos..]
                    .find("DkOpt_u64 dk_BigFkGroupedMax(")
                    .map(|_| c_w2.rfind("DkOpt_u64 dk_BigFkGroupedMax(").unwrap())
            })
            .expect("dk_BigFkGroupedMax definition");
        let grp_body = &c_w2[grp_start..];
        let grp_end = grp_body.find("\n}\n").unwrap_or(grp_body.len());
        let grp_fn = &grp_body[..grp_end];
        assert!(
            !grp_fn.contains("UINT32_C(16777216)") && grp_fn.contains("2048u"),
            "DirectForeignKey group_by VM slab must bound by lhs_live/static_max_groups, not lhs*rhs:\n{grp_fn}"
        );
        // Verify HashEquiJoin + any releases VM slab even with early-stop
        let hash_start = c_w2
            .rfind("bool dk_HasHashMatch(")
            .expect("dk_HasHashMatch definition");
        let hash_body = &c_w2[hash_start..];
        let hash_end = hash_body.find("\n}\n").unwrap_or(hash_body.len());
        let hash_fn = &hash_body[..hash_end];
        assert!(
            hash_fn.contains("&& !(") && hash_fn.contains("dk_vm_release("),
            "any() over HashEquiJoin VM slab must short-circuit and release slab:\n{hash_fn}"
        );
        assert_strict_c11(&c_w2);

        // 3. [MED-2] Zero-arg `any()` C23 emission + strict C11 compilation
        let mut z_diags = DiagnosticBag::new();
        let mut z_mod = parse_module(
            r#"
namespace Test.Wave2AnyZeroArgEmit;
region Items[32] { u32 Val; }
bool AnyPositive(in Items items) {
    return query(items) |> where(i => i.Val > 0) |> count();
}
i32 Main() {
    using var items = Items.Init();
    var id = items.SpawnDefault();
    items[id].Val = 7;
    Assert(AnyPositive(items));
    return 0;
}
"#,
            &mut z_diags,
        );
        assert!(!z_diags.has_errors());
        for expr in &mut z_mod.arena.exprs {
            if let dekker_front::ast::Expr::Query { stages, .. } = expr {
                if let Some(last) = stages.last_mut() {
                    last.op = "any".to_string();
                    last.is_zero_arg = true;
                }
            }
        }
        let z_dir = lower_to_dir(&z_mod, &mut z_diags);
        assert!(
            !z_diags.has_errors(),
            "zero-arg any() DIR errors:\n{}",
            z_diags.to_human("zero_any.dk")
        );
        let c_zero_any = emit_c23(&z_mod, &z_dir);
        assert!(
            c_zero_any.contains("= true;") && c_zero_any.contains("&& !("),
            "zero-arg any() should emit short-circuiting bool scan:\n{c_zero_any}"
        );
        assert_strict_c11(&c_zero_any);
    }
}
