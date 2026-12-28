#![forbid(unsafe_code)]

//! P2.9 Shard E (`dekker-dir`):
//! - `F22` CRDT `[Replicated]` Regions, `lattice(...)` Columns, `lattice` Join Functions & `Merge`
//! - `U8` Static Performance Linter (`dekker0 check --perf`)

use std::collections::{BTreeMap, BTreeSet};

use crate::check::{Checker, FnCtx, Ty};
use crate::refinement::{unwrap_alias_type_ref, ResolvedTypeAlias};
use crate::{
    extract_capabilities, has_attr, ColumnAccess, ColumnEffect, DirColumn, DirFn, DirModule,
    DirPolicy, DirRegion,
};
use dekker_front::ast::{
    AstArena, Expr, ExprId, FnBody, FnDecl, InterpPart, LambdaBody, Module, ParamMode,
    RegionMember, Stmt, StmtId, SwitchPattern, TypeRef,
};
use dekker_front::diag::{DiagnosticBag, Span};

const IMPURE_BUILTINS: &[&str] = &[
    "Print",
    "PrintStr",
    "PrintU64",
    "PrintI64",
    "PrintF32",
    "FsReadFile",
    "FsWriteFile",
    "FsWriteArena",
    "CliArgCount",
    "CliArgAt",
];

const IMPURE_REGION_METHODS: &[&str] = &[
    "Init",
    "Spawn",
    "TrySpawn",
    "SpawnDefault",
    "TrySpawnDefault",
    "AcquireOwned",
    "TryAcquireOwned",
    "Intern",
    "TryIntern",
    "Destroy",
    "Release",
    "Drop",
    "Merge",
    "MergeFrom",
    "FlipFrame",
    "Compact",
    "PageFlip",
    "PageFlipSwap",
    "SweepOrphans",
    "Rollback",
    "Freeze",
    "AdvancePhase",
    "Reclaim",
    "FreezeBase",
    "FlushDeltas",
    "DiscardDeltas",
    "Sync",
    "Commit",
    "MigrateTo",
    "Send",
    "TrySend",
    "Recv",
    "TryRecv",
    "Close",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScalarLatTy {
    Bool,
    Int { signed: bool, bits: u8 },
}

impl ScalarLatTy {
    fn to_checker_ty(self) -> Ty {
        match self {
            Self::Bool => Ty::Bool,
            Self::Int { signed, bits } => Ty::Int { signed, bits },
        }
    }

    fn is_unsigned_int(self) -> bool {
        matches!(self, Self::Int { signed: false, .. })
    }

    fn is_any_int(self) -> bool {
        matches!(self, Self::Int { .. })
    }
}

fn scalar_lat_ty_of_type_ref(
    ty: &TypeRef,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> Option<ScalarLatTy> {
    let base = unwrap_alias_type_ref(ty, type_aliases);
    if base.optional || base.error_ty.is_some() || base.unit.is_some() {
        return None;
    }
    match base.name.as_str() {
        "bool" => Some(ScalarLatTy::Bool),
        "u8" | "byte" => Some(ScalarLatTy::Int {
            signed: false,
            bits: 8,
        }),
        "u16" => Some(ScalarLatTy::Int {
            signed: false,
            bits: 16,
        }),
        "u32" => Some(ScalarLatTy::Int {
            signed: false,
            bits: 32,
        }),
        "u64" => Some(ScalarLatTy::Int {
            signed: false,
            bits: 64,
        }),
        "i8" => Some(ScalarLatTy::Int {
            signed: true,
            bits: 8,
        }),
        "i16" => Some(ScalarLatTy::Int {
            signed: true,
            bits: 16,
        }),
        "i32" => Some(ScalarLatTy::Int {
            signed: true,
            bits: 32,
        }),
        "i64" => Some(ScalarLatTy::Int {
            signed: true,
            bits: 64,
        }),
        _ => None,
    }
}

fn validate_lattice_decl_sig(
    lat: &FnDecl,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> Result<ScalarLatTy, (String, Span)> {
    if !lat.type_params.is_empty() || !lat.generic_params.is_empty() {
        return Err((
            format!(
                "`lattice` join function `{}` cannot declare generic parameters",
                lat.name
            ),
            lat.span,
        ));
    }
    if !extract_capabilities(&lat.attrs).is_empty() || has_attr(&lat.attrs, "Extern") {
        return Err((
            format!(
                "`lattice` join function `{}` must be pure and cannot declare capabilities or `[Extern]`",
                lat.name
            ),
            lat.span,
        ));
    }
    if !lat.effects.is_empty() {
        return Err((
            format!(
                "`lattice` join function `{}` must be a pure value function and cannot declare region effect clauses",
                lat.name
            ),
            lat.effects[0].span,
        ));
    }
    if lat.params.len() != 2 {
        return Err((
            format!(
                "`lattice` join function `{}` must take exactly 2 scalar parameters `(T a, T b)`, found {}",
                lat.name,
                lat.params.len()
            ),
            lat.span,
        ));
    }
    for p in &lat.params {
        if !matches!(p.mode, ParamMode::Default | ParamMode::In) {
            return Err((
                format!(
                    "parameter `{}` of `lattice` function `{}` must be passed by value (found `{}`)",
                    p.name,
                    lat.name,
                    p.mode.as_prefix().trim()
                ),
                p.span,
            ));
        }
    }
    let Some(ret_scalar) = scalar_lat_ty_of_type_ref(&lat.ret_ty, type_aliases) else {
        return Err((
            format!(
                "`lattice` join function `{}` return type `{}` must be a pointer-free scalar integer or `bool` (`u8`..`u64`, `i8`..`i64`, `bool`)",
                lat.name,
                lat.ret_ty.format_dekker()
            ),
            lat.ret_ty.span,
        ));
    };
    let Some(p0_scalar) = scalar_lat_ty_of_type_ref(&lat.params[0].ty, type_aliases) else {
        return Err((
            format!(
                "parameter `{}` of `lattice` function `{}` has non-scalar type `{}`; expected pointer-free integer or `bool`",
                lat.params[0].name,
                lat.name,
                lat.params[0].ty.format_dekker()
            ),
            lat.params[0].span,
        ));
    };
    let Some(p1_scalar) = scalar_lat_ty_of_type_ref(&lat.params[1].ty, type_aliases) else {
        return Err((
            format!(
                "parameter `{}` of `lattice` function `{}` has non-scalar type `{}`; expected pointer-free integer or `bool`",
                lat.params[1].name,
                lat.name,
                lat.params[1].ty.format_dekker()
            ),
            lat.params[1].span,
        ));
    };
    if p0_scalar != ret_scalar || p1_scalar != ret_scalar {
        return Err((
            format!(
                "`lattice` join function `{}` parameters (`{}`, `{}`) and return type (`{}`) must all have the exact same scalar type `T`",
                lat.name,
                lat.params[0].ty.format_dekker(),
                lat.params[1].ty.format_dekker(),
                lat.ret_ty.format_dekker()
            ),
            lat.span,
        ));
    }
    Ok(ret_scalar)
}

fn extract_ident_var(module: &Module, mut expr: ExprId) -> Option<String> {
    while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) = module.arena.expr(expr)
    {
        expr = *inner;
    }
    if let Expr::Ident(sym) = module.arena.expr(expr) {
        Some(module.arena.text.resolve(*sym).to_string())
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn check_merge_call_operands(
    checker: &mut Checker<'_>,
    ctx: &FnCtx<'_>,
    dst_expr: ExprId,
    region: &str,
    src_expr: ExprId,
    src_ty: &Ty,
    label: &str,
    span: Span,
) {
    let is_replicated = checker
        .module
        .regions
        .iter()
        .any(|r| r.name == region && has_attr(&r.attrs, "Replicated"));
    if !is_replicated {
        checker.err_fix(
            "DK-E325",
            format!("cannot call `{label}`: region `{region}` is not marked `[Replicated]`"),
            span,
            format!(
                "mark `region {region}` with `[Replicated]` and declare `lattice(...)` merge specs on its columns"
            ),
            format!("[Replicated]\nregion {region}[...] {{ ... }}"),
        );
    }

    if let Some(recv_var) = extract_ident_var(checker.module, dst_expr) {
        if let Some(local) = checker.lookup(ctx, &recv_var) {
            if !local.mutable_region || matches!(local.mode, ParamMode::In) {
                checker.err_fix(
                    "DK-E306",
                    format!("cannot call `{label}` on read-only `in` region `{recv_var}`"),
                    span,
                    format!(
                        "remove `in` from parameter `{recv_var}` so `{label}` can update destination slots"
                    ),
                    format!("{region} {recv_var}"),
                );
            }
        }
        if ctx.active_foreach_regions.iter().any(|r| r == &recv_var) {
            checker.err_fix(
                "DK-E306",
                format!("cannot call `{label}` on `{recv_var}` while iterating over `{recv_var}`"),
                span,
                "perform `.Merge(...)` outside the `foreach` loop over the destination region",
                format!("{recv_var}.Merge(other);"),
            );
        }
    }

    match src_ty {
        Ty::Region(other_reg) if other_reg == region => {}
        Ty::Unknown => {}
        _ => {
            checker.err_fix(
                "DK-E303",
                format!(
                    "source argument of `{label}` expects `{region}`, found `{}`",
                    src_ty.display()
                ),
                checker.module.arena.expr_span(src_expr),
                format!(
                    "`{label}` requires a source region of the exact same `[Replicated]` region type `{region}`"
                ),
                format!("dst.Merge(other{region})"),
            );
        }
    }

    if let (Some(dst_var), Some(src_var)) = (
        extract_ident_var(checker.module, dst_expr),
        extract_ident_var(checker.module, src_expr),
    ) {
        if dst_var == src_var {
            checker.err_fix(
                "DK-E502",
                format!(
                    "mutable region aliasing in call to `{label}`: cannot merge `{dst_var}` into itself"
                ),
                checker.module.arena.expr_span(src_expr),
                "pass a distinct source `[Replicated]` region variable to `.Merge(...)`",
                format!("{dst_var}.Merge(other)"),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn try_check_builtin_call(
    checker: &mut Checker<'_>,
    ctx: &mut FnCtx<'_>,
    call_expr_id: ExprId,
    callee_name: &str,
    args: &[ExprId],
    _expected: Option<&Ty>,
    span: Span,
) -> Option<Ty> {
    if let Some(lat) = checker
        .module
        .lattices
        .iter()
        .find(|l| l.name == callee_name)
        .cloned()
    {
        if args.len() != lat.params.len() {
            checker.err_fix(
                "DK-E304",
                format!(
                    "lattice function `{}` expects {} arguments, found {}",
                    lat.name,
                    lat.params.len(),
                    args.len()
                ),
                span,
                format!("pass {} arguments to `{}`", lat.params.len(), lat.name),
                format!("{}(a, b)", lat.name),
            );
            let ret_ty = scalar_lat_ty_of_type_ref(&lat.ret_ty, &checker.type_aliases)
                .map_or(Ty::Unknown, ScalarLatTy::to_checker_ty);
            checker.record_expr_type(call_expr_id, &ret_ty);
            return Some(ret_ty);
        }
        for (idx, &arg_id) in args.iter().enumerate() {
            let param_ty = scalar_lat_ty_of_type_ref(&lat.params[idx].ty, &checker.type_aliases)
                .map(ScalarLatTy::to_checker_ty);
            let found = checker.check_expr_expected(ctx, arg_id, param_ty.as_ref());
            if let Some(exp) = &param_ty {
                let ok = found == *exp
                    || matches!(found, Ty::Unknown)
                    || (matches!(exp, Ty::Int { .. }) && matches!(found, Ty::IntLit));
                if !ok {
                    checker.err(
                        "DK-E303",
                        format!(
                            "argument {} of `{}` expects `{}`, found `{}`",
                            idx + 1,
                            lat.name,
                            exp.display(),
                            found.display()
                        ),
                        checker.module.arena.expr_span(arg_id),
                    );
                }
            }
        }
        let ret_ty = scalar_lat_ty_of_type_ref(&lat.ret_ty, &checker.type_aliases)
            .map_or(Ty::Unknown, ScalarLatTy::to_checker_ty);
        checker.record_expr_type(call_expr_id, &ret_ty);
        return Some(ret_ty);
    }

    if callee_name == "Merge" {
        let arg_tys: Vec<Ty> = args.iter().map(|&a| checker.check_expr(ctx, a)).collect();
        if args.len() != 2 {
            checker.err_fix(
                "DK-E304",
                format!(
                    "builtin `Merge` expects 2 arguments `(dst, src)`, found {}",
                    args.len()
                ),
                span,
                "prefer `dst.Merge(src)` or pass `(dst, src)` of the same `[Replicated]` region",
                "dst.Merge(src)",
            );
            checker.record_expr_type(call_expr_id, &Ty::Void);
            return Some(Ty::Void);
        }
        match &arg_tys[0] {
            Ty::Region(dst_reg) => {
                check_merge_call_operands(
                    checker,
                    ctx,
                    args[0],
                    dst_reg,
                    args[1],
                    &arg_tys[1],
                    "Merge",
                    span,
                );
            }
            Ty::Unknown => {}
            other => {
                checker.err_fix(
                    "DK-E303",
                    format!(
                        "argument 1 of `Merge` expects a `[Replicated]` region, found `{}`",
                        other.display()
                    ),
                    checker.module.arena.expr_span(args[0]),
                    "pass a mutable `[Replicated]` region as the destination of `Merge`",
                    "dst.Merge(src)",
                );
            }
        }
        checker.record_expr_type(call_expr_id, &Ty::Void);
        return Some(Ty::Void);
    }

    None
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn try_check_region_method(
    checker: &mut Checker<'_>,
    ctx: &mut FnCtx<'_>,
    base: ExprId,
    _recv: &Ty,
    region: &str,
    method: &str,
    args: &[(ExprId, Ty)],
    span: Span,
) -> Option<Ty> {
    if !matches!(method, "Merge" | "MergeFrom") {
        return None;
    }

    let label = format!("{region}.{method}");
    if args.len() != 1 {
        checker.err_fix(
            "DK-E304",
            format!("`{label}` expects 1 argument, found {}", args.len()),
            span,
            format!("pass a single source `{region}` region to `{label}(other)`"),
            "dst.Merge(src)",
        );
        return Some(Ty::Void);
    }

    let (arg_expr, arg_ty) = &args[0];
    check_merge_call_operands(checker, ctx, base, region, *arg_expr, arg_ty, &label, span);
    Some(Ty::Void)
}

fn fn_has_non_value_params_or_caps(
    func: &FnDecl,
    region_names: &BTreeSet<String>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> bool {
    if !extract_capabilities(&func.attrs).is_empty()
        || has_attr(&func.attrs, "Extern")
        || !func.effects.is_empty()
    {
        return true;
    }
    for p in &func.params {
        if !matches!(p.mode, ParamMode::Default | ParamMode::In) {
            return true;
        }
        let base = unwrap_alias_type_ref(&p.ty, type_aliases);
        if region_names.contains(&base.name)
            || matches!(
                base.name.as_str(),
                "Text"
                    | "Arena"
                    | "Channel"
                    | "ChunkPool"
                    | "SliceBuilder"
                    | "OwnedRegion"
                    | "Span"
            )
        {
            return true;
        }
    }
    false
}

fn unwrap_grouped(arena: &AstArena, mut eid: ExprId) -> ExprId {
    while let Expr::Grouped(inner) = arena.expr(eid) {
        eid = *inner;
    }
    eid
}

fn find_direct_impurity_in_stmts(
    stmts: &[StmtId],
    module: &Module,
    comptime_branches: &BTreeMap<StmtId, bool>,
    region_names: &BTreeSet<String>,
    pipeline_names: &BTreeSet<String>,
    callee_edges: &mut BTreeSet<String>,
) -> Option<(String, Span)> {
    let arena = &module.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        let span = arena.stmt_span(sid);
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => {
                if let Some(hit) = find_direct_impurity_in_expr(
                    *init,
                    module,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
            }
            Stmt::Assign { target, value, .. } => {
                if !matches!(arena.expr(unwrap_grouped(arena, *target)), Expr::Ident(_)) {
                    return Some((
                        "impure field or column mutation is forbidden inside a `lattice` join function".to_string(),
                        arena.expr_span(*target),
                    ));
                }
                if let Some(hit) = find_direct_impurity_in_expr(
                    *value,
                    module,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                if let Some(hit) = find_direct_impurity_in_expr(
                    *e,
                    module,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let branch = if comptime_branches.get(&sid).copied().unwrap_or(false) {
                        then_body
                    } else {
                        else_body
                    };
                    if let Some(hit) = find_direct_impurity_in_stmts(
                        branch,
                        module,
                        comptime_branches,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    ) {
                        return Some(hit);
                    }
                } else {
                    if let Some(hit) = find_direct_impurity_in_expr(
                        *cond,
                        module,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    ) {
                        return Some(hit);
                    }
                    if let Some(hit) = find_direct_impurity_in_stmts(
                        then_body,
                        module,
                        comptime_branches,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    ) {
                        return Some(hit);
                    }
                    if let Some(hit) = find_direct_impurity_in_stmts(
                        else_body,
                        module,
                        comptime_branches,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    ) {
                        return Some(hit);
                    }
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                if let Some(hit) = find_direct_impurity_in_expr(
                    *scrutinee,
                    module,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
                for arm in arms {
                    if let SwitchPattern::Expr(pat) = arm.pattern {
                        if let Some(hit) = find_direct_impurity_in_expr(
                            pat,
                            module,
                            region_names,
                            pipeline_names,
                            callee_edges,
                        ) {
                            return Some(hit);
                        }
                    }
                    if let Some(hit) = find_direct_impurity_in_stmts(
                        &arm.body,
                        module,
                        comptime_branches,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    ) {
                        return Some(hit);
                    }
                }
            }
            Stmt::While { cond, body } => {
                if let Some(hit) = find_direct_impurity_in_expr(
                    *cond,
                    module,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
                if let Some(hit) = find_direct_impurity_in_stmts(
                    body,
                    module,
                    comptime_branches,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    if let Some(hit) = find_direct_impurity_in_stmts(
                        &[*i],
                        module,
                        comptime_branches,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    ) {
                        return Some(hit);
                    }
                }
                if let Some(c) = cond {
                    if let Some(hit) = find_direct_impurity_in_expr(
                        *c,
                        module,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    ) {
                        return Some(hit);
                    }
                }
                if let Some(s) = step {
                    if let Some(hit) = find_direct_impurity_in_stmts(
                        &[*s],
                        module,
                        comptime_branches,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    ) {
                        return Some(hit);
                    }
                }
                if let Some(hit) = find_direct_impurity_in_stmts(
                    body,
                    module,
                    comptime_branches,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                if let Some(hit) = find_direct_impurity_in_expr(
                    *start,
                    module,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
                if let Some(hit) = find_direct_impurity_in_expr(
                    *end,
                    module,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
                if let Some(hit) = find_direct_impurity_in_stmts(
                    body,
                    module,
                    comptime_branches,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
            }
            Stmt::Defer { body } => {
                if let Some(hit) = find_direct_impurity_in_stmts(
                    body,
                    module,
                    comptime_branches,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
            }
            Stmt::With { .. }
            | Stmt::Parallel(_)
            | Stmt::Foreach { .. }
            | Stmt::Snapshot { .. } => {
                return Some((
                    "region traversal, `parallel`, and `snapshot` statements are forbidden inside a pure `lattice` join function".to_string(),
                    span,
                ));
            }
            Stmt::GhostBlock(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
    None
}

fn find_direct_impurity_in_expr(
    expr_id: ExprId,
    module: &Module,
    region_names: &BTreeSet<String>,
    pipeline_names: &BTreeSet<String>,
    callee_edges: &mut BTreeSet<String>,
) -> Option<(String, Span)> {
    let arena = &module.arena;
    let span = arena.expr_span(expr_id);
    match arena.expr(expr_id) {
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::Ident(_)
        | Expr::GenericInst { .. } => None,
        Expr::InterpStr(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    if let Some(hit) = find_direct_impurity_in_expr(
                        *e,
                        module,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    ) {
                        return Some(hit);
                    }
                }
            }
            None
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Grouped(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        }
        | Expr::ErrVal(base) => {
            find_direct_impurity_in_expr(*base, module, region_names, pipeline_names, callee_edges)
        }
        Expr::OkVal(Some(base)) => {
            find_direct_impurity_in_expr(*base, module, region_names, pipeline_names, callee_edges)
        }
        Expr::OkVal(None) => None,
        Expr::OutVar(_) => Some((
            "`out` arguments are forbidden inside a pure `lattice` join function".to_string(),
            span,
        )),
        Expr::BitIndex { base, bit } => {
            find_direct_impurity_in_expr(*base, module, region_names, pipeline_names, callee_edges)
                .or_else(|| {
                    find_direct_impurity_in_expr(
                        *bit,
                        module,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    )
                })
        }
        Expr::BitSlice { base, hi, lo } => {
            find_direct_impurity_in_expr(*base, module, region_names, pipeline_names, callee_edges)
                .or_else(|| {
                    find_direct_impurity_in_expr(
                        *hi,
                        module,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    )
                })
                .or_else(|| {
                    find_direct_impurity_in_expr(
                        *lo,
                        module,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    )
                })
        }
        Expr::Binary { lhs, rhs, .. } => {
            find_direct_impurity_in_expr(*lhs, module, region_names, pipeline_names, callee_edges)
                .or_else(|| {
                    find_direct_impurity_in_expr(
                        *rhs,
                        module,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    )
                })
        }
        Expr::Call { callee, args } => {
            let cu = unwrap_grouped(arena, *callee);
            match arena.expr(cu) {
                Expr::Ident(sym) => {
                    let name = arena.text.resolve(*sym);
                    if IMPURE_BUILTINS.contains(&name) || name == "Merge" {
                        return Some((
                            format!(
                                "impure builtin call `{name}(...)` is forbidden inside a pure `lattice` join function"
                            ),
                            span,
                        ));
                    }
                    if pipeline_names.contains(name) {
                        return Some((
                            format!(
                                "pipeline call `{name}(...)` is forbidden inside a pure `lattice` join function"
                            ),
                            span,
                        ));
                    }
                    callee_edges.insert(name.to_string());
                }
                Expr::Field { base, field } => {
                    let method = arena.text.resolve(*field);
                    let bu = unwrap_grouped(arena, *base);
                    if let Expr::Ident(bsym) = arena.expr(bu) {
                        let bname = arena.text.resolve(*bsym);
                        if region_names.contains(bname)
                            || matches!(
                                bname,
                                "Text" | "Arena" | "Channel" | "ChunkPool" | "SliceBuilder"
                            )
                        {
                            return Some((
                                format!(
                                    "impure resource/region call `{bname}.{method}(...)` is forbidden inside a pure `lattice` join function"
                                ),
                                span,
                            ));
                        }
                    }
                    if IMPURE_REGION_METHODS.contains(&method) {
                        return Some((
                            format!(
                                "impure method call `.{method}(...)` is forbidden inside a pure `lattice` join function"
                            ),
                            span,
                        ));
                    }
                    if let Some(hit) = find_direct_impurity_in_expr(
                        *base,
                        module,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    ) {
                        return Some(hit);
                    }
                }
                _ => {
                    if let Some(hit) = find_direct_impurity_in_expr(
                        *callee,
                        module,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    ) {
                        return Some(hit);
                    }
                }
            }
            for &arg in args {
                if let Some(hit) = find_direct_impurity_in_expr(
                    arg,
                    module,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
            }
            None
        }
        Expr::StructLit { fields, .. } => {
            for &(_, val) in fields {
                if let Some(hit) = find_direct_impurity_in_expr(
                    val,
                    module,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
            }
            None
        }
        Expr::Switch { scrutinee, arms } => {
            if let Some(hit) = find_direct_impurity_in_expr(
                *scrutinee,
                module,
                region_names,
                pipeline_names,
                callee_edges,
            ) {
                return Some(hit);
            }
            for arm in arms {
                if let SwitchPattern::Expr(pat) = arm.pattern {
                    if let Some(hit) = find_direct_impurity_in_expr(
                        pat,
                        module,
                        region_names,
                        pipeline_names,
                        callee_edges,
                    ) {
                        return Some(hit);
                    }
                }
                if let Some(hit) = find_direct_impurity_in_expr(
                    arm.value,
                    module,
                    region_names,
                    pipeline_names,
                    callee_edges,
                ) {
                    return Some(hit);
                }
            }
            None
        }
        Expr::Query { .. } => Some((
            "region `query(...)` expressions are forbidden inside a pure `lattice` join function"
                .to_string(),
            span,
        )),
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(e) => {
                find_direct_impurity_in_expr(*e, module, region_names, pipeline_names, callee_edges)
            }
            LambdaBody::Block(_) => Some((
                "block lambdas are forbidden inside a pure `lattice` join function".to_string(),
                span,
            )),
        },
    }
}

pub(crate) fn check_lattices_in_typechecker(checker: &mut Checker<'_>) {
    let module = checker.module;
    if module.lattices.is_empty() {
        return;
    }

    let region_names: BTreeSet<String> = module.regions.iter().map(|r| r.name.clone()).collect();
    let pipeline_names: BTreeSet<String> =
        module.pipelines.iter().map(|p| p.name.clone()).collect();

    let mut impure_fns: BTreeSet<String> = BTreeSet::new();
    let mut fn_edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for func in &module.functions {
        if fn_has_non_value_params_or_caps(func, &region_names, &checker.type_aliases) {
            impure_fns.insert(func.name.clone());
            continue;
        }
        if let FnBody::Block(stmts) = &func.body {
            let mut edges = BTreeSet::new();
            if find_direct_impurity_in_stmts(
                stmts,
                module,
                &checker.comptime_branches,
                &region_names,
                &pipeline_names,
                &mut edges,
            )
            .is_some()
            {
                impure_fns.insert(func.name.clone());
            } else {
                fn_edges.insert(func.name.clone(), edges);
            }
        }
    }
    loop {
        let mut changed = false;
        for (fname, edges) in &fn_edges {
            if !impure_fns.contains(fname) && edges.iter().any(|c| impure_fns.contains(c)) {
                impure_fns.insert(fname.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let lattices = module.lattices.clone();
    for lat in &lattices {
        if let Err((msg, sp)) = validate_lattice_decl_sig(lat, &checker.type_aliases) {
            checker.err_fix(
                "DK-E325",
                msg,
                sp,
                "declare a pure binary join function `lattice T Join(T a, T b)` over a scalar integer or `bool` type `T`",
                format!(
                    "lattice u64 {}(u64 a, u64 b) {{ if (a >= b) {{ return a; }} return b; }}",
                    lat.name
                ),
            );
        }
        if let FnBody::Block(stmts) = &lat.body {
            let mut edges = BTreeSet::new();
            if let Some((msg, sp)) = find_direct_impurity_in_stmts(
                stmts,
                module,
                &checker.comptime_branches,
                &region_names,
                &pipeline_names,
                &mut edges,
            ) {
                checker.err_fix(
                    "DK-E325",
                    format!("in `lattice` function `{}`: {msg}", lat.name),
                    sp,
                    "`lattice` join functions must be pure, deterministic value operations free of I/O, capabilities, and region mutations",
                    "return a >= b ? ... /* pure scalar join expression */",
                );
            } else if let Some(bad_callee) = edges.iter().find(|c| impure_fns.contains(*c)) {
                checker.err_fix(
                    "DK-E325",
                    format!(
                        "`lattice` function `{}` calls impure or capability/region-bearing function `{bad_callee}`",
                        lat.name
                    ),
                    lat.span,
                    "only call pure scalar helper functions inside a `lattice` join function",
                    format!(
                        "lattice {} {}({} a, {} b) {{ ... }}",
                        lat.ret_ty.format_dekker(),
                        lat.name,
                        lat.ret_ty.format_dekker(),
                        lat.ret_ty.format_dekker()
                    ),
                );
            }
        }
    }
}

fn type_contains_pointer_or_str(
    ty: &TypeRef,
    module: &Module,
    struct_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    visited: &mut BTreeSet<String>,
) -> bool {
    let base = unwrap_alias_type_ref(ty, type_aliases);
    if let Some(err_ty) = &base.error_ty {
        if type_contains_pointer_or_str(err_ty, module, struct_index, type_aliases, visited) {
            return true;
        }
    }
    if matches!(
        base.name.as_str(),
        "str"
            | "Text"
            | "Arena"
            | "Span"
            | "ReadOnlySpan"
            | "fn"
            | "Channel"
            | "ChunkPool"
            | "SliceBuilder"
            | "OwnedRegion"
    ) {
        return true;
    }
    if let Some(&s_idx) = struct_index.get(&base.name) {
        if visited.insert(base.name.clone()) {
            let hit = module.structs[s_idx].fields.iter().any(|f| {
                type_contains_pointer_or_str(&f.ty, module, struct_index, type_aliases, visited)
            });
            visited.remove(&base.name);
            return hit;
        }
    }
    false
}

fn find_region_col_span(module: &Module, region_name: &str, col: &DirColumn) -> Span {
    if let Some(reg_decl) = module.regions.iter().find(|r| r.name == region_name) {
        for mem in &reg_decl.members {
            if let RegionMember::Column(c) = mem {
                if c.name == col.name {
                    return c.span;
                }
            }
        }
        for case in &reg_decl.cases {
            for mem in &case.members {
                if let RegionMember::Column(c) = mem {
                    if c.name == col.name {
                        return c.span;
                    }
                }
            }
        }
    }
    if let Some(schema_name) = &col.from_schema {
        if let Some(schema) = module.columns.iter().find(|s| &s.name == schema_name) {
            if let Some(c) = schema.columns.iter().find(|c| c.name == col.name) {
                return c.span;
            }
        }
    }
    col.ty.span
}

fn emit_crdt_err(
    diags: &mut DiagnosticBag,
    message: impl Into<String>,
    span: Span,
    hint: impl Into<String>,
    repair: impl Into<String>,
) {
    diags.error_with_repair("DK-E325", "crdt", message, span, hint, repair);
}

#[allow(clippy::too_many_arguments)]
pub fn validate_crdt_regions_and_merges(
    module: &Module,
    policy: &DirPolicy,
    regions: &mut [DirRegion],
    region_index: &BTreeMap<String, usize>,
    struct_index: &BTreeMap<String, usize>,
    enum_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    expr_types: &BTreeMap<ExprId, TypeRef>,
    functions: &mut [DirFn],
    diags: &mut DiagnosticBag,
) {
    let mut local_impls = BTreeMap::new();
    validate_crdt_regions_and_merges_with_impls(
        module,
        policy,
        regions,
        region_index,
        struct_index,
        enum_index,
        type_aliases,
        comptime_branches,
        expr_types,
        functions,
        &mut local_impls,
        diags,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn validate_crdt_regions_and_merges_with_impls(
    module: &Module,
    _policy: &DirPolicy,
    regions: &mut [DirRegion],
    region_index: &BTreeMap<String, usize>,
    struct_index: &BTreeMap<String, usize>,
    enum_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    _expr_types: &BTreeMap<ExprId, TypeRef>,
    functions: &mut [DirFn],
    impl_method_effects: &mut BTreeMap<String, BTreeSet<ColumnEffect>>,
    diags: &mut DiagnosticBag,
) {
    for reg_decl in &module.regions {
        if has_attr(&reg_decl.attrs, "Replicated") {
            if let Some(&r_idx) = region_index.get(&reg_decl.name) {
                regions[r_idx].is_replicated = true;
            }
        }
    }

    let mut valid_custom_lattices: BTreeMap<String, ScalarLatTy> = BTreeMap::new();
    for lat in &module.lattices {
        if let Ok(scalar_ty) = validate_lattice_decl_sig(lat, type_aliases) {
            valid_custom_lattices.insert(lat.name.clone(), scalar_ty);
        }
    }

    for region in regions.iter() {
        if !region.is_replicated {
            for col in &region.columns {
                if let Some(spec) = &col.lattice_spec {
                    emit_crdt_err(
                        diags,
                        format!(
                            "`lattice({})` column `{}.{}` is only permitted inside a `[Replicated]` region",
                            spec.kind, region.name, col.name
                        ),
                        spec.span,
                        format!(
                            "add `[Replicated]` to `region {}` or remove `lattice(...)` from `{}`",
                            region.name, col.name
                        ),
                        format!("[Replicated]\nregion {}[{}] {{ ... }}", region.name, region.capacity),
                    );
                }
            }
            continue;
        }

        // 1. Pre-scan `LWW`/`Lww` specs to validate and collect `clock` and `replica` companion columns.
        let mut lww_companion_cols: BTreeSet<String> = BTreeSet::new();
        for col in &region.columns {
            let Some(spec) = &col.lattice_spec else {
                continue;
            };
            if !matches!(spec.kind.as_str(), "LWW" | "Lww") {
                continue;
            }
            let mut clock_col: Option<&str> = None;
            let mut replica_col: Option<&str> = None;
            for arg in &spec.args {
                match arg.key.as_deref() {
                    Some("clock") => {
                        if clock_col.replace(arg.value.trim()).is_some() {
                            emit_crdt_err(
                                diags,
                                format!(
                                    "duplicate `clock` argument on `lattice({})` column `{}.{}`",
                                    spec.kind, region.name, col.name
                                ),
                                spec.span,
                                "specify `clock = <ClockCol>` at most once",
                                format!(
                                    "lattice(LWW, clock = UpdatedAt) {} {};",
                                    col.ty.format_dekker(),
                                    col.name
                                ),
                            );
                        }
                    }
                    Some("replica") => {
                        if replica_col.replace(arg.value.trim()).is_some() {
                            emit_crdt_err(
                                diags,
                                format!(
                                    "duplicate `replica` argument on `lattice({})` column `{}.{}`",
                                    spec.kind, region.name, col.name
                                ),
                                spec.span,
                                "specify `replica = <ReplicaCol>` at most once",
                                format!(
                                    "lattice(LWW, clock = UpdatedAt, replica = NodeId) {} {};",
                                    col.ty.format_dekker(),
                                    col.name
                                ),
                            );
                        }
                    }
                    Some(other_key) => {
                        emit_crdt_err(
                            diags,
                            format!(
                                "unknown argument `{other_key}` in `lattice({})` on `{}.{}`; expected `clock = <Col>` and optional `replica = <Col>`",
                                spec.kind, region.name, col.name
                            ),
                            spec.span,
                            "use `clock = <ClockCol>` and optionally `replica = <ReplicaCol>`",
                            format!(
                                "lattice(LWW, clock = UpdatedAt) {} {};",
                                col.ty.format_dekker(),
                                col.name
                            ),
                        );
                    }
                    None => {
                        emit_crdt_err(
                            diags,
                            format!(
                                "`lattice({})` on `{}.{}` requires named arguments `clock = <ClockCol>` (and optional `replica = <ReplicaCol>`)",
                                spec.kind, region.name, col.name
                            ),
                            spec.span,
                            "pass `clock = <ClockCol>` as a named argument",
                            format!(
                                "lattice(LWW, clock = UpdatedAt) {} {};",
                                col.ty.format_dekker(),
                                col.name
                            ),
                        );
                    }
                }
            }

            if let Some(clk_name) = clock_col {
                if clk_name == col.name {
                    emit_crdt_err(
                        diags,
                        format!(
                            "`LWW` column `{}.{}` cannot use itself as its `clock` column",
                            region.name, col.name
                        ),
                        spec.span,
                        "declare a separate unsigned integer clock column in the same region",
                        format!(
                            "u64 UpdatedAt;\nlattice(LWW, clock = UpdatedAt) {} {};",
                            col.ty.format_dekker(),
                            col.name
                        ),
                    );
                } else if let Some(target_col) = region.columns.iter().find(|c| c.name == clk_name)
                {
                    let is_valid_uint = target_col.physical_index.is_some()
                        && target_col.derived_expr.is_none()
                        && scalar_lat_ty_of_type_ref(&target_col.ty, type_aliases)
                            .is_some_and(ScalarLatTy::is_unsigned_int);
                    if is_valid_uint {
                        lww_companion_cols.insert(clk_name.to_string());
                    } else {
                        emit_crdt_err(
                            diags,
                            format!(
                                "`LWW` `clock = {clk_name}` on `{}.{}` must reference a physical unsigned integer (`u8`..`u64`) column in `{}`",
                                region.name, col.name, region.name
                            ),
                            spec.span,
                            format!(
                                "change `{}.{clk_name}` to an unsigned integer type such as `u64`",
                                region.name
                            ),
                            format!("u64 {clk_name};"),
                        );
                    }
                } else {
                    emit_crdt_err(
                        diags,
                        format!(
                            "`LWW` `clock = {clk_name}` on `{}.{}` references unknown column `{clk_name}` in `{}`",
                            region.name, col.name, region.name
                        ),
                        spec.span,
                        format!("declare `u64 {clk_name};` inside `region {}`", region.name),
                        format!("u64 {clk_name};"),
                    );
                }
            } else {
                emit_crdt_err(
                    diags,
                    format!(
                        "`lattice({})` column `{}.{}` is missing required `clock = <ClockCol>` argument",
                        spec.kind, region.name, col.name
                    ),
                    spec.span,
                    "specify `clock = <ClockCol>` referencing an unsigned integer timestamp column in the same region",
                    format!(
                        "lattice(LWW, clock = UpdatedAt) {} {};",
                        col.ty.format_dekker(),
                        col.name
                    ),
                );
            }

            if let Some(rep_name) = replica_col {
                if rep_name == col.name || clock_col == Some(rep_name) {
                    emit_crdt_err(
                        diags,
                        format!(
                            "`LWW` `replica = {rep_name}` on `{}.{}` must reference a distinct unsigned integer column from `{}` and `clock`",
                            region.name, col.name, col.name
                        ),
                        spec.span,
                        "declare a separate unsigned integer replica ID column in the same region",
                        "u32 ReplicaId;",
                    );
                } else if let Some(target_col) = region.columns.iter().find(|c| c.name == rep_name)
                {
                    let is_valid_uint = target_col.physical_index.is_some()
                        && target_col.derived_expr.is_none()
                        && scalar_lat_ty_of_type_ref(&target_col.ty, type_aliases)
                            .is_some_and(ScalarLatTy::is_unsigned_int);
                    if is_valid_uint {
                        lww_companion_cols.insert(rep_name.to_string());
                    } else {
                        emit_crdt_err(
                            diags,
                            format!(
                                "`LWW` `replica = {rep_name}` on `{}.{}` must reference a physical unsigned integer (`u8`..`u64`) column in `{}`",
                                region.name, col.name, region.name
                            ),
                            spec.span,
                            format!(
                                "change `{}.{rep_name}` to an unsigned integer type such as `u32`",
                                region.name
                            ),
                            format!("u32 {rep_name};"),
                        );
                    }
                } else {
                    emit_crdt_err(
                        diags,
                        format!(
                            "`LWW` `replica = {rep_name}` on `{}.{}` references unknown column `{rep_name}` in `{}`",
                            region.name, col.name, region.name
                        ),
                        spec.span,
                        format!("declare `u32 {rep_name};` inside `region {}`", region.name),
                        format!("u32 {rep_name};"),
                    );
                }
            }
        }

        // 2. Validate every column in `[Replicated]` region.
        for col in &region.columns {
            if col.is_synthesized_grad_for.is_some() {
                continue;
            }
            let col_span = find_region_col_span(module, &region.name, col);
            let mut visited_structs = BTreeSet::new();
            let has_ptr = type_contains_pointer_or_str(
                &col.ty,
                module,
                struct_index,
                type_aliases,
                &mut visited_structs,
            );
            if has_ptr {
                emit_crdt_err(
                    diags,
                    format!(
                        "`[Replicated]` region `{}` cannot contain pointer or string column `{}` of type `{}`",
                        region.name,
                        col.name,
                        col.ty.format_dekker()
                    ),
                    col_span,
                    "`[Replicated]` CRDT regions must be pointer-free so slot merges are self-contained value semilattices",
                    format!("u64 {};", col.name),
                );
                continue;
            }

            if col.is_ghost {
                continue;
            }
            if col.derived_expr.is_some() {
                if let Some(spec) = &col.lattice_spec {
                    emit_crdt_err(
                        diags,
                        format!(
                            "virtual `derived` column `{}.{}` has no physical storage and cannot declare `lattice({})`",
                            region.name, col.name, spec.kind
                        ),
                        spec.span,
                        "remove `lattice(...)` from `derived` column; derived columns recompute automatically from merged physical columns",
                        format!("{} {} = ...;", col.ty.format_dekker(), col.name),
                    );
                }
                continue;
            }

            if let Some(spec) = &col.lattice_spec {
                if lww_companion_cols.contains(&col.name) {
                    emit_crdt_err(
                        diags,
                        format!(
                            "`LWW` companion clock/replica column `{}.{}` cannot carry an explicit `lattice({})` annotation; companion columns are governed atomically by LWW tie-breaking",
                            region.name, col.name, spec.kind
                        ),
                        spec.span,
                        "remove `lattice(...)` from the LWW `clock` / `replica` companion column so `(clock, replica, value)` merges atomically",
                        format!("{} {};", col.ty.format_dekker(), col.name),
                    );
                    continue;
                }
                let col_scalar = scalar_lat_ty_of_type_ref(&col.ty, type_aliases);
                match spec.kind.as_str() {
                    "Max" | "Min" => {
                        if !spec.args.is_empty() {
                            emit_crdt_err(
                                diags,
                                format!(
                                    "built-in `lattice({})` on `{}.{}` takes 0 arguments, found {}",
                                    spec.kind,
                                    region.name,
                                    col.name,
                                    spec.args.len()
                                ),
                                spec.span,
                                format!("use `lattice({})` with no extra arguments", spec.kind),
                                format!(
                                    "lattice({}) {} {};",
                                    spec.kind,
                                    col.ty.format_dekker(),
                                    col.name
                                ),
                            );
                        }
                        if !col_scalar.is_some_and(ScalarLatTy::is_any_int) {
                            emit_crdt_err(
                                diags,
                                format!(
                                    "`lattice({})` on `{}.{}` requires an integer column (`u8`..`u64`, `i8`..`i64`), found `{}`",
                                    spec.kind,
                                    region.name,
                                    col.name,
                                    col.ty.format_dekker()
                                ),
                                spec.span,
                                format!("use an integer column type with `lattice({})`", spec.kind),
                                format!("lattice({}) u64 {};", spec.kind, col.name),
                            );
                        }
                    }
                    "GCounter" => {
                        if !spec.args.is_empty() {
                            emit_crdt_err(
                                diags,
                                format!(
                                    "built-in `lattice(GCounter)` on `{}.{}` takes 0 arguments, found {}",
                                    region.name,
                                    col.name,
                                    spec.args.len()
                                ),
                                spec.span,
                                "use `lattice(GCounter)` with no extra arguments",
                                format!("lattice(GCounter) u64 {};", col.name),
                            );
                        }
                        if !col_scalar.is_some_and(ScalarLatTy::is_unsigned_int) {
                            emit_crdt_err(
                                diags,
                                format!(
                                    "`lattice(GCounter)` on `{}.{}` requires an unsigned integer column (`u8`..`u64`), found `{}`",
                                    region.name,
                                    col.name,
                                    col.ty.format_dekker()
                                ),
                                spec.span,
                                "grow-only counters (`GCounter`) require a non-negative unsigned integer column (`u8`..`u64`)",
                                format!("lattice(GCounter) u64 {};", col.name),
                            );
                        }
                    }
                    "BitOr" | "BitAnd" | "ORSet" | "OrSet" => {
                        if !spec.args.is_empty() {
                            emit_crdt_err(
                                diags,
                                format!(
                                    "built-in `lattice({})` on `{}.{}` takes 0 arguments, found {}",
                                    spec.kind,
                                    region.name,
                                    col.name,
                                    spec.args.len()
                                ),
                                spec.span,
                                format!("use `lattice({})` with no extra arguments", spec.kind),
                                format!(
                                    "lattice({}) {} {};",
                                    spec.kind,
                                    col.ty.format_dekker(),
                                    col.name
                                ),
                            );
                        }
                        let ok = col_scalar
                            .is_some_and(|s| s.is_unsigned_int() || matches!(s, ScalarLatTy::Bool));
                        if !ok {
                            emit_crdt_err(
                                diags,
                                format!(
                                    "`lattice({})` on `{}.{}` requires an unsigned integer (`u8`..`u64`) or `bool` column, found `{}`",
                                    spec.kind,
                                    region.name,
                                    col.name,
                                    col.ty.format_dekker()
                                ),
                                spec.span,
                                format!(
                                    "use an unsigned integer bitset or `bool` column with `lattice({})`",
                                    spec.kind
                                ),
                                format!("lattice({}) u64 {};", spec.kind, col.name),
                            );
                        }
                    }
                    "LWW" | "Lww" => {
                        if col.ty.error_ty.is_some() {
                            emit_crdt_err(
                                diags,
                                format!(
                                    "`lattice({})` column `{}.{}` cannot have fallible `Result` type `{}`",
                                    spec.kind,
                                    region.name,
                                    col.name,
                                    col.ty.format_dekker()
                                ),
                                spec.span,
                                "store a plain pointer-free value type in `LWW` columns",
                                format!("lattice(LWW, clock = UpdatedAt) u64 {};", col.name),
                            );
                        }
                        let has_replica = spec.args.iter().any(|arg| {
                            arg.key.as_deref() == Some("replica") && !arg.value.trim().is_empty()
                        });
                        if !has_replica {
                            let base_ty = unwrap_alias_type_ref(&col.ty, type_aliases);
                            let is_totally_ordered_scalar = !base_ty.optional
                                && base_ty.error_ty.is_none()
                                && (matches!(
                                    base_ty.name.as_str(),
                                    "bool"
                                        | "byte"
                                        | "char"
                                        | "u8"
                                        | "u16"
                                        | "u32"
                                        | "u64"
                                        | "i8"
                                        | "i16"
                                        | "i32"
                                        | "i64"
                                        | "Id"
                                        | "ProvenId"
                                ) || enum_index.contains_key(&base_ty.name));
                            if !is_totally_ordered_scalar {
                                emit_crdt_err(
                                    diags,
                                    format!(
                                        "`lattice({})` column `{}.{}` of type `{}` requires `replica = <ReplicaCol>` because `{}` is not a totally-ordered scalar (`f32`/`f64` NaN and struct padding bytes violate total-order commutativity)",
                                        spec.kind,
                                        region.name,
                                        col.name,
                                        col.ty.format_dekker(),
                                        col.ty.format_dekker()
                                    ),
                                    spec.span,
                                    "add `replica = <ReplicaCol>` or use a totally-ordered scalar (`bool`, `byte`, `char`, `u8`..`u64`, `i8`..`i64`, `enum`, `Id`, `ProvenId`)",
                                    format!(
                                        "lattice(LWW, clock = UpdatedAt, replica = NodeId) {} {};",
                                        col.ty.format_dekker(),
                                        col.name
                                    ),
                                );
                            }
                        }
                    }
                    custom_name => {
                        if !spec.args.is_empty() {
                            emit_crdt_err(
                                diags,
                                format!(
                                    "custom `lattice({custom_name})` on `{}.{}` does not accept extra arguments",
                                    region.name, col.name
                                ),
                                spec.span,
                                format!("use `lattice({custom_name})` without extra arguments"),
                                format!(
                                    "lattice({custom_name}) {} {};",
                                    col.ty.format_dekker(),
                                    col.name
                                ),
                            );
                        }
                        if let Some(&lat_ty) = valid_custom_lattices.get(custom_name) {
                            if col_scalar != Some(lat_ty) {
                                emit_crdt_err(
                                    diags,
                                    format!(
                                        "column `{}.{}` has type `{}`, which does not match custom `lattice` join function `{custom_name}`",
                                        region.name,
                                        col.name,
                                        col.ty.format_dekker()
                                    ),
                                    spec.span,
                                    format!(
                                        "match `{}.{}`'s type to `{custom_name}`'s parameter/return type",
                                        region.name, col.name
                                    ),
                                    format!("lattice({custom_name}) u64 {};", col.name),
                                );
                            }
                        } else if module.lattices.iter().any(|l| l.name == custom_name) {
                            if col_scalar.is_none() {
                                emit_crdt_err(
                                    diags,
                                    format!(
                                        "column `{}.{}` of type `{}` cannot use invalid custom `lattice` `{custom_name}`",
                                        region.name,
                                        col.name,
                                        col.ty.format_dekker()
                                    ),
                                    spec.span,
                                    "custom `lattice` columns must be pointer-free scalar integer or `bool` types",
                                    format!("lattice(Max) u64 {};", col.name),
                                );
                            }
                        } else {
                            emit_crdt_err(
                                diags,
                                format!(
                                    "unknown `lattice({custom_name})` kind on `{}.{}`; expected built-in (`Max`, `Min`, `GCounter`, `BitOr`, `BitAnd`, `ORSet`, `LWW`) or a declared `lattice` function",
                                    region.name, col.name
                                ),
                                spec.span,
                                format!(
                                    "declare `lattice {} {custom_name}({} a, {} b)` or use a built-in lattice kind",
                                    col.ty.format_dekker(),
                                    col.ty.format_dekker(),
                                    col.ty.format_dekker()
                                ),
                                format!("lattice(Max) {} {};", col.ty.format_dekker(), col.name),
                            );
                        }
                    }
                }
            } else if col.physical_index.is_some() && !lww_companion_cols.contains(&col.name) {
                emit_crdt_err(
                    diags,
                    format!(
                        "physical column `{}.{}` in `[Replicated]` region must declare a `lattice(...)` merge strategy (or be referenced as an `LWW` `clock`/`replica` companion column)",
                        region.name, col.name
                    ),
                    col_span,
                    "annotate every replicated column with a convergent semilattice (`Max`, `Min`, `GCounter`, `BitOr`, `BitAnd`, `ORSet`, `LWW`, or custom `lattice`)",
                    format!("lattice(Max) {} {};", col.ty.format_dekker(), col.name),
                );
            }
        }
    }

    record_impl_merge_effects(
        module,
        regions,
        region_index,
        type_aliases,
        comptime_branches,
        functions,
        impl_method_effects,
        diags,
    );
}

fn add_region_merge_effects(
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    reg_name: &str,
    out: &mut BTreeSet<ColumnEffect>,
) {
    out.insert(ColumnEffect {
        region: reg_name.to_string(),
        column: "*".to_string(),
        access: ColumnAccess::Spawn,
    });
    if let Some(&r_idx) = region_index.get(reg_name) {
        let reg = &regions[r_idx];
        let mut any_phys = false;
        for col in reg.physical_columns() {
            any_phys = true;
            out.insert(ColumnEffect {
                region: reg_name.to_string(),
                column: col.name.clone(),
                access: ColumnAccess::Read,
            });
            out.insert(ColumnEffect {
                region: reg_name.to_string(),
                column: col.name.clone(),
                access: ColumnAccess::Write,
            });
        }
        if !any_phys {
            out.insert(ColumnEffect {
                region: reg_name.to_string(),
                column: "*".to_string(),
                access: ColumnAccess::Read,
            });
            out.insert(ColumnEffect {
                region: reg_name.to_string(),
                column: "*".to_string(),
                access: ColumnAccess::Write,
            });
        }
    }
}

fn extract_region_init_target(expr_id: ExprId, arena: &AstArena) -> Option<&str> {
    let u = unwrap_grouped(arena, expr_id);
    let Expr::Call { callee, .. } = arena.expr(u) else {
        return None;
    };
    let cu = unwrap_grouped(arena, *callee);
    let Expr::Field { base, field } = arena.expr(cu) else {
        return None;
    };
    if !matches!(
        arena.text.resolve(*field),
        "Init" | "OpenPersistent" | "OpenShared"
    ) {
        return None;
    }
    let bu = unwrap_grouped(arena, *base);
    if let Expr::Ident(sym) = arena.expr(bu) {
        Some(arena.text.resolve(*sym))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_stmts_for_merges_and_calls(
    stmts: &[StmtId],
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    var_regions: &mut BTreeMap<String, String>,
    merge_effects: &mut BTreeSet<ColumnEffect>,
    callees: &mut BTreeSet<String>,
) {
    let arena = &module.arena;
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl { ty, name, init, .. } => {
                scan_expr_for_merges_and_calls(
                    *init,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
                let vname = arena.text.resolve(*name);
                if let Some(t) = ty {
                    if region_index.contains_key(&t.name) {
                        var_regions.insert(vname.to_string(), t.name.clone());
                    }
                } else if let Some(rname) = extract_region_init_target(*init, arena) {
                    if region_index.contains_key(rname) {
                        var_regions.insert(vname.to_string(), rname.to_string());
                    }
                }
            }
            Stmt::Assign { target, value, .. } => {
                scan_expr_for_merges_and_calls(
                    *target,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
                scan_expr_for_merges_and_calls(
                    *value,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                scan_expr_for_merges_and_calls(
                    *e,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let branch = if comptime_branches.get(&sid).copied().unwrap_or(false) {
                        then_body
                    } else {
                        else_body
                    };
                    scan_stmts_for_merges_and_calls(
                        branch,
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        var_regions,
                        merge_effects,
                        callees,
                    );
                } else {
                    scan_expr_for_merges_and_calls(
                        *cond,
                        module,
                        regions,
                        region_index,
                        var_regions,
                        merge_effects,
                        callees,
                    );
                    let mut then_vars = var_regions.clone();
                    scan_stmts_for_merges_and_calls(
                        then_body,
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        &mut then_vars,
                        merge_effects,
                        callees,
                    );
                    let mut else_vars = var_regions.clone();
                    scan_stmts_for_merges_and_calls(
                        else_body,
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        &mut else_vars,
                        merge_effects,
                        callees,
                    );
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                scan_expr_for_merges_and_calls(
                    *init,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
                let mut b_vars = var_regions.clone();
                scan_stmts_for_merges_and_calls(
                    body,
                    module,
                    regions,
                    region_index,
                    comptime_branches,
                    &mut b_vars,
                    merge_effects,
                    callees,
                );
                let mut e_vars = var_regions.clone();
                scan_stmts_for_merges_and_calls(
                    else_body,
                    module,
                    regions,
                    region_index,
                    comptime_branches,
                    &mut e_vars,
                    merge_effects,
                    callees,
                );
            }
            Stmt::Switch { scrutinee, arms } => {
                scan_expr_for_merges_and_calls(
                    *scrutinee,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
                for arm in arms {
                    if let SwitchPattern::Expr(pat) = arm.pattern {
                        scan_expr_for_merges_and_calls(
                            pat,
                            module,
                            regions,
                            region_index,
                            var_regions,
                            merge_effects,
                            callees,
                        );
                    }
                    let mut arm_vars = var_regions.clone();
                    scan_stmts_for_merges_and_calls(
                        &arm.body,
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        &mut arm_vars,
                        merge_effects,
                        callees,
                    );
                }
            }
            Stmt::While { cond, body } => {
                scan_expr_for_merges_and_calls(
                    *cond,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
                let mut b_vars = var_regions.clone();
                scan_stmts_for_merges_and_calls(
                    body,
                    module,
                    regions,
                    region_index,
                    comptime_branches,
                    &mut b_vars,
                    merge_effects,
                    callees,
                );
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut f_vars = var_regions.clone();
                if let Some(i) = init {
                    scan_stmts_for_merges_and_calls(
                        &[*i],
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        &mut f_vars,
                        merge_effects,
                        callees,
                    );
                }
                if let Some(c) = cond {
                    scan_expr_for_merges_and_calls(
                        *c,
                        module,
                        regions,
                        region_index,
                        &f_vars,
                        merge_effects,
                        callees,
                    );
                }
                if let Some(s) = step {
                    scan_stmts_for_merges_and_calls(
                        &[*s],
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        &mut f_vars,
                        merge_effects,
                        callees,
                    );
                }
                scan_stmts_for_merges_and_calls(
                    body,
                    module,
                    regions,
                    region_index,
                    comptime_branches,
                    &mut f_vars,
                    merge_effects,
                    callees,
                );
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                scan_expr_for_merges_and_calls(
                    *start,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
                scan_expr_for_merges_and_calls(
                    *end,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
                let mut b_vars = var_regions.clone();
                scan_stmts_for_merges_and_calls(
                    body,
                    module,
                    regions,
                    region_index,
                    comptime_branches,
                    &mut b_vars,
                    merge_effects,
                    callees,
                );
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                let mut b_vars = var_regions.clone();
                scan_stmts_for_merges_and_calls(
                    body,
                    module,
                    regions,
                    region_index,
                    comptime_branches,
                    &mut b_vars,
                    merge_effects,
                    callees,
                );
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot {
                region_expr, body, ..
            } => {
                scan_expr_for_merges_and_calls(
                    *region_expr,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
                let mut b_vars = var_regions.clone();
                scan_stmts_for_merges_and_calls(
                    body,
                    module,
                    regions,
                    region_index,
                    comptime_branches,
                    &mut b_vars,
                    merge_effects,
                    callees,
                );
            }
            Stmt::GhostBlock(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn scan_expr_for_merges_and_calls(
    expr_id: ExprId,
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    var_regions: &BTreeMap<String, String>,
    merge_effects: &mut BTreeSet<ColumnEffect>,
    callees: &mut BTreeSet<String>,
) {
    let arena = &module.arena;
    match arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            let cu = unwrap_grouped(arena, *callee);
            match arena.expr(cu) {
                Expr::Field { base, field } => {
                    if matches!(arena.text.resolve(*field), "Merge" | "MergeFrom")
                        && args.len() == 1
                    {
                        if let Some(dst_var) = extract_ident_var(module, *base) {
                            if let Some(dst_reg) = var_regions.get(&dst_var) {
                                add_region_merge_effects(
                                    regions,
                                    region_index,
                                    dst_reg,
                                    merge_effects,
                                );
                            }
                        }
                        if let Some(src_var) = extract_ident_var(module, args[0]) {
                            if let Some(src_reg) = var_regions.get(&src_var) {
                                add_region_merge_effects(
                                    regions,
                                    region_index,
                                    src_reg,
                                    merge_effects,
                                );
                            }
                        }
                    } else if let Some(recv_var) = extract_ident_var(module, *base) {
                        if let Some(recv_reg) = var_regions.get(&recv_var) {
                            callees.insert(format!("{recv_reg}.{}", arena.text.resolve(*field)));
                        }
                    }
                    scan_expr_for_merges_and_calls(
                        *base,
                        module,
                        regions,
                        region_index,
                        var_regions,
                        merge_effects,
                        callees,
                    );
                }
                Expr::Ident(sym) => {
                    let cname = arena.text.resolve(*sym);
                    if cname == "Merge" && args.len() == 2 {
                        for &arg_id in &args[..2] {
                            if let Some(v) = extract_ident_var(module, arg_id) {
                                if let Some(reg) = var_regions.get(&v) {
                                    add_region_merge_effects(
                                        regions,
                                        region_index,
                                        reg,
                                        merge_effects,
                                    );
                                }
                            }
                        }
                    } else {
                        callees.insert(cname.to_string());
                    }
                }
                _ => {
                    scan_expr_for_merges_and_calls(
                        *callee,
                        module,
                        regions,
                        region_index,
                        var_regions,
                        merge_effects,
                        callees,
                    );
                }
            }
            for &arg in args {
                scan_expr_for_merges_and_calls(
                    arg,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
            }
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Grouped(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        }
        | Expr::ErrVal(base)
        | Expr::OkVal(Some(base)) => {
            scan_expr_for_merges_and_calls(
                *base,
                module,
                regions,
                region_index,
                var_regions,
                merge_effects,
                callees,
            );
        }
        Expr::BitIndex { base, bit } => {
            scan_expr_for_merges_and_calls(
                *base,
                module,
                regions,
                region_index,
                var_regions,
                merge_effects,
                callees,
            );
            scan_expr_for_merges_and_calls(
                *bit,
                module,
                regions,
                region_index,
                var_regions,
                merge_effects,
                callees,
            );
        }
        Expr::BitSlice { base, hi, lo } => {
            scan_expr_for_merges_and_calls(
                *base,
                module,
                regions,
                region_index,
                var_regions,
                merge_effects,
                callees,
            );
            scan_expr_for_merges_and_calls(
                *hi,
                module,
                regions,
                region_index,
                var_regions,
                merge_effects,
                callees,
            );
            scan_expr_for_merges_and_calls(
                *lo,
                module,
                regions,
                region_index,
                var_regions,
                merge_effects,
                callees,
            );
        }
        Expr::Binary { lhs, rhs, .. } => {
            scan_expr_for_merges_and_calls(
                *lhs,
                module,
                regions,
                region_index,
                var_regions,
                merge_effects,
                callees,
            );
            scan_expr_for_merges_and_calls(
                *rhs,
                module,
                regions,
                region_index,
                var_regions,
                merge_effects,
                callees,
            );
        }
        Expr::StructLit { fields, .. } => {
            for &(_, val) in fields {
                scan_expr_for_merges_and_calls(
                    val,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
            }
        }
        Expr::Switch { scrutinee, arms } => {
            scan_expr_for_merges_and_calls(
                *scrutinee,
                module,
                regions,
                region_index,
                var_regions,
                merge_effects,
                callees,
            );
            for arm in arms {
                if let SwitchPattern::Expr(pat) = arm.pattern {
                    scan_expr_for_merges_and_calls(
                        pat,
                        module,
                        regions,
                        region_index,
                        var_regions,
                        merge_effects,
                        callees,
                    );
                }
                scan_expr_for_merges_and_calls(
                    arm.value,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
            }
        }
        Expr::InterpStr(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    scan_expr_for_merges_and_calls(
                        *e,
                        module,
                        regions,
                        region_index,
                        var_regions,
                        merge_effects,
                        callees,
                    );
                }
            }
        }
        Expr::Query { source, stages } => {
            scan_expr_for_merges_and_calls(
                *source,
                module,
                regions,
                region_index,
                var_regions,
                merge_effects,
                callees,
            );
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    scan_expr_for_merges_and_calls(
                        rhs,
                        module,
                        regions,
                        region_index,
                        var_regions,
                        merge_effects,
                        callees,
                    );
                }
                scan_expr_for_merges_and_calls(
                    st.lambda_body,
                    module,
                    regions,
                    region_index,
                    var_regions,
                    merge_effects,
                    callees,
                );
            }
        }
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(e) => scan_expr_for_merges_and_calls(
                *e,
                module,
                regions,
                region_index,
                var_regions,
                merge_effects,
                callees,
            ),
            LambdaBody::Block(_) => {}
        },
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::Ident(_)
        | Expr::GenericInst { .. }
        | Expr::OutVar(_)
        | Expr::OkVal(None) => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn check_inline_parallel_merges(
    stmts: &[StmtId],
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    var_regions: &BTreeMap<String, String>,
    in_params: &BTreeSet<String>,
    fn_effects: &BTreeMap<String, BTreeSet<ColumnEffect>>,
    diags: &mut DiagnosticBag,
) {
    let arena = &module.arena;
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::Parallel(branches) => {
                let mut base_effs = Vec::with_capacity(branches.len());
                let mut merge_effs = Vec::with_capacity(branches.len());
                for &b in branches {
                    base_effs.push(crate::compute_stmt_full_effects(
                        b,
                        module,
                        comptime_branches,
                        regions,
                        var_regions,
                        in_params,
                        fn_effects,
                    ));
                    let mut m_eff = BTreeSet::new();
                    let mut callees = BTreeSet::new();
                    let mut b_vars = var_regions.clone();
                    scan_stmts_for_merges_and_calls(
                        &[b],
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        &mut b_vars,
                        &mut m_eff,
                        &mut callees,
                    );
                    for callee in &callees {
                        if let Some(ceffs) = fn_effects.get(callee) {
                            m_eff.extend(ceffs.iter().cloned());
                        }
                    }
                    merge_effs.push(m_eff);
                }
                for i in 0..branches.len() {
                    for j in (i + 1)..branches.len() {
                        if merge_effs[i].is_empty() && merge_effs[j].is_empty() {
                            continue;
                        }
                        let already_conflicts = base_effs[i]
                            .iter()
                            .any(|e1| base_effs[j].iter().any(|e2| e1.conflicts_with(e2)));
                        if already_conflicts {
                            continue;
                        }
                        let mut full_i = base_effs[i].clone();
                        full_i.extend(merge_effs[i].iter().cloned());
                        let mut full_j = base_effs[j].clone();
                        full_j.extend(merge_effs[j].iter().cloned());
                        let mut conflict = None;
                        'outer: for e1 in &full_i {
                            for e2 in &full_j {
                                if e1.conflicts_with(e2) {
                                    conflict = Some((e1.clone(), e2.clone()));
                                    break 'outer;
                                }
                            }
                        }
                        if let Some((e1, e2)) = conflict {
                            diags.error(
                                "DK-E501",
                                "concurrency",
                                format!(
                                    "data race in `parallel` block: branch {} ({:?} on `{}.{}`) conflicts with branch {} ({:?} on `{}.{}`)",
                                    i + 1,
                                    e1.access,
                                    e1.region,
                                    e1.column,
                                    j + 1,
                                    e2.access,
                                    e2.region,
                                    e2.column
                                ),
                                arena.stmt_span(branches[j]),
                            );
                        }
                    }
                }
                for &b in branches {
                    check_inline_parallel_merges(
                        &[b],
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        var_regions,
                        in_params,
                        fn_effects,
                        diags,
                    );
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let branch = if comptime_branches.get(&sid).copied().unwrap_or(false) {
                        then_body
                    } else {
                        else_body
                    };
                    check_inline_parallel_merges(
                        branch,
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        var_regions,
                        in_params,
                        fn_effects,
                        diags,
                    );
                } else {
                    check_inline_parallel_merges(
                        then_body,
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        var_regions,
                        in_params,
                        fn_effects,
                        diags,
                    );
                    check_inline_parallel_merges(
                        else_body,
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        var_regions,
                        in_params,
                        fn_effects,
                        diags,
                    );
                }
            }
            Stmt::With {
                body, else_body, ..
            } => {
                check_inline_parallel_merges(
                    body,
                    module,
                    regions,
                    region_index,
                    comptime_branches,
                    var_regions,
                    in_params,
                    fn_effects,
                    diags,
                );
                check_inline_parallel_merges(
                    else_body,
                    module,
                    regions,
                    region_index,
                    comptime_branches,
                    var_regions,
                    in_params,
                    fn_effects,
                    diags,
                );
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    check_inline_parallel_merges(
                        &arm.body,
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        var_regions,
                        in_params,
                        fn_effects,
                        diags,
                    );
                }
            }
            Stmt::While { body, .. }
            | Stmt::For { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Defer { body }
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. } => {
                check_inline_parallel_merges(
                    body,
                    module,
                    regions,
                    region_index,
                    comptime_branches,
                    var_regions,
                    in_params,
                    fn_effects,
                    diags,
                );
            }
            _ => {}
        }
    }
}

/// Computes and propagates `Merge` / `MergeFrom` effects for both free functions and
/// `implement` methods, recording `implement` method merge effects into `impl_method_effects`.
#[allow(clippy::too_many_arguments)]
pub fn record_impl_merge_effects(
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    functions: &mut [DirFn],
    impl_method_effects: &mut BTreeMap<String, BTreeSet<ColumnEffect>>,
    diags: &mut DiagnosticBag,
) {
    record_and_propagate_merge_effects_inner(
        module,
        regions,
        region_index,
        type_aliases,
        comptime_branches,
        functions,
        Some(impl_method_effects),
        diags,
    );
}

#[allow(clippy::too_many_arguments)]
fn record_and_propagate_merge_effects_inner(
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    functions: &mut [DirFn],
    mut impl_method_effects_out: Option<&mut BTreeMap<String, BTreeSet<ColumnEffect>>>,
    diags: &mut DiagnosticBag,
) {
    let mut fn_callees: Vec<BTreeSet<String>> = Vec::with_capacity(functions.len());
    let mut fn_var_regions: Vec<BTreeMap<String, String>> = Vec::with_capacity(functions.len());
    let mut any_merge = false;

    for dfn in functions.iter_mut() {
        let f_ast = &module.functions[dfn.ast_index];
        let mut var_regions = BTreeMap::new();
        for p in &f_ast.params {
            let pname = unwrap_alias_type_ref(&p.ty, type_aliases).name;
            if region_index.contains_key(&pname) {
                var_regions.insert(p.name.clone(), pname);
            }
        }
        let mut direct_merges = BTreeSet::new();
        let mut callees = BTreeSet::new();
        if let FnBody::Block(stmts) = &f_ast.body {
            scan_stmts_for_merges_and_calls(
                stmts,
                module,
                regions,
                region_index,
                comptime_branches,
                &mut var_regions,
                &mut direct_merges,
                &mut callees,
            );
        }
        if !direct_merges.is_empty() {
            any_merge = true;
            dfn.inferred_effects.extend(direct_merges);
        }
        fn_callees.push(callees);
        fn_var_regions.push(var_regions);
    }

    // Also scan all `implement` methods for `Merge` / `MergeFrom` effects and call edges.
    let mut impl_effects: BTreeMap<String, BTreeSet<ColumnEffect>> = BTreeMap::new();
    let mut impl_callees: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut impl_var_regions: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    if let Some(ref existing) = impl_method_effects_out {
        for (k, effs) in existing.iter() {
            impl_effects.insert(k.clone(), effs.clone());
        }
    }
    for imp in &module.implements {
        for method in &imp.methods {
            let key = format!("{}.{}", imp.target_ty, method.name);
            let mut var_regions = BTreeMap::new();
            if region_index.contains_key(&imp.target_ty) {
                var_regions.insert("self".to_string(), imp.target_ty.clone());
            }
            for p in &method.params {
                let pname = unwrap_alias_type_ref(&p.ty, type_aliases).name;
                if region_index.contains_key(&pname) {
                    var_regions.insert(p.name.clone(), pname);
                }
            }
            let mut direct_merges = BTreeSet::new();
            let mut callees = BTreeSet::new();
            if let FnBody::Block(stmts) = &method.body {
                scan_stmts_for_merges_and_calls(
                    stmts,
                    module,
                    regions,
                    region_index,
                    comptime_branches,
                    &mut var_regions,
                    &mut direct_merges,
                    &mut callees,
                );
            }
            if !direct_merges.is_empty() {
                any_merge = true;
                impl_effects
                    .entry(key.clone())
                    .or_default()
                    .extend(direct_merges);
            }
            impl_callees.insert(key.clone(), callees);
            impl_var_regions.insert(key, var_regions);
        }
    }

    if !any_merge {
        return;
    }

    let name_to_idx: BTreeMap<String, usize> = functions
        .iter()
        .enumerate()
        .map(|(idx, f)| (f.name.clone(), idx))
        .collect();
    let impl_keys: Vec<String> = impl_callees.keys().cloned().collect();

    loop {
        let mut changed = false;
        for caller_idx in 0..functions.len() {
            let mut additions = Vec::new();
            for callee_name in &fn_callees[caller_idx] {
                if let Some(&callee_idx) = name_to_idx.get(callee_name) {
                    for eff in &functions[callee_idx].inferred_effects {
                        if !functions[caller_idx].inferred_effects.contains(eff) {
                            additions.push(eff.clone());
                        }
                    }
                } else if let Some(ceffs) = impl_effects.get(callee_name) {
                    for eff in ceffs {
                        if !functions[caller_idx].inferred_effects.contains(eff) {
                            additions.push(eff.clone());
                        }
                    }
                }
            }
            if !additions.is_empty() {
                changed = true;
                functions[caller_idx].inferred_effects.extend(additions);
            }
        }
        for key in &impl_keys {
            let mut additions = Vec::new();
            if let Some(callees) = impl_callees.get(key) {
                for callee_name in callees {
                    let source_effs = name_to_idx
                        .get(callee_name)
                        .map(|&idx| &functions[idx].inferred_effects)
                        .or_else(|| impl_effects.get(callee_name));
                    if let Some(ceffs) = source_effs {
                        let existing = impl_effects.get(key);
                        for eff in ceffs {
                            if existing.is_none_or(|e| !e.contains(eff)) {
                                additions.push(eff.clone());
                            }
                        }
                    }
                }
            }
            if !additions.is_empty() {
                changed = true;
                impl_effects
                    .entry(key.clone())
                    .or_default()
                    .extend(additions);
            }
        }
        if !changed {
            break;
        }
    }

    if let Some(ref mut out_map) = impl_method_effects_out {
        for (k, effs) in &impl_effects {
            out_map
                .entry(k.clone())
                .or_default()
                .extend(effs.iter().cloned());
        }
    }

    let mut fn_effects_map: BTreeMap<String, BTreeSet<ColumnEffect>> = functions
        .iter()
        .map(|f| (f.name.clone(), f.inferred_effects.clone()))
        .collect();
    for (k, effs) in &impl_effects {
        fn_effects_map
            .entry(k.clone())
            .or_default()
            .extend(effs.iter().cloned());
    }

    for (idx, dfn) in functions.iter().enumerate() {
        let f_ast = &module.functions[dfn.ast_index];
        if let FnBody::Block(stmts) = &f_ast.body {
            let in_params: BTreeSet<String> = f_ast
                .params
                .iter()
                .filter(|p| matches!(p.mode, ParamMode::In))
                .map(|p| p.name.clone())
                .collect();
            check_inline_parallel_merges(
                stmts,
                module,
                regions,
                region_index,
                comptime_branches,
                &fn_var_regions[idx],
                &in_params,
                &fn_effects_map,
                diags,
            );
        }
    }
    for imp in &module.implements {
        for method in &imp.methods {
            if let FnBody::Block(stmts) = &method.body {
                let key = format!("{}.{}", imp.target_ty, method.name);
                let in_params: BTreeSet<String> = method
                    .params
                    .iter()
                    .filter(|p| matches!(p.mode, ParamMode::In))
                    .map(|p| p.name.clone())
                    .collect();
                if let Some(var_regions) = impl_var_regions.get(&key) {
                    check_inline_parallel_merges(
                        stmts,
                        module,
                        regions,
                        region_index,
                        comptime_branches,
                        var_regions,
                        &in_params,
                        &fn_effects_map,
                        diags,
                    );
                }
            }
        }
    }
}

/// Helper for emitting non-blocking `U8` `Severity::Warning` performance diagnostics.
pub(crate) fn emit_perf_warning(
    diags: &mut DiagnosticBag,
    code: &str,
    message: impl Into<String>,
    span: Span,
    hint: impl Into<String>,
    repair: impl Into<String>,
) {
    diags.push(dekker_front::diag::Diagnostic {
        code: code.to_string(),
        severity: dekker_front::diag::Severity::Warning,
        category: "perf".to_string(),
        message: message.into(),
        span,
        hint: Some(hint.into()),
        repair_options: vec![repair.into()],
        ebnf_hint: None,
    });
}

#[derive(Default)]
struct LoopBlockerSummary {
    has_layout_mutation: bool,
    has_control_jump: bool,
    has_nested_loop_or_query: bool,
    has_indirect_handle_lookup: bool,
    has_call: bool,
    has_branch: bool,
}

fn scan_loop_blockers_stmts(
    stmts: &[StmtId],
    module: &Module,
    comptime_branches: &BTreeMap<StmtId, bool>,
    out: &mut LoopBlockerSummary,
) {
    let arena = &module.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => scan_loop_blockers_expr(*init, module, out),
            Stmt::Assign { target, value, .. } => {
                scan_loop_blockers_expr(*target, module, out);
                scan_loop_blockers_expr(*value, module, out);
            }
            Stmt::ExprStmt(e) => scan_loop_blockers_expr(*e, module, out),
            Stmt::Return(opt) => {
                out.has_control_jump = true;
                if let Some(e) = opt {
                    scan_loop_blockers_expr(*e, module, out);
                }
            }
            Stmt::Break | Stmt::Continue => {
                out.has_control_jump = true;
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let branch = if comptime_branches.get(&sid).copied().unwrap_or(false) {
                        then_body
                    } else {
                        else_body
                    };
                    scan_loop_blockers_stmts(branch, module, comptime_branches, out);
                } else {
                    out.has_branch = true;
                    scan_loop_blockers_expr(*cond, module, out);
                    scan_loop_blockers_stmts(then_body, module, comptime_branches, out);
                    scan_loop_blockers_stmts(else_body, module, comptime_branches, out);
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                out.has_branch = true;
                scan_loop_blockers_expr(*scrutinee, module, out);
                for arm in arms {
                    scan_loop_blockers_stmts(&arm.body, module, comptime_branches, out);
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                out.has_indirect_handle_lookup = true;
                scan_loop_blockers_expr(*init, module, out);
                scan_loop_blockers_stmts(body, module, comptime_branches, out);
                scan_loop_blockers_stmts(else_body, module, comptime_branches, out);
            }
            Stmt::While { .. }
            | Stmt::For { .. }
            | Stmt::ForRange { .. }
            | Stmt::Foreach { .. }
            | Stmt::Parallel(_) => {
                out.has_nested_loop_or_query = true;
            }
            Stmt::Defer { body } | Stmt::Snapshot { body, .. } => {
                scan_loop_blockers_stmts(body, module, comptime_branches, out);
            }
            Stmt::GhostBlock(_) => {}
        }
    }
}

fn scan_loop_blockers_expr(expr_id: ExprId, module: &Module, out: &mut LoopBlockerSummary) {
    let arena = &module.arena;
    match arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            let cu = unwrap_grouped(arena, *callee);
            if let Expr::Field { base, field } = arena.expr(cu) {
                let m = arena.text.resolve(*field);
                if matches!(
                    m,
                    "Spawn"
                        | "TrySpawn"
                        | "SpawnDefault"
                        | "TrySpawnDefault"
                        | "AcquireOwned"
                        | "TryAcquireOwned"
                        | "Destroy"
                        | "Release"
                        | "Merge"
                        | "MergeFrom"
                        | "Compact"
                        | "FlipFrame"
                ) {
                    out.has_layout_mutation = true;
                } else if matches!(m, "Get" | "TryGet" | "TryGetAt") {
                    out.has_indirect_handle_lookup = true;
                } else {
                    out.has_call = true;
                }
                scan_loop_blockers_expr(*base, module, out);
            } else {
                out.has_call = true;
                scan_loop_blockers_expr(*callee, module, out);
            }
            for &a in args {
                scan_loop_blockers_expr(a, module, out);
            }
        }
        Expr::Try(inner) => {
            out.has_control_jump = true;
            scan_loop_blockers_expr(*inner, module, out);
        }
        Expr::Query { .. } => {
            out.has_nested_loop_or_query = true;
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Grouped(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        }
        | Expr::ErrVal(base)
        | Expr::OkVal(Some(base)) => scan_loop_blockers_expr(*base, module, out),
        Expr::BitIndex { base, bit } => {
            scan_loop_blockers_expr(*base, module, out);
            scan_loop_blockers_expr(*bit, module, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            scan_loop_blockers_expr(*base, module, out);
            scan_loop_blockers_expr(*hi, module, out);
            scan_loop_blockers_expr(*lo, module, out);
        }
        Expr::Binary { lhs, rhs, .. } => {
            scan_loop_blockers_expr(*lhs, module, out);
            scan_loop_blockers_expr(*rhs, module, out);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, val) in fields {
                scan_loop_blockers_expr(val, module, out);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            out.has_branch = true;
            scan_loop_blockers_expr(*scrutinee, module, out);
            for arm in arms {
                scan_loop_blockers_expr(arm.value, module, out);
            }
        }
        Expr::InterpStr(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    scan_loop_blockers_expr(*e, module, out);
                }
            }
        }
        _ => {}
    }
}

fn describe_simd_blocker(
    body: &[StmtId],
    region_opt: Option<&DirRegion>,
    module: &Module,
    dir: &DirModule,
) -> &'static str {
    let mut summary = LoopBlockerSummary::default();
    scan_loop_blockers_stmts(body, module, &dir.comptime_branches, &mut summary);
    if summary.has_layout_mutation {
        "structural region layout mutation (`Spawn`/`Destroy`/`Merge`/`Compact`) inside loop body"
    } else if summary.has_control_jump {
        "early-exit or control-flow jump (`return`/`break`/`continue`/`?`) inside loop body"
    } else if summary.has_nested_loop_or_query {
        "nested loop or `query(...)` inside loop body"
    } else if summary.has_indirect_handle_lookup {
        "indirect handle lookup (`Get`/`TryGet`/`with`) or cross-slot scatter/gather inside loop body"
    } else if summary.has_call {
        "function or method call inside loop body"
    } else if region_opt.is_some_and(|r| {
        r.columns.iter().any(|c| {
            c.compress_mode.is_some()
                || c.is_bitpacked
                || c.packed_bits.is_some()
                || c.fuse_group.is_some()
        })
    }) {
        "sub-word bit-packed or compressed column layout prevents direct SIMD lane loads/stores"
    } else if summary.has_branch {
        "divergent control-flow branch inside loop body"
    } else {
        "non-elementwise or loop-carried dependency blocks contiguous SIMD vectorization"
    }
}

#[allow(clippy::too_many_arguments)]
fn check_fn_perf_stmts(
    stmts: &[StmtId],
    module: &Module,
    dir: &DirModule,
    dir_fn: &DirFn,
    var_regions: &mut BTreeMap<String, String>,
    loop_depth: u32,
    diags: &mut DiagnosticBag,
) {
    let arena = &module.arena;
    let fn_wants_simd = dir_fn.is_hot || dir_fn.is_vectorize;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { ty, name, init, .. } => {
                if loop_depth > 0 {
                    check_expr_redundant_epoch(*init, module, dir, dir_fn, var_regions, diags);
                }
                let vname = arena.text.resolve(*name);
                if let Some(t) = ty {
                    let rname = unwrap_alias_type_ref(t, &dir.type_aliases).name;
                    if dir.region_index.contains_key(&rname) {
                        var_regions.insert(vname.to_string(), rname);
                    }
                } else if let Some(rname) = extract_region_init_target(*init, arena) {
                    if dir.region_index.contains_key(rname) {
                        var_regions.insert(vname.to_string(), rname.to_string());
                    }
                }
            }
            Stmt::Assign { target, value, .. } => {
                if loop_depth > 0 {
                    check_expr_redundant_epoch(*target, module, dir, dir_fn, var_regions, diags);
                    check_expr_redundant_epoch(*value, module, dir, dir_fn, var_regions, diags);
                }
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                if loop_depth > 0 {
                    check_expr_redundant_epoch(*e, module, dir, dir_fn, var_regions, diags);
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let branch = if dir.comptime_branches.get(&sid).copied().unwrap_or(false) {
                        then_body
                    } else {
                        else_body
                    };
                    check_fn_perf_stmts(
                        branch,
                        module,
                        dir,
                        dir_fn,
                        var_regions,
                        loop_depth,
                        diags,
                    );
                } else {
                    if loop_depth > 0 {
                        check_expr_redundant_epoch(*cond, module, dir, dir_fn, var_regions, diags);
                    }
                    let mut t_vars = var_regions.clone();
                    check_fn_perf_stmts(
                        then_body,
                        module,
                        dir,
                        dir_fn,
                        &mut t_vars,
                        loop_depth,
                        diags,
                    );
                    let mut e_vars = var_regions.clone();
                    check_fn_perf_stmts(
                        else_body,
                        module,
                        dir,
                        dir_fn,
                        &mut e_vars,
                        loop_depth,
                        diags,
                    );
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                if loop_depth > 0 {
                    check_expr_redundant_epoch(*init, module, dir, dir_fn, var_regions, diags);
                }
                let mut b_vars = var_regions.clone();
                check_fn_perf_stmts(body, module, dir, dir_fn, &mut b_vars, loop_depth, diags);
                let mut e_vars = var_regions.clone();
                check_fn_perf_stmts(
                    else_body,
                    module,
                    dir,
                    dir_fn,
                    &mut e_vars,
                    loop_depth,
                    diags,
                );
            }
            Stmt::Switch { scrutinee, arms } => {
                if loop_depth > 0 {
                    check_expr_redundant_epoch(*scrutinee, module, dir, dir_fn, var_regions, diags);
                }
                for arm in arms {
                    let mut a_vars = var_regions.clone();
                    check_fn_perf_stmts(
                        &arm.body,
                        module,
                        dir,
                        dir_fn,
                        &mut a_vars,
                        loop_depth,
                        diags,
                    );
                }
            }
            Stmt::Foreach {
                parallel,
                region_expr,
                body,
                ..
            } => {
                if loop_depth > 0 {
                    check_expr_redundant_epoch(
                        *region_expr,
                        module,
                        dir,
                        dir_fn,
                        var_regions,
                        diags,
                    );
                }
                if (*parallel || fn_wants_simd) && !dir_fn.vectorizable_loops.contains(&sid) {
                    let reg_opt = extract_ident_var(module, *region_expr)
                        .and_then(|v| var_regions.get(&v))
                        .and_then(|rn| dir.region_index.get(rn))
                        .map(|&idx| &dir.regions[idx]);
                    let blocker = describe_simd_blocker(body, reg_opt, module, dir);
                    let loop_label = if *parallel {
                        "`parallel foreach`"
                    } else if dir_fn.is_vectorize {
                        "`foreach` in `[Vectorize]` function"
                    } else {
                        "`foreach` in `[Hot]` function"
                    };
                    emit_perf_warning(
                        diags,
                        "DK-W801",
                        format!(
                            "SIMD auto-vectorization blocked on {loop_label} in `{}`: {blocker}",
                            dir_fn.name
                        ),
                        arena.stmt_span(sid),
                        "hoist function calls and divergent control flow out of the hot loop, or split structural layout mutations into a separate pass",
                        "foreach (var e in r) { /* pure contiguous arithmetic over columns */ }",
                    );
                }
                let mut b_vars = var_regions.clone();
                check_fn_perf_stmts(
                    body,
                    module,
                    dir,
                    dir_fn,
                    &mut b_vars,
                    loop_depth + 1,
                    diags,
                );
            }
            Stmt::While { cond, body } => {
                check_expr_redundant_epoch(*cond, module, dir, dir_fn, var_regions, diags);
                let mut b_vars = var_regions.clone();
                check_fn_perf_stmts(
                    body,
                    module,
                    dir,
                    dir_fn,
                    &mut b_vars,
                    loop_depth + 1,
                    diags,
                );
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut f_vars = var_regions.clone();
                if let Some(i) = init {
                    check_fn_perf_stmts(&[*i], module, dir, dir_fn, &mut f_vars, loop_depth, diags);
                }
                if let Some(c) = cond {
                    check_expr_redundant_epoch(*c, module, dir, dir_fn, &f_vars, diags);
                }
                if let Some(s) = step {
                    check_fn_perf_stmts(
                        &[*s],
                        module,
                        dir,
                        dir_fn,
                        &mut f_vars,
                        loop_depth + 1,
                        diags,
                    );
                }
                check_fn_perf_stmts(
                    body,
                    module,
                    dir,
                    dir_fn,
                    &mut f_vars,
                    loop_depth + 1,
                    diags,
                );
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                if loop_depth > 0 {
                    check_expr_redundant_epoch(*start, module, dir, dir_fn, var_regions, diags);
                    check_expr_redundant_epoch(*end, module, dir, dir_fn, var_regions, diags);
                }
                let mut b_vars = var_regions.clone();
                check_fn_perf_stmts(
                    body,
                    module,
                    dir,
                    dir_fn,
                    &mut b_vars,
                    loop_depth + 1,
                    diags,
                );
            }
            Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::Snapshot { body, .. } => {
                let mut b_vars = var_regions.clone();
                check_fn_perf_stmts(body, module, dir, dir_fn, &mut b_vars, loop_depth, diags);
            }
            Stmt::GhostBlock(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn check_expr_redundant_epoch(
    expr_id: ExprId,
    module: &Module,
    dir: &DirModule,
    dir_fn: &DirFn,
    var_regions: &BTreeMap<String, String>,
    diags: &mut DiagnosticBag,
) {
    let arena = &module.arena;
    match arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            let cu = unwrap_grouped(arena, *callee);
            if let Expr::Field { base, field } = arena.expr(cu) {
                let method = arena.text.resolve(*field);
                if matches!(method, "Get" | "TryGet") {
                    if let Some(r_var) = extract_ident_var(module, *base) {
                        let reg_name_opt = var_regions.get(&r_var).cloned().or_else(|| {
                            dir.expr_types
                                .get(base)
                                .map(|tr| unwrap_alias_type_ref(tr, &dir.type_aliases).name)
                                .filter(|n| dir.region_index.contains_key(n))
                        });
                        if let Some(reg_name) = reg_name_opt {
                            if let Some(&r_idx) = dir.region_index.get(&reg_name) {
                                let reg = &dir.regions[r_idx];
                                if reg.is_monotonic || dir_fn.is_destroy_free(&reg_name) {
                                    emit_perf_warning(
                                        diags,
                                        "DK-W803",
                                        format!(
                                            "redundant epoch/liveness check `{r_var}.{method}(...)` inside loop in `Destroy`-free function `{}` on region `{reg_name}`",
                                            dir_fn.name
                                        ),
                                        arena.expr_span(expr_id),
                                        format!(
                                            "`{reg_name}` is `S-`-free here; prove handles once into `ProvenId<{reg_name}>` and index `{r_var}[id].Col`, or use `query({r_var}) |> join(...)`"
                                        ),
                                        format!("{r_var}[provenId].Col"),
                                    );
                                }
                            }
                        }
                    }
                }
                check_expr_redundant_epoch(*base, module, dir, dir_fn, var_regions, diags);
            } else {
                check_expr_redundant_epoch(*callee, module, dir, dir_fn, var_regions, diags);
            }
            for &a in args {
                check_expr_redundant_epoch(a, module, dir, dir_fn, var_regions, diags);
            }
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Grouped(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        }
        | Expr::ErrVal(base)
        | Expr::OkVal(Some(base)) => {
            check_expr_redundant_epoch(*base, module, dir, dir_fn, var_regions, diags);
        }
        Expr::BitIndex { base, bit } => {
            check_expr_redundant_epoch(*base, module, dir, dir_fn, var_regions, diags);
            check_expr_redundant_epoch(*bit, module, dir, dir_fn, var_regions, diags);
        }
        Expr::BitSlice { base, hi, lo } => {
            check_expr_redundant_epoch(*base, module, dir, dir_fn, var_regions, diags);
            check_expr_redundant_epoch(*hi, module, dir, dir_fn, var_regions, diags);
            check_expr_redundant_epoch(*lo, module, dir, dir_fn, var_regions, diags);
        }
        Expr::Binary { lhs, rhs, .. } => {
            check_expr_redundant_epoch(*lhs, module, dir, dir_fn, var_regions, diags);
            check_expr_redundant_epoch(*rhs, module, dir, dir_fn, var_regions, diags);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, val) in fields {
                check_expr_redundant_epoch(val, module, dir, dir_fn, var_regions, diags);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            check_expr_redundant_epoch(*scrutinee, module, dir, dir_fn, var_regions, diags);
            for arm in arms {
                check_expr_redundant_epoch(arm.value, module, dir, dir_fn, var_regions, diags);
            }
        }
        Expr::InterpStr(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    check_expr_redundant_epoch(*e, module, dir, dir_fn, var_regions, diags);
                }
            }
        }
        _ => {}
    }
}

fn extract_step_region_params(
    stmt_id: StmtId,
    module: &Module,
    pipe_region_params: &BTreeMap<String, String>,
) -> (Option<String>, Vec<(String, String)>) {
    let arena = &module.arena;
    let mut callee_name = None;
    let mut touched = Vec::new();
    if let Stmt::ExprStmt(eid) = arena.stmt(stmt_id) {
        let u = unwrap_grouped(arena, *eid);
        if let Expr::Call { callee, args } = arena.expr(u) {
            let cu = unwrap_grouped(arena, *callee);
            match arena.expr(cu) {
                Expr::Ident(sym) => {
                    callee_name = Some(arena.text.resolve(*sym).to_string());
                }
                Expr::Field { base, field } => {
                    callee_name = Some(arena.text.resolve(*field).to_string());
                    if let Some(v) = extract_ident_var(module, *base) {
                        if let Some(reg) = pipe_region_params.get(&v) {
                            touched.push((v, reg.clone()));
                        }
                    }
                }
                _ => {}
            }
            for &arg in args {
                if let Some(v) = extract_ident_var(module, arg) {
                    if let Some(reg) = pipe_region_params.get(&v) {
                        if !touched.iter().any(|(p, _)| p == &v) {
                            touched.push((v, reg.clone()));
                        }
                    }
                }
            }
        }
    }
    (callee_name, touched)
}

fn fn_has_indirect_or_reduction_on_region(
    callee_name: &str,
    module: &Module,
    dir: &DirModule,
) -> bool {
    let Some(&f_idx) = dir.fn_index.get(callee_name) else {
        return false;
    };
    let f_ast = &module.functions[dir.functions[f_idx].ast_index];
    let FnBody::Block(stmts) = &f_ast.body else {
        return true;
    };
    let mut summary = LoopBlockerSummary::default();
    let mut foreach_count = 0usize;
    for &sid in stmts {
        if let Stmt::Foreach {
            reductions, body, ..
        } = module.arena.stmt(sid)
        {
            foreach_count += 1;
            if !reductions.is_empty() {
                return true;
            }
            scan_loop_blockers_stmts(body, module, &dir.comptime_branches, &mut summary);
        } else {
            scan_loop_blockers_stmts(&[sid], module, &dir.comptime_branches, &mut summary);
        }
    }
    foreach_count != 1
        || summary.has_indirect_handle_lookup
        || summary.has_nested_loop_or_query
        || summary.has_layout_mutation
}

fn is_numeric_type_name(name: &str) -> bool {
    matches!(
        name,
        "u8" | "byte" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64" | "f32" | "f64"
    )
}

/// Emits `U8` non-blocking `Severity::Warning` static performance diagnostics when
/// `dekker0 check --perf` is invoked.
pub fn check_perf_lints(module: &Module, dir: &DirModule, diags: &mut DiagnosticBag) {
    let module = dir.mono_module.as_ref().unwrap_or(module);

    // 1 & 3. `DK-W801` (Blocked SIMD Vectorization) & `DK-W803` (Redundant Epoch Check in S--Free Loop)
    for dir_fn in &dir.functions {
        if dir_fn.is_todo {
            continue;
        }
        let fn_decl = &module.functions[dir_fn.ast_index];
        let FnBody::Block(stmts) = &fn_decl.body else {
            continue;
        };
        let mut var_regions = BTreeMap::new();
        for p in &fn_decl.params {
            let rname = unwrap_alias_type_ref(&p.ty, &dir.type_aliases).name;
            if dir.region_index.contains_key(&rname) {
                var_regions.insert(p.name.clone(), rname);
            }
        }
        check_fn_perf_stmts(stmts, module, dir, dir_fn, &mut var_regions, 0, diags);
    }

    // 2. `DK-W802` (Unfused Adjacent Same-Region Pipeline Stages)
    for pipe in &dir.pipelines {
        let pipe_decl = &module.pipelines[pipe.ast_index];
        let mut pipe_region_params = BTreeMap::new();
        for p in &pipe_decl.params {
            let rname = unwrap_alias_type_ref(&p.ty, &dir.type_aliases).name;
            if dir.region_index.contains_key(&rname) {
                pipe_region_params.insert(p.name.clone(), rname);
            }
        }
        if pipe_region_params.is_empty() || pipe.waves.len() < 2 {
            continue;
        }

        for w in 0..(pipe.waves.len() - 1) {
            if pipe.waves[w].len() != 1 || pipe.waves[w + 1].len() != 1 {
                continue;
            }
            let step_a = pipe.waves[w][0];
            let step_b = pipe.waves[w + 1][0];
            let (callee_a, params_a) =
                extract_step_region_params(pipe_decl.steps[step_a], module, &pipe_region_params);
            let (callee_b, params_b) =
                extract_step_region_params(pipe_decl.steps[step_b], module, &pipe_region_params);

            let shared = params_a
                .iter()
                .find(|(p_name, _)| params_b.iter().any(|(pb, _)| pb == p_name));
            let Some((shared_param, shared_region)) = shared else {
                continue;
            };

            let is_fused = pipe
                .fused_wave_groups
                .iter()
                .any(|g| w >= g.start_wave && (w + 1) <= g.end_wave);
            if is_fused {
                continue;
            }

            let has_structural = pipe.step_effects[step_a]
                .iter()
                .chain(pipe.step_effects[step_b].iter())
                .any(|e| e.region == *shared_region && e.access.is_structural());
            let has_cascade = pipe
                .post_wave_cascades
                .get(&w)
                .is_some_and(|c| !c.is_empty());
            let reason = if has_structural {
                "structural mutation (`Spawn`/`Destroy`/`Merge`) modifies live slots between waves"
            } else if has_cascade {
                "automatic post-wave `[CascadeFrom]` orphan sweep separates the waves"
            } else if callee_a
                .as_deref()
                .is_some_and(|c| fn_has_indirect_or_reduction_on_region(c, module, dir))
                || callee_b
                    .as_deref()
                    .is_some_and(|c| fn_has_indirect_or_reduction_on_region(c, module, dir))
            {
                "cross-slot handle access, global reduction, or non-single-pass body prevents single-pass fusion"
            } else {
                "stage bodies could not be proven single-pass elementwise fusible (`F2`/`U3`)"
            };

            emit_perf_warning(
                diags,
                "DK-W802",
                format!(
                    "unfused adjacent pipeline waves {} (`{}`) and {} (`{}`) on `{shared_param}` (`{shared_region}`) in pipeline `{}`: {reason}",
                    w,
                    pipe.step_labels[step_a],
                    w + 1,
                    pipe.step_labels[step_b],
                    pipe.name
                ),
                module.arena.stmt_span(pipe_decl.steps[step_b]),
                format!(
                    "keep adjacent `{shared_region}` stages pure single-pass `foreach` loops free of `Spawn`/`Destroy` and cross-slot lookups so `F2`/`U3` fuses them into one DRAM stream"
                ),
                format!(
                    "void FusedStage({shared_region} {shared_param}) {{ foreach (var e in {shared_param}) {{ ... }} }}"
                ),
            );
        }
    }

    // 4. `DK-W804` (Cold `str` Metadata Column in Large Unsplit Region)
    for region in &dir.regions {
        let eff_cap = region.resizable_max_capacity.unwrap_or(region.capacity);
        if region.capacity < 1024 && eff_cap < 1024 {
            continue;
        }
        let has_hot_numeric = region.columns.iter().any(|c| {
            c.physical_index.is_some()
                && c.derived_expr.is_none()
                && !c.is_cold
                && c.is_synthesized_grad_for.is_none()
                && is_numeric_type_name(&unwrap_alias_type_ref(&c.ty, &dir.type_aliases).name)
        });
        if !has_hot_numeric {
            continue;
        }
        for col in &region.columns {
            if col.physical_index.is_none() || col.derived_expr.is_some() || col.is_cold {
                continue;
            }
            let base_ty = unwrap_alias_type_ref(&col.ty, &dir.type_aliases);
            if base_ty.name == "str" && base_ty.error_ty.is_none() {
                let col_span = find_region_col_span(module, &region.name, col);
                emit_perf_warning(
                    diags,
                    "DK-W804",
                    format!(
                        "non-`[Cold]` `str` metadata column `{}.{}` in large region (`capacity = {}`) mixes cold string pointers with hot numeric SoA columns",
                        region.name, col.name, region.capacity
                    ),
                    col_span,
                    "annotate rarely-touched string/label metadata columns with `[Cold]` (`M21`) to keep hot numeric TLB/RAM pages dense",
                    format!("[Cold] {} {};", col.ty.format_dekker(), col.name),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lower_to_dir;
    use dekker_front::diag::Severity;
    use dekker_front::parser::parse_module;

    fn check_src(src: &str) -> (Module, DirModule, DiagnosticBag) {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        (module, dir, diags)
    }

    #[test]
    fn f22_valid_replicated_region_custom_lattice_lww_and_merge_effects() {
        let src = r#"
namespace Test.CrdtValid;

pub lattice u64 MaxU64(u64 a, u64 b) {
    if (a >= b) {
        return a;
    }
    return b;
}

[Replicated]
pub region ReplicaState[64] {
    lattice(GCounter) u64 Hits;
    lattice(BitOr) u32 Flags;
    lattice(MaxU64) u64 HighScore;
    lattice(LWW, clock = UpdatedAt, replica = NodeId) i64 Payload;
    u64 UpdatedAt;
    u32 NodeId;
    derived u64 TotalScore = Hits + HighScore;
}

pub void SyncInto(ReplicaState dst, in ReplicaState src) {
    u64 sanity = MaxU64(10, 20);
    if (sanity > 0) {
        dst.Merge(src);
    }
}

pub u64 ReadHits(in ReplicaState r) {
    u64 acc = 0;
    foreach (var e in r) {
        acc += e.Hits;
    }
    return acc;
}

pipeline SyncThenRead(ReplicaState a, in ReplicaState b) {
    SyncInto(a, b);
    ReadHits(a);
}
"#;
        let (_m, dir, diags) = check_src(src);
        assert!(
            !diags.has_errors(),
            "unexpected errors:\n{}",
            diags.to_human("valid_crdt.dk")
        );

        let reg = &dir.regions[dir.region_index["ReplicaState"]];
        assert!(reg.is_replicated);

        let sync_fn = &dir.functions[dir.fn_index["SyncInto"]];
        assert!(sync_fn.inferred_effects.contains(&ColumnEffect {
            region: "ReplicaState".to_string(),
            column: "Hits".to_string(),
            access: ColumnAccess::Write,
        }));
        assert!(sync_fn.inferred_effects.contains(&ColumnEffect {
            region: "ReplicaState".to_string(),
            column: "Hits".to_string(),
            access: ColumnAccess::Read,
        }));
        assert!(sync_fn.inferred_effects.contains(&ColumnEffect {
            region: "ReplicaState".to_string(),
            column: "*".to_string(),
            access: ColumnAccess::Spawn,
        }));

        let pipe = &dir.pipelines[dir.pipeline_index["SyncThenRead"]];
        assert_eq!(pipe.waves.len(), 2);
    }

    #[test]
    fn f22_rejects_bad_lattices_replicated_violations_and_merge_errors() {
        let (_, _, d_impure) = check_src(
            r#"
namespace Test.ImpureLat;
[Capabilities(Io)]
lattice u64 BadPrint(u64 a, u64 b) {
    Print(a);
    return a;
}
"#,
        );
        assert!(d_impure.items().iter().any(|d| d.code == "DK-E325"));

        let (_, _, d_sig) = check_src(
            r#"
namespace Test.BadLatSig;
lattice str BadStr(str a, str b) {
    return a;
}
"#,
        );
        assert!(d_sig.items().iter().any(|d| d.code == "DK-E325"));

        let (_, _, d_outside) = check_src(
            r#"
namespace Test.OutsideRep;
region Plain[16] {
    lattice(Max) u64 Score;
}
"#,
        );
        assert!(d_outside.items().iter().any(|d| d.code == "DK-E325"));

        let (_, _, d_cols) = check_src(
            r#"
namespace Test.BadRepCols;
[Replicated]
region BadRep[16] {
    u64 RawUnmerged;
    str Label;
    lattice(GCounter) i32 SignedCounter;
}
"#,
        );
        let e325_count = d_cols
            .items()
            .iter()
            .filter(|d| d.code == "DK-E325")
            .count();
        assert!(
            e325_count >= 3,
            "expected >= 3 DK-E325 diagnostics, got:\n{}",
            d_cols.to_human("bad_cols.dk")
        );

        let (_, _, d_merge) = check_src(
            r#"
namespace Test.BadMerge;
[Replicated]
region Counters[16] {
    lattice(Max) u64 Val;
}
void ReadOnlyMerge(in Counters dst, in Counters src) {
    dst.Merge(src);
}
void SelfAliasMerge(Counters a) {
    a.Merge(a);
}
u64 ReadAll(in Counters c) {
    u64 s = 0;
    foreach (var e in c) { s += e.Val; }
    return s;
}
void ParallelRace(Counters a, in Counters b) {
    parallel {
        a.Merge(b);
        ReadAll(a);
    }
}
"#,
        );
        assert!(d_merge.items().iter().any(|d| d.code == "DK-E306"));
        assert!(d_merge.items().iter().any(|d| d.code == "DK-E502"));
        assert!(d_merge.items().iter().any(|d| d.code == "DK-E501"));
    }

    #[test]
    fn u8_perf_lints_emit_w801_w802_w803_w804_as_non_error_warnings() {
        let src = r#"
namespace Test.PerfLints;

region BigEntities[2048] {
    f32 PosX;
    f32 VelX;
    str DebugName;
}

[Monotonic]
region LookupTable[64] {
    u64 Weight;
}

u64 OpaqueHelper(u64 x) {
    return x + 1;
}

[Hot]
void SimStep(BigEntities e, in LookupTable lut, Id<LookupTable> targetId) {
    foreach (var row in e) {
        if (lut.TryGet(targetId)) {
            u64 w = OpaqueHelper(1);
            if (w > 0) {
                row.PosX = row.PosX + row.VelX;
            }
        }
    }
}

void StageSpawn(BigEntities e) {
    var id = e.SpawnDefault();
    if (e.TryGet(id)) {}
}

void StageIntegrate(BigEntities e) {
    foreach (var row in e) {
        row.PosX = row.PosX + row.VelX;
    }
}

pipeline StepWorld(BigEntities e) {
    StageSpawn(e);
    StageIntegrate(e);
}
"#;
        let (module, dir, mut diags) = check_src(src);
        assert!(
            !diags.has_errors(),
            "unexpected compile errors:\n{}",
            diags.to_human("perf.dk")
        );
        check_perf_lints(&module, &dir, &mut diags);
        assert!(
            !diags.has_errors(),
            "perf lints must be non-blocking warnings"
        );
        for code in ["DK-W801", "DK-W802", "DK-W803", "DK-W804"] {
            assert!(
                diags
                    .items()
                    .iter()
                    .any(|d| d.code == code && d.severity == Severity::Warning),
                "expected warning `{code}`, got:\n{}",
                diags.to_human("perf.dk")
            );
        }
    }

    #[test]
    fn f22_rejects_lww_companion_lattice_and_unordered_lww_without_replica() {
        // 1. Explicit `lattice(Min)` / `lattice(Max)` on LWW clock/replica companion columns -> DK-E325
        let (_, _, d_clock) = check_src(
            r#"
namespace Test.LwwCompanionLattice;
[Replicated]
region BadClock[16] {
    lattice(LWW, clock = Ts, replica = NodeId) u64 Val;
    lattice(Min) u64 Ts;
    lattice(Max) u32 NodeId;
}
"#,
        );
        let e325_clock = d_clock
            .items()
            .iter()
            .filter(|d| d.code == "DK-E325")
            .count();
        assert!(
            e325_clock >= 2,
            "expected >= 2 DK-E325 diagnostics for LWW companion lattice annotations, got:\n{}",
            d_clock.to_human("bad_clock.dk")
        );

        // 2. `LWW` without `replica` on `f32` or `struct` -> DK-E325
        let (_, _, d_float) = check_src(
            r#"
namespace Test.LwwFloatNoRep;
struct Pair { u32 A; u32 B; }
[Replicated]
region BadPayload[16] {
    lattice(LWW, clock = Ts) f32 Temp;
    lattice(LWW, clock = Ts) Pair P;
    u64 Ts;
}
"#,
        );
        let e325_payload = d_float
            .items()
            .iter()
            .filter(|d| d.code == "DK-E325")
            .count();
        assert!(
            e325_payload >= 2,
            "expected >= 2 DK-E325 diagnostics for float/struct LWW without replica, got:\n{}",
            d_float.to_human("bad_payload.dk")
        );

        // 3. `LWW` WITH `replica` on `f32` and `struct` is valid
        let (_, _, d_ok) = check_src(
            r#"
namespace Test.LwwFloatWithRep;
struct Pair { u32 A; u32 B; }
[Replicated]
region GoodPayload[16] {
    lattice(LWW, clock = Ts, replica = NodeId) f32 Temp;
    lattice(LWW, clock = Ts, replica = NodeId) Pair P;
    u64 Ts;
    u32 NodeId;
}
"#,
        );
        assert!(
            !d_ok.has_errors(),
            "expected no errors when replica tie-breaker is provided:\n{}",
            d_ok.to_human("good_payload.dk")
        );
    }

    #[test]
    fn f22_propagates_impl_method_merge_effects_and_catches_parallel_race() {
        let src = r#"
namespace Test.ImplMergeEffects;

[Replicated]
region Counters[16] {
    lattice(Max) u64 Val;
}

interface Replicable {
    void SyncFrom(in Counters other);
}

implement Replicable for Counters {
    void SyncFrom(in Counters other) {
        self.Merge(other);
    }
}

void Wrapper(Counters a, in Counters b) {
    a.SyncFrom(b);
}

u64 ReadAll(in Counters c) {
    u64 acc = 0;
    foreach (var e in c) {
        acc += e.Val;
    }
    return acc;
}

void ParallelRace(Counters a, in Counters b) {
    parallel {
        a.SyncFrom(b);
        ReadAll(a);
    }
}
"#;
        let (module, mut dir, diags) = check_src(src);
        assert!(
            diags.items().iter().any(|d| d.code == "DK-E501"),
            "expected DK-E501 parallel race via implement method Merge, got:\n{}",
            diags.to_human("impl_merge.dk")
        );
        let wrapper = &dir.functions[dir.fn_index["Wrapper"]];
        assert!(
            wrapper.inferred_effects.contains(&ColumnEffect {
                region: "Counters".to_string(),
                column: "Val".to_string(),
                access: ColumnAccess::Write,
            }),
            "expected Wrapper to inherit Counters.Val Write effect from Counters.SyncFrom"
        );

        let mut impl_effs = BTreeMap::new();
        let mut rec_diags = DiagnosticBag::new();
        record_impl_merge_effects(
            &module,
            &dir.regions,
            &dir.region_index,
            &dir.type_aliases,
            &dir.comptime_branches,
            &mut dir.functions,
            &mut impl_effs,
            &mut rec_diags,
        );
        assert!(
            impl_effs
                .get("Counters.SyncFrom")
                .is_some_and(|e| e.contains(&ColumnEffect {
                    region: "Counters".to_string(),
                    column: "Val".to_string(),
                    access: ColumnAccess::Write,
                }) && e.contains(&ColumnEffect {
                    region: "Counters".to_string(),
                    column: "*".to_string(),
                    access: ColumnAccess::Spawn,
                })),
            "expected record_impl_merge_effects to populate Counters.SyncFrom effects: {impl_effs:?}"
        );
    }
}
