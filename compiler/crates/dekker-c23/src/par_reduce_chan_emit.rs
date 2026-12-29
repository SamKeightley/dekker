#![forbid(unsafe_code)]

//! P2.9 Shard A (`dekker-c23`):
//! - `R026` Deterministic Parallel Reductions (`reduce(acc : op)`)
//! - `R030` Bounded Lock-Free `Channel<OwnedId<R>, Cap>` (`DkChannel`)
//! - `R031` SIMD Vectorizable Loop Pragmas (`DirFn.vectorizable_loops`)

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use dekker_dir::comptime::ConstValue;
use dekker_dir::par_reduce_chan::{match_reduction_update_stmt, resolve_valid_channel_cap};
use dekker_dir::{DirModule, DirRegion};
use dekker_front::ast::{
    AstArena, BinaryOp, Expr, ExprId, Module, PatternKind, ReduceClause, ReduceOp, Stmt, StmtId,
    SwitchArm, SwitchPattern, TypeRef,
};

use super::{
    c_scalar_type, c_type_of, collect_free_vars_stmts, collect_par_captures,
    collect_referenced_cols_stmts, emit_expr, emit_expr_as, emit_par_cap_fill,
    emit_par_cap_typedef, emit_scoped_stmts, emit_stmt, estimate_parallel_foreach_work_weight,
    fork_for_parallel_helper, hoist_switch_exprs, infer_expr_c_type, infer_pattern_err_c_type,
    infer_pattern_ok_c_type, insert_coalesce_temps, is_linear_region, merge_helper_ctx,
    parallel_foreach_is_safe, resolve_c23_alias_type_ref, silicon_emit, span_const_ptr_decl,
    strip_outer_parens, unwrap_grouped_expr_arena, CursorBinding, FnGenCtx, ParCapField,
    ScopeCleanup,
};

pub(crate) fn emit_runtime_helpers(_module: &Module, _dir: &DirModule, out: &mut String) {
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

    out.push_str(
        "#ifndef DK_CHANNEL_DEFINED\n\
         #define DK_CHANNEL_DEFINED\n\
         typedef DkIdChannel DkChannel;\n\
         #endif\n\n",
    );

    out.push_str(
        "DK_MAYBE_UNUSED static inline void dk_chan_init(DkChannel *ch, uint32_t cap) {\n\
         \x20   dk_assert(ch != NULL, \"Channel.Init null\");\n\
         \x20   dk_assert(dk_channel_init(ch, cap), \"Channel.Init failed\");\n\
         }\n\n\
         DK_MAYBE_UNUSED static inline void dk_chan_free(DkChannel *ch) {\n\
         \x20   if (ch != NULL) {\n\
         \x20       dk_channel_close(ch);\n\
         \x20       dk_channel_free(ch);\n\
         \x20   }\n\
         }\n\n\
         DK_MAYBE_UNUSED static inline void dk_chan_close(DkChannel *ch) {\n\
         \x20   if (ch != NULL) {\n\
         \x20       dk_channel_close(ch);\n\
         \x20   }\n\
         }\n\n\
         DK_MAYBE_UNUSED static inline bool dk_chan_is_closed(const DkChannel *ch) {\n\
         \x20   return dk_channel_is_closed(ch);\n\
         }\n\n\
         DK_MAYBE_UNUSED static inline uint32_t dk_chan_capacity(const DkChannel *ch) {\n\
         \x20   return dk_channel_capacity(ch);\n\
         }\n\n\
         DK_MAYBE_UNUSED static inline uint32_t dk_chan_len(const DkChannel *ch) {\n\
         \x20   return dk_channel_len(ch);\n\
         }\n\n\
         DK_MAYBE_UNUSED static inline void dk_chan_send(DkChannel *ch, DkId id) {\n\
         \x20   dk_assert(ch != NULL && id != DK_ID_NONE, \"Channel.Send invalid handle\");\n\
         \x20   dk_assert(dk_channel_send(ch, id), \"Channel.Send on closed channel\");\n\
         }\n\n\
         DK_MAYBE_UNUSED static inline DkId dk_chan_try_send_opt(DkChannel *ch, DkId id) {\n\
         \x20   dk_assert(ch != NULL && id != DK_ID_NONE, \"Channel.TrySend invalid handle\");\n\
         \x20   return dk_channel_try_send(ch, id) ? DK_ID_NONE : id;\n\
         }\n\n\
         DK_MAYBE_UNUSED static inline bool dk_chan_try_recv_out(DkChannel *ch, DkId *out_id) {\n\
         \x20   if (ch == NULL || out_id == NULL) { return false; }\n\
         \x20   if (dk_channel_try_recv(ch, out_id)) {\n\
         \x20       return true;\n\
         \x20   }\n\
         \x20   *out_id = DK_ID_NONE;\n\
         \x20   return false;\n\
         }\n\n\
         DK_MAYBE_UNUSED static inline DkId dk_chan_try_recv_opt(DkChannel *ch) {\n\
         \x20   DkId out_id = DK_ID_NONE;\n\
         \x20   return dk_chan_try_recv_out(ch, &out_id) ? out_id : DK_ID_NONE;\n\
         }\n\n",
    );
}

pub(crate) fn emit_free_channel(name: &str, indent: &str, out: &mut String) {
    let _ = writeln!(out, "{}dk_chan_free(&{});", indent, name);
}

// ============================================================================
// `R030` `Channel<OwnedId<R>, Cap>` C11/C23 Lowering
// ============================================================================

fn resolve_cap_u32(cap_raw: &str, ctx: &FnGenCtx<'_>) -> u32 {
    if let Some(cap) = resolve_valid_channel_cap(cap_raw, &ctx.dir.const_values) {
        return cap;
    }
    let trimmed = cap_raw.trim();
    if let Some(ConstValue::Int(v)) = ctx.const_env.get(trimmed) {
        if let Ok(c) = u32::try_from(*v) {
            if c >= 2 && c.is_power_of_two() {
                return c;
            }
        }
    }
    16
}

fn match_channel_init_call(
    expr_id: ExprId,
    ty: Option<&TypeRef>,
    ctx: &FnGenCtx<'_>,
) -> Option<(String, u32)> {
    let arena = &ctx.module.arena;
    let u = unwrap_grouped_expr_arena(expr_id, arena);
    let Expr::Call { callee, args } = arena.expr(u) else {
        return None;
    };
    if !args.is_empty() {
        return None;
    }
    let Expr::Field { base, field } = arena.expr(*callee) else {
        return None;
    };
    let method = arena.text.resolve(*field);
    if !matches!(method, "Init" | "Create") {
        return None;
    }
    let base_u = unwrap_grouped_expr_arena(*base, arena);
    match arena.expr(base_u) {
        Expr::GenericInst { name, type_args } if arena.text.resolve(*name) == "Channel" => {
            let dummy = TypeRef {
                name: "Channel".to_string(),
                unit: (!type_args.is_empty()).then(|| type_args.join(", ")),
                optional: false,
                refinement: None,
                error_ty: None,
                span: Default::default(),
            };
            let erased = resolve_c23_alias_type_ref(&dummy, ctx.module);
            let (reg_raw, cap_raw) = erased.split_channel()?;
            Some((reg_raw.to_string(), resolve_cap_u32(cap_raw, ctx)))
        }
        Expr::Ident(sym) => {
            let bname = arena.text.resolve(*sym);
            if let Some(alias) = ctx.module.type_aliases.iter().find(|ta| ta.name == bname) {
                let resolved = resolve_c23_alias_type_ref(&alias.base_ty, ctx.module);
                if let Some((reg_raw, cap_raw)) = resolved.split_channel() {
                    return Some((reg_raw.to_string(), resolve_cap_u32(cap_raw, ctx)));
                }
            }
            if bname == "Channel" {
                let hint = ty
                    .cloned()
                    .or_else(|| ctx.dir.expr_types.get(&u).cloned())
                    .or_else(|| ctx.dir.expr_types.get(&expr_id).cloned())?;
                let resolved = resolve_c23_alias_type_ref(&hint, ctx.module);
                let (reg_raw, cap_raw) = resolved.split_channel()?;
                return Some((reg_raw.to_string(), resolve_cap_u32(cap_raw, ctx)));
            }
            None
        }
        _ => None,
    }
}

fn resolve_channel_receiver(base: ExprId, ctx: &FnGenCtx<'_>) -> Option<(String, u32, String)> {
    let arena = &ctx.module.arena;
    let base_u = unwrap_grouped_expr_arena(base, arena);
    if let Expr::Ident(sym) = arena.expr(base_u) {
        let bname = arena.text.resolve(*sym);
        if let Some(found) = ctx.channel_ptr_expr(bname) {
            return Some(found);
        }
    }
    let ty = ctx
        .dir
        .expr_types
        .get(&base_u)
        .or_else(|| ctx.dir.expr_types.get(&base))?;
    let resolved = resolve_c23_alias_type_ref(ty, ctx.module);
    let (reg_raw, cap_raw) = resolved.split_channel()?;
    let cap = resolve_cap_u32(cap_raw, ctx);
    let ptr_expr = format!("&({})", emit_expr(base_u, ctx));
    Some((reg_raw.to_string(), cap, ptr_expr))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn try_emit_channel_var_decl(
    is_using: bool,
    ty: Option<&TypeRef>,
    vname: &str,
    init: ExprId,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> bool {
    let Some((reg_name, cap)) = match_channel_init_call(init, ty, ctx) else {
        return false;
    };
    let _ = writeln!(out, "{}DkChannel {};", indent, vname);
    let _ = writeln!(out, "{}dk_chan_init(&{}, {}u);", indent, vname, cap);
    ctx.channel_vars
        .insert(vname.to_string(), (reg_name, cap, false));
    ctx.ref_vars.remove(vname);
    let fn_returns_channel = resolve_c23_alias_type_ref(&ctx.ret_ty, ctx.module).name == "Channel";
    if is_using || !fn_returns_channel {
        ctx.scope_cleanups
            .push(ScopeCleanup::FreeChannel(vname.to_string()));
    }
    true
}

enum ChannelCondMatch {
    /// `[prefix &&] ch.TryRecv(out var id)`
    TryRecvOut {
        prefix: Option<ExprId>,
        reg_name: String,
        ch_ptr: String,
        out_var: String,
    },
    /// `[prefix &&] (ch.TryRecv() is some [var id])` or `[prefix &&] (ch.TrySend(move x) is some [var id])`
    OptCallIsSome {
        prefix: Option<ExprId>,
        reg_name: String,
        call_expr: ExprId,
        binding: Option<String>,
    },
}

fn match_channel_opt_call_region(expr_id: ExprId, ctx: &FnGenCtx<'_>) -> Option<String> {
    let arena = &ctx.module.arena;
    let u = unwrap_grouped_expr_arena(expr_id, arena);
    let Expr::Call { callee, args } = arena.expr(u) else {
        return None;
    };
    let Expr::Field { base, field } = arena.expr(*callee) else {
        return None;
    };
    let method = arena.text.resolve(*field);
    let (reg_name, _, _) = resolve_channel_receiver(*base, ctx)?;
    match method {
        "TryRecv" if args.is_empty() => Some(reg_name),
        "TrySend" if args.len() == 1 => Some(reg_name),
        _ => None,
    }
}

fn match_single_channel_cond(
    cond: ExprId,
    prefix: Option<ExprId>,
    ctx: &FnGenCtx<'_>,
) -> Option<ChannelCondMatch> {
    let arena = &ctx.module.arena;
    let u = unwrap_grouped_expr_arena(cond, arena);
    match arena.expr(u) {
        Expr::Call { callee, args } if args.len() == 1 => {
            let Expr::OutVar(out_sym) = arena.expr(args[0]) else {
                return None;
            };
            let Expr::Field { base, field } = arena.expr(*callee) else {
                return None;
            };
            if arena.text.resolve(*field) != "TryRecv" {
                return None;
            }
            let (reg_name, _, ch_ptr) = resolve_channel_receiver(*base, ctx)?;
            Some(ChannelCondMatch::TryRecvOut {
                prefix,
                reg_name,
                ch_ptr,
                out_var: arena.text.resolve(*out_sym).to_string(),
            })
        }
        Expr::IsPattern {
            scrutinee,
            kind: PatternKind::Some,
            binding,
        } => {
            let reg_name = match_channel_opt_call_region(*scrutinee, ctx)?;
            let bname = binding.map(|s| arena.text.resolve(s).to_string());
            Some(ChannelCondMatch::OptCallIsSome {
                prefix,
                reg_name,
                call_expr: *scrutinee,
                binding: bname,
            })
        }
        _ => None,
    }
}

fn match_channel_cond(cond: ExprId, ctx: &FnGenCtx<'_>) -> Option<ChannelCondMatch> {
    let arena = &ctx.module.arena;
    let u = unwrap_grouped_expr_arena(cond, arena);
    if let Some(direct) = match_single_channel_cond(u, None, ctx) {
        return Some(direct);
    }
    if let Expr::Binary {
        op: BinaryOp::And,
        lhs,
        rhs,
    } = arena.expr(u)
    {
        return match_single_channel_cond(*rhs, Some(*lhs), ctx);
    }
    None
}

fn bind_channel_handle_in_ctx(var_name: &str, reg_name: &str, ctx: &mut FnGenCtx<'_>) {
    ctx.var_c_types
        .insert(var_name.to_string(), "DkId".to_string());
    ctx.optional_vars.remove(var_name);
    ctx.ref_vars.remove(var_name);
    ctx.const_env.remove(var_name);
    ctx.const_types.remove(var_name);
    if !reg_name.is_empty() {
        ctx.handle_var_regions
            .insert(var_name.to_string(), reg_name.to_string());
    } else {
        ctx.handle_var_regions.remove(var_name);
    }
}

pub(crate) fn try_emit_channel_if_stmt(
    cond: ExprId,
    then_body: &[StmtId],
    else_body: &[StmtId],
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> bool {
    let Some(matched) = match_channel_cond(cond, ctx) else {
        return false;
    };
    let _ = writeln!(out, "{}{{", indent);
    let blk = format!("{}    ", indent);
    let inner = format!("{}    ", blk);

    match matched {
        ChannelCondMatch::TryRecvOut {
            prefix,
            reg_name,
            ch_ptr,
            out_var,
        } => {
            if let Some(pref) = prefix {
                hoist_switch_exprs(pref, None, ctx, &blk, out);
            }
            let _ = writeln!(out, "{}DkId {} = DK_ID_NONE;", blk, out_var);
            if let Some(pref) = prefix {
                let pref_c = emit_expr(pref, ctx);
                let _ = writeln!(
                    out,
                    "{}if (({}) && dk_chan_try_recv_out({}, &{})) {{",
                    blk,
                    strip_outer_parens(&pref_c),
                    ch_ptr,
                    out_var
                );
            } else {
                let _ = writeln!(
                    out,
                    "{}if (dk_chan_try_recv_out({}, &{})) {{",
                    blk, ch_ptr, out_var
                );
            }
            let saved_vars = ctx.var_c_types.clone();
            let saved_opts = ctx.optional_vars.clone();
            let saved_refs = ctx.ref_vars.clone();
            let saved_consts = ctx.const_env.clone();
            let saved_const_types = ctx.const_types.clone();
            let saved_handles = ctx.handle_var_regions.clone();
            bind_channel_handle_in_ctx(&out_var, &reg_name, ctx);
            emit_scoped_stmts(then_body, ctx, &inner, out);
            ctx.var_c_types = saved_vars;
            ctx.optional_vars = saved_opts;
            ctx.ref_vars = saved_refs;
            ctx.const_env = saved_consts;
            ctx.const_types = saved_const_types;
            ctx.handle_var_regions = saved_handles;
        }
        ChannelCondMatch::OptCallIsSome {
            prefix,
            reg_name,
            call_expr,
            binding,
        } => {
            let pat_tmp = ctx.next_tmp("ch_pat");
            if let Some(pref) = prefix {
                hoist_switch_exprs(pref, None, ctx, &blk, out);
                let pref_c = emit_expr(pref, ctx);
                let call_c = emit_expr(call_expr, ctx);
                let _ = writeln!(out, "{}DkId {} = DK_ID_NONE;", blk, pat_tmp);
                let _ = writeln!(
                    out,
                    "{}if (({}) && (({} = {}) != DK_ID_NONE)) {{",
                    blk,
                    strip_outer_parens(&pref_c),
                    pat_tmp,
                    call_c
                );
            } else {
                hoist_switch_exprs(call_expr, None, ctx, &blk, out);
                let call_c = emit_expr(call_expr, ctx);
                let _ = writeln!(out, "{}DkId {} = {};", blk, pat_tmp, call_c);
                let _ = writeln!(out, "{}if ({} != DK_ID_NONE) {{", blk, pat_tmp);
            }
            let saved_vars = ctx.var_c_types.clone();
            let saved_opts = ctx.optional_vars.clone();
            let saved_refs = ctx.ref_vars.clone();
            let saved_consts = ctx.const_env.clone();
            let saved_const_types = ctx.const_types.clone();
            let saved_handles = ctx.handle_var_regions.clone();
            if let Some(bname) = binding {
                let _ = writeln!(
                    out,
                    "{}DK_MAYBE_UNUSED DkId {} = {};",
                    inner, bname, pat_tmp
                );
                bind_channel_handle_in_ctx(&bname, &reg_name, ctx);
            }
            emit_scoped_stmts(then_body, ctx, &inner, out);
            ctx.var_c_types = saved_vars;
            ctx.optional_vars = saved_opts;
            ctx.ref_vars = saved_refs;
            ctx.const_env = saved_consts;
            ctx.const_types = saved_const_types;
            ctx.handle_var_regions = saved_handles;
        }
    }

    if !else_body.is_empty() {
        let _ = writeln!(out, "{}}} else {{", blk);
        emit_scoped_stmts(else_body, ctx, &inner, out);
    }
    let _ = writeln!(out, "{}}}", blk);
    let _ = writeln!(out, "{}}}", indent);
    true
}

pub(crate) fn try_emit_channel_while_stmt(
    cond: ExprId,
    body: &[StmtId],
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> bool {
    let Some(matched) = match_channel_cond(cond, ctx) else {
        return false;
    };
    let inner = format!("{}    ", indent);
    let _ = writeln!(out, "{}while (true) {{", indent);

    let saved_vars = ctx.var_c_types.clone();
    let saved_opts = ctx.optional_vars.clone();
    let saved_refs = ctx.ref_vars.clone();
    let saved_consts = ctx.const_env.clone();
    let saved_const_types = ctx.const_types.clone();
    let saved_handles = ctx.handle_var_regions.clone();
    let saved_hoisted = ctx.hoisted_exprs.clone();

    match matched {
        ChannelCondMatch::TryRecvOut {
            prefix,
            reg_name,
            ch_ptr,
            out_var,
        } => {
            if let Some(pref) = prefix {
                hoist_switch_exprs(pref, None, ctx, &inner, out);
                let pref_c = emit_expr(pref, ctx);
                let _ = writeln!(
                    out,
                    "{}if (!({})) {{ break; }}",
                    inner,
                    strip_outer_parens(&pref_c)
                );
            }
            let _ = writeln!(out, "{}DkId {} = DK_ID_NONE;", inner, out_var);
            let _ = writeln!(
                out,
                "{}if (!dk_chan_try_recv_out({}, &{})) {{ break; }}",
                inner, ch_ptr, out_var
            );
            bind_channel_handle_in_ctx(&out_var, &reg_name, ctx);
        }
        ChannelCondMatch::OptCallIsSome {
            prefix,
            reg_name,
            call_expr,
            binding,
        } => {
            if let Some(pref) = prefix {
                hoist_switch_exprs(pref, None, ctx, &inner, out);
                let pref_c = emit_expr(pref, ctx);
                let _ = writeln!(
                    out,
                    "{}if (!({})) {{ break; }}",
                    inner,
                    strip_outer_parens(&pref_c)
                );
            }
            let pat_tmp = ctx.next_tmp("ch_wpat");
            hoist_switch_exprs(call_expr, None, ctx, &inner, out);
            let call_c = emit_expr(call_expr, ctx);
            let _ = writeln!(out, "{}DkId {} = {};", inner, pat_tmp, call_c);
            let _ = writeln!(out, "{}if ({} == DK_ID_NONE) {{ break; }}", inner, pat_tmp);
            if let Some(bname) = binding {
                let _ = writeln!(
                    out,
                    "{}DK_MAYBE_UNUSED DkId {} = {};",
                    inner, bname, pat_tmp
                );
                bind_channel_handle_in_ctx(&bname, &reg_name, ctx);
            }
        }
    }
    ctx.hoisted_exprs = saved_hoisted;

    let loop_mark = ctx.scope_mark();
    ctx.loop_marks.push(loop_mark);
    emit_scoped_stmts(body, ctx, &inner, out);
    ctx.loop_marks.pop();

    ctx.var_c_types = saved_vars;
    ctx.optional_vars = saved_opts;
    ctx.ref_vars = saved_refs;
    ctx.const_env = saved_consts;
    ctx.const_types = saved_const_types;
    ctx.handle_var_regions = saved_handles;

    let _ = writeln!(out, "{}}}", indent);
    true
}

pub(crate) fn try_emit_channel_call(
    callee: ExprId,
    args: &[ExprId],
    ctx: &FnGenCtx<'_>,
) -> Option<String> {
    let arena = &ctx.module.arena;
    let Expr::Field { base, field } = arena.expr(callee) else {
        return None;
    };
    let (_, _, ch_ptr) = resolve_channel_receiver(*base, ctx)?;
    let method = arena.text.resolve(*field);
    match method {
        "Send" if args.len() == 1 => Some(format!(
            "dk_chan_send({}, {})",
            ch_ptr,
            emit_expr(args[0], ctx)
        )),
        "TrySend" if args.len() == 1 => Some(format!(
            "dk_chan_try_send_opt({}, {})",
            ch_ptr,
            emit_expr(args[0], ctx)
        )),
        "TryRecv" if args.is_empty() => Some(format!("dk_chan_try_recv_opt({})", ch_ptr)),
        "TryRecv" if args.len() == 1 => {
            if let Expr::OutVar(out_sym) = arena.expr(args[0]) {
                let out_name = arena.text.resolve(*out_sym);
                Some(format!("dk_chan_try_recv_out({}, &{})", ch_ptr, out_name))
            } else {
                None
            }
        }
        "Close" if args.is_empty() => Some(format!("dk_chan_close({})", ch_ptr)),
        "Drop" if args.is_empty() => Some(format!("dk_chan_free({})", ch_ptr)),
        "Len" if args.is_empty() => Some(format!("dk_chan_len({})", ch_ptr)),
        "Capacity" if args.is_empty() => Some(format!("dk_chan_capacity({})", ch_ptr)),
        "IsClosed" if args.is_empty() => Some(format!("dk_chan_is_closed({})", ch_ptr)),
        _ => None,
    }
}

pub(crate) fn try_emit_channel_field(
    base: ExprId,
    field_name: &str,
    ctx: &FnGenCtx<'_>,
) -> Option<String> {
    let (_, _, ch_ptr) = resolve_channel_receiver(base, ctx)?;
    match field_name {
        "Len" => Some(format!("dk_chan_len({})", ch_ptr)),
        "Capacity" => Some(format!("dk_chan_capacity({})", ch_ptr)),
        "IsClosed" => Some(format!("dk_chan_is_closed({})", ch_ptr)),
        _ => None,
    }
}

// ============================================================================
// `R026` Deterministic Parallel Binary-Tree Reductions & `R031` SIMD Pragmas
// ============================================================================

struct ReduceAccSpec {
    name: String,
    op: ReduceOp,
    c_ty: String,
    dekker_ty: TypeRef,
}

fn c_type_to_dekker_scalar_name(c_ty: &str) -> &'static str {
    match c_ty {
        "uint8_t" => "u8",
        "int8_t" => "i8",
        "uint16_t" => "u16",
        "int16_t" => "i16",
        "uint32_t" => "u32",
        "int32_t" => "i32",
        "int64_t" => "i64",
        "float" => "f32",
        "double" => "f64",
        _ => "u64",
    }
}

fn zero_literal_for_c_type(c_ty: &str) -> &'static str {
    match c_ty {
        "float" => "0.0f",
        "double" => "0.0",
        "uint32_t" | "uint64_t" => "0u",
        _ => "0",
    }
}

fn dk_reduce_op_c_enum(op: ReduceOp) -> &'static str {
    match op {
        ReduceOp::Add => "DK_REDUCE_ADD",
        ReduceOp::Mul => "DK_REDUCE_MUL",
        ReduceOp::Min => "DK_REDUCE_MIN",
        ReduceOp::Max => "DK_REDUCE_MAX",
        ReduceOp::BitAnd => "DK_REDUCE_BITAND",
        ReduceOp::BitOr => "DK_REDUCE_BITOR",
    }
}

fn emit_reduce_combine_expr(op: ReduceOp, c_ty: &str, lhs: &str, rhs: &str) -> String {
    let op_enum = dk_reduce_op_c_enum(op);
    match c_ty {
        "uint64_t" => format!(
            "dk_reduce_combine_u64({}, (uint64_t)({}), (uint64_t)({}))",
            op_enum, lhs, rhs
        ),
        "int64_t" => format!(
            "dk_reduce_combine_i64({}, (int64_t)({}), (int64_t)({}))",
            op_enum, lhs, rhs
        ),
        "int8_t" | "int16_t" => format!(
            "(({})dk_reduce_combine_i64({}, (int64_t)({}), (int64_t)({})))",
            c_ty, op_enum, lhs, rhs
        ),
        "double" => format!(
            "dk_reduce_combine_f64({}, (double)({}), (double)({}))",
            op_enum, lhs, rhs
        ),
        "uint32_t" => match op {
            ReduceOp::Add => format!("((uint32_t)((uint32_t)({}) + (uint32_t)({})))", lhs, rhs),
            ReduceOp::Mul => format!("((uint32_t)((uint32_t)({}) * (uint32_t)({})))", lhs, rhs),
            ReduceOp::Min => format!("((({}) < ({})) ? ({}) : ({}))", lhs, rhs, lhs, rhs),
            ReduceOp::Max => format!("((({}) > ({})) ? ({}) : ({}))", lhs, rhs, lhs, rhs),
            ReduceOp::BitAnd => format!("((uint32_t)({}) & (uint32_t)({}))", lhs, rhs),
            ReduceOp::BitOr => format!("((uint32_t)({}) | (uint32_t)({}))", lhs, rhs),
        },
        "int32_t" => match op {
            ReduceOp::Add => format!("((int32_t)((uint32_t)({}) + (uint32_t)({})))", lhs, rhs),
            ReduceOp::Mul => format!("((int32_t)((uint32_t)({}) * (uint32_t)({})))", lhs, rhs),
            ReduceOp::Min => format!("((({}) < ({})) ? ({}) : ({}))", lhs, rhs, lhs, rhs),
            ReduceOp::Max => format!("((({}) > ({})) ? ({}) : ({}))", lhs, rhs, lhs, rhs),
            ReduceOp::BitAnd => format!("((int32_t)((uint32_t)({}) & (uint32_t)({})))", lhs, rhs),
            ReduceOp::BitOr => format!("((int32_t)((uint32_t)({}) | (uint32_t)({})))", lhs, rhs),
        },
        "float" => match op {
            ReduceOp::Add => format!("((float)({}) + (float)({}))", lhs, rhs),
            ReduceOp::Mul => format!("((float)({}) * (float)({}))", lhs, rhs),
            ReduceOp::Min => format!("((({}) < ({})) ? ({}) : ({}))", lhs, rhs, lhs, rhs),
            ReduceOp::Max => format!("((({}) > ({})) ? ({}) : ({}))", lhs, rhs, lhs, rhs),
            ReduceOp::BitAnd | ReduceOp::BitOr => lhs.to_string(),
        },
        _ => format!(
            "(({})dk_reduce_combine_u64({}, (uint64_t)({}), (uint64_t)({})))",
            c_ty, op_enum, lhs, rhs
        ),
    }
}

fn build_reduce_specs(reductions: &[ReduceClause], ctx: &FnGenCtx<'_>) -> Vec<ReduceAccSpec> {
    let arena = &ctx.module.arena;
    reductions
        .iter()
        .map(|rc| {
            let name = arena.text.resolve(rc.acc).to_string();
            let c_ty = ctx
                .var_c_types
                .get(&name)
                .cloned()
                .unwrap_or_else(|| "uint64_t".to_string());
            let dekker_ty = TypeRef {
                name: c_type_to_dekker_scalar_name(&c_ty).to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span: rc.span,
            };
            ReduceAccSpec {
                name,
                op: rc.op,
                c_ty,
                dekker_ty,
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn emit_reduce_switch_arms(
    scrutinee: ExprId,
    arms: &[SwitchArm],
    specs: &[ReduceAccSpec],
    acc_ops: &BTreeMap<String, ReduceOp>,
    acc_idx_map: &BTreeMap<String, usize>,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) {
    hoist_switch_exprs(scrutinee, None, ctx, indent, out);
    let scr_tmp = ctx.next_tmp("rscr");
    let scr_ty = infer_expr_c_type(scrutinee, ctx);
    let scr_c = emit_expr(scrutinee, ctx);
    let _ = writeln!(
        out,
        "{}DK_MAYBE_UNUSED {} {} = {};",
        indent, scr_ty, scr_tmp, scr_c
    );
    let inner = format!("{}    ", indent);
    for (idx, arm) in arms.iter().enumerate() {
        let is_default = matches!(arm.pattern, SwitchPattern::Default);
        if is_default {
            if idx == 0 {
                let _ = writeln!(out, "{}{{", indent);
            } else {
                let _ = writeln!(out, "{}}} else {{", indent);
            }
        } else {
            let cond_c = match &arm.pattern {
                SwitchPattern::Expr(pat) => {
                    let pat_c = emit_expr(*pat, ctx);
                    format!("({}) == ({})", scr_tmp, pat_c)
                }
                SwitchPattern::None => {
                    if scr_ty == "DkId" {
                        format!("{} == DK_ID_NONE", scr_tmp)
                    } else {
                        format!("!{}.is_some", scr_tmp)
                    }
                }
                SwitchPattern::Some(_) => {
                    if scr_ty == "DkId" {
                        format!("{} != DK_ID_NONE", scr_tmp)
                    } else {
                        format!("{}.is_some", scr_tmp)
                    }
                }
                SwitchPattern::Ok(_) => format!("{}.is_ok", scr_tmp),
                SwitchPattern::Err(_) => format!("!{}.is_ok", scr_tmp),
                SwitchPattern::Default => "true".to_string(),
            };
            if idx == 0 {
                let _ = writeln!(out, "{}if ({}) {{", indent, cond_c);
            } else {
                let _ = writeln!(out, "{}}} else if ({}) {{", indent, cond_c);
            }
        }
        if let Some(bind_sym) = arm.pattern.binding() {
            let bname = ctx.module.arena.text.resolve(bind_sym).to_string();
            match arm.pattern {
                SwitchPattern::Some(_) => {
                    if scr_ty == "DkId" {
                        let _ = writeln!(
                            out,
                            "{}DK_MAYBE_UNUSED DkId {} = {};",
                            inner, bname, scr_tmp
                        );
                        ctx.var_c_types.insert(bname, "DkId".to_string());
                    } else {
                        let val_ty = scr_ty
                            .strip_prefix("DkOpt_")
                            .map(|n| c_scalar_type(n, Some(ctx.module)))
                            .unwrap_or_else(|| "uint64_t".to_string());
                        let _ = writeln!(
                            out,
                            "{}DK_MAYBE_UNUSED {} {} = {}.val;",
                            inner, val_ty, bname, scr_tmp
                        );
                        ctx.var_c_types.insert(bname, val_ty);
                    }
                }
                SwitchPattern::Ok(_) => {
                    let ok_ty = infer_pattern_ok_c_type(scrutinee, &scr_ty, ctx);
                    if ok_ty != "void" {
                        let _ = writeln!(
                            out,
                            "{}DK_MAYBE_UNUSED {} {} = {}.ok;",
                            inner, ok_ty, bname, scr_tmp
                        );
                        ctx.var_c_types.insert(bname, ok_ty);
                    }
                }
                SwitchPattern::Err(_) => {
                    let err_ty = infer_pattern_err_c_type(scrutinee, &scr_ty, ctx);
                    let _ = writeln!(
                        out,
                        "{}DK_MAYBE_UNUSED {} {} = {}.err;",
                        inner, err_ty, bname, scr_tmp
                    );
                    ctx.var_c_types.insert(bname, err_ty);
                }
                SwitchPattern::Expr(_) | SwitchPattern::None | SwitchPattern::Default => {}
            }
        }
        emit_reduce_body_stmts(&arm.body, specs, acc_ops, acc_idx_map, ctx, &inner, out);
    }
    if !arms.is_empty() {
        let _ = writeln!(out, "{}}}", indent);
    }
}

fn emit_reduce_body_stmts(
    stmts: &[StmtId],
    specs: &[ReduceAccSpec],
    acc_ops: &BTreeMap<String, ReduceOp>,
    acc_idx_map: &BTreeMap<String, usize>,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) {
    let saved_vars = ctx.var_c_types.clone();
    let saved_opts = ctx.optional_vars.clone();
    let saved_handles = ctx.handle_var_regions.clone();
    let saved_hoisted = ctx.hoisted_exprs.clone();

    for &sid in stmts {
        if ctx.module.arena.ghost_stmts.contains(&sid)
            || matches!(ctx.module.arena.stmt(sid), Stmt::GhostBlock(_))
        {
            continue;
        }
        if let Some((acc_name, red_op, contrib_expr)) =
            match_reduction_update_stmt(sid, &ctx.module.arena, acc_ops)
        {
            let k = acc_idx_map[acc_name];
            let spec = &specs[k];
            hoist_switch_exprs(contrib_expr, Some(&spec.dekker_ty), ctx, indent, out);
            let contrib_c = emit_expr_as(contrib_expr, &spec.dekker_ty, ctx);
            let val_tmp = ctx.next_tmp("rval");
            let wacc = format!("dk_wacc_{}", k);
            let whas = format!("dk_whas_{}", k);
            let comb = emit_reduce_combine_expr(red_op, &spec.c_ty, &wacc, &val_tmp);
            let _ = writeln!(out, "{}{{", indent);
            let pad = format!("{}    ", indent);
            let _ = writeln!(
                out,
                "{}const {} {} = {};",
                pad, spec.c_ty, val_tmp, contrib_c
            );
            let _ = writeln!(out, "{}if (!{}) {{", pad, whas);
            let _ = writeln!(out, "{}    {} = {};", pad, wacc, val_tmp);
            let _ = writeln!(out, "{}    {} = true;", pad, whas);
            let _ = writeln!(out, "{}}} else {{", pad);
            let _ = writeln!(out, "{}    {} = {};", pad, wacc, comb);
            let _ = writeln!(out, "{}}}", pad);
            let _ = writeln!(out, "{}}}", indent);
            continue;
        }

        match ctx.module.arena.stmt(sid).clone() {
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if ctx.module.arena.comptime_if_stmts.contains(&sid) {
                    let active = ctx
                        .dir
                        .comptime_branches
                        .get(&sid)
                        .copied()
                        .unwrap_or(false);
                    let branch = if active { &then_body } else { &else_body };
                    emit_reduce_body_stmts(branch, specs, acc_ops, acc_idx_map, ctx, indent, out);
                    continue;
                }
                hoist_switch_exprs(cond, None, ctx, indent, out);
                let cond_c = emit_expr(cond, ctx);
                let _ = writeln!(out, "{}if ({}) {{", indent, strip_outer_parens(&cond_c));
                let inner = format!("{}    ", indent);
                emit_reduce_body_stmts(&then_body, specs, acc_ops, acc_idx_map, ctx, &inner, out);
                if !else_body.is_empty() {
                    let _ = writeln!(out, "{}}} else {{", indent);
                    emit_reduce_body_stmts(
                        &else_body,
                        specs,
                        acc_ops,
                        acc_idx_map,
                        ctx,
                        &inner,
                        out,
                    );
                }
                let _ = writeln!(out, "{}}}", indent);
            }
            Stmt::Switch { scrutinee, arms } => {
                emit_reduce_switch_arms(
                    scrutinee,
                    &arms,
                    specs,
                    acc_ops,
                    acc_idx_map,
                    ctx,
                    indent,
                    out,
                );
            }
            _ => {
                emit_stmt(sid, ctx, indent, out);
            }
        }
    }

    ctx.var_c_types = saved_vars;
    ctx.optional_vars = saved_opts;
    ctx.handle_var_regions = saved_handles;
    ctx.hoisted_exprs = saved_hoisted;
}

fn emit_hoisted_col_decls(
    plane: &DirRegion,
    region_ptr_expr: &str,
    region_is_const: bool,
    used_cols: &BTreeSet<String>,
    ctx: &FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> BTreeSet<String> {
    let mut hoisted_cols = BTreeSet::new();
    if plane.is_append_delta {
        return hoisted_cols;
    }
    let upper = plane.name.to_ascii_uppercase();
    for col in plane.physical_columns() {
        if !used_cols.contains(&col.name) || !silicon_emit::col_supports_raw_hoist(plane, col) {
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
                        indent, bank_ty, col.name, suffix, bank_ty, region_ptr_expr, upper, col_upper, b_idx
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "{}{} * restrict col_{}_{} = ({} *)dk_region_tmr_bank({}, DK_{}_COL_{}, {}u);",
                        indent, bank_ty, col.name, suffix, bank_ty, region_ptr_expr, upper, col_upper, b_idx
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
                    indent,
                    const_ptr.trim_end(),
                    col.name,
                    const_ptr.trim_end(),
                    region_ptr_expr,
                    upper,
                    col_upper
                );
            } else {
                let _ = writeln!(
                    out,
                    "{}{} * restrict col_{} = ({} *)dk_region_col_ptr({}, DK_{}_COL_{});",
                    indent, cty, col.name, cty, region_ptr_expr, upper, col_upper
                );
            }
        }
    }
    hoisted_cols
}

fn push_hoisted_col_cap_fields(
    plane: &DirRegion,
    hoisted_cols: &BTreeSet<String>,
    region_is_const: bool,
    module: &Module,
    extra: &mut Vec<ParCapField>,
) {
    for col in plane.physical_columns() {
        if !hoisted_cols.contains(&col.name) {
            continue;
        }
        if col.is_tmr {
            let bank_ty = if matches!(col.ty.name.as_str(), "u64" | "i64") {
                "uint64_t"
            } else {
                "uint32_t"
            };
            for suffix in ["a", "b", "c"] {
                let cname = format!("col_{}_{}", col.name, suffix);
                let ty = if region_is_const {
                    format!("const {} * restrict", bank_ty)
                } else {
                    format!("{} * restrict", bank_ty)
                };
                extra.push(ParCapField {
                    name: cname.clone(),
                    decl: format!("{} {}", ty, cname),
                    fill: cname.clone(),
                    unpack: format!("DK_MAYBE_UNUSED {} {} = dk_cap->{};", ty, cname, cname),
                });
            }
        } else {
            let cname = format!("col_{}", col.name);
            let cty = c_type_of(&col.ty, module);
            let ty = if region_is_const {
                format!("{} restrict", span_const_ptr_decl(&cty).trim_end())
            } else {
                format!("{} * restrict", cty)
            };
            extra.push(ParCapField {
                name: cname.clone(),
                decl: format!("{} {}", ty, cname),
                fill: cname.clone(),
                unpack: format!("DK_MAYBE_UNUSED {} {} = dk_cap->{};", ty, cname, cname),
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_parallel_reduce_foreach<'a>(
    stmt_id: StmtId,
    var_name: &str,
    region_param_name: &str,
    plane: &'a DirRegion,
    region_ptr_expr: &str,
    reductions: &[ReduceClause],
    body: &[StmtId],
    ctx: &mut FnGenCtx<'a>,
    indent: &str,
    out: &mut String,
) {
    let specs = build_reduce_specs(reductions, ctx);
    let mut acc_ops = BTreeMap::new();
    let mut acc_idx_map = BTreeMap::new();
    for (idx, sp) in specs.iter().enumerate() {
        acc_ops.insert(sp.name.clone(), sp.op);
        acc_idx_map.insert(sp.name.clone(), idx);
    }

    // Special case: `StackArrays` promoted micro-region (<= 64 slots, always 1 word).
    if let Some(sa_prefix) = ctx.stack_array_access(region_param_name) {
        let _ = writeln!(
            out,
            "{}/* R026 deterministic parallel reduction (<=64-slot stack micro-region) */",
            indent
        );
        let _ = writeln!(out, "{}{{", indent);
        let blk = format!("{}    ", indent);
        for (k, sp) in specs.iter().enumerate() {
            let _ = writeln!(
                out,
                "{}{} dk_wacc_{} = {};",
                blk,
                sp.c_ty,
                k,
                zero_literal_for_c_type(&sp.c_ty)
            );
            let _ = writeln!(out, "{}bool dk_whas_{} = false;", blk, k);
        }
        let binding = CursorBinding {
            plane,
            region_ptr_expr: region_ptr_expr.to_string(),
            slot_var: "dk_idx".to_string(),
            hoisted_foreach: false,
            hoisted_cols: BTreeSet::new(),
            stream_write_cols: BTreeSet::new(),
            stack_array_access: Some(sa_prefix.clone()),
        };
        let prev = ctx.cursors.insert(var_name.to_string(), binding);
        let _ = writeln!(
            out,
            "{}for (uint32_t dk_idx = 0u; dk_idx < {}live_count; dk_idx++) {{",
            blk, sa_prefix
        );
        let inner = format!("{}    ", blk);
        emit_reduce_body_stmts(body, &specs, &acc_ops, &acc_idx_map, ctx, &inner, out);
        let _ = writeln!(out, "{}}}", blk);
        if let Some(old) = prev {
            ctx.cursors.insert(var_name.to_string(), old);
        } else {
            ctx.cursors.remove(var_name);
        }
        for (k, sp) in specs.iter().enumerate() {
            let outer_lval = if ctx.ref_vars.contains(&sp.name) {
                format!("(*{})", sp.name)
            } else {
                sp.name.clone()
            };
            let comb =
                emit_reduce_combine_expr(sp.op, &sp.c_ty, &outer_lval, &format!("dk_wacc_{}", k));
            let _ = writeln!(
                out,
                "{}if (dk_whas_{}) {{ {} = {}; }}",
                blk, k, outer_lval, comb
            );
        }
        let _ = writeln!(out, "{}}}", indent);
        return;
    }

    let site = ctx.par_next_id;
    ctx.par_next_id += 1;
    let struct_name = format!("dk_pred_{}_cap", site);
    let helper_name = format!("dk_pred_{}", site);

    let linear = is_linear_region(plane, ctx.module, ctx.library_mode);
    let region_is_const = ctx.const_regions.contains(region_param_name);
    let mut used_cols = BTreeSet::new();
    collect_referenced_cols_stmts(body, &ctx.module.arena, var_name, &mut used_cols);

    let _ = writeln!(
        out,
        "{}/* R026 deterministic parallel binary-tree reduction */",
        indent
    );
    let _ = writeln!(out, "{}{{", indent);
    let blk = format!("{}    ", indent);
    let hoisted_cols = emit_hoisted_col_decls(
        plane,
        region_ptr_expr,
        region_is_const,
        &used_cols,
        ctx,
        &blk,
        out,
    );
    let stream_write_cols = silicon_emit::collect_foreach_stream_cols(
        stmt_id,
        plane,
        &hoisted_cols,
        ctx.fn_stream_write_cols,
        ctx.module,
    );

    let mut extra = vec![
        ParCapField {
            name: "dk_w_lo".to_string(),
            decl: "uint32_t dk_w_lo".to_string(),
            fill: "0u".to_string(),
            unpack: "DK_MAYBE_UNUSED uint32_t dk_w_lo = dk_cap->dk_w_lo;".to_string(),
        },
        ParCapField {
            name: "dk_w_hi".to_string(),
            decl: "uint32_t dk_w_hi".to_string(),
            fill: "0u".to_string(),
            unpack: "DK_MAYBE_UNUSED uint32_t dk_w_hi = dk_cap->dk_w_hi;".to_string(),
        },
        ParCapField {
            name: "dk_slots".to_string(),
            decl: "uint32_t dk_slots".to_string(),
            fill: "dk_red_slots".to_string(),
            unpack: "DK_MAYBE_UNUSED uint32_t dk_slots = dk_cap->dk_slots;".to_string(),
        },
    ];
    for (k, sp) in specs.iter().enumerate() {
        let p_field = format!("dk_part_{}", k);
        let h_field = format!("dk_has_{}", k);
        let p_src = format!("dk_red_part_{}", k);
        let h_src = format!("dk_red_has_{}", k);
        extra.push(ParCapField {
            name: p_field.clone(),
            decl: format!("{} * restrict {}", sp.c_ty, p_field),
            fill: p_src,
            unpack: format!(
                "DK_MAYBE_UNUSED {} * restrict {} = dk_cap->{};",
                sp.c_ty, p_field, p_field
            ),
        });
        extra.push(ParCapField {
            name: h_field.clone(),
            decl: format!("uint8_t * restrict {}", h_field),
            fill: h_src,
            unpack: format!(
                "DK_MAYBE_UNUSED uint8_t * restrict {} = dk_cap->{};",
                h_field, h_field
            ),
        });
    }
    push_hoisted_col_cap_fields(
        plane,
        &hoisted_cols,
        region_is_const,
        ctx.module,
        &mut extra,
    );

    let plane_ptr = region_ptr_expr.strip_prefix('&').unwrap_or(region_ptr_expr);
    let mut bound_names = BTreeSet::new();
    bound_names.insert(var_name.to_string());
    for sp in &specs {
        bound_names.insert(sp.name.clone());
    }
    let mut needed_names = BTreeSet::new();
    needed_names.insert(plane_ptr.to_string());
    collect_free_vars_stmts(body, &ctx.module.arena, &bound_names, &mut needed_names);
    let saved_cursors = std::mem::take(&mut ctx.cursors);
    let fields = collect_par_captures(ctx, &needed_names, &extra);
    ctx.cursors = saved_cursors;
    emit_par_cap_typedef(&struct_name, &fields, &mut ctx.par_types);
    let _ = writeln!(ctx.par_protos, "static void {}(void *dk_arg);", helper_name);

    // Emit worker helper: reduces each 64-slot liveness word `dk_w` in ascending slot order `0..63`.
    let mut helper_ctx = fork_for_parallel_helper(ctx);
    helper_ctx.cursors.insert(
        var_name.to_string(),
        CursorBinding {
            plane,
            region_ptr_expr: plane_ptr.to_string(),
            slot_var: "dk_idx".to_string(),
            hoisted_foreach: !hoisted_cols.is_empty(),
            hoisted_cols: hoisted_cols.clone(),
            stream_write_cols: stream_write_cols.clone(),
            stack_array_access: None,
        },
    );
    helper_ctx
        .var_c_types
        .insert("dk_idx".to_string(), "uint32_t".to_string());

    let mut helper_body = String::new();
    let _ = writeln!(helper_body, "static void {}(void *dk_arg) {{", helper_name);
    let locals_pos = helper_body.len();
    let _ = writeln!(
        helper_body,
        "    {} *dk_cap = ({} *)dk_arg;",
        struct_name, struct_name
    );
    for f in &fields {
        let _ = writeln!(helper_body, "    {}", f.unpack);
    }
    let _ = writeln!(
        helper_body,
        "    for (uint32_t dk_w = dk_w_lo; dk_w < dk_w_hi; dk_w++) {{"
    );
    for (k, sp) in specs.iter().enumerate() {
        let _ = writeln!(
            helper_body,
            "        {} dk_wacc_{} = {};",
            sp.c_ty,
            k,
            zero_literal_for_c_type(&sp.c_ty)
        );
        let _ = writeln!(helper_body, "        bool dk_whas_{} = false;", k);
    }
    let _ = writeln!(helper_body, "        const uint32_t dk_base = dk_w << 6;");
    if linear {
        let _ = writeln!(helper_body, "        if (dk_base < dk_slots) {{");
        let _ = writeln!(
            helper_body,
            "            const uint32_t dk_rem = dk_slots - dk_base;"
        );
        let _ = writeln!(helper_body, "            if (dk_rem >= 64u) {{");
        let _ = writeln!(
            helper_body,
            "                for (uint32_t dk_i = 0u; dk_i < 64u; dk_i++) {{"
        );
        let _ = writeln!(
            helper_body,
            "                    DK_MAYBE_UNUSED const uint32_t dk_idx = dk_base + dk_i;"
        );
        emit_reduce_body_stmts(
            body,
            &specs,
            &acc_ops,
            &acc_idx_map,
            &mut helper_ctx,
            "                    ",
            &mut helper_body,
        );
        let _ = writeln!(helper_body, "                }}");
        let _ = writeln!(helper_body, "            }} else {{");
        let _ = writeln!(
            helper_body,
            "                for (uint32_t dk_i = 0u; dk_i < dk_rem; dk_i++) {{"
        );
        let _ = writeln!(
            helper_body,
            "                    DK_MAYBE_UNUSED const uint32_t dk_idx = dk_base + dk_i;"
        );
        emit_reduce_body_stmts(
            body,
            &specs,
            &acc_ops,
            &acc_idx_map,
            &mut helper_ctx,
            "                    ",
            &mut helper_body,
        );
        let _ = writeln!(helper_body, "                }}");
        let _ = writeln!(helper_body, "            }}");
        let _ = writeln!(helper_body, "        }}");
    } else {
        let _ = writeln!(
            helper_body,
            "        uint64_t dk_word = {}->liveness[dk_w];",
            plane_ptr
        );
        let _ = writeln!(helper_body, "        if (dk_word != 0ULL) {{");
        let _ = writeln!(
            helper_body,
            "            if (dk_word == ~UINT64_C(0) && (dk_base + 64u) <= dk_slots) {{"
        );
        let _ = writeln!(
            helper_body,
            "                for (uint32_t dk_i = 0u; dk_i < 64u; dk_i++) {{"
        );
        let _ = writeln!(
            helper_body,
            "                    DK_MAYBE_UNUSED const uint32_t dk_idx = dk_base + dk_i;"
        );
        emit_reduce_body_stmts(
            body,
            &specs,
            &acc_ops,
            &acc_idx_map,
            &mut helper_ctx,
            "                    ",
            &mut helper_body,
        );
        let _ = writeln!(helper_body, "                }}");
        let _ = writeln!(helper_body, "            }} else {{");
        let _ = writeln!(helper_body, "                while (dk_word != 0ULL) {{");
        let _ = writeln!(
            helper_body,
            "                    const uint32_t dk_bit = dk_ctz64(dk_word);"
        );
        let _ = writeln!(
            helper_body,
            "                    dk_word &= (dk_word - 1ULL);"
        );
        let _ = writeln!(
            helper_body,
            "                    DK_MAYBE_UNUSED const uint32_t dk_idx = dk_base + dk_bit;"
        );
        let _ = writeln!(
            helper_body,
            "                    if (dk_idx >= dk_slots) {{ break; }}"
        );
        emit_reduce_body_stmts(
            body,
            &specs,
            &acc_ops,
            &acc_idx_map,
            &mut helper_ctx,
            "                    ",
            &mut helper_body,
        );
        let _ = writeln!(helper_body, "                }}");
        let _ = writeln!(helper_body, "            }}");
        let _ = writeln!(helper_body, "        }}");
    }
    for k in 0..specs.len() {
        let _ = writeln!(helper_body, "        dk_part_{0}[dk_w] = dk_wacc_{0};", k);
        let _ = writeln!(
            helper_body,
            "        dk_has_{0}[dk_w] = dk_whas_{0} ? (uint8_t)1u : (uint8_t)0u;",
            k
        );
    }
    let _ = writeln!(helper_body, "    }}");
    if !stream_write_cols.is_empty() {
        helper_body.push_str("    dk_stream_fence();\n");
    }
    insert_coalesce_temps(&mut helper_body, locals_pos, &helper_ctx);
    helper_body.push_str("}\n\n");
    merge_helper_ctx(ctx, &helper_ctx);
    ctx.par_helpers.push_str(&helper_body);

    let member_access = if let Some(local_var) = region_ptr_expr.strip_prefix('&') {
        format!("{}.", local_var)
    } else {
        format!("{}->", region_ptr_expr)
    };
    // Emit caller-side word limit calculation, zero-`malloc` partials storage, dispatch & fixed tree fold.
    if linear {
        let _ = writeln!(
            out,
            "{}uint32_t dk_red_slots = (uint32_t){}live_count;",
            blk, member_access
        );
    } else {
        let _ = writeln!(
            out,
            "{}uint64_t dk_red_end = (uint64_t){}high_water_word * 64u;",
            blk, member_access
        );
        let _ = writeln!(
            out,
            "{}if (dk_red_end > {}capacity) {{ dk_red_end = {}capacity; }}",
            blk, member_access, member_access
        );
        let _ = writeln!(out, "{}uint32_t dk_red_slots = (uint32_t)dk_red_end;", blk);
    }
    let _ = writeln!(
        out,
        "{}uint32_t dk_red_words = dk_red_slots / 64u + (dk_red_slots % 64u != 0u);",
        blk
    );
    let _ = writeln!(out, "{}if (dk_red_words > 0u) {{", blk);
    let wblk = format!("{}    ", blk);

    let static_words = plane.capacity.max(1).div_ceil(64);
    let needs_vm_fallback = plane.is_resizable || static_words > 1024;
    for (k, sp) in specs.iter().enumerate() {
        if needs_vm_fallback {
            let _ = writeln!(out, "{}{} dk_red_part_{}_sbuf[1024];", wblk, sp.c_ty, k);
            let _ = writeln!(out, "{}uint8_t dk_red_has_{}_sbuf[1024];", wblk, k);
            let _ = writeln!(
                out,
                "{}{} *dk_red_part_{} = dk_red_part_{}_sbuf;",
                wblk, sp.c_ty, k, k
            );
            let _ = writeln!(
                out,
                "{}uint8_t *dk_red_has_{} = dk_red_has_{}_sbuf;",
                wblk, k, k
            );
            let _ = writeln!(out, "{}size_t dk_red_pbytes_{} = 0u;", wblk, k);
            let _ = writeln!(out, "{}size_t dk_red_hbytes_{} = 0u;", wblk, k);
            let _ = writeln!(out, "{}if (dk_red_words > 1024u) {{", wblk);
            let _ = writeln!(
                out,
                "{}    size_t dk_gran_{} = dk_os_page_granularity();",
                wblk, k
            );
            let _ = writeln!(
                out,
                "{}    dk_red_pbytes_{} = dk_align_up((size_t)dk_red_words * sizeof({}), dk_gran_{});",
                wblk, k, sp.c_ty, k
            );
            let _ = writeln!(
                out,
                "{}    dk_red_hbytes_{} = dk_align_up((size_t)dk_red_words * sizeof(uint8_t), dk_gran_{});",
                wblk, k, k
            );
            let _ = writeln!(
                out,
                "{}    void *dk_pm_{} = dk_vm_reserve(dk_red_pbytes_{});",
                wblk, k, k
            );
            let _ = writeln!(
                out,
                "{}    dk_assert(dk_pm_{} != NULL && dk_vm_commit(dk_pm_{}, dk_red_pbytes_{}), \"reduce VM commit\");",
                wblk, k, k, k
            );
            let _ = writeln!(
                out,
                "{}    void *dk_hm_{} = dk_vm_reserve(dk_red_hbytes_{});",
                wblk, k, k
            );
            let _ = writeln!(
                out,
                "{}    dk_assert(dk_hm_{} != NULL && dk_vm_commit(dk_hm_{}, dk_red_hbytes_{}), \"reduce VM commit\");",
                wblk, k, k, k
            );
            let _ = writeln!(
                out,
                "{}    dk_red_part_{} = ({} *)dk_pm_{};",
                wblk, k, sp.c_ty, k
            );
            let _ = writeln!(
                out,
                "{}    dk_red_has_{} = (uint8_t *)dk_hm_{};",
                wblk, k, k
            );
            let _ = writeln!(out, "{}}}", wblk);
        } else {
            let _ = writeln!(
                out,
                "{}{} dk_red_part_{}[{}];",
                wblk, sp.c_ty, k, static_words
            );
            let _ = writeln!(out, "{}uint8_t dk_red_has_{}[{}];", wblk, k, static_words);
        }
    }

    let cap_var = format!("dk_pred_{}_capv", site);
    let _ = writeln!(out, "{}{} {};", wblk, struct_name, cap_var);
    emit_par_cap_fill(&cap_var, &fields, &wblk, out);

    let work_weight = estimate_parallel_foreach_work_weight(body, &ctx.module.arena);
    out.push_str("#ifdef DK_PAR_HAVE_OPTIMAL_WORKERS\n");
    let _ = writeln!(
        out,
        "{}uint32_t dk_pfor_count = dk_par_optimal_workers((uint32_t){}live_count, {}u);",
        wblk, member_access, work_weight
    );
    out.push_str("#else\n");
    let _ = writeln!(
        out,
        "{}uint32_t dk_pfor_count = ({}live_count > 64u) ? dk_par_worker_count() : 1u;",
        wblk, member_access
    );
    out.push_str("#endif\n");
    let _ = writeln!(
        out,
        "{}if (dk_pfor_count > DK_PAR_MAX_WORKERS) {{ dk_pfor_count = DK_PAR_MAX_WORKERS; }}",
        wblk
    );
    let _ = writeln!(
        out,
        "{}if (dk_pfor_count > dk_red_words) {{ dk_pfor_count = dk_red_words; }}",
        wblk
    );
    let _ = writeln!(out, "{}if (dk_pfor_count <= 1u) {{", wblk);
    let _ = writeln!(out, "{}    {}.dk_w_lo = 0u;", wblk, cap_var);
    let _ = writeln!(out, "{}    {}.dk_w_hi = dk_red_words;", wblk, cap_var);
    let _ = writeln!(out, "{}    {}(&{});", wblk, helper_name, cap_var);
    let _ = writeln!(out, "{}}} else {{", wblk);
    let _ = writeln!(
        out,
        "{}    {} dk_pfor_caps[DK_PAR_MAX_WORKERS];",
        wblk, struct_name
    );
    let _ = writeln!(
        out,
        "{}    DkParJob dk_pfor_jobs[DK_PAR_MAX_WORKERS];",
        wblk
    );
    let _ = writeln!(out, "{}    uint32_t dk_pfor_word = 0u;", wblk);
    let _ = writeln!(
        out,
        "{}    for (uint32_t dk_ci = 0u; dk_ci < dk_pfor_count; dk_ci++) {{",
        wblk
    );
    let _ = writeln!(out, "{}        dk_pfor_caps[dk_ci] = {};", wblk, cap_var);
    let _ = writeln!(
        out,
        "{}        dk_pfor_caps[dk_ci].dk_w_lo = dk_pfor_word;",
        wblk
    );
    let _ = writeln!(
        out,
        "{}        dk_pfor_word += dk_red_words / dk_pfor_count + (dk_ci < (dk_red_words % dk_pfor_count) ? 1u : 0u);",
        wblk
    );
    let _ = writeln!(
        out,
        "{}        dk_pfor_caps[dk_ci].dk_w_hi = dk_pfor_word;",
        wblk
    );
    let _ = writeln!(
        out,
        "{}        dk_pfor_jobs[dk_ci].fn = {};",
        wblk, helper_name
    );
    let _ = writeln!(
        out,
        "{}        dk_pfor_jobs[dk_ci].arg = &dk_pfor_caps[dk_ci];",
        wblk
    );
    let _ = writeln!(out, "{}    }}", wblk);
    let _ = writeln!(
        out,
        "{}    dk_par_dispatch(dk_pfor_jobs, dk_pfor_count);",
        wblk
    );
    let _ = writeln!(out, "{}}}", wblk);

    // Fixed power-of-two binary-tree combine across `[0, dk_red_words)` (independent of worker count!).
    let _ = writeln!(
        out,
        "{}for (uint32_t dk_stride = 1u; dk_stride < dk_red_words; dk_stride <<= 1u) {{",
        wblk
    );
    let _ = writeln!(out, "{}    const uint32_t dk_step = dk_stride << 1u;", wblk);
    let _ = writeln!(
        out,
        "{}    for (uint32_t dk_wi = 0u; dk_wi + dk_stride < dk_red_words; dk_wi += dk_step) {{",
        wblk
    );
    for (k, sp) in specs.iter().enumerate() {
        let lhs_e = format!("dk_red_part_{}[dk_wi]", k);
        let rhs_e = format!("dk_red_part_{}[dk_wi + dk_stride]", k);
        let comb = emit_reduce_combine_expr(sp.op, &sp.c_ty, &lhs_e, &rhs_e);
        let _ = writeln!(
            out,
            "{}        if (dk_red_has_{}[dk_wi + dk_stride] != 0u) {{",
            wblk, k
        );
        let _ = writeln!(
            out,
            "{}            if (dk_red_has_{}[dk_wi] != 0u) {{",
            wblk, k
        );
        let _ = writeln!(out, "{}                {} = {};", wblk, lhs_e, comb);
        let _ = writeln!(out, "{}            }} else {{", wblk);
        let _ = writeln!(out, "{}                {} = {};", wblk, lhs_e, rhs_e);
        let _ = writeln!(out, "{}                dk_red_has_{}[dk_wi] = 1u;", wblk, k);
        let _ = writeln!(out, "{}            }}", wblk);
        let _ = writeln!(out, "{}        }}", wblk);
    }
    let _ = writeln!(out, "{}    }}", wblk);
    let _ = writeln!(out, "{}}}", wblk);

    for (k, sp) in specs.iter().enumerate() {
        let outer_lval = if ctx.ref_vars.contains(&sp.name) {
            format!("(*{})", sp.name)
        } else {
            sp.name.clone()
        };
        let comb = emit_reduce_combine_expr(
            sp.op,
            &sp.c_ty,
            &outer_lval,
            &format!("dk_red_part_{}[0]", k),
        );
        let _ = writeln!(
            out,
            "{}if (dk_red_has_{}[0] != 0u) {{ {} = {}; }}",
            wblk, k, outer_lval, comb
        );
        if needs_vm_fallback {
            let _ = writeln!(out, "{}if (dk_red_pbytes_{} != 0u) {{", wblk, k);
            let _ = writeln!(
                out,
                "{}    dk_vm_release(dk_red_part_{}, dk_red_pbytes_{});",
                wblk, k, k
            );
            let _ = writeln!(
                out,
                "{}    dk_vm_release(dk_red_has_{}, dk_red_hbytes_{});",
                wblk, k, k
            );
            let _ = writeln!(out, "{}}}", wblk);
        }
    }

    let _ = writeln!(out, "{}}}", blk);
    let _ = writeln!(out, "{}}}", indent);
}

#[allow(clippy::too_many_arguments)]
fn emit_parallel_foreach_with_simd(
    var_name: &str,
    region_ptr_expr: &str,
    plane: &DirRegion,
    hoisted_cols: &BTreeSet<String>,
    stream_write_cols: &BTreeSet<String>,
    region_is_const: bool,
    emit_simd_pragma: bool,
    body: &[StmtId],
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) {
    let site = ctx.par_next_id;
    ctx.par_next_id += 1;
    let struct_name = format!("dk_pfor_{}_cap", site);
    let helper_name = format!("dk_pfor_{}", site);

    let mut extra = vec![
        ParCapField {
            name: "dk_lo".to_string(),
            decl: "uint32_t dk_lo".to_string(),
            fill: "0u".to_string(),
            unpack: "DK_MAYBE_UNUSED uint32_t dk_lo = dk_cap->dk_lo;".to_string(),
        },
        ParCapField {
            name: "dk_hi".to_string(),
            decl: "uint32_t dk_hi".to_string(),
            fill: "0u".to_string(),
            unpack: "DK_MAYBE_UNUSED uint32_t dk_hi = dk_cap->dk_hi;".to_string(),
        },
        ParCapField {
            name: "dk_idx".to_string(),
            decl: "uint32_t dk_idx".to_string(),
            fill: "0u".to_string(),
            unpack: "DK_MAYBE_UNUSED uint32_t dk_idx = 0u;".to_string(),
        },
    ];
    push_hoisted_col_cap_fields(plane, hoisted_cols, region_is_const, ctx.module, &mut extra);

    let plane_ptr = region_ptr_expr.strip_prefix('&').unwrap_or(region_ptr_expr);
    let mut helper_ctx = fork_for_parallel_helper(ctx);
    helper_ctx.cursors.insert(
        var_name.to_string(),
        CursorBinding {
            plane,
            region_ptr_expr: plane_ptr.to_string(),
            slot_var: "dk_idx".to_string(),
            hoisted_foreach: !hoisted_cols.is_empty(),
            hoisted_cols: hoisted_cols.clone(),
            stream_write_cols: stream_write_cols.clone(),
            stack_array_access: None,
        },
    );
    helper_ctx
        .var_c_types
        .insert("dk_idx".to_string(), "uint32_t".to_string());

    let mut pfor_bound = BTreeSet::new();
    pfor_bound.insert(var_name.to_string());
    let mut pfor_needed = BTreeSet::new();
    pfor_needed.insert(plane_ptr.to_string());
    collect_free_vars_stmts(body, &ctx.module.arena, &pfor_bound, &mut pfor_needed);
    let saved_cursors = std::mem::take(&mut ctx.cursors);
    let fields = collect_par_captures(ctx, &pfor_needed, &extra);
    ctx.cursors = saved_cursors;
    emit_par_cap_typedef(&struct_name, &fields, &mut ctx.par_types);
    let _ = writeln!(ctx.par_protos, "static void {}(void *dk_arg);", helper_name);

    let linear = is_linear_region(plane, ctx.module, ctx.library_mode);
    let mut helper_body = String::new();
    let _ = writeln!(helper_body, "static void {}(void *dk_arg) {{", helper_name);
    let locals_pos = helper_body.len();
    let _ = writeln!(
        helper_body,
        "    {} *dk_cap = ({} *)dk_arg;",
        struct_name, struct_name
    );
    for f in &fields {
        let _ = writeln!(helper_body, "    {}", f.unpack);
    }
    if linear {
        if emit_simd_pragma {
            let _ = writeln!(helper_body, "    DK_SIMD_LOOP_PRAGMA");
        }
        let _ = writeln!(
            helper_body,
            "    for (dk_idx = dk_lo; dk_idx < dk_hi; dk_idx++) {{"
        );
        for &s in body {
            emit_stmt(s, &mut helper_ctx, "        ", &mut helper_body);
        }
        helper_body.push_str("    }\n");
    } else {
        let _ = writeln!(
            helper_body,
            "    for (uint32_t dk_w = (dk_lo >> 6); (dk_w << 6) < dk_hi; dk_w++) {{"
        );
        let _ = writeln!(
            helper_body,
            "        uint64_t dk_word = {}->liveness[dk_w];",
            plane_ptr
        );
        let _ = writeln!(helper_body, "        if (dk_word == 0ULL) {{ continue; }}");
        let _ = writeln!(helper_body, "        const uint32_t dk_base = dk_w << 6;");
        let _ = writeln!(
            helper_body,
            "        if (dk_word == ~UINT64_C(0) && dk_base >= dk_lo && (dk_base + 64u) <= dk_hi) {{"
        );
        if emit_simd_pragma {
            let _ = writeln!(helper_body, "            DK_SIMD_LOOP_PRAGMA");
        }
        let _ = writeln!(
            helper_body,
            "            for (uint32_t dk_i = 0u; dk_i < 64u; dk_i++) {{"
        );
        let _ = writeln!(helper_body, "                dk_idx = dk_base + dk_i;");
        for &s in body {
            emit_stmt(s, &mut helper_ctx, "                ", &mut helper_body);
        }
        let _ = writeln!(helper_body, "            }}");
        let _ = writeln!(helper_body, "        }} else {{");
        let _ = writeln!(helper_body, "            while (dk_word != 0ULL) {{");
        let _ = writeln!(
            helper_body,
            "                const uint32_t dk_bit = dk_ctz64(dk_word);"
        );
        let _ = writeln!(helper_body, "                dk_word &= (dk_word - 1ULL);");
        let _ = writeln!(helper_body, "                dk_idx = dk_base + dk_bit;");
        let _ = writeln!(
            helper_body,
            "                if (dk_idx < dk_lo || dk_idx >= dk_hi) {{ continue; }}"
        );
        for &s in body {
            emit_stmt(s, &mut helper_ctx, "                ", &mut helper_body);
        }
        let _ = writeln!(helper_body, "            }}");
        let _ = writeln!(helper_body, "        }}");
        helper_body.push_str("    }\n");
    }
    insert_coalesce_temps(&mut helper_body, locals_pos, &helper_ctx);
    if !stream_write_cols.is_empty() {
        helper_body.push_str("    dk_stream_fence();\n");
    }
    helper_body.push_str("}\n\n");
    merge_helper_ctx(ctx, &helper_ctx);
    ctx.par_helpers.push_str(&helper_body);

    let member_access = if let Some(local_var) = region_ptr_expr.strip_prefix('&') {
        format!("{}.", local_var)
    } else {
        format!("{}->", region_ptr_expr)
    };
    let _ = writeln!(
        out,
        "{}/* parallel foreach: worker-sized, word-aligned slot chunks (R031 SIMD) */",
        indent
    );
    let _ = writeln!(out, "{}{{", indent);
    let inner = format!("{}    ", indent);
    if linear {
        let _ = writeln!(
            out,
            "{}uint64_t dk_pfor_end = (uint64_t){}live_count;",
            inner, member_access
        );
    } else {
        let _ = writeln!(
            out,
            "{}uint64_t dk_pfor_end = (uint64_t){}high_water_word * 64u;",
            inner, member_access
        );
        let _ = writeln!(
            out,
            "{}if (dk_pfor_end > {}capacity) {{ dk_pfor_end = {}capacity; }}",
            inner, member_access, member_access
        );
    }
    let _ = writeln!(
        out,
        "{}uint32_t dk_pfor_slots = (uint32_t)dk_pfor_end;",
        inner
    );
    let cap_var = format!("dk_pfor_{}_capv", site);
    let _ = writeln!(out, "{}{} {};", inner, struct_name, cap_var);
    emit_par_cap_fill(&cap_var, &fields, &inner, out);
    let _ = writeln!(
        out,
        "{}uint32_t dk_pfor_words = dk_pfor_slots / 64u + (dk_pfor_slots % 64u != 0u);",
        inner
    );
    let work_weight = estimate_parallel_foreach_work_weight(body, &ctx.module.arena);
    out.push_str("#ifdef DK_PAR_HAVE_OPTIMAL_WORKERS\n");
    let _ = writeln!(
        out,
        "{}uint32_t dk_pfor_count = dk_par_optimal_workers((uint32_t){}live_count, {}u);",
        inner, member_access, work_weight
    );
    out.push_str("#else\n");
    let _ = writeln!(
        out,
        "{}uint32_t dk_pfor_count = ({}live_count > 64u) ? dk_par_worker_count() : 1u;",
        inner, member_access
    );
    out.push_str("#endif\n");
    let _ = writeln!(
        out,
        "{}if (dk_pfor_count > DK_PAR_MAX_WORKERS) {{ dk_pfor_count = DK_PAR_MAX_WORKERS; }}",
        inner
    );
    let _ = writeln!(
        out,
        "{}if (dk_pfor_count > dk_pfor_words) {{ dk_pfor_count = dk_pfor_words; }}",
        inner
    );
    let _ = writeln!(out, "{}if (dk_pfor_count <= 1u) {{", inner);
    let _ = writeln!(out, "{}    {}.dk_lo = 0u;", inner, cap_var);
    let _ = writeln!(out, "{}    {}.dk_hi = dk_pfor_slots;", inner, cap_var);
    let _ = writeln!(out, "{}    {}(&{});", inner, helper_name, cap_var);
    let _ = writeln!(out, "{}}} else {{", inner);
    let _ = writeln!(
        out,
        "{}    {} dk_pfor_caps[DK_PAR_MAX_WORKERS];",
        inner, struct_name
    );
    let _ = writeln!(
        out,
        "{}    DkParJob dk_pfor_jobs[DK_PAR_MAX_WORKERS];",
        inner
    );
    let _ = writeln!(out, "{}    uint32_t dk_pfor_word = 0u;", inner);
    let _ = writeln!(
        out,
        "{}    for (uint32_t dk_ci = 0u; dk_ci < dk_pfor_count; dk_ci++) {{",
        inner
    );
    let _ = writeln!(out, "{}        dk_pfor_caps[dk_ci] = {};", inner, cap_var);
    let _ = writeln!(
        out,
        "{}        dk_pfor_caps[dk_ci].dk_lo = (uint32_t)((uint64_t)dk_pfor_word * 64u);",
        inner
    );
    let _ = writeln!(
        out,
        "{}        dk_pfor_word += dk_pfor_words / dk_pfor_count + (dk_ci < dk_pfor_words % dk_pfor_count);",
        inner
    );
    let _ = writeln!(
        out,
        "{}        dk_pfor_end = (uint64_t)dk_pfor_word * 64u;",
        inner
    );
    let _ = writeln!(
        out,
        "{}        dk_pfor_caps[dk_ci].dk_hi = dk_pfor_end < dk_pfor_slots ? (uint32_t)dk_pfor_end : dk_pfor_slots;",
        inner
    );
    let _ = writeln!(
        out,
        "{}        dk_pfor_jobs[dk_ci].fn = {};",
        inner, helper_name
    );
    let _ = writeln!(
        out,
        "{}        dk_pfor_jobs[dk_ci].arg = &dk_pfor_caps[dk_ci];",
        inner
    );
    let _ = writeln!(out, "{}    }}", inner);
    let _ = writeln!(
        out,
        "{}    dk_par_dispatch(dk_pfor_jobs, dk_pfor_count);",
        inner
    );
    let _ = writeln!(out, "{}}}", inner);
    let _ = writeln!(out, "{}}}", indent);
}

fn is_m5_foreach_target(region_expr: ExprId, arena: &AstArena, ctx: &FnGenCtx<'_>) -> bool {
    let inner = unwrap_grouped_expr_arena(region_expr, arena);
    if let Expr::Ident(sym) = arena.expr(inner) {
        return ctx
            .slice_builder_vars
            .contains_key(arena.text.resolve(*sym));
    }
    if let Expr::Call { callee, args } = arena.expr(inner) {
        if args.len() == 1 {
            if let Expr::Field { base, field } = arena.expr(*callee) {
                if arena.text.resolve(*field) == "Iter" {
                    let bu = unwrap_grouped_expr_arena(*base, arena);
                    if let Expr::Ident(psym) = arena.expr(bu) {
                        return ctx.chunk_pool_vars.contains_key(arena.text.resolve(*psym));
                    }
                }
            }
        }
    }
    false
}

fn c11_expr_is_float(expr_id: ExprId, ctx: &FnGenCtx<'_>) -> bool {
    let arena = &ctx.module.arena;
    let u = unwrap_grouped_expr_arena(expr_id, arena);
    if ctx
        .dir
        .expr_types
        .get(&u)
        .or_else(|| ctx.dir.expr_types.get(&expr_id))
        .is_some_and(|t| matches!(t.name.as_str(), "f32" | "f64"))
    {
        return true;
    }
    match arena.expr(u) {
        Expr::FloatLit(_) => true,
        Expr::Unary { rhs, .. } => c11_expr_is_float(*rhs, ctx),
        Expr::Binary { lhs, rhs, .. } => {
            c11_expr_is_float(*lhs, ctx) || c11_expr_is_float(*rhs, ctx)
        }
        _ => false,
    }
}

fn c11_expr_is_simd_trap_free(
    expr_id: ExprId,
    var_name: &str,
    plane: &DirRegion,
    ctx: &FnGenCtx<'_>,
) -> bool {
    let arena = &ctx.module.arena;
    let u = unwrap_grouped_expr_arena(expr_id, arena);
    match arena.expr(u) {
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::Ident(_) => true,
        Expr::Field { base, field } => {
            let bu = unwrap_grouped_expr_arena(*base, arena);
            if matches!(arena.expr(bu), Expr::Ident(s) if arena.text.resolve(*s) == var_name) {
                let col_name = arena.text.resolve(*field);
                plane.columns.iter().any(|c| {
                    c.name == col_name
                        && c.physical_index.is_some()
                        && !c.is_virtual()
                        && !c.is_tmr
                        && !c.is_bitpacked
                        && c.packed_bits.is_none()
                        && c.fuse_group.is_none()
                        && c.compress_mode.is_none()
                })
            } else {
                false
            }
        }
        Expr::Unary { op, rhs } => {
            let ok = match op {
                dekker_front::ast::UnaryOp::Not => true,
                dekker_front::ast::UnaryOp::Neg => c11_expr_is_float(*rhs, ctx),
            };
            ok && c11_expr_is_simd_trap_free(*rhs, var_name, plane, ctx)
        }
        Expr::Binary { op, lhs, rhs } => {
            if !c11_expr_is_simd_trap_free(*lhs, var_name, plane, ctx)
                || !c11_expr_is_simd_trap_free(*rhs, var_name, plane, ctx)
            {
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
                | BinaryOp::Ge
                | BinaryOp::And
                | BinaryOp::Or => true,
                BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => {
                    c11_expr_is_float(*lhs, ctx) || c11_expr_is_float(*rhs, ctx)
                }
                _ => false,
            }
        }
        _ => false,
    }
}

fn c11_stmts_are_simd_trap_free(
    stmts: &[StmtId],
    var_name: &str,
    plane: &DirRegion,
    ctx: &FnGenCtx<'_>,
) -> bool {
    let arena = &ctx.module.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl {
                is_using: false,
                init,
                ..
            } => {
                if !c11_expr_is_simd_trap_free(*init, var_name, plane, ctx) {
                    return false;
                }
            }
            Stmt::Assign { target, op, value } => {
                if !c11_expr_is_simd_trap_free(*target, var_name, plane, ctx)
                    || !c11_expr_is_simd_trap_free(*value, var_name, plane, ctx)
                {
                    return false;
                }
                if !matches!(op, dekker_front::ast::AssignOp::Assign)
                    && !c11_expr_is_float(*target, ctx)
                {
                    return false;
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } if arena.comptime_if_stmts.contains(&sid) => {
                let chosen = if ctx
                    .dir
                    .comptime_branches
                    .get(&sid)
                    .copied()
                    .unwrap_or(false)
                {
                    then_body
                } else {
                    else_body
                };
                if !c11_stmts_are_simd_trap_free(chosen, var_name, plane, ctx) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn foreach_body_is_c11_simd_safe(
    body: &[StmtId],
    var_name: &str,
    plane: &DirRegion,
    stream_write_cols: &BTreeSet<String>,
    ctx: &FnGenCtx<'_>,
) -> bool {
    stream_write_cols.is_empty()
        && !plane.is_mte
        && !plane.is_append_delta
        && c11_stmts_are_simd_trap_free(body, var_name, plane, ctx)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn try_emit_reduce_or_simd_foreach(
    stmt_id: StmtId,
    parallel: bool,
    var_name: &str,
    region_expr: ExprId,
    reductions: &[ReduceClause],
    body: &[StmtId],
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> bool {
    let arena = &ctx.module.arena;
    if is_m5_foreach_target(region_expr, arena, ctx) {
        return false;
    }

    let is_vectorizable = ctx
        .fn_vectorizable_loops
        .is_some_and(|set| set.contains(&stmt_id));

    let has_reduce = parallel && !reductions.is_empty();
    if !has_reduce && !is_vectorizable {
        return false;
    }

    let region_param_name = match arena.expr(unwrap_grouped_expr_arena(region_expr, arena)) {
        Expr::Ident(sym) => arena.text.resolve(*sym).to_string(),
        _ => return false,
    };
    let Some((plane, region_ptr_expr)) = ctx.region_ptr_expr(&region_param_name) else {
        return false;
    };

    let empty_stream_cols = BTreeSet::new();
    if has_reduce {
        emit_parallel_reduce_foreach(
            stmt_id,
            var_name,
            &region_param_name,
            plane,
            &region_ptr_expr,
            reductions,
            body,
            ctx,
            indent,
            out,
        );
        return true;
    }

    if !foreach_body_is_c11_simd_safe(body, var_name, plane, &empty_stream_cols, ctx) {
        return false;
    }

    // `R031` vectorizable `foreach` / `parallel foreach` (without `reduce` clauses).
    if let Some(sa_prefix) = ctx.stack_array_access(&region_param_name) {
        let idx_var = ctx.next_tmp("sidx");
        let binding = CursorBinding {
            plane,
            region_ptr_expr,
            slot_var: idx_var.clone(),
            hoisted_foreach: false,
            hoisted_cols: BTreeSet::new(),
            stream_write_cols: BTreeSet::new(),
            stack_array_access: Some(sa_prefix.clone()),
        };
        let prev = ctx.cursors.insert(var_name.to_string(), binding);
        let _ = writeln!(out, "{}{{", indent);
        let blk_indent = format!("{}    ", indent);
        let _ = writeln!(out, "{}DK_SIMD_LOOP_PRAGMA", blk_indent);
        let _ = writeln!(
            out,
            "{0}for (uint32_t {1} = 0u; {1} < {2}live_count; {1}++) {{",
            blk_indent, idx_var, sa_prefix
        );
        let inner_indent = format!("{}    ", blk_indent);
        let loop_mark = ctx.scope_mark();
        ctx.loop_marks.push(loop_mark);
        emit_scoped_stmts(body, ctx, &inner_indent, out);
        ctx.loop_marks.pop();
        let _ = writeln!(out, "{}}}", blk_indent);
        let _ = writeln!(out, "{}}}", indent);
        if let Some(old) = prev {
            ctx.cursors.insert(var_name.to_string(), old);
        } else {
            ctx.cursors.remove(var_name);
        }
        return true;
    }

    let linear = is_linear_region(plane, ctx.module, ctx.library_mode);
    let region_is_const = ctx.const_regions.contains(&region_param_name);
    let mut used_cols = BTreeSet::new();
    collect_referenced_cols_stmts(body, arena, var_name, &mut used_cols);
    let hoist_cols = !plane.is_append_delta;

    let _ = writeln!(out, "{}{{", indent);
    let blk_indent = format!("{}    ", indent);
    let hoisted_cols = if hoist_cols {
        emit_hoisted_col_decls(
            plane,
            &region_ptr_expr,
            region_is_const,
            &used_cols,
            ctx,
            &blk_indent,
            out,
        )
    } else {
        BTreeSet::new()
    };
    let stream_write_cols = silicon_emit::collect_foreach_stream_cols(
        stmt_id,
        plane,
        &hoisted_cols,
        ctx.fn_stream_write_cols,
        ctx.module,
    );
    let emit_simd_pragma = stream_write_cols.is_empty();

    let linear_idx_var = if linear && ctx.cursors.values().any(|c| c.slot_var == "dk_idx") {
        ctx.next_tmp("idx")
    } else {
        "dk_idx".to_string()
    };
    let binding = CursorBinding {
        plane,
        region_ptr_expr: region_ptr_expr.clone(),
        slot_var: linear_idx_var.clone(),
        hoisted_foreach: !hoisted_cols.is_empty(),
        hoisted_cols: hoisted_cols.clone(),
        stream_write_cols: stream_write_cols.clone(),
        stack_array_access: None,
    };
    let prev = ctx.cursors.insert(var_name.to_string(), binding);

    if parallel && hoist_cols && parallel_foreach_is_safe(body, arena, var_name) {
        emit_parallel_foreach_with_simd(
            var_name,
            &region_ptr_expr,
            plane,
            &hoisted_cols,
            &stream_write_cols,
            region_is_const,
            emit_simd_pragma,
            body,
            ctx,
            &blk_indent,
            out,
        );
        let _ = writeln!(out, "{}}}", indent);
        if let Some(old) = prev {
            ctx.cursors.insert(var_name.to_string(), old);
        } else {
            ctx.cursors.remove(var_name);
        }
        return true;
    }

    if parallel {
        let _ = writeln!(
            out,
            "{}/* parallel foreach lowered sequentially: body is not slot-local */",
            blk_indent
        );
    }

    let fence_mark = if !stream_write_cols.is_empty() {
        let m = ctx.scope_mark();
        ctx.scope_cleanups.push(ScopeCleanup::StreamFence);
        Some(m)
    } else {
        None
    };

    if linear {
        let n_var = ctx.next_tmp("lin_n");
        let _ = writeln!(
            out,
            "{}uint32_t {} = ({})->live_count;",
            blk_indent, n_var, region_ptr_expr
        );
        if emit_simd_pragma {
            let _ = writeln!(out, "{}DK_SIMD_LOOP_PRAGMA", blk_indent);
        }
        let _ = writeln!(
            out,
            "{0}for (uint32_t {1} = 0u; {1} < {2}; {1}++) {{",
            blk_indent, linear_idx_var, n_var
        );
        let linear_indent = format!("{}    ", blk_indent);
        let loop_mark = ctx.scope_mark();
        ctx.loop_marks.push(loop_mark);
        emit_scoped_stmts(body, ctx, &linear_indent, out);
        ctx.loop_marks.pop();
        let _ = writeln!(out, "{}}}", blk_indent);
    } else {
        let _ = writeln!(
            out,
            "{}for (uint32_t dk_w = 0u; dk_w < ({})->high_water_word; dk_w++) {{",
            blk_indent, region_ptr_expr
        );
        let w_pad = format!("{}    ", blk_indent);
        let _ = writeln!(
            out,
            "{}uint64_t dk_word = ({})->liveness[dk_w];",
            w_pad, region_ptr_expr
        );
        let _ = writeln!(out, "{}if (dk_word == 0ULL) {{ continue; }}", w_pad);
        let _ = writeln!(out, "{}const uint32_t dk_base = dk_w << 6;", w_pad);
        let _ = writeln!(out, "{}if (dk_word == ~UINT64_C(0)) {{", w_pad);
        let d_pad = format!("{}    ", w_pad);
        if emit_simd_pragma {
            let _ = writeln!(out, "{}DK_SIMD_LOOP_PRAGMA", d_pad);
        }
        let _ = writeln!(
            out,
            "{}for (uint32_t dk_i = 0u; dk_i < 64u; dk_i++) {{",
            d_pad
        );
        let dense_indent = format!("{}    ", d_pad);
        let _ = writeln!(
            out,
            "{}const uint32_t dk_idx = dk_base + dk_i;",
            dense_indent
        );
        let loop_mark = ctx.scope_mark();
        ctx.loop_marks.push(loop_mark);
        emit_scoped_stmts(body, ctx, &dense_indent, out);
        ctx.loop_marks.pop();
        let _ = writeln!(out, "{}}}", d_pad);
        let _ = writeln!(out, "{}}} else {{", w_pad);
        let _ = writeln!(out, "{}while (dk_word != 0ULL) {{", d_pad);
        let sparse_indent = format!("{}    ", d_pad);
        let _ = writeln!(
            out,
            "{}const uint32_t dk_bit = dk_ctz64(dk_word);",
            sparse_indent
        );
        let _ = writeln!(out, "{}dk_word &= (dk_word - 1ULL);", sparse_indent);
        let _ = writeln!(
            out,
            "{}const uint32_t dk_idx = dk_base + dk_bit;",
            sparse_indent
        );
        let loop_mark = ctx.scope_mark();
        ctx.loop_marks.push(loop_mark);
        emit_scoped_stmts(body, ctx, &sparse_indent, out);
        ctx.loop_marks.pop();
        let _ = writeln!(out, "{}}}", d_pad);
        let _ = writeln!(out, "{}}}", w_pad);
        let _ = writeln!(out, "{}}}", blk_indent);
    }

    if let Some(m) = fence_mark {
        ctx.pop_scope(m, true, &blk_indent, out);
    }
    let _ = writeln!(out, "{}}}", indent);
    if let Some(old) = prev {
        ctx.cursors.insert(var_name.to_string(), old);
    } else {
        ctx.cursors.remove(var_name);
    }
    true
}

#[cfg(test)]
mod tests {
    use crate::{emit_c23, emit_c23_with_options, C23EmitOptions};
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    fn emit_src(src: &str) -> String {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics:\n{}",
            diags.to_human("par_reduce_chan_emit_test.dk")
        );
        emit_c23(&module, &dir)
    }

    fn assert_compiles_strict_c11(c23: &str) {
        use std::io::Write as _;
        use std::path::PathBuf;
        use std::process::{Command, Stdio};
        use std::sync::atomic::{AtomicU64, Ordering};

        static OBJ_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = OBJ_SEQ.fetch_add(1, Ordering::Relaxed);
        let obj_path = std::env::temp_dir().join(format!(
            "dekker_par_reduce_chan_{}_{}.o",
            std::process::id(),
            seq
        ));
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
                "-c",
                "-o",
                obj_path.to_str().unwrap(),
                "-I",
                poc_dir.to_str().unwrap(),
                "-x",
                "c",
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
        let _ = std::fs::remove_file(&obj_path);
        assert!(
            output.status.success(),
            "clang strict C11 failed:\n{}\n--- C23 ---\n{}",
            String::from_utf8_lossy(&output.stderr),
            c23
        );
    }

    #[test]
    fn r026_deterministic_tree_reduction_emits_zero_malloc_c11() {
        let src = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Test.EmitR026;

[StrictEpoch]
region Telemetry[256] {
    f64 Energy;
    u64 Ticks;
    u32 Mask;
    bool Valid;
}

pub f64 Aggregate(in Telemetry t) {
    f64 totalEnergy = 0.0;
    f64 minEnergy = 1000000.0;
    f64 maxEnergy = -1000000.0;
    u64 tickProd = 1;
    u32 bitAll = 0xFFFF_FFFF;
    u32 bitAny = 0;
    parallel foreach (var e in t) reduce(totalEnergy : +, minEnergy : min, maxEnergy : max, tickProd : *, bitAll : &, bitAny : |) {
        if (e.Valid) {
            totalEnergy += e.Energy;
            if (e.Energy < minEnergy) {
                minEnergy = e.Energy;
            }
            if (e.Energy > maxEnergy) {
                maxEnergy = e.Energy;
            }
            tickProd *= e.Ticks;
            bitAll = bitAll & e.Mask;
            bitAny = bitAny | e.Mask;
        }
    }
    return totalEnergy + (maxEnergy - minEnergy) + tickProd.ClampTo<f64>() + (bitAll ^ bitAny).ProvenTo<f64>();
}

pub i32 Main() {
    using var t = Telemetry.Init();
    var h0 = t.Spawn();
    t[h0].Energy = 12.5;
    t[h0].Ticks = 3;
    t[h0].Mask = 0x0F;
    t[h0].Valid = true;
    f64 res = Aggregate(t);
    Assert(res > 0.0);
    return 0;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors());
        let c23 = emit_c23(&module, &dir);
        let det_c23 = emit_c23_with_options(
            &module,
            &dir,
            &C23EmitOptions {
                source_file: None,
                library_mode: false,
                single_thread_deterministic: true,
                proven_ops: None,
            },
        );

        assert!(!c23.contains("malloc("));
        assert!(c23.contains("dk_pred_0"));
        assert!(c23.contains("dk_stride <<= 1u"));
        assert!(c23.contains("dk_reduce_combine_f64"));
        assert!(c23.contains("DK_SIMD_LOOP_PRAGMA"));
        assert_compiles_strict_c11(&c23);
        assert_compiles_strict_c11(&det_c23);
    }

    #[test]
    fn r030_channel_ring_and_r031_simd_pragmas_compile_strict_c11() {
        let src = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Test.EmitR030R031;

const u32 RingCap = 8;

[StrictEpoch]
region Packets[128] {
    u64 Seq;
    u32 Flags;
}

[Ring]
type PacketChan = Channel<OwnedId<Packets>, RingCap>;

pub void StepFlags(Packets p) {
    foreach (var e in p) {
        e.Flags = e.Flags +% 1;
    }
}

pub i32 Main() {
    using var packets = Packets.Init();
    using var ch = PacketChan.Init();
    Assert(ch.Capacity == 8 && ch.Len == 0 && !ch.IsClosed);

    var a = packets.AcquireOwned();
    with (var row = packets.Get(a)) {
        row.Seq = 42;
        row.Flags = 1;
    }
    ch.Send(move a);

    var b = packets.AcquireOwned();
    if (ch.TrySend(move b) is some var unsent) {
        packets.Release(move unsent);
    }

    StepFlags(packets);

    u64 count = 0;
    if (ch.TryRecv(out var first)) {
        count += 1;
        packets.Release(move first);
    }
    while (ch.TryRecv() is some var next) {
        count += 1;
        packets.Release(move next);
    }
    ch.Close();
    Assert(ch.IsClosed && count == 2);
    return 0;
}
"#;
        let c23 = emit_src(src);
        assert!(!c23.contains("malloc("));
        assert!(c23.contains("#include \"dekker_region_par.h\""));
        assert!(c23.contains("dk_chan_init(&ch, 8u);"));
        assert!(c23.contains("dk_chan_send("));
        assert!(c23.contains("dk_chan_try_send_opt("));
        assert!(c23.contains("dk_chan_try_recv_out("));
        assert!(c23.contains("dk_chan_try_recv_opt("));
        assert!(c23.contains("dk_chan_close("));
        assert!(c23.contains("dk_chan_free(&ch);"));
        assert!(c23.contains("DK_SIMD_LOOP_PRAGMA"));
        assert_compiles_strict_c11(&c23);
    }

    #[test]
    fn r026_optional_column_and_i16_min_max_compile_strict_c11() {
        let src = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Test.EmitR026OptI16;

[StrictEpoch]
region Items[128] {
    u32? MaybeBonus;
    i16 Delta;
}

pub i32 Summarize(in Items items) {
    u64 totalBonus = 0;
    i16 minDelta = 1000;
    i16 maxDelta = -1000;
    parallel foreach (var e in items) reduce(totalBonus : +, minDelta : min, maxDelta : max) {
        totalBonus += (e.MaybeBonus ?? 0).ProvenTo<u64>();
        if (e.Delta < minDelta) {
            minDelta = e.Delta;
        }
        if (e.Delta > maxDelta) {
            maxDelta = e.Delta;
        }
    }
    return totalBonus.ClampTo<i32>() + minDelta.ProvenTo<i32>() + maxDelta.ProvenTo<i32>();
}

pub i32 Main() {
    using var items = Items.Init();
    var h0 = items.Spawn();
    items[h0].MaybeBonus = 7;
    items[h0].Delta = -12;
    var h1 = items.Spawn();
    items[h1].Delta = 25;
    i32 s = Summarize(items);
    Assert(s == 20);
    return 0;
}
"#;
        let c23 = emit_src(src);
        assert!(
            c23.contains("const DkOpt_u32 * restrict col_MaybeBonus"),
            "expected optional column capture pointer to use DkOpt_u32:\n{c23}"
        );
        assert!(
            c23.contains("dk_reduce_combine_i64(DK_REDUCE_MIN, (int64_t)(")
                && c23.contains("dk_reduce_combine_i64(DK_REDUCE_MAX, (int64_t)("),
            "expected signed i16 min/max to use dk_reduce_combine_i64:\n{c23}"
        );
        assert_compiles_strict_c11(&c23);
    }
}
