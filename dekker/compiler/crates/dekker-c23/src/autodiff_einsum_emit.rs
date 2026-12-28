#![forbid(unsafe_code)]

//! P2.9 Shard D (`dekker-c23`):
//! - `F14` Compile-Time Automatic Differentiation (`[Diff]` shadow adjoint zeroing,
//!   forward-mode dual `dk_grad_<Fn>`, and zero-tape reverse-mode `dk_grad_bwd_<Kernel>`)
//! - `F19` Static Tensor Contractions (`[Shape]` & cache-blocked SIMD `einsum`)

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use dekker_dir::autodiff_tensor::AutoDiffFnKind;
use dekker_dir::{AutoDiffFnPlan, DirModule, DirRegion, EinsumPlan};
use dekker_front::ast::{
    AssignOp, AstArena, BinaryOp, Expr, ExprId, FnBody, FnDecl, Module, ParamDecl, Stmt, StmtId,
    SwitchPattern, TypeRef, UnaryOp,
};

use super::{C23EmitOptions, FnGenCtx};

fn module_uses_autodiff_or_einsum(dir: &DirModule) -> bool {
    !dir.autodiff_fn_plans.is_empty()
        || !dir.einsum_plans.is_empty()
        || dir.regions.iter().any(|r| {
            r.columns
                .iter()
                .any(|c| c.is_synthesized_grad_for.is_some())
        })
}

fn emit_simd_pragma_macro_once(out: &mut String) {
    out.push_str("#ifndef DK_SIMD_LOOP_PRAGMA\n");
    out.push_str("#if defined(__clang__)\n");
    out.push_str("#define DK_SIMD_LOOP_PRAGMA _Pragma(\"clang loop vectorize(enable)\")\n");
    out.push_str("#elif defined(__GNUC__)\n");
    out.push_str("#define DK_SIMD_LOOP_PRAGMA _Pragma(\"GCC ivdep\")\n");
    out.push_str("#elif defined(_MSC_VER)\n");
    out.push_str("#define DK_SIMD_LOOP_PRAGMA __pragma(loop(ivdep))\n");
    out.push_str("#else\n");
    out.push_str("#define DK_SIMD_LOOP_PRAGMA\n");
    out.push_str("#endif\n");
    out.push_str("#endif\n");
}

fn emit_dual_runtime_helpers(out: &mut String) {
    out.push_str(
        r#"#ifndef DK_DUAL_TYPES_DEFINED
#define DK_DUAL_TYPES_DEFINED
typedef struct DkDual64 { double v; double dv; } DkDual64;
typedef struct DkDual32 { float v; float dv; } DkDual32;

DK_MAYBE_UNUSED static inline DkDual64 dk_dual64_const(double v) {
    return (DkDual64){ v, 0.0 };
}
DK_MAYBE_UNUSED static inline DkDual64 dk_dual64_neg(DkDual64 a) {
    return (DkDual64){ -a.v, -a.dv };
}
DK_MAYBE_UNUSED static inline DkDual64 dk_dual64_add(DkDual64 a, DkDual64 b) {
    return (DkDual64){ a.v + b.v, a.dv + b.dv };
}
DK_MAYBE_UNUSED static inline DkDual64 dk_dual64_sub(DkDual64 a, DkDual64 b) {
    return (DkDual64){ a.v - b.v, a.dv - b.dv };
}
DK_MAYBE_UNUSED static inline DkDual64 dk_dual64_mul(DkDual64 a, DkDual64 b) {
    return (DkDual64){ a.v * b.v, a.dv * b.v + a.v * b.dv };
}
DK_MAYBE_UNUSED static inline DkDual64 dk_dual64_div(DkDual64 a, DkDual64 b) {
    return (DkDual64){ a.v / b.v, (a.dv * b.v - a.v * b.dv) / (b.v * b.v) };
}
DK_MAYBE_UNUSED static inline DkDual32 dk_dual32_const(float v) {
    return (DkDual32){ v, 0.0f };
}
DK_MAYBE_UNUSED static inline DkDual32 dk_dual32_neg(DkDual32 a) {
    return (DkDual32){ -a.v, -a.dv };
}
DK_MAYBE_UNUSED static inline DkDual32 dk_dual32_add(DkDual32 a, DkDual32 b) {
    return (DkDual32){ a.v + b.v, a.dv + b.dv };
}
DK_MAYBE_UNUSED static inline DkDual32 dk_dual32_sub(DkDual32 a, DkDual32 b) {
    return (DkDual32){ a.v - b.v, a.dv - b.dv };
}
DK_MAYBE_UNUSED static inline DkDual32 dk_dual32_mul(DkDual32 a, DkDual32 b) {
    return (DkDual32){ a.v * b.v, a.dv * b.v + a.v * b.dv };
}
DK_MAYBE_UNUSED static inline DkDual32 dk_dual32_div(DkDual32 a, DkDual32 b) {
    return (DkDual32){ a.v / b.v, (a.dv * b.v - a.v * b.dv) / (b.v * b.v) };
}
DK_MAYBE_UNUSED static inline DkDual64 dk_dual32_to_64(DkDual32 a) {
    return (DkDual64){ (double)a.v, (double)a.dv };
}
DK_MAYBE_UNUSED static inline DkDual32 dk_dual64_to_32(DkDual64 a) {
    return (DkDual32){ (float)a.v, (float)a.dv };
}
#endif
"#,
    );
}

fn float_bits_of_c_type(cty: &str) -> Option<u8> {
    match cty {
        "float" => Some(32),
        "double" => Some(64),
        _ => None,
    }
}

fn dual_c_type_for_bits(bits: u8) -> &'static str {
    if bits == 32 {
        "DkDual32"
    } else {
        "DkDual64"
    }
}

fn emit_dual_param_list(params: &[ParamDecl], module: &Module, out: &mut String) {
    if params.is_empty() {
        out.push_str("void");
        return;
    }
    for (i, param) in params.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let cty = super::c_type_of(&param.ty, module);
        if let Some(bits) = float_bits_of_c_type(&cty) {
            let _ = write!(out, "{} {}", dual_c_type_for_bits(bits), param.name);
        } else {
            let _ = write!(out, "{} {}", cty, param.name);
        }
    }
}

fn emit_einsum_liveness_helpers(out: &mut String) {
    out.push_str(
        r#"#ifndef DK_EINSUM_HELPERS_DEFINED
#define DK_EINSUM_HELPERS_DEFINED
DK_MAYBE_UNUSED static inline bool dk_einsum_slot_is_live(const DkRegion *p, uint32_t slot) {
    if (p->is_monotonic || p->is_frame) {
        return slot < p->live_count;
    }
    if (slot >= p->capacity || slot >= p->committed_slots || !p->liveness) {
        return false;
    }
    return ((p->liveness[slot >> 6] >> (slot & 63u)) & 1ULL) != 0ULL;
}
DK_MAYBE_UNUSED static inline bool dk_einsum_is_dense_live(const DkRegion *p, uint32_t count) {
    if (p->is_monotonic || p->is_frame) {
        return p->live_count >= count;
    }
    if (p->live_count < count || p->committed_slots < count || !p->liveness) {
        return false;
    }
    uint32_t full_words = count >> 6;
    for (uint32_t w = 0u; w < full_words; w++) {
        if (p->liveness[w] != UINT64_MAX) {
            return false;
        }
    }
    uint32_t rem = count & 63u;
    if (rem > 0u) {
        uint64_t mask = (1ULL << rem) - 1ULL;
        if ((p->liveness[full_words] & mask) != mask) {
            return false;
        }
    }
    return true;
}
DK_MAYBE_UNUSED static inline void dk_einsum_ensure_out_slots(DkRegion *p, uint32_t count) {
    if (p->is_monotonic || p->is_frame) {
        while (p->live_count < count) {
            dk_assert(dk_region_try_spawn(p) != DK_ID_NONE, "einsum output capacity");
        }
        return;
    }
    for (uint32_t dk_s = 0u; dk_s < count; dk_s++) {
        while (!dk_einsum_slot_is_live(p, dk_s)) {
            dk_assert(dk_region_try_spawn(p) != DK_ID_NONE, "einsum output capacity");
        }
    }
}
#endif
"#,
    );
}

pub(crate) fn emit_autodiff_and_einsum_protos(
    module: &Module,
    dir: &DirModule,
    options: &C23EmitOptions,
    out: &mut String,
) {
    if !module_uses_autodiff_or_einsum(dir) {
        return;
    }
    if !dir.einsum_plans.is_empty() {
        emit_einsum_liveness_helpers(out);
    }
    emit_simd_pragma_macro_once(out);
    if !dir.autodiff_fn_plans.is_empty() {
        emit_dual_runtime_helpers(out);
    }
    for plane in &dir.regions {
        if plane
            .columns
            .iter()
            .any(|c| c.is_synthesized_grad_for.is_some())
        {
            let _ = writeln!(
                out,
                "DK_MAYBE_UNUSED static inline void dk_{}_zero_grads(DkRegion * restrict p);",
                plane.name
            );
        }
    }

    let linkage = if options.library_mode {
        ""
    } else {
        "DK_MAYBE_UNUSED static inline "
    };

    for (fn_name, plan) in &dir.autodiff_fn_plans {
        let Some(&fn_idx) = dir.fn_index.get(fn_name) else {
            continue;
        };
        let func = &module.functions[dir.functions[fn_idx].ast_index];
        match plan.kind {
            AutoDiffFnKind::ScalarForward => {
                let ret_c = super::c_return_type(&func.ret_ty, module);
                let ret_bits = float_bits_of_c_type(&ret_c).unwrap_or(64);
                let _ = write!(
                    out,
                    "DK_MAYBE_UNUSED static inline {} dk_dual_{}(",
                    dual_c_type_for_bits(ret_bits),
                    func.name
                );
                emit_dual_param_list(&func.params, module, out);
                out.push_str(");\n");

                let _ = write!(out, "{}{} {}(", linkage, ret_c, plan.adjoint_c_name);
                for (i, param) in func.params.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    super::emit_c_param_sig(param, None, module, dir, out);
                }
                if func.params.is_empty() {
                    out.push_str("void");
                }
                out.push_str(");\n");
            }
            AutoDiffFnKind::ColumnarReverse => {
                let _ = write!(out, "{}void {}(", linkage, plan.adjoint_c_name);
                for (i, param) in func.params.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    super::emit_c_param_sig(param, None, module, dir, out);
                }
                out.push_str(");\n");
            }
        }
    }
}

fn emit_region_zero_grads_fns(module: &Module, dir: &DirModule, out: &mut String) {
    for plane in &dir.regions {
        let grad_cols: Vec<_> = plane
            .columns
            .iter()
            .filter(|c| c.is_synthesized_grad_for.is_some() && c.physical_index.is_some())
            .collect();
        if grad_cols.is_empty() {
            continue;
        }
        let upper = plane.name.to_ascii_uppercase();
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline void dk_{}_zero_grads(DkRegion * restrict p) {{",
            plane.name
        );
        out.push_str("    uint32_t dk_zg_n = (p->is_monotonic || p->is_frame) ? p->live_count : (p->high_water_word * 64u);\n");
        out.push_str("    if (dk_zg_n > p->committed_slots) { dk_zg_n = p->committed_slots; }\n");
        out.push_str("    if (dk_zg_n > 0u) {\n");
        for col in grad_cols {
            let col_upper = col.name.to_ascii_uppercase();
            let cty = super::c_type_of(&col.ty, module);
            if col.is_tmr {
                let bank_ty = if cty == "double" {
                    "uint64_t"
                } else {
                    "uint32_t"
                };
                for bank in 0..3u32 {
                    let _ = writeln!(
                        out,
                        "        memset(dk_region_tmr_bank(p, DK_{upper}_COL_{col_upper}, {bank}u), 0, (size_t)dk_zg_n * sizeof({bank_ty}));"
                    );
                }
            } else {
                let _ = writeln!(
                    out,
                    "        memset(dk_region_col_ptr(p, DK_{upper}_COL_{col_upper}), 0, (size_t)dk_zg_n * sizeof({cty}));"
                );
            }
        }
        out.push_str("    }\n");
        out.push_str("}\n\n");
    }
}

// ---------------------------------------------------------------------------
// Forward-Mode Dual Synthesis (`dk_dual_<Fn>` & `dk_grad_<Fn>`)
// ---------------------------------------------------------------------------

struct DualGenEnv<'a> {
    module: &'a Module,
    dir: &'a DirModule,
    ret_bits: u8,
    dual_vars: BTreeMap<String, u8>,
}

fn coerce_dual_bits(expr_c: String, from_bits: u8, to_bits: u8) -> String {
    if from_bits == to_bits {
        expr_c
    } else if from_bits == 32 && to_bits == 64 {
        format!("dk_dual32_to_64({expr_c})")
    } else {
        format!("dk_dual64_to_32({expr_c})")
    }
}

fn const_ident_c_expr(name: &str, module: &Module, dir: &DirModule) -> Option<String> {
    let val = dir.const_values.get(name).copied()?;
    let decl_ty = module.consts.iter().find(|c| c.name == name).map(|c| &c.ty);
    Some(super::const_value_c(val, decl_ty, module))
}

fn infer_dual_expr_bits(expr_id: ExprId, env: &DualGenEnv<'_>) -> Option<u8> {
    let arena = &env.module.arena;
    let e = super::unwrap_grouped_expr_arena(expr_id, arena);
    if let Some(tr) = env
        .dir
        .expr_types
        .get(&e)
        .or_else(|| env.dir.expr_types.get(&expr_id))
    {
        let cty = super::c_type_of(tr, env.module);
        if let Some(bits) = float_bits_of_c_type(&cty) {
            return Some(bits);
        }
    }
    match arena.expr(e) {
        Expr::FloatLit(raw) => {
            let numeric = raw.split('<').next().unwrap_or(raw);
            if matches!(numeric.chars().last(), Some('f' | 'F')) {
                Some(32)
            } else {
                Some(64)
            }
        }
        Expr::Ident(sym) => env.dual_vars.get(arena.text.resolve(*sym)).copied(),
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => infer_dual_expr_bits(*rhs, env),
        Expr::Binary {
            op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div,
            lhs,
            rhs,
        } => infer_dual_expr_bits(*lhs, env).or_else(|| infer_dual_expr_bits(*rhs, env)),
        Expr::NumericConversion { target, .. } => match arena.text.resolve(*target) {
            "f32" => Some(32),
            "f64" => Some(64),
            _ => None,
        },
        Expr::Call { callee, .. } => {
            let cu = super::unwrap_grouped_expr_arena(*callee, arena);
            if let Expr::Ident(fn_sym) = arena.expr(cu) {
                let fname = arena.text.resolve(*fn_sym);
                if let Some(f) = env.module.functions.iter().find(|f| f.name == fname) {
                    let r_cty = super::c_return_type(&f.ret_ty, env.module);
                    return float_bits_of_c_type(&r_cty);
                }
            }
            None
        }
        Expr::Switch { arms, .. } => arms
            .first()
            .and_then(|a| infer_dual_expr_bits(a.value, env)),
        _ => None,
    }
}

fn emit_primal_expr_in_dual(expr_id: ExprId, env: &DualGenEnv<'_>) -> String {
    let arena = &env.module.arena;
    let e = super::unwrap_grouped_expr_arena(expr_id, arena);
    match arena.expr(e) {
        Expr::IntLit(raw) => raw.replace('_', ""),
        Expr::FloatLit(raw) => raw.split('<').next().unwrap_or(raw).replace('_', ""),
        Expr::BoolLit(b) => if *b { "true" } else { "false" }.to_string(),
        Expr::CharLit(v, _) => format!("((uint8_t)0x{:02X}u)", v),
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            if env.dual_vars.contains_key(name) {
                format!("({name}.v)")
            } else if let Some(c_lit) = const_ident_c_expr(name, env.module, env.dir) {
                c_lit
            } else {
                name.to_string()
            }
        }
        Expr::Field { base, field } => {
            let b = super::unwrap_grouped_expr_arena(*base, arena);
            if let Expr::Ident(bsym) = arena.expr(b) {
                let bname = arena.text.resolve(*bsym);
                if env.dir.enum_index.contains_key(bname) {
                    return format!("{}_{}", bname, arena.text.resolve(*field));
                }
            }
            format!(
                "{}.{}",
                emit_primal_expr_in_dual(*base, env),
                arena.text.resolve(*field)
            )
        }
        Expr::Unary { op, rhs } => {
            let r = emit_primal_expr_in_dual(*rhs, env);
            match op {
                UnaryOp::Neg => format!("(-({r}))"),
                UnaryOp::Not => format!("(!({r}))"),
            }
        }
        Expr::Binary { op, lhs, rhs } => {
            let l = emit_primal_expr_in_dual(*lhs, env);
            let r = emit_primal_expr_in_dual(*rhs, env);
            if matches!(op, BinaryOp::Implies) {
                return format!("((!({l})) || ({r}))");
            }
            let op_s = match op {
                BinaryOp::Add | BinaryOp::AddWrap | BinaryOp::AddSat => "+",
                BinaryOp::Sub | BinaryOp::SubWrap | BinaryOp::SubSat => "-",
                BinaryOp::Mul | BinaryOp::MulWrap | BinaryOp::MulSat => "*",
                BinaryOp::Div => "/",
                BinaryOp::Rem => "%",
                BinaryOp::Eq => "==",
                BinaryOp::Ne => "!=",
                BinaryOp::Lt => "<",
                BinaryOp::Le => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::Ge => ">=",
                BinaryOp::And => "&&",
                BinaryOp::Or => "||",
                BinaryOp::Implies => "||",
                BinaryOp::BitAnd => "&",
                BinaryOp::BitOr => "|",
                BinaryOp::BitXor => "^",
                BinaryOp::Shl => "<<",
                BinaryOp::Shr => ">>",
                BinaryOp::Coalesce => "+",
            };
            format!("({l} {op_s} {r})")
        }
        Expr::NumericConversion {
            receiver, target, ..
        } => {
            let t_cty = super::c_scalar_type(arena.text.resolve(*target), Some(env.module));
            format!("(({t_cty})({}))", emit_primal_expr_in_dual(*receiver, env))
        }
        Expr::Call { callee, args } => {
            let cu = super::unwrap_grouped_expr_arena(*callee, arena);
            if let Expr::Ident(fn_sym) = arena.expr(cu) {
                let fname = arena.text.resolve(*fn_sym);
                let args_c: Vec<String> = args
                    .iter()
                    .map(|&a| emit_primal_expr_in_dual(a, env))
                    .collect();
                return format!("dk_{fname}({})", args_c.join(", "));
            }
            "0.0".to_string()
        }
        Expr::Switch { scrutinee, arms } => {
            let scrut_c = emit_primal_expr_in_dual(*scrutinee, env);
            let mut chain = "0.0".to_string();
            for arm in arms.iter().rev() {
                let val_c = emit_primal_expr_in_dual(arm.value, env);
                match arm.pattern {
                    SwitchPattern::Default => {
                        chain = val_c;
                    }
                    SwitchPattern::Expr(pe) => {
                        let pat_c = emit_primal_expr_in_dual(pe, env);
                        chain = format!("(({scrut_c} == {pat_c}) ? ({val_c}) : ({chain}))");
                    }
                    _ => {}
                }
            }
            chain
        }
        _ => "0.0".to_string(),
    }
}

fn emit_dual_expr(expr_id: ExprId, target_bits: u8, env: &DualGenEnv<'_>) -> String {
    let arena = &env.module.arena;
    let e = super::unwrap_grouped_expr_arena(expr_id, arena);
    let pfx = if target_bits == 32 {
        "dk_dual32"
    } else {
        "dk_dual64"
    };
    let scalar_cty = if target_bits == 32 { "float" } else { "double" };

    match arena.expr(e) {
        Expr::FloatLit(raw) => {
            let clean = raw.split('<').next().unwrap_or(raw).replace('_', "");
            format!("{pfx}_const(({scalar_cty})({clean}))")
        }
        Expr::IntLit(raw) => {
            let clean = raw.replace('_', "");
            format!("{pfx}_const(({scalar_cty})({clean}))")
        }
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            if let Some(&vbits) = env.dual_vars.get(name) {
                coerce_dual_bits(name.to_string(), vbits, target_bits)
            } else if let Some(c_lit) = const_ident_c_expr(name, env.module, env.dir) {
                format!("{pfx}_const(({scalar_cty})({c_lit}))")
            } else {
                format!("{pfx}_const(({scalar_cty})({name}))")
            }
        }
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => {
            let r = emit_dual_expr(*rhs, target_bits, env);
            format!("{pfx}_neg({r})")
        }
        Expr::Binary { op, lhs, rhs } => {
            let l = emit_dual_expr(*lhs, target_bits, env);
            let r = emit_dual_expr(*rhs, target_bits, env);
            match op {
                BinaryOp::Add => format!("{pfx}_add({l}, {r})"),
                BinaryOp::Sub => format!("{pfx}_sub({l}, {r})"),
                BinaryOp::Mul => format!("{pfx}_mul({l}, {r})"),
                BinaryOp::Div => format!("{pfx}_div({l}, {r})"),
                _ => {
                    let prim = emit_primal_expr_in_dual(e, env);
                    format!("{pfx}_const(({scalar_cty})({prim}))")
                }
            }
        }
        Expr::NumericConversion {
            receiver, target, ..
        } => {
            let tname = arena.text.resolve(*target);
            match tname {
                "f32" => {
                    let src_bits = infer_dual_expr_bits(*receiver, env).unwrap_or(64);
                    let inner = emit_dual_expr(*receiver, src_bits, env);
                    let as_32 = coerce_dual_bits(inner, src_bits, 32);
                    coerce_dual_bits(as_32, 32, target_bits)
                }
                "f64" => {
                    let src_bits = infer_dual_expr_bits(*receiver, env).unwrap_or(32);
                    let inner = emit_dual_expr(*receiver, src_bits, env);
                    let as_64 = coerce_dual_bits(inner, src_bits, 64);
                    coerce_dual_bits(as_64, 64, target_bits)
                }
                _ => {
                    let prim = emit_primal_expr_in_dual(e, env);
                    format!("{pfx}_const(({scalar_cty})({prim}))")
                }
            }
        }
        Expr::Call { callee, args } => {
            let cu = super::unwrap_grouped_expr_arena(*callee, arena);
            if let Expr::Ident(fn_sym) = arena.expr(cu) {
                let fname = arena.text.resolve(*fn_sym);
                if let Some(callee_fn) = env.module.functions.iter().find(|f| f.name == fname) {
                    let callee_ret_c = super::c_return_type(&callee_fn.ret_ty, env.module);
                    let callee_bits = float_bits_of_c_type(&callee_ret_c).unwrap_or(64);
                    let mut c_args = Vec::with_capacity(args.len());
                    for (i, &arg_id) in args.iter().enumerate() {
                        let p_cty = callee_fn
                            .params
                            .get(i)
                            .map(|p| super::c_type_of(&p.ty, env.module))
                            .unwrap_or_else(|| "double".to_string());
                        if let Some(p_bits) = float_bits_of_c_type(&p_cty) {
                            c_args.push(emit_dual_expr(arg_id, p_bits, env));
                        } else {
                            c_args.push(emit_primal_expr_in_dual(arg_id, env));
                        }
                    }
                    let call_c = format!("dk_dual_{fname}({})", c_args.join(", "));
                    return coerce_dual_bits(call_c, callee_bits, target_bits);
                }
            }
            format!("{pfx}_const(({scalar_cty})0.0)")
        }
        Expr::Switch { scrutinee, arms } => {
            let scrut_c = emit_primal_expr_in_dual(*scrutinee, env);
            let mut chain = format!("{pfx}_const(({scalar_cty})0.0)");
            for arm in arms.iter().rev() {
                let val_c = emit_dual_expr(arm.value, target_bits, env);
                match arm.pattern {
                    SwitchPattern::Default => {
                        chain = val_c;
                    }
                    SwitchPattern::Expr(pe) => {
                        let pat_c = emit_primal_expr_in_dual(pe, env);
                        chain = format!("(({scrut_c} == {pat_c}) ? ({val_c}) : ({chain}))");
                    }
                    _ => {}
                }
            }
            chain
        }
        _ => {
            let prim = emit_primal_expr_in_dual(e, env);
            format!("{pfx}_const(({scalar_cty})({prim}))")
        }
    }
}

fn emit_dual_stmts(stmts: &[StmtId], env: &mut DualGenEnv<'_>, indent: &str, out: &mut String) {
    let arena = &env.module.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl { ty, name, init, .. } => {
                let vname = arena.text.resolve(*name).to_string();
                let explicit_cty = ty.as_ref().map(|t| super::c_type_of(t, env.module));
                let inferred_bits = explicit_cty
                    .as_deref()
                    .and_then(float_bits_of_c_type)
                    .or_else(|| {
                        if explicit_cty.is_none() {
                            infer_dual_expr_bits(*init, env)
                        } else {
                            None
                        }
                    });
                if let Some(bits) = inferred_bits {
                    let rhs_c = emit_dual_expr(*init, bits, env);
                    let _ = writeln!(
                        out,
                        "{indent}DK_MAYBE_UNUSED {} {vname} = {rhs_c};",
                        dual_c_type_for_bits(bits)
                    );
                    env.dual_vars.insert(vname, bits);
                } else {
                    let cty = explicit_cty
                        .or_else(|| {
                            env.dir
                                .expr_types
                                .get(init)
                                .map(|t| super::c_type_of(t, env.module))
                        })
                        .unwrap_or_else(|| "int64_t".to_string());
                    let rhs_c = emit_primal_expr_in_dual(*init, env);
                    let _ = writeln!(out, "{indent}DK_MAYBE_UNUSED {cty} {vname} = {rhs_c};");
                    env.dual_vars.remove(&vname);
                }
            }
            Stmt::Assign { target, op, value } => {
                let t = super::unwrap_grouped_expr_arena(*target, arena);
                if let Expr::Ident(sym) = arena.expr(t) {
                    let vname = arena.text.resolve(*sym);
                    if let Some(&bits) = env.dual_vars.get(vname) {
                        let rhs_c = emit_dual_expr(*value, bits, env);
                        let pfx = if bits == 32 { "dk_dual32" } else { "dk_dual64" };
                        match op {
                            AssignOp::Assign => {
                                let _ = writeln!(out, "{indent}{vname} = {rhs_c};");
                            }
                            AssignOp::AddAssign => {
                                let _ =
                                    writeln!(out, "{indent}{vname} = {pfx}_add({vname}, {rhs_c});");
                            }
                            AssignOp::SubAssign => {
                                let _ =
                                    writeln!(out, "{indent}{vname} = {pfx}_sub({vname}, {rhs_c});");
                            }
                            AssignOp::MulAssign => {
                                let _ =
                                    writeln!(out, "{indent}{vname} = {pfx}_mul({vname}, {rhs_c});");
                            }
                            AssignOp::DivAssign => {
                                let _ =
                                    writeln!(out, "{indent}{vname} = {pfx}_div({vname}, {rhs_c});");
                            }
                        }
                    } else {
                        let rhs_c = emit_primal_expr_in_dual(*value, env);
                        let op_s = match op {
                            AssignOp::Assign => "=",
                            AssignOp::AddAssign => "+=",
                            AssignOp::SubAssign => "-=",
                            AssignOp::MulAssign => "*=",
                            AssignOp::DivAssign => "/=",
                        };
                        let _ = writeln!(out, "{indent}{vname} {op_s} {rhs_c};");
                    }
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = env
                        .dir
                        .comptime_branches
                        .get(&sid)
                        .copied()
                        .unwrap_or(false);
                    let saved_duals = env.dual_vars.clone();
                    emit_dual_stmts(
                        if selected { then_body } else { else_body },
                        env,
                        indent,
                        out,
                    );
                    env.dual_vars = saved_duals;
                } else {
                    let cond_c = emit_primal_expr_in_dual(*cond, env);
                    let _ = writeln!(out, "{indent}if ({cond_c}) {{");
                    let inner = format!("{indent}    ");
                    let saved_duals = env.dual_vars.clone();
                    emit_dual_stmts(then_body, env, &inner, out);
                    env.dual_vars = saved_duals.clone();
                    if !else_body.is_empty() {
                        let _ = writeln!(out, "{indent}}} else {{");
                        emit_dual_stmts(else_body, env, &inner, out);
                        env.dual_vars = saved_duals;
                    }
                    let _ = writeln!(out, "{indent}}}");
                }
            }
            Stmt::Return(Some(ret_expr)) => {
                let rhs_c = emit_dual_expr(*ret_expr, env.ret_bits, env);
                let _ = writeln!(out, "{indent}return {rhs_c};");
            }
            _ => {}
        }
    }
}

fn stmts_definitely_return(
    stmts: &[StmtId],
    arena: &AstArena,
    comptime_branches: &BTreeMap<StmtId, bool>,
) -> bool {
    let Some(&last) = stmts.iter().rev().find(|&&sid| {
        !arena.ghost_stmts.contains(&sid) && !matches!(arena.stmt(sid), Stmt::GhostBlock(_))
    }) else {
        return false;
    };
    match arena.stmt(last) {
        Stmt::Return(Some(_)) => true,
        Stmt::If {
            then_body,
            else_body,
            ..
        } => {
            if arena.comptime_if_stmts.contains(&last) {
                let selected = comptime_branches.get(&last).copied().unwrap_or(false);
                stmts_definitely_return(
                    if selected { then_body } else { else_body },
                    arena,
                    comptime_branches,
                )
            } else {
                !else_body.is_empty()
                    && stmts_definitely_return(then_body, arena, comptime_branches)
                    && stmts_definitely_return(else_body, arena, comptime_branches)
            }
        }
        _ => false,
    }
}

fn emit_scalar_forward_diff_fn(
    func: &FnDecl,
    plan: &AutoDiffFnPlan,
    module: &Module,
    dir: &DirModule,
    options: &C23EmitOptions,
    out: &mut String,
) {
    let FnBody::Block(ref body_stmts) = func.body else {
        return;
    };
    let ret_c = super::c_return_type(&func.ret_ty, module);
    let ret_bits = float_bits_of_c_type(&ret_c).unwrap_or(64);
    let ret_dual_ty = dual_c_type_for_bits(ret_bits);

    let _ = write!(
        out,
        "DK_MAYBE_UNUSED static inline {ret_dual_ty} dk_dual_{}(",
        func.name
    );
    emit_dual_param_list(&func.params, module, out);
    out.push_str(") {\n");

    let mut dual_vars = BTreeMap::new();
    for param in &func.params {
        let _ = writeln!(out, "    (void){};", param.name);
        let cty = super::c_type_of(&param.ty, module);
        if let Some(bits) = float_bits_of_c_type(&cty) {
            dual_vars.insert(param.name.clone(), bits);
        }
    }

    let mut env = DualGenEnv {
        module,
        dir,
        ret_bits,
        dual_vars,
    };
    emit_dual_stmts(body_stmts, &mut env, "    ", out);
    if !stmts_definitely_return(body_stmts, &module.arena, &dir.comptime_branches) {
        if ret_bits == 32 {
            out.push_str("    return dk_dual32_const(0.0f);\n");
        } else {
            out.push_str("    return dk_dual64_const(0.0);\n");
        }
    }
    out.push_str("}\n\n");

    let linkage = if options.library_mode {
        ""
    } else {
        "DK_MAYBE_UNUSED static inline "
    };
    let _ = write!(out, "{linkage}{ret_c} {}(", plan.adjoint_c_name);
    for (i, param) in func.params.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        super::emit_c_param_sig(param, None, module, dir, out);
    }
    out.push_str(") {\n");

    let mut dual_call_args = Vec::with_capacity(func.params.len());
    for (i, param) in func.params.iter().enumerate() {
        let cty = super::c_type_of(&param.ty, module);
        match float_bits_of_c_type(&cty) {
            Some(32) => {
                let seed = if i == 0 { "1.0f" } else { "0.0f" };
                dual_call_args.push(format!("(DkDual32){{ {}, {seed} }}", param.name));
            }
            Some(_) => {
                let seed = if i == 0 { "1.0" } else { "0.0" };
                dual_call_args.push(format!("(DkDual64){{ {}, {seed} }}", param.name));
            }
            None => {
                dual_call_args.push(param.name.clone());
            }
        }
    }
    let _ = writeln!(
        out,
        "    return dk_dual_{}({}).dv;",
        func.name,
        dual_call_args.join(", ")
    );
    out.push_str("}\n\n");
}

// ---------------------------------------------------------------------------
// Reverse-Mode Columnar Kernel Synthesis (`dk_grad_bwd_<Kernel>`)
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum ScalarCallArg {
    FloatNode { node_id: usize, bits: u8 },
    PlainExpr(String),
}

#[derive(Clone)]
enum TapeMathOp {
    Input,
    Const,
    Neg(usize),
    Add(usize, usize),
    Sub(usize, usize),
    Mul(usize, usize),
    Div(usize, usize),
    CallScalar {
        fn_name: String,
        args: Vec<ScalarCallArg>,
    },
}

enum SlotAdOp {
    Node {
        id: usize,
        rhs_c: String,
        math: TapeMathOp,
    },
    PlainDecl {
        decl_c: String,
    },
    PlainAssign {
        stmt_c: String,
    },
    Branch {
        cond_var: String,
        cond_c: String,
        then_ops: Vec<SlotAdOp>,
        else_ops: Vec<SlotAdOp>,
        phis: Vec<(usize, usize, usize)>,
    },
}

struct SlotTapeBuilder<'a> {
    module: &'a Module,
    dir: &'a DirModule,
    plane: &'a DirRegion,
    region_c_var: &'a str,
    cursor_var: &'a str,
    next_node_id: usize,
    next_cond_id: usize,
    plain_vars: BTreeSet<String>,
    read_diff_cols: BTreeSet<String>,
    written_diff_cols: BTreeSet<String>,
}

impl<'a> SlotTapeBuilder<'a> {
    fn alloc_node(&mut self) -> usize {
        let id = self.next_node_id;
        self.next_node_id += 1;
        id
    }

    fn alloc_cond_var(&mut self) -> String {
        let id = self.next_cond_id;
        self.next_cond_id += 1;
        format!("dk_ad_c_{id}")
    }

    fn expr_is_float(&self, expr_id: ExprId, env: &BTreeMap<String, usize>) -> bool {
        let arena = &self.module.arena;
        let e = super::unwrap_grouped_expr_arena(expr_id, arena);
        if let Some(tr) = self
            .dir
            .expr_types
            .get(&e)
            .or_else(|| self.dir.expr_types.get(&expr_id))
        {
            let cty = super::c_type_of(tr, self.module);
            if matches!(cty.as_str(), "float" | "double") {
                return true;
            }
            if matches!(
                cty.as_str(),
                "bool" | "int32_t" | "int64_t" | "uint32_t" | "uint64_t"
            ) {
                return false;
            }
        }
        match arena.expr(e) {
            Expr::FloatLit(_) => true,
            Expr::Ident(sym) => env.contains_key(arena.text.resolve(*sym)),
            Expr::Field { base, field } => {
                let b = super::unwrap_grouped_expr_arena(*base, arena);
                if matches!(arena.expr(b), Expr::Ident(s) if arena.text.resolve(*s) == self.cursor_var)
                {
                    let key = format!("@col:{}", arena.text.resolve(*field));
                    return env.contains_key(&key);
                }
                false
            }
            Expr::Unary {
                op: UnaryOp::Neg,
                rhs,
            } => self.expr_is_float(*rhs, env),
            Expr::Binary {
                op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div,
                lhs,
                rhs,
            } => self.expr_is_float(*lhs, env) || self.expr_is_float(*rhs, env),
            Expr::NumericConversion { target, .. } => {
                matches!(arena.text.resolve(*target), "f32" | "f64")
            }
            Expr::Call { callee, .. } => {
                let cu = super::unwrap_grouped_expr_arena(*callee, arena);
                if let Expr::Ident(s) = arena.expr(cu) {
                    let fname = arena.text.resolve(*s);
                    return self.dir.autodiff_fn_plans.contains_key(fname);
                }
                false
            }
            Expr::Switch { arms, .. } => arms
                .first()
                .is_some_and(|a| self.expr_is_float(a.value, env)),
            _ => false,
        }
    }

    fn emit_primal_cond_c(
        &mut self,
        expr_id: ExprId,
        env: &BTreeMap<String, usize>,
        ops: &mut Vec<SlotAdOp>,
    ) -> String {
        let arena = &self.module.arena;
        let e = super::unwrap_grouped_expr_arena(expr_id, arena);
        if self.expr_is_float(e, env) {
            let nid = self.compile_float_expr(e, env, ops);
            return format!("dk_v[{nid}]");
        }
        match arena.expr(e) {
            Expr::IntLit(raw) => raw.replace('_', ""),
            Expr::BoolLit(b) => if *b { "true" } else { "false" }.to_string(),
            Expr::CharLit(v, _) => format!("((uint8_t)0x{:02X}u)", v),
            Expr::Ident(sym) => {
                let name = arena.text.resolve(*sym);
                if let Some(&nid) = env.get(name) {
                    format!("dk_v[{nid}]")
                } else if let Some(c_lit) = const_ident_c_expr(name, self.module, self.dir) {
                    c_lit
                } else {
                    name.to_string()
                }
            }
            Expr::Field { base, field } => {
                let b = super::unwrap_grouped_expr_arena(*base, arena);
                let fname = arena.text.resolve(*field);
                if matches!(arena.expr(b), Expr::Ident(s) if arena.text.resolve(*s) == self.cursor_var)
                {
                    let key = format!("@col:{fname}");
                    if let Some(&nid) = env.get(&key) {
                        return format!("dk_v[{nid}]");
                    }
                    return format!(
                        "dk_{}_get_{}({}, dk_idx)",
                        self.plane.name, fname, self.region_c_var
                    );
                }
                if let Expr::Ident(bsym) = arena.expr(b) {
                    let bname = arena.text.resolve(*bsym);
                    if self.dir.enum_index.contains_key(bname) {
                        return format!("{bname}_{fname}");
                    }
                }
                format!("{}.{}", self.emit_primal_cond_c(*base, env, ops), fname)
            }
            Expr::Unary { op, rhs } => {
                let r = self.emit_primal_cond_c(*rhs, env, ops);
                match op {
                    UnaryOp::Neg => format!("(-({r}))"),
                    UnaryOp::Not => format!("(!({r}))"),
                }
            }
            Expr::Binary { op, lhs, rhs } => {
                let l = self.emit_primal_cond_c(*lhs, env, ops);
                let r = self.emit_primal_cond_c(*rhs, env, ops);
                if matches!(op, BinaryOp::Implies) {
                    return format!("((!({l})) || ({r}))");
                }
                let op_s = match op {
                    BinaryOp::Add => "+",
                    BinaryOp::Sub => "-",
                    BinaryOp::Mul => "*",
                    BinaryOp::Div => "/",
                    BinaryOp::Eq => "==",
                    BinaryOp::Ne => "!=",
                    BinaryOp::Lt => "<",
                    BinaryOp::Le => "<=",
                    BinaryOp::Gt => ">",
                    BinaryOp::Ge => ">=",
                    BinaryOp::And => "&&",
                    BinaryOp::Or => "||",
                    _ => "==",
                };
                format!("({l} {op_s} {r})")
            }
            Expr::NumericConversion {
                receiver, target, ..
            } => {
                let t_cty = super::c_scalar_type(arena.text.resolve(*target), Some(self.module));
                let r = self.emit_primal_cond_c(*receiver, env, ops);
                format!("(({t_cty})({r}))")
            }
            _ => "false".to_string(),
        }
    }

    fn compile_float_expr(
        &mut self,
        expr_id: ExprId,
        env: &BTreeMap<String, usize>,
        ops: &mut Vec<SlotAdOp>,
    ) -> usize {
        let arena = &self.module.arena;
        let e = super::unwrap_grouped_expr_arena(expr_id, arena);
        match arena.expr(e) {
            Expr::FloatLit(raw) => {
                let clean = raw.split('<').next().unwrap_or(raw).replace('_', "");
                let id = self.alloc_node();
                ops.push(SlotAdOp::Node {
                    id,
                    rhs_c: format!("((double)({clean}))"),
                    math: TapeMathOp::Const,
                });
                id
            }
            Expr::IntLit(raw) => {
                let clean = raw.replace('_', "");
                let id = self.alloc_node();
                ops.push(SlotAdOp::Node {
                    id,
                    rhs_c: format!("((double)({clean}))"),
                    math: TapeMathOp::Const,
                });
                id
            }
            Expr::Ident(sym) => {
                let name = arena.text.resolve(*sym);
                if let Some(&nid) = env.get(name) {
                    nid
                } else {
                    let c_expr = const_ident_c_expr(name, self.module, self.dir)
                        .unwrap_or_else(|| name.to_string());
                    let id = self.alloc_node();
                    ops.push(SlotAdOp::Node {
                        id,
                        rhs_c: format!("((double)({c_expr}))"),
                        math: TapeMathOp::Const,
                    });
                    id
                }
            }
            Expr::Field { base, field } => {
                let b = super::unwrap_grouped_expr_arena(*base, arena);
                let col_name = arena.text.resolve(*field);
                if matches!(arena.expr(b), Expr::Ident(s) if arena.text.resolve(*s) == self.cursor_var)
                {
                    if self
                        .plane
                        .columns
                        .iter()
                        .any(|c| c.name == col_name && c.is_diff)
                    {
                        self.read_diff_cols.insert(col_name.to_string());
                    }
                    let key = format!("@col:{col_name}");
                    if let Some(&nid) = env.get(&key) {
                        return nid;
                    }
                    let id = self.alloc_node();
                    ops.push(SlotAdOp::Node {
                        id,
                        rhs_c: format!(
                            "((double)dk_{}_get_{}({}, dk_idx))",
                            self.plane.name, col_name, self.region_c_var
                        ),
                        math: TapeMathOp::Const,
                    });
                    return id;
                }
                let id = self.alloc_node();
                ops.push(SlotAdOp::Node {
                    id,
                    rhs_c: "0.0".to_string(),
                    math: TapeMathOp::Const,
                });
                id
            }
            Expr::Unary {
                op: UnaryOp::Neg,
                rhs,
            } => {
                let rid = self.compile_float_expr(*rhs, env, ops);
                let id = self.alloc_node();
                ops.push(SlotAdOp::Node {
                    id,
                    rhs_c: format!("(-dk_v[{rid}])"),
                    math: TapeMathOp::Neg(rid),
                });
                id
            }
            Expr::Binary { op, lhs, rhs } => {
                let lid = self.compile_float_expr(*lhs, env, ops);
                let rid = self.compile_float_expr(*rhs, env, ops);
                let id = self.alloc_node();
                let (rhs_c, math) = match op {
                    BinaryOp::Add => (
                        format!("(dk_v[{lid}] + dk_v[{rid}])"),
                        TapeMathOp::Add(lid, rid),
                    ),
                    BinaryOp::Sub => (
                        format!("(dk_v[{lid}] - dk_v[{rid}])"),
                        TapeMathOp::Sub(lid, rid),
                    ),
                    BinaryOp::Mul => (
                        format!("(dk_v[{lid}] * dk_v[{rid}])"),
                        TapeMathOp::Mul(lid, rid),
                    ),
                    BinaryOp::Div => (
                        format!("(dk_v[{lid}] / dk_v[{rid}])"),
                        TapeMathOp::Div(lid, rid),
                    ),
                    _ => ("0.0".to_string(), TapeMathOp::Const),
                };
                ops.push(SlotAdOp::Node { id, rhs_c, math });
                id
            }
            Expr::NumericConversion { receiver, .. } => {
                self.compile_float_expr(*receiver, env, ops)
            }
            Expr::Call { callee, args } => {
                let cu = super::unwrap_grouped_expr_arena(*callee, arena);
                if let Expr::Ident(fn_sym) = arena.expr(cu) {
                    let fname = arena.text.resolve(*fn_sym).to_string();
                    if let Some(callee_fn) = self.module.functions.iter().find(|f| f.name == fname)
                    {
                        let mut call_args_meta = Vec::with_capacity(args.len());
                        let mut primal_c_args = Vec::with_capacity(args.len());
                        for (i, &arg_id) in args.iter().enumerate() {
                            let p_cty = callee_fn
                                .params
                                .get(i)
                                .map(|p| super::c_type_of(&p.ty, self.module))
                                .unwrap_or_else(|| "double".to_string());
                            if let Some(bits) = float_bits_of_c_type(&p_cty) {
                                let anid = self.compile_float_expr(arg_id, env, ops);
                                primal_c_args.push(format!("(({p_cty})dk_v[{anid}])"));
                                call_args_meta.push(ScalarCallArg::FloatNode {
                                    node_id: anid,
                                    bits,
                                });
                            } else {
                                let plain_c = self.emit_primal_cond_c(arg_id, env, ops);
                                primal_c_args.push(plain_c.clone());
                                call_args_meta.push(ScalarCallArg::PlainExpr(plain_c));
                            }
                        }
                        let id = self.alloc_node();
                        ops.push(SlotAdOp::Node {
                            id,
                            rhs_c: format!("((double)dk_{fname}({}))", primal_c_args.join(", ")),
                            math: TapeMathOp::CallScalar {
                                fn_name: fname,
                                args: call_args_meta,
                            },
                        });
                        return id;
                    }
                }
                let id = self.alloc_node();
                ops.push(SlotAdOp::Node {
                    id,
                    rhs_c: "0.0".to_string(),
                    math: TapeMathOp::Const,
                });
                id
            }
            Expr::Switch { scrutinee, arms } => {
                let scrut_c = self.emit_primal_cond_c(*scrutinee, env, ops);
                let mut expr_arms: Vec<(ExprId, ExprId)> = Vec::new();
                let mut default_arm: Option<ExprId> = None;
                for arm in arms {
                    match arm.pattern {
                        SwitchPattern::Expr(pe) => expr_arms.push((pe, arm.value)),
                        SwitchPattern::Default if default_arm.is_none() => {
                            default_arm = Some(arm.value);
                        }
                        _ => {}
                    }
                }
                if expr_arms.is_empty() {
                    return if let Some(def_val) = default_arm {
                        self.compile_float_expr(def_val, env, ops)
                    } else {
                        let z = self.alloc_node();
                        ops.push(SlotAdOp::Node {
                            id: z,
                            rhs_c: "0.0".to_string(),
                            math: TapeMathOp::Const,
                        });
                        z
                    };
                }
                let mut else_ops = Vec::new();
                let mut else_id = if let Some(def_val) = default_arm {
                    self.compile_float_expr(def_val, env, &mut else_ops)
                } else {
                    let z = self.alloc_node();
                    else_ops.push(SlotAdOp::Node {
                        id: z,
                        rhs_c: "0.0".to_string(),
                        math: TapeMathOp::Const,
                    });
                    z
                };
                for (pat_expr, val_expr) in expr_arms.into_iter().rev() {
                    let mut pat_ops = Vec::new();
                    let pat_c = self.emit_primal_cond_c(pat_expr, env, &mut pat_ops);
                    let cond_var = self.alloc_cond_var();
                    let cond_c = format!("({scrut_c} == {pat_c})");
                    let mut then_ops = Vec::new();
                    let t_id = self.compile_float_expr(val_expr, env, &mut then_ops);
                    let phi_id = self.alloc_node();
                    let mut wrapped_ops = pat_ops;
                    wrapped_ops.push(SlotAdOp::Branch {
                        cond_var,
                        cond_c,
                        then_ops,
                        else_ops,
                        phis: vec![(phi_id, t_id, else_id)],
                    });
                    else_ops = wrapped_ops;
                    else_id = phi_id;
                }
                ops.extend(else_ops);
                else_id
            }
            _ => {
                let id = self.alloc_node();
                ops.push(SlotAdOp::Node {
                    id,
                    rhs_c: "0.0".to_string(),
                    math: TapeMathOp::Const,
                });
                id
            }
        }
    }

    fn apply_compound_math(
        &mut self,
        op: AssignOp,
        lhs_id: usize,
        rhs_id: usize,
        ops: &mut Vec<SlotAdOp>,
    ) -> usize {
        if matches!(op, AssignOp::Assign) {
            return rhs_id;
        }
        let id = self.alloc_node();
        let (rhs_c, math) = match op {
            AssignOp::AddAssign => (
                format!("(dk_v[{lhs_id}] + dk_v[{rhs_id}])"),
                TapeMathOp::Add(lhs_id, rhs_id),
            ),
            AssignOp::SubAssign => (
                format!("(dk_v[{lhs_id}] - dk_v[{rhs_id}])"),
                TapeMathOp::Sub(lhs_id, rhs_id),
            ),
            AssignOp::MulAssign => (
                format!("(dk_v[{lhs_id}] * dk_v[{rhs_id}])"),
                TapeMathOp::Mul(lhs_id, rhs_id),
            ),
            AssignOp::DivAssign => (
                format!("(dk_v[{lhs_id}] / dk_v[{rhs_id}])"),
                TapeMathOp::Div(lhs_id, rhs_id),
            ),
            AssignOp::Assign => unreachable!(),
        };
        ops.push(SlotAdOp::Node { id, rhs_c, math });
        id
    }

    fn compile_stmts(
        &mut self,
        stmts: &[StmtId],
        env: &mut BTreeMap<String, usize>,
        ops: &mut Vec<SlotAdOp>,
    ) {
        let arena = &self.module.arena;
        for &sid in stmts {
            if arena.ghost_stmts.contains(&sid) {
                continue;
            }
            match arena.stmt(sid) {
                Stmt::GhostBlock(_) => {}
                Stmt::VarDecl { ty, name, init, .. } => {
                    let vname = arena.text.resolve(*name).to_string();
                    let is_flt = ty
                        .as_ref()
                        .map(|t| super::c_type_of(t, self.module))
                        .is_some_and(|cty| matches!(cty.as_str(), "float" | "double"))
                        || self.expr_is_float(*init, env);
                    if is_flt {
                        let nid = self.compile_float_expr(*init, env, ops);
                        env.insert(vname, nid);
                    } else {
                        let cty = ty
                            .as_ref()
                            .map(|t| super::c_type_of(t, self.module))
                            .or_else(|| {
                                self.dir
                                    .expr_types
                                    .get(init)
                                    .map(|t| super::c_type_of(t, self.module))
                            })
                            .unwrap_or_else(|| "int64_t".to_string());
                        let rhs_c = self.emit_primal_cond_c(*init, env, ops);
                        self.plain_vars.insert(vname.clone());
                        ops.push(SlotAdOp::PlainDecl {
                            decl_c: format!("DK_MAYBE_UNUSED {cty} {vname} = {rhs_c};"),
                        });
                    }
                }
                Stmt::Assign { target, op, value } => {
                    let t = super::unwrap_grouped_expr_arena(*target, arena);
                    match arena.expr(t) {
                        Expr::Ident(sym) => {
                            let vname = arena.text.resolve(*sym).to_string();
                            if let Some(&prev_id) = env.get(&vname) {
                                let rhs_id = self.compile_float_expr(*value, env, ops);
                                let new_id = self.apply_compound_math(*op, prev_id, rhs_id, ops);
                                env.insert(vname, new_id);
                            } else if self.plain_vars.contains(&vname) {
                                let rhs_c = self.emit_primal_cond_c(*value, env, ops);
                                let op_s = match op {
                                    AssignOp::Assign => "=",
                                    AssignOp::AddAssign => "+=",
                                    AssignOp::SubAssign => "-=",
                                    AssignOp::MulAssign => "*=",
                                    AssignOp::DivAssign => "/=",
                                };
                                ops.push(SlotAdOp::PlainAssign {
                                    stmt_c: format!("{vname} {op_s} {rhs_c};"),
                                });
                            }
                        }
                        Expr::Field { base, field } => {
                            let b = super::unwrap_grouped_expr_arena(*base, arena);
                            let col_name = arena.text.resolve(*field).to_string();
                            if matches!(arena.expr(b), Expr::Ident(s) if arena.text.resolve(*s) == self.cursor_var)
                            {
                                let is_diff_col = self
                                    .plane
                                    .columns
                                    .iter()
                                    .any(|c| c.name == col_name && c.is_diff);
                                let key = format!("@col:{col_name}");
                                if is_diff_col && !matches!(op, AssignOp::Assign) {
                                    self.read_diff_cols.insert(col_name.clone());
                                }
                                let rhs_id = self.compile_float_expr(*value, env, ops);
                                let new_id = if let Some(&prev_id) = env.get(&key) {
                                    self.apply_compound_math(*op, prev_id, rhs_id, ops)
                                } else {
                                    rhs_id
                                };
                                env.insert(key, new_id);
                                if is_diff_col {
                                    self.written_diff_cols.insert(col_name);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    if arena.comptime_if_stmts.contains(&sid) {
                        let selected = self
                            .dir
                            .comptime_branches
                            .get(&sid)
                            .copied()
                            .unwrap_or(false);
                        self.compile_stmts(if selected { then_body } else { else_body }, env, ops);
                    } else {
                        let cond_c = self.emit_primal_cond_c(*cond, env, ops);
                        let cond_var = self.alloc_cond_var();
                        let outer_keys: Vec<String> = env.keys().cloned().collect();
                        let mut then_env = env.clone();
                        let mut then_ops = Vec::new();
                        self.compile_stmts(then_body, &mut then_env, &mut then_ops);

                        let mut else_env = env.clone();
                        let mut else_ops = Vec::new();
                        self.compile_stmts(else_body, &mut else_env, &mut else_ops);

                        let mut phis = Vec::new();
                        for k in outer_keys {
                            let t_id = then_env[&k];
                            let f_id = else_env[&k];
                            if t_id != f_id {
                                let phi_id = self.alloc_node();
                                phis.push((phi_id, t_id, f_id));
                                env.insert(k, phi_id);
                            }
                        }
                        ops.push(SlotAdOp::Branch {
                            cond_var,
                            cond_c,
                            then_ops,
                            else_ops,
                            phis,
                        });
                    }
                }
                _ => {}
            }
        }
    }
}

fn collect_referenced_cols_in_kernel_stmts(
    stmts: &[StmtId],
    arena: &AstArena,
    cursor_var: &str,
    cols: &mut BTreeSet<String>,
) {
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl { init, .. } => {
                collect_referenced_cols_in_kernel_expr(*init, arena, cursor_var, cols);
            }
            Stmt::Assign { target, value, .. } => {
                collect_referenced_cols_in_kernel_expr(*target, arena, cursor_var, cols);
                collect_referenced_cols_in_kernel_expr(*value, arena, cursor_var, cols);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_referenced_cols_in_kernel_expr(*cond, arena, cursor_var, cols);
                collect_referenced_cols_in_kernel_stmts(then_body, arena, cursor_var, cols);
                collect_referenced_cols_in_kernel_stmts(else_body, arena, cursor_var, cols);
            }
            _ => {}
        }
    }
}

fn collect_referenced_cols_in_kernel_expr(
    expr_id: ExprId,
    arena: &AstArena,
    cursor_var: &str,
    cols: &mut BTreeSet<String>,
) {
    match arena.expr(expr_id) {
        Expr::Field { base, field } => {
            let b = super::unwrap_grouped_expr_arena(*base, arena);
            if matches!(arena.expr(b), Expr::Ident(s) if arena.text.resolve(*s) == cursor_var) {
                cols.insert(arena.text.resolve(*field).to_string());
            } else {
                collect_referenced_cols_in_kernel_expr(*base, arena, cursor_var, cols);
            }
        }
        Expr::Grouped(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::NumericConversion {
            receiver: inner, ..
        } => {
            collect_referenced_cols_in_kernel_expr(*inner, arena, cursor_var, cols);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_referenced_cols_in_kernel_expr(*lhs, arena, cursor_var, cols);
            collect_referenced_cols_in_kernel_expr(*rhs, arena, cursor_var, cols);
        }
        Expr::Call { callee, args } => {
            collect_referenced_cols_in_kernel_expr(*callee, arena, cursor_var, cols);
            for &a in args {
                collect_referenced_cols_in_kernel_expr(a, arena, cursor_var, cols);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_referenced_cols_in_kernel_expr(*scrutinee, arena, cursor_var, cols);
            for arm in arms {
                if let SwitchPattern::Expr(pe) = arm.pattern {
                    collect_referenced_cols_in_kernel_expr(pe, arena, cursor_var, cols);
                }
                collect_referenced_cols_in_kernel_expr(arm.value, arena, cursor_var, cols);
            }
        }
        _ => {}
    }
}

fn emit_slot_cond_decls(ops: &[SlotAdOp], indent: &str, out: &mut String) {
    for op in ops {
        if let SlotAdOp::Branch {
            cond_var,
            then_ops,
            else_ops,
            ..
        } = op
        {
            let _ = writeln!(out, "{indent}bool {cond_var} = false;");
            emit_slot_cond_decls(then_ops, indent, out);
            emit_slot_cond_decls(else_ops, indent, out);
        }
    }
}

fn emit_slot_forward_ops(ops: &[SlotAdOp], indent: &str, out: &mut String) {
    for op in ops {
        match op {
            SlotAdOp::Node { id, rhs_c, .. } => {
                let _ = writeln!(out, "{indent}dk_v[{id}] = {rhs_c};");
            }
            SlotAdOp::PlainDecl { decl_c } => {
                let _ = writeln!(out, "{indent}{decl_c}");
            }
            SlotAdOp::PlainAssign { stmt_c } => {
                let _ = writeln!(out, "{indent}{stmt_c}");
            }
            SlotAdOp::Branch {
                cond_var,
                cond_c,
                then_ops,
                else_ops,
                phis,
            } => {
                let _ = writeln!(out, "{indent}{cond_var} = {cond_c};");
                let inner = format!("{indent}    ");
                let _ = writeln!(out, "{indent}if ({cond_var}) {{");
                emit_slot_forward_ops(then_ops, &inner, out);
                if !else_ops.is_empty() {
                    let _ = writeln!(out, "{indent}}} else {{");
                    emit_slot_forward_ops(else_ops, &inner, out);
                }
                let _ = writeln!(out, "{indent}}}");
                for &(phi_id, t_id, f_id) in phis {
                    let _ = writeln!(
                        out,
                        "{indent}dk_v[{phi_id}] = {cond_var} ? dk_v[{t_id}] : dk_v[{f_id}];"
                    );
                }
            }
        }
    }
}

fn emit_slot_backward_ops(ops: &[SlotAdOp], indent: &str, out: &mut String) {
    for op in ops.iter().rev() {
        match op {
            SlotAdOp::Node { id, math, .. } => match math {
                TapeMathOp::Input | TapeMathOp::Const => {}
                TapeMathOp::Neg(a) => {
                    let _ = writeln!(out, "{indent}dk_a[{a}] -= dk_a[{id}];");
                }
                TapeMathOp::Add(a, b) => {
                    let _ = writeln!(out, "{indent}dk_a[{a}] += dk_a[{id}];");
                    let _ = writeln!(out, "{indent}dk_a[{b}] += dk_a[{id}];");
                }
                TapeMathOp::Sub(a, b) => {
                    let _ = writeln!(out, "{indent}dk_a[{a}] += dk_a[{id}];");
                    let _ = writeln!(out, "{indent}dk_a[{b}] -= dk_a[{id}];");
                }
                TapeMathOp::Mul(a, b) => {
                    let _ = writeln!(out, "{indent}dk_a[{a}] += dk_a[{id}] * dk_v[{b}];");
                    let _ = writeln!(out, "{indent}dk_a[{b}] += dk_a[{id}] * dk_v[{a}];");
                }
                TapeMathOp::Div(a, b) => {
                    let _ = writeln!(out, "{indent}dk_a[{a}] += dk_a[{id}] / dk_v[{b}];");
                    let _ = writeln!(
                        out,
                        "{indent}dk_a[{b}] -= (dk_a[{id}] * dk_v[{a}]) / (dk_v[{b}] * dk_v[{b}]);"
                    );
                }
                TapeMathOp::CallScalar { fn_name, args } => {
                    for (focus_idx, arg) in args.iter().enumerate() {
                        let ScalarCallArg::FloatNode {
                            node_id: target_nid,
                            ..
                        } = arg
                        else {
                            continue;
                        };
                        let mut dual_args = Vec::with_capacity(args.len());
                        for (j, a_j) in args.iter().enumerate() {
                            match a_j {
                                ScalarCallArg::FloatNode { node_id, bits } => {
                                    if *bits == 32 {
                                        let seed = if j == focus_idx { "1.0f" } else { "0.0f" };
                                        dual_args.push(format!(
                                            "(DkDual32){{ (float)dk_v[{node_id}], {seed} }}"
                                        ));
                                    } else {
                                        let seed = if j == focus_idx { "1.0" } else { "0.0" };
                                        dual_args.push(format!(
                                            "(DkDual64){{ dk_v[{node_id}], {seed} }}"
                                        ));
                                    }
                                }
                                ScalarCallArg::PlainExpr(c_str) => {
                                    dual_args.push(c_str.clone());
                                }
                            }
                        }
                        let _ = writeln!(
                            out,
                            "{indent}dk_a[{target_nid}] += dk_a[{id}] * (double)dk_dual_{fn_name}({}).dv;",
                            dual_args.join(", ")
                        );
                    }
                }
            },
            SlotAdOp::PlainDecl { .. } | SlotAdOp::PlainAssign { .. } => {}
            SlotAdOp::Branch {
                cond_var,
                then_ops,
                else_ops,
                phis,
                ..
            } => {
                for &(phi_id, t_id, f_id) in phis.iter().rev() {
                    let _ = writeln!(
                        out,
                        "{indent}if ({cond_var}) {{ dk_a[{t_id}] += dk_a[{phi_id}]; }} else {{ dk_a[{f_id}] += dk_a[{phi_id}]; }}"
                    );
                }
                let inner = format!("{indent}    ");
                if !then_ops.is_empty() || !else_ops.is_empty() {
                    let _ = writeln!(out, "{indent}if ({cond_var}) {{");
                    emit_slot_backward_ops(then_ops, &inner, out);
                    if !else_ops.is_empty() {
                        let _ = writeln!(out, "{indent}}} else {{");
                        emit_slot_backward_ops(else_ops, &inner, out);
                    }
                    let _ = writeln!(out, "{indent}}}");
                }
            }
        }
    }
}

fn emit_columnar_reverse_diff_fn(
    func: &FnDecl,
    plan: &AutoDiffFnPlan,
    module: &Module,
    dir: &DirModule,
    options: &C23EmitOptions,
    out: &mut String,
) {
    let FnBody::Block(ref body_stmts) = func.body else {
        return;
    };
    let Some((_, ref reg_name)) = plan.diff_region_params.first() else {
        return;
    };
    let Some(&reg_idx) = dir.region_index.get(reg_name) else {
        return;
    };
    let plane = &dir.regions[reg_idx];
    let r_param = &func.params[0].name;

    let mut top_scalars: Vec<(String, String, ExprId, bool)> = Vec::new();
    let mut foreach_loops: Vec<(String, &[StmtId])> = Vec::new();
    for &sid in body_stmts {
        if module.arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match module.arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl { ty, name, init, .. } => {
                let vname = module.arena.text.resolve(*name).to_string();
                let cty = ty
                    .as_ref()
                    .map(|t| super::c_type_of(t, module))
                    .or_else(|| {
                        dir.expr_types
                            .get(init)
                            .map(|t| super::c_type_of(t, module))
                    })
                    .unwrap_or_else(|| "double".to_string());
                let is_flt = float_bits_of_c_type(&cty).is_some();
                top_scalars.push((vname, cty, *init, is_flt));
            }
            Stmt::Foreach { var, body, .. } => {
                let cvar = module.arena.text.resolve(*var).to_string();
                foreach_loops.push((cvar, body.as_slice()));
            }
            _ => {}
        }
    }

    for (loop_idx, (cursor_var, loop_body)) in foreach_loops.iter().enumerate() {
        let mut ref_cols = BTreeSet::new();
        collect_referenced_cols_in_kernel_stmts(
            loop_body,
            &module.arena,
            cursor_var,
            &mut ref_cols,
        );

        let mut builder = SlotTapeBuilder {
            module,
            dir,
            plane,
            region_c_var: r_param,
            cursor_var,
            next_node_id: 0,
            next_cond_id: 0,
            plain_vars: BTreeSet::new(),
            read_diff_cols: BTreeSet::new(),
            written_diff_cols: BTreeSet::new(),
        };
        let mut env = BTreeMap::new();
        let mut ops = Vec::new();
        let mut col_init_nodes = BTreeMap::new();

        for col in &plane.columns {
            if !ref_cols.contains(&col.name) || col.is_synthesized_grad_for.is_some() {
                continue;
            }
            let cty = super::c_type_of(&col.ty, module);
            if matches!(cty.as_str(), "float" | "double") {
                let nid = builder.alloc_node();
                ops.push(SlotAdOp::Node {
                    id: nid,
                    rhs_c: format!(
                        "((double)dk_{}_get_{}({}, dk_idx))",
                        plane.name, col.name, r_param
                    ),
                    math: TapeMathOp::Input,
                });
                env.insert(format!("@col:{}", col.name), nid);
                col_init_nodes.insert(col.name.clone(), nid);
            }
        }

        for param in func.params.iter().skip(1) {
            let cty = super::c_type_of(&param.ty, module);
            if matches!(cty.as_str(), "float" | "double") {
                let nid = builder.alloc_node();
                ops.push(SlotAdOp::Node {
                    id: nid,
                    rhs_c: format!("((double){})", param.name),
                    math: TapeMathOp::Input,
                });
                env.insert(param.name.clone(), nid);
            } else {
                builder.plain_vars.insert(param.name.clone());
            }
        }
        for (vname, _, _, is_flt) in &top_scalars {
            if *is_flt {
                let nid = builder.alloc_node();
                ops.push(SlotAdOp::Node {
                    id: nid,
                    rhs_c: format!("((double){vname})"),
                    math: TapeMathOp::Input,
                });
                env.insert(vname.clone(), nid);
            } else {
                builder.plain_vars.insert(vname.clone());
            }
        }

        builder.compile_stmts(loop_body, &mut env, &mut ops);
        let tape_len = builder.next_node_id.max(1);

        let _ = write!(
            out,
            "DK_MAYBE_UNUSED static inline void dk_grad_bwd_slot_{}_{loop_idx}(DkRegion * restrict {r_param}, uint32_t dk_idx",
            func.name
        );
        for param in func.params.iter().skip(1) {
            out.push_str(", ");
            super::emit_c_param_sig(param, None, module, dir, out);
        }
        for (vname, cty, _, _) in &top_scalars {
            let _ = write!(out, ", {cty} {vname}");
        }
        out.push_str(") {\n");
        let _ = writeln!(out, "    (void){r_param};");
        out.push_str("    (void)dk_idx;\n");
        for param in func.params.iter().skip(1) {
            let _ = writeln!(out, "    (void){};", param.name);
        }
        for (vname, _, _, _) in &top_scalars {
            let _ = writeln!(out, "    (void){vname};");
        }
        let _ = writeln!(out, "    double dk_v[{tape_len}] = {{ 0 }};");
        let _ = writeln!(out, "    double dk_a[{tape_len}] = {{ 0 }};");
        emit_slot_cond_decls(&ops, "    ", out);

        emit_slot_forward_ops(&ops, "    ", out);

        for out_col in &builder.written_diff_cols {
            if let Some(&final_nid) = env.get(&format!("@col:{out_col}")) {
                let _ = writeln!(
                    out,
                    "    dk_a[{final_nid}] += (double)dk_{}_get_Grad{out_col}({r_param}, dk_idx);",
                    plane.name
                );
            }
        }

        emit_slot_backward_ops(&ops, "    ", out);

        for in_col in &builder.read_diff_cols {
            let Some(&init_nid) = col_init_nodes.get(in_col) else {
                continue;
            };
            let grad_cty = plane
                .columns
                .iter()
                .find(|c| c.name == *in_col)
                .map(|c| super::c_type_of(&c.ty, module))
                .unwrap_or_else(|| "double".to_string());
            if builder.written_diff_cols.contains(in_col) {
                let _ = writeln!(
                    out,
                    "    dk_{}_set_Grad{in_col}({r_param}, dk_idx, ({grad_cty})dk_a[{init_nid}]);",
                    plane.name
                );
            } else {
                let _ = writeln!(
                    out,
                    "    dk_{0}_set_Grad{in_col}({r_param}, dk_idx, ({grad_cty})((double)dk_{0}_get_Grad{in_col}({r_param}, dk_idx) + dk_a[{init_nid}]));",
                    plane.name
                );
            }
        }

        out.push_str("}\n\n");
    }

    let linkage = if options.library_mode {
        ""
    } else {
        "DK_MAYBE_UNUSED static inline "
    };
    let _ = write!(out, "{linkage}void {}(", plan.adjoint_c_name);
    for (i, param) in func.params.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        super::emit_c_param_sig(param, None, module, dir, out);
    }
    out.push_str(") {\n");
    for param in &func.params {
        let _ = writeln!(out, "    (void){};", param.name);
    }

    if !top_scalars.is_empty() {
        let top_env = DualGenEnv {
            module,
            dir,
            ret_bits: 64,
            dual_vars: BTreeMap::new(),
        };
        for (vname, cty, init_eid, _) in &top_scalars {
            let init_c = emit_primal_expr_in_dual(*init_eid, &top_env);
            let _ = writeln!(out, "    DK_MAYBE_UNUSED {cty} {vname} = {init_c};");
        }
    }

    let mut extra_arg_names = Vec::new();
    for param in func.params.iter().skip(1) {
        extra_arg_names.push(param.name.clone());
    }
    for (vname, _, _, _) in &top_scalars {
        extra_arg_names.push(vname.clone());
    }
    let extra_suffix = if extra_arg_names.is_empty() {
        String::new()
    } else {
        format!(", {}", extra_arg_names.join(", "))
    };

    let linear = super::is_linear_region(plane, module, options.library_mode);
    for loop_idx in (0..foreach_loops.len()).rev() {
        if linear {
            out.push_str("    {\n");
            let _ = writeln!(
                out,
                "        const uint32_t dk_ad_n = {r_param}->live_count;"
            );
            out.push_str("        for (uint32_t dk_idx = 0u; dk_idx < dk_ad_n; dk_idx++) {\n");
            let _ = writeln!(
                out,
                "            dk_grad_bwd_slot_{}_{loop_idx}({r_param}, dk_idx{extra_suffix});",
                func.name
            );
            out.push_str("        }\n");
            out.push_str("    }\n");
        } else {
            let _ = writeln!(
                out,
                "    DK_REGION_FOREACH_BLOCK({r_param}, dk_w, dk_base, dk_word, {{"
            );
            out.push_str("        for (uint32_t dk_i = 0u; dk_i < 64u; dk_i++) {\n");
            out.push_str("            const uint32_t dk_idx = dk_base + dk_i;\n");
            let _ = writeln!(
                out,
                "            dk_grad_bwd_slot_{}_{loop_idx}({r_param}, dk_idx{extra_suffix});",
                func.name
            );
            out.push_str("        }\n");
            out.push_str("    }, {\n");
            out.push_str("        const uint32_t dk_idx = dk_base + bit;\n");
            let _ = writeln!(
                out,
                "        dk_grad_bwd_slot_{}_{loop_idx}({r_param}, dk_idx{extra_suffix});",
                func.name
            );
            out.push_str("    });\n");
        }
    }

    out.push_str("}\n\n");
}

pub(crate) fn emit_autodiff_and_einsum_fns(
    module: &Module,
    dir: &DirModule,
    _fn_ret_types: &BTreeMap<String, &TypeRef>,
    options: &C23EmitOptions,
    out: &mut String,
) {
    if !module_uses_autodiff_or_einsum(dir) {
        return;
    }
    emit_region_zero_grads_fns(module, dir, out);

    for (fn_name, plan) in &dir.autodiff_fn_plans {
        if plan.kind != AutoDiffFnKind::ScalarForward {
            continue;
        }
        if let Some(&fn_idx) = dir.fn_index.get(fn_name) {
            let func = &module.functions[dir.functions[fn_idx].ast_index];
            emit_scalar_forward_diff_fn(func, plan, module, dir, options, out);
        }
    }
    for (fn_name, plan) in &dir.autodiff_fn_plans {
        if plan.kind != AutoDiffFnKind::ColumnarReverse {
            continue;
        }
        if let Some(&fn_idx) = dir.fn_index.get(fn_name) {
            let func = &module.functions[dir.functions[fn_idx].ast_index];
            emit_columnar_reverse_diff_fn(func, plan, module, dir, options, out);
        }
    }
}

// ---------------------------------------------------------------------------
// `einsum` Cache-Blocked (`TILE = 32`) & General Static Microkernel Emission
// ---------------------------------------------------------------------------

fn compute_row_major_strides(shape: &[u32]) -> Vec<u32> {
    if shape.is_empty() {
        return Vec::new();
    }
    let mut strides = vec![1u32; shape.len()];
    for i in (0..shape.len() - 1).rev() {
        strides[i] = strides[i + 1].saturating_mul(shape[i + 1]);
    }
    strides
}

fn shape_element_count(shape: &[u32]) -> u32 {
    shape.iter().fold(1u32, |acc, &d| acc.saturating_mul(d))
}

fn format_linear_index_c(indices: &[char], strides: &[u32]) -> String {
    if indices.is_empty() {
        return "0u".to_string();
    }
    let mut terms = Vec::with_capacity(indices.len());
    for (ch, &stride) in indices.iter().zip(strides.iter()) {
        if stride == 1 {
            terms.push(format!("dk_idx_{ch}"));
        } else {
            terms.push(format!("(dk_idx_{ch} * {stride}u)"));
        }
    }
    terms.join(" + ")
}

fn emit_region_arg_ptr(arg_eid: ExprId, ctx: &FnGenCtx<'_>) -> String {
    let arena = &ctx.module.arena;
    let mut cur = arg_eid;
    while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) = arena.expr(cur) {
        cur = *inner;
    }
    if let Expr::Ident(sym) = arena.expr(cur) {
        let vname = arena.text.resolve(*sym);
        if let Some((_, ptr_expr)) = ctx.region_ptr_expr(vname) {
            return ptr_expr;
        }
    }
    super::emit_expr(arg_eid, ctx)
}

fn is_2d_matmul_plan(plan: &EinsumPlan) -> Option<(u32, u32, u32)> {
    if plan.output_region.is_none()
        || plan.lhs_indices.len() != 2
        || plan.lhs_indices[0].len() != 2
        || plan.lhs_indices[1].len() != 2
        || plan.rhs_indices.len() != 2
    {
        return None;
    }
    let i_ch = plan.lhs_indices[0][0];
    let k1_ch = plan.lhs_indices[0][1];
    let k2_ch = plan.lhs_indices[1][0];
    let j_ch = plan.lhs_indices[1][1];
    if k1_ch == k2_ch
        && i_ch != k1_ch
        && j_ch != k1_ch
        && i_ch != j_ch
        && plan.rhs_indices[0] == i_ch
        && plan.rhs_indices[1] == j_ch
    {
        Some((
            plan.dim_map[&i_ch],
            plan.dim_map[&k1_ch],
            plan.dim_map[&j_ch],
        ))
    } else {
        None
    }
}

fn emit_signed_safe_mac(acc_lval: &str, prod_terms: &[String], elem_cty: &str) -> String {
    match elem_cty {
        "int32_t" => {
            let u_prod: Vec<String> = prod_terms
                .iter()
                .map(|t| format!("((uint32_t)({t}))"))
                .collect();
            format!(
                "{acc_lval} = (int32_t)((uint32_t)({acc_lval}) + ({}));",
                u_prod.join(" * ")
            )
        }
        "int64_t" => {
            let u_prod: Vec<String> = prod_terms
                .iter()
                .map(|t| format!("((uint64_t)({t}))"))
                .collect();
            format!(
                "{acc_lval} = (int64_t)((uint64_t)({acc_lval}) + ({}));",
                u_prod.join(" * ")
            )
        }
        _ => format!("{acc_lval} += {};", prod_terms.join(" * ")),
    }
}

fn emit_void_einsum_kernel(
    plan: &EinsumPlan,
    args: &[ExprId],
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) {
    for &arg in args.iter().skip(1) {
        super::hoist_switch_exprs(arg, None, ctx, indent, out);
    }
    let num_inputs = plan.input_regions.len();
    if args.len() != 1 + num_inputs + 1 {
        return;
    }
    let Some(ref out_reg_name) = plan.output_region else {
        return;
    };
    let Some(ref out_col_name) = plan.output_col else {
        return;
    };
    let elem_cty = plan
        .elem_ty
        .as_ref()
        .map(|t| super::c_type_of(t, ctx.module))
        .unwrap_or_else(|| "double".to_string());

    let in_ptrs: Vec<String> = args[1..1 + num_inputs]
        .iter()
        .map(|&e| emit_region_arg_ptr(e, ctx))
        .collect();
    let out_ptr = emit_region_arg_ptr(args[1 + num_inputs], ctx);
    let out_upper = out_reg_name.to_ascii_uppercase();
    let out_col_upper = out_col_name.to_ascii_uppercase();
    let out_shape: Vec<u32> = plan.output_dims.iter().map(|&(_, d)| d).collect();
    let out_elems = shape_element_count(&out_shape);

    // Fast cache-blocked (`TILE = 32`) 2D matrix multiplication path (`"ik,kj->ij"`):
    if let Some((m, k_dim, n)) = is_2d_matmul_plan(plan) {
        let a_upper = plan.input_regions[0].to_ascii_uppercase();
        let a_col_upper = plan.input_cols[0].to_ascii_uppercase();
        let b_upper = plan.input_regions[1].to_ascii_uppercase();
        let b_col_upper = plan.input_cols[1].to_ascii_uppercase();
        let a_elems = m.saturating_mul(k_dim);
        let b_elems = k_dim.saturating_mul(n);
        let inputs_distinct = in_ptrs[0] != in_ptrs[1];
        let in_restrict = if inputs_distinct { " restrict" } else { "" };

        let _ = writeln!(
            out,
            "{indent}{{ /* einsum(\"{}\") cache-tiled TILE=32 */",
            plan.spec
        );
        let pad = format!("{indent}    ");
        let _ = writeln!(out, "{pad}DkRegion * restrict dk_es_c_reg = {out_ptr};");
        let _ = writeln!(
            out,
            "{pad}dk_einsum_ensure_out_slots(dk_es_c_reg, {out_elems}u);"
        );
        let _ = writeln!(out, "{pad}const DkRegion *dk_es_a_reg = {};", in_ptrs[0]);
        let _ = writeln!(out, "{pad}const DkRegion *dk_es_b_reg = {};", in_ptrs[1]);
        let _ = writeln!(
            out,
            "{pad}{elem_cty} * restrict dk_es_c = ({elem_cty} *)dk_region_col_ptr(dk_es_c_reg, DK_{out_upper}_COL_{out_col_upper});"
        );
        let _ = writeln!(
            out,
            "{pad}memset(dk_es_c, 0, (size_t){out_elems}u * sizeof({elem_cty}));"
        );
        let _ = writeln!(
            out,
            "{pad}if (dk_einsum_is_dense_live(dk_es_a_reg, {a_elems}u) && dk_einsum_is_dense_live(dk_es_b_reg, {b_elems}u)) {{"
        );
        let _ = writeln!(
            out,
            "{pad}    const {elem_cty} *{in_restrict} dk_es_a = (const {elem_cty} *)dk_region_col_ptr(dk_es_a_reg, DK_{a_upper}_COL_{a_col_upper});"
        );
        let _ = writeln!(
            out,
            "{pad}    const {elem_cty} *{in_restrict} dk_es_b = (const {elem_cty} *)dk_region_col_ptr(dk_es_b_reg, DK_{b_upper}_COL_{b_col_upper});"
        );
        let _ = writeln!(
            out,
            "{pad}    for (uint32_t dk_i0 = 0u; dk_i0 < {m}u; dk_i0 += 32u) {{"
        );
        let _ = writeln!(
            out,
            "{pad}        const uint32_t dk_i_end = (dk_i0 + 32u < {m}u) ? (dk_i0 + 32u) : {m}u;"
        );
        let _ = writeln!(
            out,
            "{pad}        for (uint32_t dk_k0 = 0u; dk_k0 < {k_dim}u; dk_k0 += 32u) {{"
        );
        let _ = writeln!(
            out,
            "{pad}            const uint32_t dk_k_end = (dk_k0 + 32u < {k_dim}u) ? (dk_k0 + 32u) : {k_dim}u;"
        );
        let _ = writeln!(
            out,
            "{pad}            for (uint32_t dk_j0 = 0u; dk_j0 < {n}u; dk_j0 += 32u) {{"
        );
        let _ = writeln!(
            out,
            "{pad}                const uint32_t dk_j_end = (dk_j0 + 32u < {n}u) ? (dk_j0 + 32u) : {n}u;"
        );
        let _ = writeln!(
            out,
            "{pad}                for (uint32_t dk_i = dk_i0; dk_i < dk_i_end; dk_i++) {{"
        );
        let _ = writeln!(
            out,
            "{pad}                    {elem_cty} * restrict dk_c_row = &dk_es_c[dk_i * {n}u];"
        );
        let _ = writeln!(
            out,
            "{pad}                    for (uint32_t dk_k = dk_k0; dk_k < dk_k_end; dk_k++) {{"
        );
        let _ = writeln!(
            out,
            "{pad}                        const {elem_cty} dk_a_val = dk_es_a[dk_i * {k_dim}u + dk_k];"
        );
        let _ = writeln!(
            out,
            "{pad}                        const {elem_cty} *{in_restrict} dk_b_row = &dk_es_b[dk_k * {n}u];"
        );
        let _ = writeln!(out, "{pad}                        DK_SIMD_LOOP_PRAGMA");
        let _ = writeln!(
            out,
            "{pad}                        for (uint32_t dk_j = dk_j0; dk_j < dk_j_end; dk_j++) {{"
        );
        let mac_c = emit_signed_safe_mac(
            "dk_c_row[dk_j]",
            &["dk_a_val".to_string(), "dk_b_row[dk_j]".to_string()],
            &elem_cty,
        );
        let _ = writeln!(out, "{pad}                            {mac_c}");
        let _ = writeln!(out, "{pad}                        }}");
        let _ = writeln!(out, "{pad}                    }}");
        let _ = writeln!(out, "{pad}                }}");
        let _ = writeln!(out, "{pad}            }}");
        let _ = writeln!(out, "{pad}        }}");
        let _ = writeln!(out, "{pad}    }}");
        let _ = writeln!(
            out,
            "{pad}}} else if (dk_es_a_reg->live_count > 0u && dk_es_b_reg->live_count > 0u) {{"
        );
        let _ = writeln!(
            out,
            "{pad}    const {elem_cty} *dk_es_a = (const {elem_cty} *)dk_region_col_ptr(dk_es_a_reg, DK_{a_upper}_COL_{a_col_upper});"
        );
        let _ = writeln!(
            out,
            "{pad}    const {elem_cty} *dk_es_b = (const {elem_cty} *)dk_region_col_ptr(dk_es_b_reg, DK_{b_upper}_COL_{b_col_upper});"
        );
        let _ = writeln!(
            out,
            "{pad}    for (uint32_t dk_i = 0u; dk_i < {m}u; dk_i++) {{"
        );
        let _ = writeln!(
            out,
            "{pad}        for (uint32_t dk_k = 0u; dk_k < {k_dim}u; dk_k++) {{"
        );
        let _ = writeln!(
            out,
            "{pad}            const uint32_t dk_ai = dk_i * {k_dim}u + dk_k;"
        );
        let _ = writeln!(
            out,
            "{pad}            const {elem_cty} dk_av = dk_einsum_slot_is_live(dk_es_a_reg, dk_ai) ? dk_es_a[dk_ai] : ({elem_cty})0;"
        );
        let _ = writeln!(
            out,
            "{pad}            for (uint32_t dk_j = 0u; dk_j < {n}u; dk_j++) {{"
        );
        let _ = writeln!(
            out,
            "{pad}                const uint32_t dk_bi = dk_k * {n}u + dk_j;"
        );
        let _ = writeln!(
            out,
            "{pad}                const {elem_cty} dk_bv = dk_einsum_slot_is_live(dk_es_b_reg, dk_bi) ? dk_es_b[dk_bi] : ({elem_cty})0;"
        );
        let fallback_mac = emit_signed_safe_mac(
            &format!("dk_es_c[dk_i * {n}u + dk_j]"),
            &["dk_av".to_string(), "dk_bv".to_string()],
            &elem_cty,
        );
        let _ = writeln!(out, "{pad}                {fallback_mac}");
        let _ = writeln!(out, "{pad}            }}");
        let _ = writeln!(out, "{pad}        }}");
        let _ = writeln!(out, "{pad}    }}");
        let _ = writeln!(out, "{pad}}}");
        let _ = writeln!(out, "{indent}}}");
        return;
    }

    // General static nested-loop contraction for all rank 1..=4 output patterns:
    let _ = writeln!(out, "{indent}{{ /* einsum(\"{}\") */", plan.spec);
    let pad = format!("{indent}    ");
    let _ = writeln!(out, "{pad}DkRegion * restrict dk_es_c_reg = {out_ptr};");
    let _ = writeln!(
        out,
        "{pad}dk_einsum_ensure_out_slots(dk_es_c_reg, {out_elems}u);"
    );
    let _ = writeln!(
        out,
        "{pad}{elem_cty} * restrict dk_es_c = ({elem_cty} *)dk_region_col_ptr(dk_es_c_reg, DK_{out_upper}_COL_{out_col_upper});"
    );
    let _ = writeln!(
        out,
        "{pad}memset(dk_es_c, 0, (size_t){out_elems}u * sizeof({elem_cty}));"
    );

    let unique_ptrs: BTreeSet<&str> = in_ptrs.iter().map(String::as_str).collect();
    let in_restrict = if unique_ptrs.len() == in_ptrs.len() {
        " restrict"
    } else {
        ""
    };
    let mut non_empty_checks = Vec::with_capacity(num_inputs);
    for (k, ptr) in in_ptrs.iter().enumerate() {
        let in_upper = plan.input_regions[k].to_ascii_uppercase();
        let col_upper = plan.input_cols[k].to_ascii_uppercase();
        let _ = writeln!(out, "{pad}const DkRegion *dk_es_in_reg_{k} = {ptr};");
        let _ = writeln!(
            out,
            "{pad}const {elem_cty} *{in_restrict} dk_es_in_{k} = (dk_es_in_reg_{k}->live_count > 0u) ? (const {elem_cty} *)dk_region_col_ptr(dk_es_in_reg_{k}, DK_{in_upper}_COL_{col_upper}) : NULL;"
        );
        non_empty_checks.push(format!("dk_es_in_reg_{k}->live_count > 0u"));
    }

    let _ = writeln!(out, "{pad}if ({}) {{", non_empty_checks.join(" && "));
    let mut cur_pad = format!("{pad}    ");
    let out_strides = compute_row_major_strides(&out_shape);
    let in_strides: Vec<Vec<u32>> = plan
        .input_shapes
        .iter()
        .map(|s| compute_row_major_strides(s))
        .collect();

    let total_out_loops = plan.output_dims.len();
    let has_contracted = !plan.contracted_dims.is_empty();
    for (loop_i, &(ch, dim)) in plan.output_dims.iter().enumerate() {
        if !has_contracted && loop_i + 1 == total_out_loops {
            let _ = writeln!(out, "{cur_pad}DK_SIMD_LOOP_PRAGMA");
        }
        let _ = writeln!(
            out,
            "{cur_pad}for (uint32_t dk_idx_{ch} = 0u; dk_idx_{ch} < {dim}u; dk_idx_{ch}++) {{"
        );
        cur_pad.push_str("    ");
    }

    let _ = writeln!(out, "{cur_pad}{elem_cty} dk_acc = ({elem_cty})0;");
    let total_con_loops = plan.contracted_dims.len();
    for (con_i, &(ch, dim)) in plan.contracted_dims.iter().enumerate() {
        if con_i + 1 == total_con_loops {
            let _ = writeln!(out, "{cur_pad}DK_SIMD_LOOP_PRAGMA");
        }
        let _ = writeln!(
            out,
            "{cur_pad}for (uint32_t dk_idx_{ch} = 0u; dk_idx_{ch} < {dim}u; dk_idx_{ch}++) {{"
        );
        cur_pad.push_str("    ");
    }

    let mut prod_terms = Vec::with_capacity(num_inputs);
    for (k, stride_vec) in in_strides.iter().enumerate() {
        let lin = format_linear_index_c(&plan.lhs_indices[k], stride_vec);
        let _ = writeln!(out, "{cur_pad}const uint32_t dk_li_{k} = {lin};");
        prod_terms.push(format!(
            "(dk_einsum_slot_is_live(dk_es_in_reg_{k}, dk_li_{k}) ? dk_es_in_{k}[dk_li_{k}] : ({elem_cty})0)"
        ));
    }
    let mac = emit_signed_safe_mac("dk_acc", &prod_terms, &elem_cty);
    let _ = writeln!(out, "{cur_pad}{mac}");

    for _ in 0..total_con_loops {
        cur_pad.truncate(cur_pad.len() - 4);
        let _ = writeln!(out, "{cur_pad}}}");
    }

    let out_lin = format_linear_index_c(&plan.rhs_indices, &out_strides);
    let _ = writeln!(out, "{cur_pad}dk_es_c[{out_lin}] = dk_acc;");

    for _ in 0..total_out_loops {
        cur_pad.truncate(cur_pad.len() - 4);
        let _ = writeln!(out, "{cur_pad}}}");
    }
    let _ = writeln!(out, "{pad}}}");
    let _ = writeln!(out, "{indent}}}");
}

fn emit_scalar_einsum_hoist(
    expr_id: ExprId,
    plan: &EinsumPlan,
    args: &[ExprId],
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> String {
    for &arg in args.iter().skip(1) {
        super::hoist_switch_exprs(arg, None, ctx, indent, out);
    }
    let num_inputs = plan.input_regions.len();
    let elem_cty = plan
        .elem_ty
        .as_ref()
        .map(|t| super::c_type_of(t, ctx.module))
        .unwrap_or_else(|| "double".to_string());
    let acc_tmp = ctx.next_tmp("einsum");
    let _ = writeln!(
        out,
        "{indent}DK_MAYBE_UNUSED {elem_cty} {acc_tmp} = ({elem_cty})0;"
    );

    if args.len() != 1 + num_inputs {
        ctx.var_c_types.insert(acc_tmp.clone(), elem_cty);
        ctx.hoisted_exprs.insert(expr_id, acc_tmp.clone());
        return acc_tmp;
    }

    let in_ptrs: Vec<String> = args[1..1 + num_inputs]
        .iter()
        .map(|&e| emit_region_arg_ptr(e, ctx))
        .collect();
    let unique_ptrs: BTreeSet<&str> = in_ptrs.iter().map(String::as_str).collect();
    let in_restrict = if unique_ptrs.len() == in_ptrs.len() {
        " restrict"
    } else {
        ""
    };

    let _ = writeln!(out, "{indent}{{ /* scalar einsum(\"{}\") */", plan.spec);
    let pad = format!("{indent}    ");
    let mut non_empty_checks = Vec::with_capacity(num_inputs);
    for (k, ptr) in in_ptrs.iter().enumerate() {
        let in_upper = plan.input_regions[k].to_ascii_uppercase();
        let col_upper = plan.input_cols[k].to_ascii_uppercase();
        let _ = writeln!(out, "{pad}const DkRegion *dk_es_in_reg_{k} = {ptr};");
        let _ = writeln!(
            out,
            "{pad}const {elem_cty} *{in_restrict} dk_es_in_{k} = (dk_es_in_reg_{k}->live_count > 0u) ? (const {elem_cty} *)dk_region_col_ptr(dk_es_in_reg_{k}, DK_{in_upper}_COL_{col_upper}) : NULL;"
        );
        non_empty_checks.push(format!("dk_es_in_reg_{k}->live_count > 0u"));
    }

    let _ = writeln!(out, "{pad}if ({}) {{", non_empty_checks.join(" && "));
    let mut cur_pad = format!("{pad}    ");
    let in_strides: Vec<Vec<u32>> = plan
        .input_shapes
        .iter()
        .map(|s| compute_row_major_strides(s))
        .collect();

    let total_con_loops = plan.contracted_dims.len();
    for (con_i, &(ch, dim)) in plan.contracted_dims.iter().enumerate() {
        if con_i + 1 == total_con_loops {
            let _ = writeln!(out, "{cur_pad}DK_SIMD_LOOP_PRAGMA");
        }
        let _ = writeln!(
            out,
            "{cur_pad}for (uint32_t dk_idx_{ch} = 0u; dk_idx_{ch} < {dim}u; dk_idx_{ch}++) {{"
        );
        cur_pad.push_str("    ");
    }

    let mut prod_terms = Vec::with_capacity(num_inputs);
    for (k, stride_vec) in in_strides.iter().enumerate() {
        let lin = format_linear_index_c(&plan.lhs_indices[k], stride_vec);
        let _ = writeln!(out, "{cur_pad}const uint32_t dk_li_{k} = {lin};");
        prod_terms.push(format!(
            "(dk_einsum_slot_is_live(dk_es_in_reg_{k}, dk_li_{k}) ? dk_es_in_{k}[dk_li_{k}] : ({elem_cty})0)"
        ));
    }
    let mac = emit_signed_safe_mac(&acc_tmp, &prod_terms, &elem_cty);
    let _ = writeln!(out, "{cur_pad}{mac}");

    for _ in 0..total_con_loops {
        cur_pad.truncate(cur_pad.len() - 4);
        let _ = writeln!(out, "{cur_pad}}}");
    }
    let _ = writeln!(out, "{pad}}}");
    let _ = writeln!(out, "{indent}}}");

    ctx.var_c_types.insert(acc_tmp.clone(), elem_cty);
    ctx.hoisted_exprs.insert(expr_id, acc_tmp.clone());
    acc_tmp
}

pub(crate) fn try_emit_stmt(
    stmt_id: StmtId,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> bool {
    let Stmt::ExprStmt(expr_id) = ctx.module.arena.stmt(stmt_id).clone() else {
        return false;
    };
    let unwrapped = super::unwrap_grouped_expr_arena(expr_id, &ctx.module.arena);
    if let Some(plan) = ctx.dir.einsum_plans.get(&unwrapped).cloned() {
        if plan.output_region.is_some() {
            if let Expr::Call { args, .. } = ctx.module.arena.expr(unwrapped).clone() {
                emit_void_einsum_kernel(&plan, &args, ctx, indent, out);
                return true;
            }
        }
    }
    false
}

#[allow(dead_code)]
pub(crate) fn expr_needs_hoist(expr_id: ExprId, _arena: &AstArena, dir: &DirModule) -> bool {
    dir.einsum_plans.contains_key(&expr_id)
}

pub(crate) fn try_hoist_expr(
    expr_id: ExprId,
    _expected_ty: Option<&TypeRef>,
    ctx: &mut FnGenCtx<'_>,
    indent: &str,
    out: &mut String,
) -> bool {
    let Some(plan) = ctx.dir.einsum_plans.get(&expr_id).cloned() else {
        return false;
    };
    let Expr::Call { args, .. } = ctx.module.arena.expr(expr_id).clone() else {
        return false;
    };
    if plan.output_region.is_none() {
        let _ = emit_scalar_einsum_hoist(expr_id, &plan, &args, ctx, indent, out);
    } else {
        emit_void_einsum_kernel(&plan, &args, ctx, indent, out);
        ctx.hoisted_exprs.insert(expr_id, "((void)0)".to_string());
    }
    true
}

pub(crate) fn try_emit_call(
    expr_id: ExprId,
    callee: ExprId,
    args: &[ExprId],
    ctx: &FnGenCtx<'_>,
) -> Option<String> {
    if let Some(hoisted) = ctx.hoisted_exprs.get(&expr_id) {
        return Some(hoisted.clone());
    }
    let arena = &ctx.module.arena;
    let cu = super::unwrap_grouped_expr_arena(callee, arena);
    match arena.expr(cu) {
        Expr::Field { base, field } if arena.text.resolve(*field) == "ZeroGrads" => {
            if !args.is_empty() {
                return None;
            }
            let bu = super::unwrap_grouped_expr_arena(*base, arena);
            if let Expr::Ident(sym) = arena.expr(bu) {
                let vname = arena.text.resolve(*sym);
                if let Some((plane, ptr_expr)) = ctx.region_ptr_expr(vname) {
                    if plane
                        .columns
                        .iter()
                        .any(|c| c.is_synthesized_grad_for.is_some())
                    {
                        return Some(format!("dk_{}_zero_grads({ptr_expr})", plane.name));
                    }
                    return Some(format!("((void)({ptr_expr}))"));
                }
            }
            None
        }
        Expr::Ident(sym) => {
            let cname = arena.text.resolve(*sym);
            if cname == "Grad" && args.len() >= 2 {
                let fn_u = super::unwrap_grouped_expr_arena(args[0], arena);
                let Expr::Ident(fn_sym) = arena.expr(fn_u) else {
                    return None;
                };
                let target_name = arena.text.resolve(*fn_sym);
                let plan = ctx.dir.autodiff_fn_plans.get(target_name)?;
                let fn_idx = *ctx.dir.fn_index.get(target_name)?;
                let target_fn = &ctx.module.functions[ctx.dir.functions[fn_idx].ast_index];
                let mut c_args = Vec::with_capacity(args.len() - 1);
                for (i, &arg_id) in args[1..].iter().enumerate() {
                    if let Some(p) = target_fn.params.get(i) {
                        c_args.push(super::emit_expr_as(arg_id, &p.ty, ctx));
                    } else {
                        c_args.push(super::emit_expr(arg_id, ctx));
                    }
                }
                return Some(format!("{}({})", plan.adjoint_c_name, c_args.join(", ")));
            }
            if cname == "GradBackward" && args.len() >= 2 {
                let fn_u = super::unwrap_grouped_expr_arena(args[0], arena);
                let Expr::Ident(fn_sym) = arena.expr(fn_u) else {
                    return None;
                };
                let target_name = arena.text.resolve(*fn_sym);
                let plan = ctx.dir.autodiff_fn_plans.get(target_name)?;
                let fn_idx = *ctx.dir.fn_index.get(target_name)?;
                let target_fn = &ctx.module.functions[ctx.dir.functions[fn_idx].ast_index];
                let mut c_args = Vec::with_capacity(args.len() - 1);
                c_args.push(emit_region_arg_ptr(args[1], ctx));
                for (i, &arg_id) in args[2..].iter().enumerate() {
                    if let Some(p) = target_fn.params.get(i + 1) {
                        c_args.push(super::emit_expr_as(arg_id, &p.ty, ctx));
                    } else {
                        c_args.push(super::emit_expr(arg_id, ctx));
                    }
                }
                return Some(format!("{}({})", plan.adjoint_c_name, c_args.join(", ")));
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn try_emit_field(
    _expr_id: ExprId,
    _base: ExprId,
    _field_name: &str,
    _ctx: &FnGenCtx<'_>,
) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use crate::emit_c23;
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    fn compile_src(src: &str) -> String {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics: {:?}",
            diags.items()
        );
        emit_c23(&module, &dir)
    }

    #[test]
    fn emits_forward_dual_and_reverse_columnar_autodiff_without_malloc() {
        let src = r#"
namespace C23.AutoDiff;

region Particles[16] {
    [Diff]
    f64 Pos;
    [Diff]
    f64 Vel;
    [Diff]
    f64 Loss;
}

[Diff]
f64 RationalObj(f64 x, f64 bias) {
    var num = x * x + bias;
    var den = x + 1.0;
    return num / den;
}

[Diff]
void EnergyLoss(Particles r, f64 dt) {
    foreach (var e in r) {
        var nextPos = e.Pos + e.Vel * dt;
        if (nextPos > 0.0) {
            e.Loss = nextPos * nextPos;
        } else {
            e.Loss = -nextPos;
        }
    }
}

i32 Main() {
    using var p = Particles.Init();
    var id = p.Spawn();
    p[id].Pos = 3.0;
    p[id].Vel = 2.0;
    p.ZeroGrads();
    p[id].GradLoss = 1.0;
    EnergyLoss(p, 0.5);
    GradBackward(EnergyLoss, p, 0.5);
    var df = Grad(RationalObj, 2.0, 1.0);
    Assert(df > 0.0);
    Assert(p[id].GradPos > 0.0);
    return 0;
}
"#;
        let c23 = compile_src(src);
        assert!(!c23.contains("malloc("));
        assert!(c23.contains("DK_PARTICLES_COL_GRADPOS"));
        assert!(c23.contains("DK_PARTICLES_COL_GRADVEL"));
        assert!(c23.contains("DK_PARTICLES_COL_GRADLOSS"));
        assert!(c23.contains("dk_Particles_zero_grads("));
        assert!(c23.contains("dk_dual_RationalObj("));
        assert!(c23.contains("dk_grad_RationalObj("));
        assert!(c23.contains("dk_grad_bwd_EnergyLoss("));
    }

    #[test]
    fn emits_cache_blocked_simd_matmul_and_hoisted_scalar_einsum() {
        let src = r#"
namespace C23.Einsum;

unit Newtons;
unit Meters;
unit Joules = Newtons * Meters;

[Shape(4, 8)]
region ForceMat[32] {
    f64<Newtons> Val;
}

[Shape(8, 4)]
region DispMat[32] {
    f64<Meters> Val;
}

[Shape(4, 4)]
region WorkMat[16] {
    f64<Joules> Val;
}

i32 Main() {
    using var f = ForceMat.Init();
    using var d = DispMat.Init();
    using var w = WorkMat.Init();
    einsum("ik,kj->ij", f, d, w);
    var tr = einsum("ii->", w);
    Assert(tr == 0.0<Joules>);
    return 0;
}
"#;
        let c23 = compile_src(src);
        assert!(!c23.contains("malloc("));
        assert!(c23.contains("cache-tiled TILE=32"));
        assert!(c23.contains("dk_i0 += 32u"));
        assert!(c23.contains("dk_k0 += 32u"));
        assert!(c23.contains("dk_j0 += 32u"));
        assert!(c23.contains("DK_SIMD_LOOP_PRAGMA"));
        assert!(c23.contains("scalar einsum(\"ii->\")"));
    }

    #[test]
    fn emits_general_rank3_batched_contraction_transpose_and_dot_product() {
        let src = r#"
namespace C23.EinsumGeneral;

[Shape(2, 3, 4)]
region BatchA[24] {
    f32 Val;
}

[Shape(2, 4, 2)]
region BatchB[16] {
    f32 Val;
}

[Shape(2, 3, 2)]
region BatchC[12] {
    f32 Val;
}

[Shape(2, 3)]
region Mat23[6] {
    f32 Val;
}

[Shape(3, 2)]
region Mat32[6] {
    f32 Val;
}

region Vec4[4] {
    f32 Val;
}

i32 Main() {
    using var ba = BatchA.Init();
    using var bb = BatchB.Init();
    using var bc = BatchC.Init();
    einsum("bik,bkj->bij", ba, bb, bc);

    using var m = Mat23.Init();
    using var mt = Mat32.Init();
    einsum("ij->ji", m, mt);

    using var v1 = Vec4.Init();
    using var v2 = Vec4.Init();
    var dot = einsum("i,i->", v1, v2);
    Assert(dot == 0.0f);
    return 0;
}
"#;
        let c23 = compile_src(src);
        assert!(!c23.contains("malloc("));
        assert!(c23.contains("einsum(\"bik,bkj->bij\")"));
        assert!(c23.contains("einsum(\"ij->ji\")"));
        assert!(c23.contains("scalar einsum(\"i,i->\")"));
        assert!(c23.contains("DK_SIMD_LOOP_PRAGMA"));
    }

    #[test]
    fn frame_flip_einsum_reads_live_count_zero_not_stale_committed_slots() {
        let src = r#"
namespace C23.FrameEinsum;

[Frame, Shape(2, 2)]
region FrameMat[4] {
    f64 Val;
}

[Monotonic, Shape(2, 2)]
region OutMat[4] {
    f64 Val;
}

i32 Main() {
    using var a = FrameMat.Init();
    using var b = FrameMat.Init();
    using var c = OutMat.Init();
    var ia = a.Spawn();
    a[ia].Val = 9.0;
    var ib = b.Spawn();
    b[ib].Val = 4.0;
    a.FlipFrame();
    einsum("ik,kj->ij", a, b, c);
    var tr = einsum("ii->", a);
    Assert(tr == 0.0);
    return 0;
}
"#;
        let c23 = compile_src(src);
        assert!(c23.contains("dk_einsum_is_dense_live("));
        assert!(c23.contains("dk_einsum_slot_is_live("));
        assert!(c23.contains("dk_einsum_ensure_out_slots("));
        assert!(!c23.contains("dk_es_lim_"));
        assert!(!c23.contains("dk_a_lim"));
    }

    #[test]
    fn reverse_mode_switch_default_arm_guards_division_against_nan_poisoning() {
        let src = r#"
namespace C23.SwitchGuardAd;

[Monotonic]
region Items[8] {
    i32 Mode;
    [Diff]
    f64 X;
    [Diff]
    f64 Y;
    [Diff]
    f64 Out;
}

[Diff]
void GuardedDiv(Items r) {
    foreach (var e in r) {
        e.Out = switch (e.Mode) {
            case 0: 0.0;
            case 1: e.X;
            default: e.X / e.Y;
        };
    }
}

i32 Main() {
    using var items = Items.Init();
    var id = items.Spawn();
    items[id].Mode = 0;
    items[id].X = 4.0;
    items[id].Y = 0.0;
    items.ZeroGrads();
    items[id].GradOut = 1.0;
    GuardedDiv(items);
    GradBackward(GuardedDiv, items);
    Assert(items[id].GradY == 0.0);
    return 0;
}
"#;
        let c23 = compile_src(src);
        let slot_fn_start = c23
            .rfind("static void dk_grad_bwd_slot_GuardedDiv_0(")
            .or_else(|| c23.rfind("void dk_grad_bwd_slot_GuardedDiv_0("))
            .expect("missing slot backward helper");
        let slot_fn = &c23[slot_fn_start..];
        let slot_fn_end = slot_fn.find("\n}\n").unwrap_or(slot_fn.len());
        let body = &slot_fn[..slot_fn_end];

        // Both nested branch cond vars must be hoisted to top level so backward pass sees them.
        assert!(body.contains("bool dk_ad_c_0 = false;"));
        assert!(body.contains("bool dk_ad_c_1 = false;"));
        // The division must appear ONLY AFTER the first `else {` guard (never unconditionally before it).
        let first_else = body.find("} else {").expect("missing guarded else branch");
        let first_div = body.find(" / dk_v[").expect("missing guarded division");
        assert!(
            first_div > first_else,
            "Default division must be guarded inside else branch, not evaluated unconditionally:\n{body}"
        );
    }

    #[test]
    fn forward_mode_dual_non_float_shadowing_inside_if_restores_outer_dual() {
        let src = r#"
namespace C23.DualShadow;

[Diff]
f64 ShadowObj(f64 x) {
    if (x > 0.0) {
        i32 x = 5;
        if (x > 3) {
            return 2.0;
        }
    }
    return x * x;
}

i32 Main() {
    var d = Grad(ShadowObj, -3.0);
    Assert(d == -6.0);
    return 0;
}
"#;
        let c23 = compile_src(src);
        let dual_start = c23
            .find("dk_dual_ShadowObj(DkDual64 x) {")
            .expect("missing dual helper");
        let dual_body = &c23[dual_start..];
        let dual_end = dual_body.find("\n}\n").unwrap_or(dual_body.len());
        let body = &dual_body[..dual_end];
        assert!(body.contains("int32_t x = 5;"));
        assert!(body.contains("if ((x > 3))") || body.contains("if (x > 3)"));
        assert!(!body.contains("x.v > 3"));
        assert!(body.contains("dk_dual64_mul(x, x)"));
    }
}
