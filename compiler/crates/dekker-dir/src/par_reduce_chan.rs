#![forbid(unsafe_code)]

//! P2.9 Shard A (`dekker-dir`):
//! - `R026` Deterministic Parallel Reductions (`reduce(acc : op)`)
//! - `R030` Bounded Lock-Free `[Ring]` `Channel<OwnedId<R>, Cap>`
//! - `R031` Auto-Vectorizable Loop Analysis (`DirFn.vectorizable_loops`)

use std::collections::{BTreeMap, BTreeSet};

use crate::check::{Checker, FnCtx, Local, Ty};
use crate::comptime::ConstValue;
use crate::refinement::{unwrap_alias_type_ref, ResolvedTypeAlias};
use crate::{DirFn, DirPolicy, DirRegion};
use dekker_front::ast::{
    AssignOp, AstArena, Attr, BinaryOp, ColumnDecl, Expr, ExprId, FnBody, InterpPart, LambdaBody,
    Module, ParamMode, ReduceClause, ReduceOp, RegionMember, Stmt, StmtId, SwitchPattern, SymId,
    TypeRef,
};
use dekker_front::diag::{DiagnosticBag, Span};
use dekker_front::parser::parse_standalone_type;

fn parse_int_lit_i128(raw: &str) -> Option<i128> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (neg, rest) = if let Some(stripped) = trimmed.strip_prefix('-') {
        (true, stripped.trim())
    } else if let Some(stripped) = trimmed.strip_prefix('+') {
        (false, stripped.trim())
    } else {
        (false, trimmed)
    };
    let clean = rest.replace('_', "");
    if clean.is_empty() {
        return None;
    }
    let unsigned = if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        i128::from_str_radix(hex, 16).ok()?
    } else if let Some(bin) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        i128::from_str_radix(bin, 2).ok()?
    } else if let Some(oct) = clean
        .strip_prefix("0o")
        .or_else(|| clean.strip_prefix("0O"))
    {
        i128::from_str_radix(oct, 8).ok()?
    } else {
        clean.parse::<i128>().ok()?
    };
    if neg {
        unsigned.checked_neg()
    } else {
        Some(unsigned)
    }
}

/// Evaluates a raw `Channel<OwnedId<R>, Cap>` capacity token (`16`, `0x20`, or a `const` name)
/// to an integer value if known at compile time.
pub(crate) fn resolve_channel_cap_i128(
    cap_raw: &str,
    ctx: Option<&FnCtx<'_>>,
    const_values: &BTreeMap<String, ConstValue>,
) -> Option<i128> {
    let trimmed = cap_raw.trim();
    if let Some(lit) = parse_int_lit_i128(trimmed) {
        return Some(lit);
    }
    if let Some(fn_ctx) = ctx {
        for scope in fn_ctx.scopes.iter().rev() {
            if let Some(local) = scope.get(trimmed) {
                if let Some(ConstValue::Int(v)) = local.const_value {
                    return Some(v);
                }
                return None;
            }
        }
    }
    if let Some(ConstValue::Int(v)) = const_values.get(trimmed) {
        return Some(*v);
    }
    None
}

/// Evaluates and validates a concrete `Channel` capacity (`u32` power of two `>= 2`).
pub fn resolve_valid_channel_cap(
    cap_raw: &str,
    const_values: &BTreeMap<String, ConstValue>,
) -> Option<u32> {
    let val = resolve_channel_cap_i128(cap_raw, None, const_values)?;
    let cap = u32::try_from(val).ok()?;
    (cap >= 2 && cap.is_power_of_two()).then_some(cap)
}

fn validate_channel_cap_in_checker(
    checker: &mut Checker<'_>,
    ctx: Option<&FnCtx<'_>>,
    region: &str,
    cap_raw: &str,
    span: Span,
) {
    let Some(val) = resolve_channel_cap_i128(cap_raw, ctx, &checker.const_values) else {
        checker.err(
            "DK-E504",
            format!(
                "`Channel<OwnedId<{region}>, {cap_raw}>` capacity must be a compile-time power of two >= 2"
            ),
            span,
        );
        return;
    };
    let is_valid = u32::try_from(val)
        .ok()
        .is_some_and(|cap| cap >= 2 && cap.is_power_of_two());
    if !is_valid {
        checker.err(
            "DK-E504",
            format!(
                "`Channel<OwnedId<{region}>, {cap_raw}>` capacity must be a power of two >= 2, found `{val}`"
            ),
            span,
        );
    }
}

pub(crate) fn resolve_channel_type(checker: &mut Checker<'_>, ty: &TypeRef) -> Ty {
    if let Some((raw_r, raw_cap)) = ty.split_channel() {
        let resolved_r = checker
            .type_aliases
            .get(raw_r)
            .map_or_else(|| raw_r.to_string(), |a| a.base_ty.name.clone());
        Ty::Channel {
            region: resolved_r,
            cap_raw: raw_cap.to_string(),
        }
    } else {
        checker.err(
            "DK-E303",
            format!(
                "`Channel` requires `<OwnedId<Region>, Cap>` type arguments, found `{}`",
                ty.format_dekker()
            ),
            ty.span,
        );
        Ty::Unknown
    }
}

pub(crate) fn check_channel_type_ref(
    checker: &mut Checker<'_>,
    ty: &TypeRef,
    type_params: &BTreeSet<String>,
) {
    if let Some((raw_r, raw_cap)) = ty.split_channel() {
        if let Some(parsed_reg) = parse_standalone_type(raw_r, ty.span) {
            checker.check_unknown_type(&parsed_reg, type_params);
        }
        let resolved_r = checker
            .type_aliases
            .get(raw_r)
            .map_or_else(|| raw_r.to_string(), |a| a.base_ty.name.clone());
        if !checker.regions.contains_key(&resolved_r) && !type_params.contains(raw_r) {
            checker.err_fix(
                "DK-E301",
                format!("unknown region `{raw_r}` in `Channel<OwnedId<{raw_r}>, {raw_cap}>`"),
                ty.span,
                "declare the region, or pass a schema parameter that `has` the columns",
                format!("region {raw_r}[1] {{ }}"),
            );
        } else if checker.is_frame_region(&resolved_r) {
            checker.err(
                "DK-E504",
                format!(
                    "`Channel<OwnedId<{raw_r}>, {raw_cap}>` cannot carry handles to `[Frame]` region `{resolved_r}` across threads"
                ),
                ty.span,
            );
        }
        if !type_params.contains(raw_cap.trim()) {
            validate_channel_cap_in_checker(checker, None, &resolved_r, raw_cap, ty.span);
        }
    }
}

pub(crate) fn check_channel_static_call(
    checker: &mut Checker<'_>,
    ctx: &mut FnCtx<'_>,
    type_args: &[String],
    method: &str,
    args: &[ExprId],
    span: Span,
) -> Ty {
    for &a in args {
        checker.check_expr(ctx, a);
    }
    let dummy = TypeRef {
        name: "Channel".to_string(),
        unit: (!type_args.is_empty()).then(|| type_args.join(", ")),
        optional: false,
        refinement: None,
        error_ty: None,
        span,
    };
    let Some((raw_r, raw_cap)) = dummy.split_channel() else {
        checker.err(
            "DK-E303",
            format!(
                "`Channel` requires `<OwnedId<Region>, Cap>` type arguments, found `{}`",
                dummy.format_dekker()
            ),
            span,
        );
        return Ty::Unknown;
    };
    let resolved_r = checker
        .type_aliases
        .get(raw_r)
        .map_or_else(|| raw_r.to_string(), |a| a.base_ty.name.clone());
    if !checker.regions.contains_key(&resolved_r) && !ctx.schema_bounds.contains_key(&resolved_r) {
        checker.err_fix(
            "DK-E301",
            format!("unknown region `{raw_r}` in `Channel<OwnedId<{raw_r}>, {raw_cap}>`"),
            span,
            "declare the region before constructing a `Channel` for its handles",
            format!("region {raw_r}[1] {{ }}"),
        );
    } else if checker.is_frame_region(&resolved_r) {
        checker.err(
            "DK-E504",
            format!(
                "`Channel<OwnedId<{raw_r}>, {raw_cap}>` cannot carry handles to `[Frame]` region `{resolved_r}` across threads"
            ),
            span,
        );
    }
    validate_channel_cap_in_checker(checker, Some(ctx), &resolved_r, raw_cap, span);

    match method {
        "Init" | "Create" => {
            if !args.is_empty() {
                checker.err(
                    "DK-E304",
                    format!(
                        "`Channel.{method}` expects 0 arguments, found {}",
                        args.len()
                    ),
                    span,
                );
            }
            Ty::Channel {
                region: resolved_r,
                cap_raw: raw_cap.to_string(),
            }
        }
        other => {
            checker.err(
                "DK-E308",
                format!("type `Channel` has no static method `{other}`"),
                span,
            );
            Ty::Unknown
        }
    }
}

fn require_mutable_channel(checker: &mut Checker<'_>, ctx: &FnCtx<'_>, base: ExprId, span: Span) {
    let mut cur = base;
    while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) =
        checker.module.arena.expr(cur)
    {
        cur = *inner;
    }
    if let Expr::Ident(sym) = checker.module.arena.expr(cur) {
        let name = checker.module.arena.text.resolve(*sym);
        if let Some(local) = checker.lookup(ctx, name) {
            if !local.mutable_region || matches!(local.mode, ParamMode::In) {
                checker.err_fix(
                    "DK-E306",
                    format!("cannot mutate `in` channel `{name}`"),
                    span,
                    format!("`{name}` is borrowed `in`; channel state mutations require a non-`in` channel parameter"),
                    format!("remove `in` from `{name}`"),
                );
            }
        }
    }
}

fn expr_is_explicit_move(expr_id: ExprId, arena: &AstArena) -> bool {
    let mut cur = expr_id;
    while let Expr::Grouped(inner) = arena.expr(cur) {
        cur = *inner;
    }
    matches!(arena.expr(cur), Expr::Move(_))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn check_channel_method_call(
    checker: &mut Checker<'_>,
    ctx: &mut FnCtx<'_>,
    base: ExprId,
    region: &str,
    cap_raw: &str,
    method: &str,
    args: &[(ExprId, Ty)],
    span: Span,
) -> Ty {
    match method {
        "Send" | "TrySend" => {
            require_mutable_channel(checker, ctx, base, span);
            if args.len() != 1 {
                checker.err(
                    "DK-E304",
                    format!(
                        "`Channel<OwnedId<{region}>, {cap_raw}>.{method}` expects 1 `move OwnedId<{region}>` argument, found {}",
                        args.len()
                    ),
                    span,
                );
            } else {
                let (arg_expr, ref arg_ty) = args[0];
                let arg_span = checker.module.arena.expr_span(arg_expr);
                if !expr_is_explicit_move(arg_expr, &checker.module.arena) {
                    checker.err(
                        "DK-E504",
                        format!(
                            "`Channel<OwnedId<{region}>, {cap_raw}>.{method}` requires explicit `move` ownership transfer (`ch.{method}(move id)`)"
                        ),
                        arg_span,
                    );
                }
                match arg_ty {
                    Ty::OwnedId { region: arg_reg } if arg_reg == region => {}
                    Ty::Unknown => {}
                    other => {
                        checker.err(
                            "DK-E303",
                            format!(
                                "argument 1 of `Channel<OwnedId<{region}>, {cap_raw}>.{method}` expects `OwnedId<{region}>`, found `{}`",
                                other.display()
                            ),
                            arg_span,
                        );
                    }
                }
            }
            if method == "Send" {
                Ty::Void
            } else {
                Ty::Optional(Box::new(Ty::OwnedId {
                    region: region.to_string(),
                }))
            }
        }
        "TryRecv" => {
            require_mutable_channel(checker, ctx, base, span);
            if args.len() > 1 {
                checker.err(
                    "DK-E304",
                    format!(
                        "`Channel<OwnedId<{region}>, {cap_raw}>.TryRecv` expects 0 arguments or 1 `out var` argument, found {}",
                        args.len()
                    ),
                    span,
                );
                return Ty::Unknown;
            }
            if let Some(&(arg_expr, _)) = args.first() {
                if let Expr::OutVar(sym) = checker.module.arena.expr(arg_expr) {
                    let vname = checker.module.arena.text.resolve(*sym).to_string();
                    let owned_ty = Ty::OwnedId {
                        region: region.to_string(),
                    };
                    checker.bind_out_var_in_ctx(ctx, vname, owned_ty.clone());
                    checker.record_expr_type(arg_expr, &owned_ty);
                } else {
                    checker.err(
                        "DK-E303",
                        format!(
                            "argument 1 of `Channel<OwnedId<{region}>, {cap_raw}>.TryRecv` must be an `out var` binding"
                        ),
                        checker.module.arena.expr_span(arg_expr),
                    );
                }
                Ty::Bool
            } else {
                Ty::Optional(Box::new(Ty::OwnedId {
                    region: region.to_string(),
                }))
            }
        }
        "Close" | "Drop" => {
            require_mutable_channel(checker, ctx, base, span);
            if !args.is_empty() {
                checker.err(
                    "DK-E304",
                    format!(
                        "`Channel<OwnedId<{region}>, {cap_raw}>.{method}` expects 0 arguments, found {}",
                        args.len()
                    ),
                    span,
                );
            }
            Ty::Void
        }
        "Len" | "Capacity" => {
            if !args.is_empty() {
                checker.err(
                    "DK-E304",
                    format!(
                        "`Channel<OwnedId<{region}>, {cap_raw}>.{method}` expects 0 arguments, found {}",
                        args.len()
                    ),
                    span,
                );
            }
            Ty::Int {
                signed: false,
                bits: 32,
            }
        }
        "IsClosed" => {
            if !args.is_empty() {
                checker.err(
                    "DK-E304",
                    format!(
                        "`Channel<OwnedId<{region}>, {cap_raw}>.IsClosed` expects 0 arguments, found {}",
                        args.len()
                    ),
                    span,
                );
            }
            Ty::Bool
        }
        other => {
            checker.err(
                "DK-E308",
                format!("type `Channel<OwnedId<{region}>, {cap_raw}>` has no method `{other}`"),
                span,
            );
            Ty::Unknown
        }
    }
}

pub(crate) fn check_channel_field_access(
    checker: &mut Checker<'_>,
    region: &str,
    cap_raw: &str,
    field: &str,
    span: Span,
) -> Ty {
    match field {
        "Len" | "Capacity" => Ty::Int {
            signed: false,
            bits: 32,
        },
        "IsClosed" => Ty::Bool,
        other => {
            checker.err(
                "DK-E308",
                format!("type `Channel<OwnedId<{region}>, {cap_raw}>` has no field `{other}`"),
                span,
            );
            Ty::Unknown
        }
    }
}

// ============================================================================
// `R026` Deterministic Parallel Reduction Validation & Pattern Extraction
// ============================================================================

fn unwrap_grouped(mut expr_id: ExprId, arena: &AstArena) -> ExprId {
    while let Expr::Grouped(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    expr_id
}

fn expr_ident_name(expr_id: ExprId, arena: &AstArena) -> Option<&str> {
    let u = unwrap_grouped(expr_id, arena);
    if let Expr::Ident(sym) = arena.expr(u) {
        Some(arena.text.resolve(*sym))
    } else {
        None
    }
}

/// Structural AST equality ignoring redundant `Expr::Grouped` parentheses, used to verify
/// `if (expr < acc) { acc = expr; }` / `if (acc > expr) { acc = expr; }` min/max updates.
pub fn expr_ast_eq(a: ExprId, b: ExprId, arena: &AstArena) -> bool {
    let ua = unwrap_grouped(a, arena);
    let ub = unwrap_grouped(b, arena);
    match (arena.expr(ua), arena.expr(ub)) {
        (Expr::IntLit(x), Expr::IntLit(y)) => x.replace('_', "") == y.replace('_', ""),
        (Expr::FloatLit(x), Expr::FloatLit(y)) => x.replace('_', "") == y.replace('_', ""),
        (Expr::StrLit(x), Expr::StrLit(y)) => x == y,
        (Expr::CharLit(vx, _), Expr::CharLit(vy, _)) => vx == vy,
        (Expr::BoolLit(x), Expr::BoolLit(y)) => x == y,
        (Expr::NoneLit, Expr::NoneLit) => true,
        (Expr::Ident(sx), Expr::Ident(sy)) => sx == sy,
        (
            Expr::Field {
                base: bx,
                field: fx,
            },
            Expr::Field {
                base: by,
                field: fy,
            },
        ) => fx == fy && expr_ast_eq(*bx, *by, arena),
        (
            Expr::BitIndex {
                base: bx,
                bit: bitx,
            },
            Expr::BitIndex {
                base: by,
                bit: bity,
            },
        ) => expr_ast_eq(*bx, *by, arena) && expr_ast_eq(*bitx, *bity, arena),
        (
            Expr::BitSlice {
                base: bx,
                hi: hx,
                lo: lx,
            },
            Expr::BitSlice {
                base: by,
                hi: hy,
                lo: ly,
            },
        ) => {
            expr_ast_eq(*bx, *by, arena)
                && expr_ast_eq(*hx, *hy, arena)
                && expr_ast_eq(*lx, *ly, arena)
        }
        (
            Expr::NumericConversion {
                receiver: rx,
                method: mx,
                target: tx,
            },
            Expr::NumericConversion {
                receiver: ry,
                method: my,
                target: ty,
            },
        ) => mx == my && tx == ty && expr_ast_eq(*rx, *ry, arena),
        (Expr::Unary { op: ox, rhs: rx }, Expr::Unary { op: oy, rhs: ry }) => {
            ox == oy && expr_ast_eq(*rx, *ry, arena)
        }
        (
            Expr::Binary {
                op: ox,
                lhs: lx,
                rhs: rx,
            },
            Expr::Binary {
                op: oy,
                lhs: ly,
                rhs: ry,
            },
        ) => ox == oy && expr_ast_eq(*lx, *ly, arena) && expr_ast_eq(*rx, *ry, arena),
        (
            Expr::Call {
                callee: cx,
                args: ax,
            },
            Expr::Call {
                callee: cy,
                args: ay,
            },
        ) => {
            ax.len() == ay.len()
                && expr_ast_eq(*cx, *cy, arena)
                && ax
                    .iter()
                    .zip(ay.iter())
                    .all(|(&x, &y)| expr_ast_eq(x, y, arena))
        }
        _ => false,
    }
}

fn find_mentioned_acc_in_expr<'a>(
    expr_id: ExprId,
    arena: &AstArena,
    accs: &'a BTreeMap<String, ReduceOp>,
) -> Option<(&'a str, Span)> {
    let u = unwrap_grouped(expr_id, arena);
    match arena.expr(u) {
        Expr::Ident(sym) | Expr::OutVar(sym) => {
            let name = arena.text.resolve(*sym);
            accs.get_key_value(name)
                .map(|(k, _)| (k.as_str(), arena.expr_span(u)))
        }
        Expr::InterpStr(parts) => {
            for p in parts {
                if let InterpPart::Expr(sub) = p {
                    if let Some(hit) = find_mentioned_acc_in_expr(*sub, arena, accs) {
                        return Some(hit);
                    }
                }
            }
            None
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        } => find_mentioned_acc_in_expr(*base, arena, accs),
        Expr::BitIndex { base, bit } => find_mentioned_acc_in_expr(*base, arena, accs)
            .or_else(|| find_mentioned_acc_in_expr(*bit, arena, accs)),
        Expr::BitSlice { base, hi, lo } => find_mentioned_acc_in_expr(*base, arena, accs)
            .or_else(|| find_mentioned_acc_in_expr(*hi, arena, accs))
            .or_else(|| find_mentioned_acc_in_expr(*lo, arena, accs)),
        Expr::Binary { lhs, rhs, .. } => find_mentioned_acc_in_expr(*lhs, arena, accs)
            .or_else(|| find_mentioned_acc_in_expr(*rhs, arena, accs)),
        Expr::Call { callee, args } => {
            if let Some(hit) = find_mentioned_acc_in_expr(*callee, arena, accs) {
                return Some(hit);
            }
            for &a in args {
                if let Some(hit) = find_mentioned_acc_in_expr(a, arena, accs) {
                    return Some(hit);
                }
            }
            None
        }
        Expr::StructLit { fields, .. } => {
            for &(_, val) in fields {
                if let Some(hit) = find_mentioned_acc_in_expr(val, arena, accs) {
                    return Some(hit);
                }
            }
            None
        }
        Expr::Switch { scrutinee, arms } => {
            if let Some(hit) = find_mentioned_acc_in_expr(*scrutinee, arena, accs) {
                return Some(hit);
            }
            for arm in arms {
                if let SwitchPattern::Expr(pat) = &arm.pattern {
                    if let Some(hit) = find_mentioned_acc_in_expr(*pat, arena, accs) {
                        return Some(hit);
                    }
                }
                if let Some(hit) = find_mentioned_acc_in_expr(arm.value, arena, accs) {
                    return Some(hit);
                }
            }
            None
        }
        Expr::Query { source, stages } => {
            if let Some(hit) = find_mentioned_acc_in_expr(*source, arena, accs) {
                return Some(hit);
            }
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    if let Some(hit) = find_mentioned_acc_in_expr(rhs, arena, accs) {
                        return Some(hit);
                    }
                }
                if let Some(hit) = find_mentioned_acc_in_expr(st.lambda_body, arena, accs) {
                    return Some(hit);
                }
            }
            None
        }
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(sub) => find_mentioned_acc_in_expr(*sub, arena, accs),
            LambdaBody::Block(stmts) => {
                for &s in stmts {
                    if let Some(hit) = find_mentioned_acc_in_stmt_raw(s, arena, accs) {
                        return Some(hit);
                    }
                }
                None
            }
        },
        Expr::Grouped(inner) => find_mentioned_acc_in_expr(*inner, arena, accs),
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::GenericInst { .. }
        | Expr::OkVal(None) => None,
    }
}

fn find_mentioned_acc_in_stmt_raw<'a>(
    stmt_id: StmtId,
    arena: &AstArena,
    accs: &'a BTreeMap<String, ReduceOp>,
) -> Option<(&'a str, Span)> {
    if arena.ghost_stmts.contains(&stmt_id) {
        return None;
    }
    match arena.stmt(stmt_id) {
        Stmt::VarDecl { name, init, .. } => {
            let vname = arena.text.resolve(*name);
            if let Some((k, _)) = accs.get_key_value(vname) {
                return Some((k.as_str(), arena.stmt_span(stmt_id)));
            }
            find_mentioned_acc_in_expr(*init, arena, accs)
        }
        Stmt::Assign { target, value, .. } => find_mentioned_acc_in_expr(*target, arena, accs)
            .or_else(|| find_mentioned_acc_in_expr(*value, arena, accs)),
        Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => find_mentioned_acc_in_expr(*e, arena, accs),
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => find_mentioned_acc_in_expr(*cond, arena, accs)
            .or_else(|| {
                then_body
                    .iter()
                    .find_map(|&s| find_mentioned_acc_in_stmt_raw(s, arena, accs))
            })
            .or_else(|| {
                else_body
                    .iter()
                    .find_map(|&s| find_mentioned_acc_in_stmt_raw(s, arena, accs))
            }),
        Stmt::With {
            var,
            init,
            body,
            else_body,
        } => {
            let vname = arena.text.resolve(*var);
            if let Some((k, _)) = accs.get_key_value(vname) {
                return Some((k.as_str(), arena.stmt_span(stmt_id)));
            }
            find_mentioned_acc_in_expr(*init, arena, accs)
                .or_else(|| {
                    body.iter()
                        .find_map(|&s| find_mentioned_acc_in_stmt_raw(s, arena, accs))
                })
                .or_else(|| {
                    else_body
                        .iter()
                        .find_map(|&s| find_mentioned_acc_in_stmt_raw(s, arena, accs))
                })
        }
        Stmt::Switch { scrutinee, arms } => find_mentioned_acc_in_expr(*scrutinee, arena, accs)
            .or_else(|| {
                for arm in arms {
                    if let SwitchPattern::Expr(p) = &arm.pattern {
                        if let Some(hit) = find_mentioned_acc_in_expr(*p, arena, accs) {
                            return Some(hit);
                        }
                    }
                    for &s in &arm.body {
                        if let Some(hit) = find_mentioned_acc_in_stmt_raw(s, arena, accs) {
                            return Some(hit);
                        }
                    }
                }
                None
            }),
        Stmt::While { cond, body } => {
            find_mentioned_acc_in_expr(*cond, arena, accs).or_else(|| {
                body.iter()
                    .find_map(|&s| find_mentioned_acc_in_stmt_raw(s, arena, accs))
            })
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => init
            .and_then(|s| find_mentioned_acc_in_stmt_raw(s, arena, accs))
            .or_else(|| cond.and_then(|c| find_mentioned_acc_in_expr(c, arena, accs)))
            .or_else(|| step.and_then(|s| find_mentioned_acc_in_stmt_raw(s, arena, accs)))
            .or_else(|| {
                body.iter()
                    .find_map(|&s| find_mentioned_acc_in_stmt_raw(s, arena, accs))
            }),
        Stmt::ForRange {
            var,
            start,
            end,
            body,
        } => {
            let vname = arena.text.resolve(*var);
            if let Some((k, _)) = accs.get_key_value(vname) {
                return Some((k.as_str(), arena.stmt_span(stmt_id)));
            }
            find_mentioned_acc_in_expr(*start, arena, accs)
                .or_else(|| find_mentioned_acc_in_expr(*end, arena, accs))
                .or_else(|| {
                    body.iter()
                        .find_map(|&s| find_mentioned_acc_in_stmt_raw(s, arena, accs))
                })
        }
        Stmt::Foreach {
            var,
            region_expr,
            reductions,
            body,
            ..
        } => {
            let vname = arena.text.resolve(*var);
            if let Some((k, _)) = accs.get_key_value(vname) {
                return Some((k.as_str(), arena.stmt_span(stmt_id)));
            }
            for r in reductions {
                let rname = arena.text.resolve(r.acc);
                if let Some((k, _)) = accs.get_key_value(rname) {
                    return Some((k.as_str(), r.span));
                }
            }
            find_mentioned_acc_in_expr(*region_expr, arena, accs).or_else(|| {
                body.iter()
                    .find_map(|&s| find_mentioned_acc_in_stmt_raw(s, arena, accs))
            })
        }
        Stmt::Defer { body } | Stmt::Parallel(body) => body
            .iter()
            .find_map(|&s| find_mentioned_acc_in_stmt_raw(s, arena, accs)),
        Stmt::Snapshot { region_expr, body } => {
            find_mentioned_acc_in_expr(*region_expr, arena, accs).or_else(|| {
                body.iter()
                    .find_map(|&s| find_mentioned_acc_in_stmt_raw(s, arena, accs))
            })
        }
        Stmt::GhostBlock(_) | Stmt::Break | Stmt::Continue | Stmt::Return(None) => None,
    }
}

fn match_minmax_cmp_cond(
    cond: ExprId,
    acc_name: &str,
    is_min: bool,
    arena: &AstArena,
) -> Option<ExprId> {
    let u = unwrap_grouped(cond, arena);
    let Expr::Binary { op, lhs, rhs } = arena.expr(u) else {
        return None;
    };
    if is_min {
        if matches!(op, BinaryOp::Lt | BinaryOp::Le)
            && expr_ident_name(*rhs, arena) == Some(acc_name)
        {
            return Some(*lhs);
        }
        if matches!(op, BinaryOp::Gt | BinaryOp::Ge)
            && expr_ident_name(*lhs, arena) == Some(acc_name)
        {
            return Some(*rhs);
        }
    } else {
        if matches!(op, BinaryOp::Gt | BinaryOp::Ge)
            && expr_ident_name(*rhs, arena) == Some(acc_name)
        {
            return Some(*lhs);
        }
        if matches!(op, BinaryOp::Lt | BinaryOp::Le)
            && expr_ident_name(*lhs, arena) == Some(acc_name)
        {
            return Some(*rhs);
        }
    }
    None
}

fn match_minmax_switch_expr(
    val_expr: ExprId,
    acc_name: &str,
    is_min: bool,
    arena: &AstArena,
) -> Option<ExprId> {
    let u = unwrap_grouped(val_expr, arena);
    let Expr::Switch { scrutinee, arms } = arena.expr(u) else {
        return None;
    };
    if arms.len() != 2 {
        return None;
    }
    let cand = match_minmax_cmp_cond(*scrutinee, acc_name, is_min, arena)?;
    let (true_arm, false_arm) = match (&arms[0].pattern, &arms[1].pattern) {
        (SwitchPattern::Expr(p0), SwitchPattern::Expr(p1))
            if matches!(arena.expr(unwrap_grouped(*p0, arena)), Expr::BoolLit(true))
                && matches!(arena.expr(unwrap_grouped(*p1, arena)), Expr::BoolLit(false)) =>
        {
            (arms[0].value, arms[1].value)
        }
        (SwitchPattern::Expr(p0), SwitchPattern::Default)
            if matches!(arena.expr(unwrap_grouped(*p0, arena)), Expr::BoolLit(true)) =>
        {
            (arms[0].value, arms[1].value)
        }
        _ => return None,
    };
    if expr_ident_name(false_arm, arena) == Some(acc_name) && expr_ast_eq(cand, true_arm, arena) {
        Some(true_arm)
    } else {
        None
    }
}

/// Matches a single canonical `R026` reduction update statement against `accs` (`acc_name -> ReduceOp`),
/// returning `(acc_name, ReduceOp, contribution_expr)` if the statement is a valid associative
/// reduction contribution whose `contribution_expr` does not reference any accumulator in `accs`.
pub fn match_reduction_update_stmt<'a>(
    stmt_id: StmtId,
    arena: &AstArena,
    accs: &'a BTreeMap<String, ReduceOp>,
) -> Option<(&'a str, ReduceOp, ExprId)> {
    match arena.stmt(stmt_id) {
        Stmt::Assign { target, op, value } => {
            let tname = expr_ident_name(*target, arena)?;
            let (acc_key, &red_op) = accs.get_key_value(tname)?;
            let acc_name = acc_key.as_str();
            match red_op {
                ReduceOp::Add => match op {
                    AssignOp::AddAssign => {
                        if find_mentioned_acc_in_expr(*value, arena, accs).is_none() {
                            return Some((acc_name, red_op, *value));
                        }
                    }
                    AssignOp::Assign => {
                        let vu = unwrap_grouped(*value, arena);
                        if let Expr::Binary {
                            op: BinaryOp::Add | BinaryOp::AddWrap,
                            lhs,
                            rhs,
                        } = arena.expr(vu)
                        {
                            if expr_ident_name(*lhs, arena) == Some(acc_name)
                                && find_mentioned_acc_in_expr(*rhs, arena, accs).is_none()
                            {
                                return Some((acc_name, red_op, *rhs));
                            }
                            if expr_ident_name(*rhs, arena) == Some(acc_name)
                                && find_mentioned_acc_in_expr(*lhs, arena, accs).is_none()
                            {
                                return Some((acc_name, red_op, *lhs));
                            }
                        }
                    }
                    _ => {}
                },
                ReduceOp::Mul => match op {
                    AssignOp::MulAssign => {
                        if find_mentioned_acc_in_expr(*value, arena, accs).is_none() {
                            return Some((acc_name, red_op, *value));
                        }
                    }
                    AssignOp::Assign => {
                        let vu = unwrap_grouped(*value, arena);
                        if let Expr::Binary {
                            op: BinaryOp::Mul | BinaryOp::MulWrap,
                            lhs,
                            rhs,
                        } = arena.expr(vu)
                        {
                            if expr_ident_name(*lhs, arena) == Some(acc_name)
                                && find_mentioned_acc_in_expr(*rhs, arena, accs).is_none()
                            {
                                return Some((acc_name, red_op, *rhs));
                            }
                            if expr_ident_name(*rhs, arena) == Some(acc_name)
                                && find_mentioned_acc_in_expr(*lhs, arena, accs).is_none()
                            {
                                return Some((acc_name, red_op, *lhs));
                            }
                        }
                    }
                    _ => {}
                },
                ReduceOp::BitAnd => {
                    if matches!(op, AssignOp::Assign) {
                        let vu = unwrap_grouped(*value, arena);
                        if let Expr::Binary {
                            op: BinaryOp::BitAnd,
                            lhs,
                            rhs,
                        } = arena.expr(vu)
                        {
                            if expr_ident_name(*lhs, arena) == Some(acc_name)
                                && find_mentioned_acc_in_expr(*rhs, arena, accs).is_none()
                            {
                                return Some((acc_name, red_op, *rhs));
                            }
                            if expr_ident_name(*rhs, arena) == Some(acc_name)
                                && find_mentioned_acc_in_expr(*lhs, arena, accs).is_none()
                            {
                                return Some((acc_name, red_op, *lhs));
                            }
                        }
                    }
                }
                ReduceOp::BitOr => {
                    if matches!(op, AssignOp::Assign) {
                        let vu = unwrap_grouped(*value, arena);
                        if let Expr::Binary {
                            op: BinaryOp::BitOr,
                            lhs,
                            rhs,
                        } = arena.expr(vu)
                        {
                            if expr_ident_name(*lhs, arena) == Some(acc_name)
                                && find_mentioned_acc_in_expr(*rhs, arena, accs).is_none()
                            {
                                return Some((acc_name, red_op, *rhs));
                            }
                            if expr_ident_name(*rhs, arena) == Some(acc_name)
                                && find_mentioned_acc_in_expr(*lhs, arena, accs).is_none()
                            {
                                return Some((acc_name, red_op, *lhs));
                            }
                        }
                    }
                }
                ReduceOp::Min | ReduceOp::Max => {
                    let is_min = red_op == ReduceOp::Min;
                    let builtin_fn = if is_min { "Min" } else { "Max" };
                    if matches!(op, AssignOp::Assign) {
                        let vu = unwrap_grouped(*value, arena);
                        if let Expr::Call { callee, args } = arena.expr(vu) {
                            if expr_ident_name(*callee, arena) == Some(builtin_fn)
                                && args.len() == 2
                            {
                                if expr_ident_name(args[0], arena) == Some(acc_name)
                                    && find_mentioned_acc_in_expr(args[1], arena, accs).is_none()
                                {
                                    return Some((acc_name, red_op, args[1]));
                                }
                                if expr_ident_name(args[1], arena) == Some(acc_name)
                                    && find_mentioned_acc_in_expr(args[0], arena, accs).is_none()
                                {
                                    return Some((acc_name, red_op, args[0]));
                                }
                            }
                        }
                        if let Some(contrib) = match_minmax_switch_expr(vu, acc_name, is_min, arena)
                        {
                            if find_mentioned_acc_in_expr(contrib, arena, accs).is_none() {
                                return Some((acc_name, red_op, contrib));
                            }
                        }
                    }
                }
            }
            None
        }
        Stmt::If {
            cond,
            then_body,
            else_body,
        } if else_body.is_empty() && then_body.len() == 1 => {
            let Stmt::Assign {
                target,
                op: AssignOp::Assign,
                value,
            } = arena.stmt(then_body[0])
            else {
                return None;
            };
            let tname = expr_ident_name(*target, arena)?;
            let (acc_key, &red_op) = accs.get_key_value(tname)?;
            if !matches!(red_op, ReduceOp::Min | ReduceOp::Max) {
                return None;
            }
            let acc_name = acc_key.as_str();
            let is_min = red_op == ReduceOp::Min;
            let cand = match_minmax_cmp_cond(*cond, acc_name, is_min, arena)?;
            if expr_ast_eq(cand, *value, arena)
                && find_mentioned_acc_in_expr(*value, arena, accs).is_none()
            {
                Some((acc_name, red_op, *value))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn lookup_outer_local<'a>(ctx: &'a FnCtx<'_>, name: &str) -> Option<&'a Local> {
    let outer_end = ctx.scopes.len().saturating_sub(1);
    for scope in ctx.scopes[..outer_end].iter().rev() {
        if let Some(local) = scope.get(name) {
            return Some(local);
        }
    }
    None
}

fn is_valid_reduce_scalar_ty(ty: &Ty, op: ReduceOp) -> Result<(), &'static str> {
    match ty {
        Ty::Int {
            bits: 8 | 16 | 32 | 64,
            ..
        } => Ok(()),
        Ty::Float {
            bits: 32 | 64, ..
        } => {
            if matches!(op, ReduceOp::BitAnd | ReduceOp::BitOr) {
                Err("bitwise reduction `&` / `|` requires an integer accumulator (`u8..u64` or `i8..i64`)")
            } else {
                Ok(())
            }
        }
        _ => Err(
            "reduction accumulator must have numeric scalar type `u8..u64`, `i8..i64`, `f32`, or `f64`",
        ),
    }
}

fn root_lvalue_ident_name(mut expr: ExprId, arena: &AstArena) -> Option<&str> {
    loop {
        match arena.expr(expr) {
            Expr::Grouped(inner)
            | Expr::Field { base: inner, .. }
            | Expr::BitIndex { base: inner, .. }
            | Expr::BitSlice { base: inner, .. } => expr = *inner,
            Expr::Ident(sym) => return Some(arena.text.resolve(*sym)),
            _ => return None,
        }
    }
}

fn verify_reduce_body_stmts(
    checker: &mut Checker<'_>,
    ctx: &FnCtx<'_>,
    stmts: &[StmtId],
    cursor_name: &str,
    accs: &BTreeMap<String, ReduceOp>,
    inner_locals: &mut BTreeSet<String>,
    nested_loop_depth: u32,
) {
    let arena = &checker.module.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        if match_reduction_update_stmt(sid, arena, accs).is_some() {
            continue;
        }
        let sspan = arena.stmt_span(sid);
        match arena.stmt(sid) {
            Stmt::VarDecl { name, init, .. } => {
                let vname = arena.text.resolve(*name);
                if let Some(&op) = accs.get(vname) {
                    checker.err(
                        "DK-E504",
                        format!(
                            "local variable `{vname}` inside `parallel foreach` cannot shadow `reduce({vname} : {})` accumulator",
                            op.as_str()
                        ),
                        sspan,
                    );
                }
                if let Some((bad_acc, bad_span)) = find_mentioned_acc_in_expr(*init, arena, accs) {
                    let op = accs[bad_acc];
                    checker.err(
                        "DK-E504",
                        format!(
                            "reduction accumulator `{bad_acc}` cannot be read inside `parallel foreach`; only `{}` reduction updates are allowed",
                            op.as_str()
                        ),
                        bad_span,
                    );
                }
                inner_locals.insert(vname.to_string());
            }
            Stmt::Assign { target, value, .. } => {
                if let Some((bad_acc, bad_span)) = find_mentioned_acc_in_expr(*target, arena, accs)
                    .or_else(|| find_mentioned_acc_in_expr(*value, arena, accs))
                {
                    let op = accs[bad_acc];
                    checker.err(
                        "DK-E504",
                        format!(
                            "invalid mutation or read of reduction accumulator `{bad_acc}` inside `parallel foreach` (declared `reduce({bad_acc} : {})`)",
                            op.as_str()
                        ),
                        bad_span,
                    );
                } else if let Some(tname) = root_lvalue_ident_name(*target, arena) {
                    if tname != cursor_name
                        && !inner_locals.contains(tname)
                        && lookup_outer_local(ctx, tname).is_some()
                    {
                        checker.err(
                            "DK-E504",
                            format!(
                                "outer variable `{tname}` cannot be mutated inside `parallel foreach` without a `reduce({tname} : ...)` clause"
                            ),
                            sspan,
                        );
                    }
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if let Some((bad_acc, bad_span)) = find_mentioned_acc_in_expr(*cond, arena, accs) {
                    let op = accs[bad_acc];
                    checker.err(
                        "DK-E504",
                        format!(
                            "invalid use of reduction accumulator `{bad_acc}` in `if` condition inside `parallel foreach` (declared `reduce({bad_acc} : {})`)",
                            op.as_str()
                        ),
                        bad_span,
                    );
                }
                let mut then_locals = inner_locals.clone();
                verify_reduce_body_stmts(
                    checker,
                    ctx,
                    then_body,
                    cursor_name,
                    accs,
                    &mut then_locals,
                    nested_loop_depth,
                );
                let mut else_locals = inner_locals.clone();
                verify_reduce_body_stmts(
                    checker,
                    ctx,
                    else_body,
                    cursor_name,
                    accs,
                    &mut else_locals,
                    nested_loop_depth,
                );
            }
            Stmt::Switch { scrutinee, arms } => {
                if let Some((bad_acc, bad_span)) =
                    find_mentioned_acc_in_expr(*scrutinee, arena, accs)
                {
                    let op = accs[bad_acc];
                    checker.err(
                        "DK-E504",
                        format!(
                            "invalid use of reduction accumulator `{bad_acc}` in `switch` scrutinee (declared `reduce({bad_acc} : {})`)",
                            op.as_str()
                        ),
                        bad_span,
                    );
                }
                for arm in arms {
                    if let SwitchPattern::Expr(pat) = &arm.pattern {
                        if let Some((bad_acc, bad_span)) =
                            find_mentioned_acc_in_expr(*pat, arena, accs)
                        {
                            let op = accs[bad_acc];
                            checker.err(
                                "DK-E504",
                                format!(
                                    "invalid use of reduction accumulator `{bad_acc}` in `case` pattern (declared `reduce({bad_acc} : {})`)",
                                    op.as_str()
                                ),
                                bad_span,
                            );
                        }
                    }
                    let mut arm_locals = inner_locals.clone();
                    if let Some(bsym) = arm.pattern.binding() {
                        let bname = arena.text.resolve(bsym);
                        if let Some(&op) = accs.get(bname) {
                            checker.err(
                                "DK-E504",
                                format!(
                                    "pattern binding `{bname}` cannot shadow `reduce({bname} : {})` accumulator",
                                    op.as_str()
                                ),
                                sspan,
                            );
                        }
                        arm_locals.insert(bname.to_string());
                    }
                    verify_reduce_body_stmts(
                        checker,
                        ctx,
                        &arm.body,
                        cursor_name,
                        accs,
                        &mut arm_locals,
                        nested_loop_depth,
                    );
                }
            }
            Stmt::While { cond, body } => {
                if let Some((bad_acc, bad_span)) = find_mentioned_acc_in_expr(*cond, arena, accs) {
                    let op = accs[bad_acc];
                    checker.err(
                        "DK-E504",
                        format!(
                            "invalid use of reduction accumulator `{bad_acc}` in `while` condition inside `parallel foreach` (declared `reduce({bad_acc} : {})`)",
                            op.as_str()
                        ),
                        bad_span,
                    );
                }
                let mut loop_locals = inner_locals.clone();
                verify_reduce_body_stmts(
                    checker,
                    ctx,
                    body,
                    cursor_name,
                    accs,
                    &mut loop_locals,
                    nested_loop_depth + 1,
                );
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut loop_locals = inner_locals.clone();
                if let Some(init_sid) = init {
                    verify_reduce_body_stmts(
                        checker,
                        ctx,
                        &[*init_sid],
                        cursor_name,
                        accs,
                        &mut loop_locals,
                        nested_loop_depth + 1,
                    );
                }
                if let Some(cond_eid) = cond {
                    if let Some((bad_acc, bad_span)) =
                        find_mentioned_acc_in_expr(*cond_eid, arena, accs)
                    {
                        let op = accs[bad_acc];
                        checker.err(
                            "DK-E504",
                            format!(
                                "invalid use of reduction accumulator `{bad_acc}` in `for` condition inside `parallel foreach` (declared `reduce({bad_acc} : {})`)",
                                op.as_str()
                            ),
                            bad_span,
                        );
                    }
                }
                if let Some(step_sid) = step {
                    verify_reduce_body_stmts(
                        checker,
                        ctx,
                        &[*step_sid],
                        cursor_name,
                        accs,
                        &mut loop_locals,
                        nested_loop_depth + 1,
                    );
                }
                verify_reduce_body_stmts(
                    checker,
                    ctx,
                    body,
                    cursor_name,
                    accs,
                    &mut loop_locals,
                    nested_loop_depth + 1,
                );
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                if let Some((bad_acc, bad_span)) = find_mentioned_acc_in_expr(*start, arena, accs)
                    .or_else(|| find_mentioned_acc_in_expr(*end, arena, accs))
                {
                    let op = accs[bad_acc];
                    checker.err(
                        "DK-E504",
                        format!(
                            "invalid use of reduction accumulator `{bad_acc}` in `for` range bounds inside `parallel foreach` (declared `reduce({bad_acc} : {})`)",
                            op.as_str()
                        ),
                        bad_span,
                    );
                }
                let mut loop_locals = inner_locals.clone();
                let vname = arena.text.resolve(*var);
                if let Some(&op) = accs.get(vname) {
                    checker.err(
                        "DK-E504",
                        format!(
                            "loop variable `{vname}` cannot shadow `reduce({vname} : {})` accumulator",
                            op.as_str()
                        ),
                        sspan,
                    );
                }
                loop_locals.insert(vname.to_string());
                verify_reduce_body_stmts(
                    checker,
                    ctx,
                    body,
                    cursor_name,
                    accs,
                    &mut loop_locals,
                    nested_loop_depth + 1,
                );
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                if let Some((bad_acc, bad_span)) = find_mentioned_acc_in_expr(*init, arena, accs) {
                    let op = accs[bad_acc];
                    checker.err(
                        "DK-E504",
                        format!(
                            "invalid use of reduction accumulator `{bad_acc}` in `with` initializer inside `parallel foreach` (declared `reduce({bad_acc} : {})`)",
                            op.as_str()
                        ),
                        bad_span,
                    );
                }
                let mut with_locals = inner_locals.clone();
                let vname = arena.text.resolve(*var);
                if let Some(&op) = accs.get(vname) {
                    checker.err(
                        "DK-E504",
                        format!(
                            "`with` binding `{vname}` cannot shadow `reduce({vname} : {})` accumulator",
                            op.as_str()
                        ),
                        sspan,
                    );
                }
                with_locals.insert(vname.to_string());
                verify_reduce_body_stmts(
                    checker,
                    ctx,
                    body,
                    cursor_name,
                    accs,
                    &mut with_locals,
                    nested_loop_depth,
                );
                let mut else_locals = inner_locals.clone();
                verify_reduce_body_stmts(
                    checker,
                    ctx,
                    else_body,
                    cursor_name,
                    accs,
                    &mut else_locals,
                    nested_loop_depth,
                );
            }
            Stmt::Foreach {
                var,
                region_expr,
                reductions: nested_reds,
                body,
                ..
            } => {
                if let Some((bad_acc, bad_span)) =
                    find_mentioned_acc_in_expr(*region_expr, arena, accs)
                {
                    let op = accs[bad_acc];
                    checker.err(
                        "DK-E504",
                        format!(
                            "invalid use of reduction accumulator `{bad_acc}` in nested `foreach` target (declared `reduce({bad_acc} : {})`)",
                            op.as_str()
                        ),
                        bad_span,
                    );
                }
                for nr in nested_reds {
                    let nname = arena.text.resolve(nr.acc);
                    if let Some(&op) = accs.get(nname) {
                        checker.err(
                            "DK-E504",
                            format!(
                                "nested `reduce` cannot re-declare outer reduction accumulator `{nname}` (declared `reduce({nname} : {})`)",
                                op.as_str()
                            ),
                            nr.span,
                        );
                    }
                }
                let mut loop_locals = inner_locals.clone();
                let vname = arena.text.resolve(*var);
                if let Some(&op) = accs.get(vname) {
                    checker.err(
                        "DK-E504",
                        format!(
                            "nested `foreach` cursor `{vname}` cannot shadow `reduce({vname} : {})` accumulator",
                            op.as_str()
                        ),
                        sspan,
                    );
                }
                loop_locals.insert(vname.to_string());
                verify_reduce_body_stmts(
                    checker,
                    ctx,
                    body,
                    cursor_name,
                    accs,
                    &mut loop_locals,
                    nested_loop_depth + 1,
                );
            }
            Stmt::Parallel(branches) => {
                let mut par_locals = inner_locals.clone();
                verify_reduce_body_stmts(
                    checker,
                    ctx,
                    branches,
                    cursor_name,
                    accs,
                    &mut par_locals,
                    nested_loop_depth,
                );
            }
            Stmt::Break => {
                if nested_loop_depth == 0 {
                    checker.err(
                        "DK-E504",
                        "`break`, `return`, `snapshot`, and `defer` are not allowed inside `parallel foreach ... reduce(...)`".to_string(),
                        sspan,
                    );
                }
            }
            Stmt::Continue | Stmt::GhostBlock(_) => {}
            Stmt::Return(_) | Stmt::Snapshot { .. } | Stmt::Defer { .. } => {
                checker.err(
                    "DK-E504",
                    "`break`, `return`, `snapshot`, and `defer` are not allowed inside `parallel foreach ... reduce(...)`".to_string(),
                    sspan,
                );
                if let Some((bad_acc, bad_span)) = find_mentioned_acc_in_stmt_raw(sid, arena, accs)
                {
                    let op = accs[bad_acc];
                    checker.err(
                        "DK-E504",
                        format!(
                            "invalid use of reduction accumulator `{bad_acc}` (declared `reduce({bad_acc} : {})`)",
                            op.as_str()
                        ),
                        bad_span,
                    );
                }
            }
            Stmt::ExprStmt(expr) => {
                if let Some((bad_acc, bad_span)) = find_mentioned_acc_in_expr(*expr, arena, accs) {
                    let op = accs[bad_acc];
                    checker.err(
                        "DK-E504",
                        format!(
                            "invalid use or mutation of reduction accumulator `{bad_acc}` inside `parallel foreach` (declared `reduce({bad_acc} : {})`)",
                            op.as_str()
                        ),
                        bad_span,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn check_foreach_reductions(
    checker: &mut Checker<'_>,
    ctx: &mut FnCtx<'_>,
    _stmt_id: StmtId,
    parallel: bool,
    var: SymId,
    region_expr: ExprId,
    reductions: &[ReduceClause],
    body: &[StmtId],
    _span: Span,
) {
    if reductions.is_empty() {
        return;
    }
    if !parallel {
        checker.err(
            "DK-E504",
            "`reduce(...)` clauses are only allowed on `parallel foreach` loops".to_string(),
            reductions[0].span,
        );
        return;
    }

    let cursor_name = checker.module.arena.text.resolve(var).to_string();
    let is_chunk_or_slice_target = ctx
        .scopes
        .last()
        .and_then(|s| s.get(&cursor_name))
        .is_some_and(|l| matches!(l.ty, Ty::Id { .. }))
        || expr_ident_name(region_expr, &checker.module.arena).is_some_and(|rname| {
            lookup_outer_local(ctx, rname)
                .is_some_and(|l| matches!(l.ty, Ty::SliceBuilder(_) | Ty::ChunkIter(_)))
        });
    if is_chunk_or_slice_target {
        checker.err(
            "DK-E504",
            "`reduce(...)` clauses are only supported on direct `region` `parallel foreach` loops, not `ChunkIter` or `SliceBuilder` targets".to_string(),
            reductions[0].span,
        );
        return;
    }

    let mut seen_accs: BTreeMap<String, ReduceOp> = BTreeMap::new();
    for clause in reductions {
        let acc_name = checker.module.arena.text.resolve(clause.acc).to_string();
        if seen_accs.contains_key(&acc_name) {
            checker.err(
                "DK-E504",
                format!("duplicate `reduce` accumulator `{acc_name}` in `parallel foreach`"),
                clause.span,
            );
            continue;
        }
        if acc_name == cursor_name {
            checker.err(
                "DK-E504",
                format!("`foreach` cursor `{acc_name}` cannot be used as a `reduce` accumulator"),
                clause.span,
            );
            continue;
        }
        let Some(local) = lookup_outer_local(ctx, &acc_name).cloned() else {
            checker.err(
                "DK-E302",
                format!("unknown reduction accumulator `{acc_name}`"),
                clause.span,
            );
            continue;
        };
        if local.is_constant || matches!(local.mode, ParamMode::In) {
            checker.err(
                "DK-E504",
                format!("reduction accumulator `{acc_name}` must be mutable (not `const` or `in`)"),
                clause.span,
            );
        }
        if !matches!(local.ty, Ty::Unknown) {
            if let Err(msg) = is_valid_reduce_scalar_ty(&local.ty, clause.op) {
                checker.err(
                    "DK-E504",
                    format!(
                        "invalid `reduce({acc_name} : {})`: {msg}, found `{}`",
                        clause.op.as_str(),
                        local.ty.display()
                    ),
                    clause.span,
                );
            }
        }
        seen_accs.insert(acc_name, clause.op);
    }

    if !seen_accs.is_empty() {
        let mut inner_locals = BTreeSet::new();
        verify_reduce_body_stmts(
            checker,
            ctx,
            body,
            &cursor_name,
            &seen_accs,
            &mut inner_locals,
            0,
        );
    }
}

// ============================================================================
// `R030` `[Ring]` Attribute Checks & `R031` `DirFn.vectorizable_loops` Analysis
// ============================================================================

fn validate_ring_attrs_on_decl(
    attrs: &[Attr],
    is_channel_target: bool,
    target_desc: &str,
    diags: &mut DiagnosticBag,
) {
    for attr in attrs.iter().filter(|a| a.name == "Ring") {
        if !is_channel_target {
            diags.error(
                "DK-E504",
                "channel",
                format!(
                    "`[Ring]` attribute is only valid on `Channel<OwnedId<R>, Cap>` declarations, not {target_desc}"
                ),
                attr.span,
            );
        } else if !attr.args.is_empty() {
            diags.error(
                "DK-E504",
                "channel",
                "`[Ring]` attribute does not accept arguments; specify ring capacity in `Channel<OwnedId<R>, Cap>`".to_string(),
                attr.span,
            );
        }
    }
}

fn validate_ring_attrs_on_cols(cols: &[ColumnDecl], diags: &mut DiagnosticBag) {
    for col in cols {
        validate_ring_attrs_on_decl(&col.attrs, false, &format!("column `{}`", col.name), diags);
    }
}

fn validate_module_ring_attrs(
    module: &Module,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    diags: &mut DiagnosticBag,
) {
    let is_chan_ty = |ty: &TypeRef| unwrap_alias_type_ref(ty, type_aliases).name == "Channel";

    for ta in &module.type_aliases {
        validate_ring_attrs_on_decl(
            &ta.attrs,
            is_chan_ty(&ta.base_ty),
            &format!("type alias `{}`", ta.name),
            diags,
        );
    }
    for st in &module.structs {
        validate_ring_attrs_on_decl(&st.attrs, false, &format!("struct `{}`", st.name), diags);
        for field in &st.fields {
            validate_ring_attrs_on_decl(
                &field.attrs,
                is_chan_ty(&field.ty),
                &format!("field `{}.{}`", st.name, field.name),
                diags,
            );
        }
    }
    for en in &module.enums {
        validate_ring_attrs_on_decl(&en.attrs, false, &format!("enum `{}`", en.name), diags);
    }
    for sc in &module.columns {
        validate_ring_attrs_on_decl(
            &sc.attrs,
            false,
            &format!("columns schema `{}`", sc.name),
            diags,
        );
        validate_ring_attrs_on_cols(&sc.columns, diags);
    }
    for reg in &module.regions {
        validate_ring_attrs_on_decl(&reg.attrs, false, &format!("region `{}`", reg.name), diags);
        for member in &reg.members {
            if let RegionMember::Column(col) = member {
                validate_ring_attrs_on_decl(
                    &col.attrs,
                    false,
                    &format!("column `{}.{}`", reg.name, col.name),
                    diags,
                );
            }
        }
        for case_decl in &reg.cases {
            for member in &case_decl.members {
                if let RegionMember::Column(col) = member {
                    validate_ring_attrs_on_decl(
                        &col.attrs,
                        false,
                        &format!("column `{}.{}`", reg.name, col.name),
                        diags,
                    );
                }
            }
        }
    }
    for func in &module.functions {
        validate_ring_attrs_on_decl(
            &func.attrs,
            is_chan_ty(&func.ret_ty),
            &format!("function `{}`", func.name),
            diags,
        );
    }
    for pipe in &module.pipelines {
        validate_ring_attrs_on_decl(
            &pipe.attrs,
            false,
            &format!("pipeline `{}`", pipe.name),
            diags,
        );
    }
}

fn is_simd_scalar_type_name(name: &str, module: &Module) -> bool {
    matches!(
        name,
        "bool"
            | "byte"
            | "u8"
            | "i8"
            | "u16"
            | "i16"
            | "u32"
            | "i32"
            | "u64"
            | "i64"
            | "f32"
            | "f64"
            | "Id"
            | "ProvenId"
    ) || module.enums.iter().any(|e| e.name == name)
        || module
            .regions
            .iter()
            .any(|r| r.is_variant && format!("{}Tag", r.name) == name)
}

fn cursor_col_assign_name<'a>(
    target: ExprId,
    arena: &'a AstArena,
    cursor_var: &str,
) -> Option<&'a str> {
    let u = unwrap_grouped(target, arena);
    match arena.expr(u) {
        Expr::Field { base, field } => {
            if expr_ident_name(*base, arena) == Some(cursor_var) {
                Some(arena.text.resolve(*field))
            } else {
                None
            }
        }
        Expr::BitIndex { base, .. } | Expr::BitSlice { base, .. } => {
            cursor_col_assign_name(*base, arena, cursor_var)
        }
        _ => None,
    }
}

fn expr_is_simd_vectorizable(
    expr_id: ExprId,
    arena: &AstArena,
    module: &Module,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    dir_reg: &DirRegion,
    cursor_var: &str,
) -> bool {
    let u = unwrap_grouped(expr_id, arena);
    match arena.expr(u) {
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::Ident(_) => true,
        Expr::Field { base, field } => {
            if expr_ident_name(*base, arena) == Some(cursor_var) {
                let col_name = arena.text.resolve(*field);
                if col_name == "Slot" || col_name == "Tag" {
                    return true;
                }
                let Some(col) = dir_reg.columns.iter().find(|c| c.name == col_name) else {
                    return false;
                };
                if col.compress_mode.is_some() {
                    return false;
                }
                let resolved = unwrap_alias_type_ref(&col.ty, type_aliases);
                !resolved.optional
                    && resolved.error_ty.is_none()
                    && is_simd_scalar_type_name(&resolved.name, module)
            } else {
                expr_is_simd_vectorizable(*base, arena, module, type_aliases, dir_reg, cursor_var)
            }
        }
        Expr::BitIndex { base, bit } => {
            expr_is_simd_vectorizable(*base, arena, module, type_aliases, dir_reg, cursor_var)
                && expr_is_simd_vectorizable(*bit, arena, module, type_aliases, dir_reg, cursor_var)
        }
        Expr::BitSlice { base, hi, lo } => {
            expr_is_simd_vectorizable(*base, arena, module, type_aliases, dir_reg, cursor_var)
                && expr_is_simd_vectorizable(*hi, arena, module, type_aliases, dir_reg, cursor_var)
                && expr_is_simd_vectorizable(*lo, arena, module, type_aliases, dir_reg, cursor_var)
        }
        Expr::Unary { rhs, .. } | Expr::Move(rhs) | Expr::Ref(rhs) => {
            expr_is_simd_vectorizable(*rhs, arena, module, type_aliases, dir_reg, cursor_var)
        }
        Expr::NumericConversion {
            receiver, method, ..
        } => {
            let mname = arena.text.resolve(*method);
            matches!(mname, "ClampTo" | "ProvenTo")
                && expr_is_simd_vectorizable(
                    *receiver,
                    arena,
                    module,
                    type_aliases,
                    dir_reg,
                    cursor_var,
                )
        }
        Expr::Binary { lhs, rhs, .. } => {
            expr_is_simd_vectorizable(*lhs, arena, module, type_aliases, dir_reg, cursor_var)
                && expr_is_simd_vectorizable(*rhs, arena, module, type_aliases, dir_reg, cursor_var)
        }
        Expr::Call { callee, args } => {
            let Some(fname) = expr_ident_name(*callee, arena) else {
                return false;
            };
            if !matches!(fname, "Abs" | "Min" | "Max" | "Clamp")
                || module.functions.iter().any(|f| f.name == fname)
            {
                return false;
            }
            args.iter().all(|&a| {
                expr_is_simd_vectorizable(a, arena, module, type_aliases, dir_reg, cursor_var)
            })
        }
        Expr::StructLit { fields, .. } => fields.iter().all(|&(_, v)| {
            expr_is_simd_vectorizable(v, arena, module, type_aliases, dir_reg, cursor_var)
        }),
        Expr::Switch { scrutinee, arms } => {
            expr_is_simd_vectorizable(*scrutinee, arena, module, type_aliases, dir_reg, cursor_var)
                && arms.iter().all(|arm| {
                    let pat_ok = match &arm.pattern {
                        SwitchPattern::Expr(p) => expr_is_simd_vectorizable(
                            *p,
                            arena,
                            module,
                            type_aliases,
                            dir_reg,
                            cursor_var,
                        ),
                        SwitchPattern::Default => true,
                        _ => false,
                    };
                    pat_ok
                        && expr_is_simd_vectorizable(
                            arm.value,
                            arena,
                            module,
                            type_aliases,
                            dir_reg,
                            cursor_var,
                        )
                })
        }
        Expr::Grouped(inner) => {
            expr_is_simd_vectorizable(*inner, arena, module, type_aliases, dir_reg, cursor_var)
        }
        Expr::StrLit(_)
        | Expr::NoneLit
        | Expr::InterpStr(_)
        | Expr::GenericInst { .. }
        | Expr::OptionalField { .. }
        | Expr::Try(_)
        | Expr::OutVar(_)
        | Expr::IsPattern { .. }
        | Expr::Query { .. }
        | Expr::Lambda { .. }
        | Expr::OkVal(_)
        | Expr::ErrVal(_) => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn stmts_are_simd_vectorizable(
    stmts: &[StmtId],
    arena: &AstArena,
    module: &Module,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    dir_reg: &DirRegion,
    cursor_var: &str,
    reduce_accs: &BTreeMap<String, ReduceOp>,
    local_vars: &mut BTreeSet<String>,
) -> bool {
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        if !reduce_accs.is_empty() {
            if let Some((_, _, contrib)) = match_reduction_update_stmt(sid, arena, reduce_accs) {
                if !expr_is_simd_vectorizable(
                    contrib,
                    arena,
                    module,
                    type_aliases,
                    dir_reg,
                    cursor_var,
                ) {
                    return false;
                }
                continue;
            }
        }
        match arena.stmt(sid) {
            Stmt::VarDecl {
                is_using: false,
                name,
                init,
                ..
            } => {
                if !expr_is_simd_vectorizable(
                    *init,
                    arena,
                    module,
                    type_aliases,
                    dir_reg,
                    cursor_var,
                ) {
                    return false;
                }
                local_vars.insert(arena.text.resolve(*name).to_string());
            }
            Stmt::Assign { target, value, .. } => {
                if !expr_is_simd_vectorizable(
                    *value,
                    arena,
                    module,
                    type_aliases,
                    dir_reg,
                    cursor_var,
                ) {
                    return false;
                }
                if let Some(col_name) = cursor_col_assign_name(*target, arena, cursor_var) {
                    let Some(col) = dir_reg.columns.iter().find(|c| c.name == col_name) else {
                        return false;
                    };
                    // Sub-word bitfield writes RMW a shared 64-bit word across adjacent slots and
                    // must not receive `ivdep` / forced SIMD vectorization.
                    if col.physical_index.is_none()
                        || col.is_virtual()
                        || col.is_bitpacked
                        || col.packed_bits.is_some()
                        || col.fuse_group.is_some()
                        || col.compress_mode.is_some()
                    {
                        return false;
                    }
                    let resolved = unwrap_alias_type_ref(&col.ty, type_aliases);
                    if resolved.optional
                        || resolved.error_ty.is_some()
                        || !is_simd_scalar_type_name(&resolved.name, module)
                    {
                        return false;
                    }
                    if !expr_is_simd_vectorizable(
                        *target,
                        arena,
                        module,
                        type_aliases,
                        dir_reg,
                        cursor_var,
                    ) {
                        return false;
                    }
                } else if let Some(tname) = expr_ident_name(*target, arena) {
                    if !local_vars.contains(tname) {
                        return false;
                    }
                } else {
                    return false;
                }
            }
            Stmt::ExprStmt(e) => {
                if !expr_is_simd_vectorizable(*e, arena, module, type_aliases, dir_reg, cursor_var)
                {
                    return false;
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let active = comptime_branches.get(&sid).copied().unwrap_or(false);
                    let branch = if active { then_body } else { else_body };
                    let mut branch_locals = local_vars.clone();
                    if !stmts_are_simd_vectorizable(
                        branch,
                        arena,
                        module,
                        type_aliases,
                        comptime_branches,
                        dir_reg,
                        cursor_var,
                        reduce_accs,
                        &mut branch_locals,
                    ) {
                        return false;
                    }
                } else {
                    if !expr_is_simd_vectorizable(
                        *cond,
                        arena,
                        module,
                        type_aliases,
                        dir_reg,
                        cursor_var,
                    ) {
                        return false;
                    }
                    let mut then_locals = local_vars.clone();
                    let mut else_locals = local_vars.clone();
                    if !stmts_are_simd_vectorizable(
                        then_body,
                        arena,
                        module,
                        type_aliases,
                        comptime_branches,
                        dir_reg,
                        cursor_var,
                        reduce_accs,
                        &mut then_locals,
                    ) || !stmts_are_simd_vectorizable(
                        else_body,
                        arena,
                        module,
                        type_aliases,
                        comptime_branches,
                        dir_reg,
                        cursor_var,
                        reduce_accs,
                        &mut else_locals,
                    ) {
                        return false;
                    }
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                if !expr_is_simd_vectorizable(
                    *scrutinee,
                    arena,
                    module,
                    type_aliases,
                    dir_reg,
                    cursor_var,
                ) {
                    return false;
                }
                for arm in arms {
                    let pat_ok = match &arm.pattern {
                        SwitchPattern::Expr(p) => expr_is_simd_vectorizable(
                            *p,
                            arena,
                            module,
                            type_aliases,
                            dir_reg,
                            cursor_var,
                        ),
                        SwitchPattern::Default => true,
                        _ => false,
                    };
                    if !pat_ok {
                        return false;
                    }
                    let mut arm_locals = local_vars.clone();
                    if !stmts_are_simd_vectorizable(
                        &arm.body,
                        arena,
                        module,
                        type_aliases,
                        comptime_branches,
                        dir_reg,
                        cursor_var,
                        reduce_accs,
                        &mut arm_locals,
                    ) {
                        return false;
                    }
                }
            }
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl { is_using: true, .. }
            | Stmt::With { .. }
            | Stmt::While { .. }
            | Stmt::For { .. }
            | Stmt::ForRange { .. }
            | Stmt::Defer { .. }
            | Stmt::Break
            | Stmt::Continue
            | Stmt::Parallel(_)
            | Stmt::Foreach { .. }
            | Stmt::Snapshot { .. }
            | Stmt::Return(_) => return false,
        }
    }
    true
}

fn resolve_var_decl_region(
    ty: Option<&TypeRef>,
    init: ExprId,
    arena: &AstArena,
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    expr_types: &BTreeMap<ExprId, TypeRef>,
) -> Option<String> {
    if let Some(t) = ty {
        let unwrapped = unwrap_alias_type_ref(t, type_aliases);
        if !unwrapped.optional
            && unwrapped.error_ty.is_none()
            && region_index.contains_key(&unwrapped.name)
        {
            return Some(unwrapped.name);
        }
    }
    if let Some(t) = expr_types.get(&init) {
        let unwrapped = unwrap_alias_type_ref(t, type_aliases);
        if !unwrapped.optional
            && unwrapped.error_ty.is_none()
            && region_index.contains_key(&unwrapped.name)
        {
            return Some(unwrapped.name);
        }
    }
    let u = unwrap_grouped(init, arena);
    if let Expr::Call { callee, args } = arena.expr(u) {
        if args.is_empty() {
            if let Expr::Field { base, field } = arena.expr(*callee) {
                if arena.text.resolve(*field) == "Init" {
                    if let Some(bname) = expr_ident_name(*base, arena) {
                        let resolved = type_aliases
                            .get(bname)
                            .map_or(bname, |a| a.base_ty.name.as_str());
                        if region_index.contains_key(resolved) {
                            return Some(resolved.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

fn resolve_foreach_target_region<'a>(
    region_expr: ExprId,
    arena: &AstArena,
    regions: &'a [DirRegion],
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    expr_types: &BTreeMap<ExprId, TypeRef>,
    var_regions: &BTreeMap<String, String>,
) -> Option<&'a DirRegion> {
    let u = unwrap_grouped(region_expr, arena);
    if let Some(t) = expr_types.get(&u).or_else(|| expr_types.get(&region_expr)) {
        let unwrapped = unwrap_alias_type_ref(t, type_aliases);
        if !unwrapped.optional && unwrapped.error_ty.is_none() {
            if let Some(&idx) = region_index.get(&unwrapped.name) {
                return Some(&regions[idx]);
            }
        }
        return None;
    }
    let ident = expr_ident_name(u, arena)?;
    let reg_name = var_regions.get(ident)?;
    let &idx = region_index.get(reg_name)?;
    Some(&regions[idx])
}

#[allow(clippy::too_many_arguments)]
fn collect_vectorizable_loops_in_stmts(
    stmts: &[StmtId],
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    expr_types: &BTreeMap<ExprId, TypeRef>,
    var_regions: &mut BTreeMap<String, String>,
    out_loops: &mut BTreeSet<StmtId>,
) {
    let arena = &module.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { ty, name, init, .. } => {
                let vname = arena.text.resolve(*name).to_string();
                if let Some(rname) = resolve_var_decl_region(
                    ty.as_ref(),
                    *init,
                    arena,
                    region_index,
                    type_aliases,
                    expr_types,
                ) {
                    var_regions.insert(vname, rname);
                } else {
                    var_regions.remove(&vname);
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let active = comptime_branches.get(&sid).copied().unwrap_or(false);
                    let branch = if active { then_body } else { else_body };
                    let mut scoped = var_regions.clone();
                    collect_vectorizable_loops_in_stmts(
                        branch,
                        module,
                        regions,
                        region_index,
                        type_aliases,
                        comptime_branches,
                        expr_types,
                        &mut scoped,
                        out_loops,
                    );
                } else {
                    let mut s1 = var_regions.clone();
                    collect_vectorizable_loops_in_stmts(
                        then_body,
                        module,
                        regions,
                        region_index,
                        type_aliases,
                        comptime_branches,
                        expr_types,
                        &mut s1,
                        out_loops,
                    );
                    let mut s2 = var_regions.clone();
                    collect_vectorizable_loops_in_stmts(
                        else_body,
                        module,
                        regions,
                        region_index,
                        type_aliases,
                        comptime_branches,
                        expr_types,
                        &mut s2,
                        out_loops,
                    );
                }
            }
            Stmt::With {
                body, else_body, ..
            } => {
                let mut s1 = var_regions.clone();
                collect_vectorizable_loops_in_stmts(
                    body,
                    module,
                    regions,
                    region_index,
                    type_aliases,
                    comptime_branches,
                    expr_types,
                    &mut s1,
                    out_loops,
                );
                let mut s2 = var_regions.clone();
                collect_vectorizable_loops_in_stmts(
                    else_body,
                    module,
                    regions,
                    region_index,
                    type_aliases,
                    comptime_branches,
                    expr_types,
                    &mut s2,
                    out_loops,
                );
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    let mut scoped = var_regions.clone();
                    collect_vectorizable_loops_in_stmts(
                        &arm.body,
                        module,
                        regions,
                        region_index,
                        type_aliases,
                        comptime_branches,
                        expr_types,
                        &mut scoped,
                        out_loops,
                    );
                }
            }
            Stmt::GhostBlock(_) => {}
            Stmt::While { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::Snapshot { body, .. } => {
                let mut scoped = var_regions.clone();
                collect_vectorizable_loops_in_stmts(
                    body,
                    module,
                    regions,
                    region_index,
                    type_aliases,
                    comptime_branches,
                    expr_types,
                    &mut scoped,
                    out_loops,
                );
            }
            Stmt::For { init, body, .. } => {
                let mut scoped = var_regions.clone();
                if let Some(i_stmt) = init {
                    collect_vectorizable_loops_in_stmts(
                        &[*i_stmt],
                        module,
                        regions,
                        region_index,
                        type_aliases,
                        comptime_branches,
                        expr_types,
                        &mut scoped,
                        out_loops,
                    );
                }
                collect_vectorizable_loops_in_stmts(
                    body,
                    module,
                    regions,
                    region_index,
                    type_aliases,
                    comptime_branches,
                    expr_types,
                    &mut scoped,
                    out_loops,
                );
            }
            Stmt::Foreach {
                parallel,
                var,
                region_expr,
                reductions,
                body,
            } => {
                let mut scoped = var_regions.clone();
                collect_vectorizable_loops_in_stmts(
                    body,
                    module,
                    regions,
                    region_index,
                    type_aliases,
                    comptime_branches,
                    expr_types,
                    &mut scoped,
                    out_loops,
                );

                if !reductions.is_empty() && !parallel {
                    continue;
                }
                let Some(dir_reg) = resolve_foreach_target_region(
                    *region_expr,
                    arena,
                    regions,
                    region_index,
                    type_aliases,
                    expr_types,
                    var_regions,
                ) else {
                    continue;
                };
                if dir_reg.is_append_delta
                    || dir_reg.is_mte
                    || dir_reg.columns.iter().any(|c| c.compress_mode.is_some())
                {
                    continue;
                }
                let cursor_name = arena.text.resolve(*var);
                let mut reduce_accs = BTreeMap::new();
                if *parallel {
                    for r in reductions {
                        reduce_accs.insert(arena.text.resolve(r.acc).to_string(), r.op);
                    }
                }
                let mut local_vars = BTreeSet::new();
                if stmts_are_simd_vectorizable(
                    body,
                    arena,
                    module,
                    type_aliases,
                    comptime_branches,
                    dir_reg,
                    cursor_name,
                    &reduce_accs,
                    &mut local_vars,
                ) {
                    out_loops.insert(sid);
                }
            }
            Stmt::Assign { .. }
            | Stmt::ExprStmt(_)
            | Stmt::Break
            | Stmt::Continue
            | Stmt::Return(_) => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn analyze_reduce_chan_and_simd(
    module: &Module,
    _policy: &DirPolicy,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    const_values: &BTreeMap<String, ConstValue>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    expr_types: &BTreeMap<ExprId, TypeRef>,
    functions: &mut [DirFn],
    diags: &mut DiagnosticBag,
) {
    validate_module_ring_attrs(module, type_aliases, diags);

    // Ensure unused `type Alias = Channel<OwnedId<R>, BadCap>;` declarations are also validated.
    if !diags.has_errors() {
        for ta in &module.type_aliases {
            if let Some((raw_r, raw_cap)) = ta.base_ty.split_channel() {
                let resolved_r = type_aliases
                    .get(raw_r)
                    .map_or(raw_r, |a| a.base_ty.name.as_str());
                if !region_index.contains_key(resolved_r) {
                    diags.error(
                        "DK-E301",
                        "channel",
                        format!(
                            "unknown region `{raw_r}` in `Channel<OwnedId<{raw_r}>, {raw_cap}>`"
                        ),
                        ta.base_ty.span,
                    );
                } else if resolve_valid_channel_cap(raw_cap, const_values).is_none() {
                    diags.error(
                        "DK-E504",
                        "channel",
                        format!(
                            "`Channel<OwnedId<{resolved_r}>, {raw_cap}>` capacity must be a power of two >= 2"
                        ),
                        ta.base_ty.span,
                    );
                }
            }
        }
    }

    for dir_fn in functions.iter_mut() {
        let Some(func) = module.functions.get(dir_fn.ast_index) else {
            continue;
        };
        let FnBody::Block(ref stmts) = func.body else {
            continue;
        };
        let mut var_regions = BTreeMap::new();
        for param in &func.params {
            let unwrapped = unwrap_alias_type_ref(&param.ty, type_aliases);
            if region_index.contains_key(&unwrapped.name) {
                var_regions.insert(param.name.clone(), unwrapped.name);
            }
        }
        let mut vec_loops = BTreeSet::new();
        collect_vectorizable_loops_in_stmts(
            stmts,
            module,
            regions,
            region_index,
            type_aliases,
            comptime_branches,
            expr_types,
            &mut var_regions,
            &mut vec_loops,
        );
        dir_fn.vectorizable_loops = vec_loops;
    }
}

#[cfg(test)]
mod tests {
    use crate::{lower_to_dir, DirModule};
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    fn check_src(src: &str) -> (DirModule, DiagnosticBag) {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        (dir, diags)
    }

    fn assert_ok(src: &str) -> DirModule {
        let (dir, diags) = check_src(src);
        assert!(
            !diags.has_errors(),
            "expected clean DIR lowering, got:\n{}",
            diags.to_human("par_reduce_chan_test.dk")
        );
        dir
    }

    fn assert_err_code(src: &str, code: &str) {
        let (_, diags) = check_src(src);
        assert!(
            diags.items().iter().any(|d| d.code == code),
            "expected diagnostic `{code}`, got:\n{}",
            diags.to_human("par_reduce_chan_test.dk")
        );
    }

    #[test]
    fn r026_reduce_valid_all_six_ops_and_rejected_abuses() {
        let valid = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Test.R026;

region Samples[128] {
    u64 Score;
    f64 Weight;
    u32 Flags;
    bool Active;
}

pub f64 ComputeAll(in Samples s) {
    u64 sum = 0;
    u64 prod = 1;
    u32 maskAnd = 0xFFFF_FFFF;
    u32 maskOr = 0;
    f64 lo = 1000.0;
    f64 hi = -1000.0;
    parallel foreach (var e in s) reduce(sum : +, prod : *, maskAnd : &, maskOr : |, lo : min, hi : max) {
        if (e.Active) {
            sum += e.Score;
            prod = prod * e.Score;
            maskAnd = maskAnd & e.Flags;
            maskOr = e.Flags | maskOr;
            if (e.Weight < lo) {
                lo = e.Weight;
            }
            if (e.Weight > hi) {
                hi = e.Weight;
            }
        }
    }
    return hi - lo + sum.ClampTo<f64>() + prod.ClampTo<f64>() + (maskAnd | maskOr).ProvenTo<f64>();
}
"#;
        let dir = assert_ok(valid);
        let compute_fn = &dir.functions[dir.fn_index["ComputeAll"]];
        assert_eq!(
            compute_fn.vectorizable_loops.len(),
            1,
            "parallel foreach reduce over dense numeric columns must be marked vectorizable"
        );

        // 1. `reduce(...)` on sequential `foreach` -> DK-E504
        assert_err_code(
            r#"
namespace Test.SeqReduce;
region R[64] { u64 V; }
u64 Bad(in R r) {
    u64 s = 0;
    foreach (var e in r) reduce(s : +) { s += e.V; }
    return s;
}
"#,
            "DK-E504",
        );

        // 2. Duplicate accumulator -> DK-E504
        assert_err_code(
            r#"
namespace Test.DupReduce;
region R[64] { u64 V; }
u64 Bad(in R r) {
    u64 s = 0;
    parallel foreach (var e in r) reduce(s : +, s : +) { s += e.V; }
    return s;
}
"#,
            "DK-E504",
        );

        // 3. Bitwise `&` on float accumulator -> DK-E504
        assert_err_code(
            r#"
namespace Test.FloatBitAnd;
region R[64] { f64 V; }
f64 Bad(in R r) {
    f64 s = 0.0;
    parallel foreach (var e in r) reduce(s : &) { s = s + e.V; }
    return s;
}
"#,
            "DK-E504",
        );

        // 4. Arbitrary overwrite `s = e.V;` on `reduce(s : +)` -> DK-E504
        assert_err_code(
            r#"
namespace Test.WrongMutation;
region R[64] { u64 V; }
u64 Bad(in R r) {
    u64 s = 0;
    parallel foreach (var e in r) reduce(s : +) { s = e.V; }
    return s;
}
"#,
            "DK-E504",
        );

        // 5. Undeclared accumulator -> DK-E302
        assert_err_code(
            r#"
namespace Test.MissingAcc;
region R[64] { u64 V; }
void Bad(in R r) {
    parallel foreach (var e in r) reduce(missing : +) { }
}
"#,
            "DK-E302",
        );
    }

    #[test]
    fn r030_channel_capacity_move_and_affine_rules() {
        let valid = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Test.R030;

const u32 Cap = 16;

region Jobs[64] {
    u64 Work;
}

[Ring]
type JobChan = Channel<OwnedId<Jobs>, Cap>;

void Producer(Jobs jobs, JobChan ch) {
    var id = jobs.AcquireOwned();
    ch.Send(move id);
    var id2 = jobs.AcquireOwned();
    if (ch.TrySend(move id2) is some var unsent) {
        jobs.Release(move unsent);
    }
}

void Consumer(Jobs jobs, JobChan ch) {
    if (ch.TryRecv(out var first)) {
        jobs.Release(move first);
    }
    if (ch.TryRecv() is some var second) {
        jobs.Release(move second);
    }
    while (ch.TryRecv(out var next)) {
        jobs.Release(move next);
    }
}

pub u32 Run() {
    using var jobs = Jobs.Init();
    using var ch = Channel<OwnedId<Jobs>, 16>.Init();
    Producer(jobs, ch);
    Consumer(jobs, ch);
    ch.Close();
    Assert(ch.IsClosed);
    return ch.Capacity + ch.Len;
}
"#;
        assert_ok(valid);

        // Non-power-of-two capacity -> DK-E504
        assert_err_code(
            r#"
namespace Test.BadChanCap;
region Jobs[16] { u32 V; }
void Bad() {
    using var ch = Channel<OwnedId<Jobs>, 6>.Init();
}
"#,
            "DK-E504",
        );

        // Capacity < 2 -> DK-E504
        assert_err_code(
            r#"
namespace Test.CapOne;
region Jobs[16] { u32 V; }
void Bad() {
    using var ch = Channel<OwnedId<Jobs>, 1>.Init();
}
"#,
            "DK-E504",
        );

        // Missing `move` on `Send` -> DK-E504
        assert_err_code(
            r#"
namespace Test.NoMoveSend;
region Jobs[16] { u32 V; }
void Bad() {
    using var jobs = Jobs.Init();
    using var ch = Channel<OwnedId<Jobs>, 4>.Init();
    var id = jobs.AcquireOwned();
    ch.Send(id);
}
"#,
            "DK-E504",
        );

        // Discarded `TrySend(move id)` without handling `some(unsent)` -> DK-E316
        assert_err_code(
            r#"
namespace Test.LeakTrySend;
region Jobs[16] { u32 V; }
void Bad() {
    using var jobs = Jobs.Init();
    using var ch = Channel<OwnedId<Jobs>, 4>.Init();
    var id = jobs.AcquireOwned();
    ch.TrySend(move id);
}
"#,
            "DK-E316",
        );

        // Leaked `TryRecv(out var id)` in `then` branch -> DK-E316
        assert_err_code(
            r#"
namespace Test.LeakTryRecvOut;
region Jobs[16] { u32 V; }
void Bad(Channel<OwnedId<Jobs>, 4> ch) {
    if (ch.TryRecv(out var id)) {
        u32 s = id.Slot;
    }
}
"#,
            "DK-E316",
        );

        // `[Ring]` on non-Channel region -> DK-E504
        assert_err_code(
            r#"
namespace Test.BadRingAttr;
[Ring]
region Jobs[16] { u32 V; }
"#,
            "DK-E504",
        );
    }

    #[test]
    fn r031_vectorizable_loops_classification() {
        let src = r#"
namespace Test.R031;

region VecNodes[256] {
    f32 Pos;
    f32 Vel;
    [Tmr] u32 Health;
}

region CompressedNodes[256] {
    [Compressed] u32 Data;
}

pub void GoodSimd(VecNodes v, f32 dt) {
    foreach (var e in v) {
        e.Pos += e.Vel * dt;
    }
    parallel foreach (var e in v) {
        e.Health = e.Health + 1;
    }
}

pub void NonSimdCallsAndCompressed(VecNodes v, CompressedNodes c) {
    foreach (var e in v) {
        Print(e.Pos);
    }
    foreach (var x in c) {
        u32 d = x.Data;
    }
}
"#;
        let dir = assert_ok(src);
        let good_fn = &dir.functions[dir.fn_index["GoodSimd"]];
        assert_eq!(good_fn.vectorizable_loops.len(), 2);
        let non_simd_fn = &dir.functions[dir.fn_index["NonSimdCallsAndCompressed"]];
        assert!(non_simd_fn.vectorizable_loops.is_empty());
    }

    #[test]
    fn r026_rejects_nested_loop_outer_writes_struct_field_writes_and_chunk_targets() {
        // 1. Nested `while` mutating outer non-accumulator variable -> DK-E504
        assert_err_code(
            r#"
namespace Test.NestedLoopOuterWrite;
region R[64] { u64 V; }
u64 Bad(in R r) {
    u64 sum = 0;
    u64 leaked = 0;
    parallel foreach (var e in r) reduce(sum : +) {
        u32 i = 0;
        while (i < 2) {
            leaked += e.V;
            i += 1;
        }
        sum += e.V;
    }
    return sum + leaked;
}
"#,
            "DK-E504",
        );

        // 2. Nested `while` with `return` inside `reduce(...)` -> DK-E504
        assert_err_code(
            r#"
namespace Test.NestedLoopReturn;
region R[64] { u64 V; }
u64 Bad(in R r) {
    u64 sum = 0;
    parallel foreach (var e in r) reduce(sum : +) {
        u32 i = 0;
        while (i < 2) {
            return sum;
        }
        sum += e.V;
    }
    return sum;
}
"#,
            "DK-E504",
        );

        // 3. Nested `while` with loop-local `break` is allowed
        assert_ok(
            r#"
namespace Test.NestedLoopLocalBreak;
region R[64] { u64 V; }
u64 Good(in R r) {
    u64 sum = 0;
    parallel foreach (var e in r) reduce(sum : +) {
        u32 i = 0;
        while (i < 4) {
            if (i == 2) {
                break;
            }
            i += 1;
        }
        sum += e.V;
    }
    return sum;
}
"#,
        );

        // 4. Outer struct field mutation `box.X = e.V;` -> DK-E504
        assert_err_code(
            r#"
namespace Test.OuterStructFieldWrite;
struct BoxVal { u64 X; }
region R[64] { u64 V; }
u64 Bad(in R r) {
    u64 sum = 0;
    var b = BoxVal { X = 0 };
    parallel foreach (var e in r) reduce(sum : +) {
        b.X = e.V;
        sum += e.V;
    }
    return sum + b.X;
}
"#,
            "DK-E504",
        );

        // 5. `reduce(...)` on `SliceBuilder<R>` target -> DK-E504
        assert_err_code(
            r#"
namespace Test.SliceBuilderReduce;
region R[64] { u64 V; }
u64 Bad(in SliceBuilder<R> sb) {
    u64 sum = 0;
    parallel foreach (var id in sb) reduce(sum : +) {
        sum += id.Slot.ProvenTo<u64>();
    }
    return sum;
}
"#,
            "DK-E504",
        );

        // 6. User-defined `Abs` function must NOT be treated as SIMD-safe builtin
        let shadowed = assert_ok(
            r#"
namespace Test.ShadowedBuiltinSimd;
region R[64] { f32 X; }
f32 Abs(f32 v) { return v; }
void Kernel(R r) {
    foreach (var e in r) {
        e.X = Abs(e.X);
    }
}
"#,
        );
        let kfn = &shadowed.functions[shadowed.fn_index["Kernel"]];
        assert!(kfn.vectorizable_loops.is_empty());
    }
}
