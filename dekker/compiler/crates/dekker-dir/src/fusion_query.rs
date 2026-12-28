#![forbid(unsafe_code)]

//! P2.9 Shard C (`dekker-dir`):
//! - `F2`/`U3` Cross-Function Polyhedral Pipeline Wave Fusion (`DirPipeline.fused_wave_groups`)
//! - `F7` Multi-Region `query |>` (`join`, `semi_join`, `where`, `map`, `group_by`, `sum`, `min`, `max`, `count`)

use std::collections::{BTreeMap, BTreeSet};

use crate::check::{Checker, FnCtx, Local, Ty};
use crate::refinement::{unwrap_alias_type_ref, ResolvedTypeAlias};
use crate::{
    fk_target_region_of_type, ColumnAccess, DirFn, DirPipeline, DirPolicy, DirRegion,
    FusedWaveGroup, OverlayAliasGroup,
};
use dekker_front::ast::{
    AstArena, BinaryOp, Expr, ExprId, FnBody, FnDecl, InterpPart, LambdaBody, Module, ParamMode,
    QueryStage, Stmt, StmtId, SwitchPattern, TypeRef, UnaryOp,
};
use dekker_front::diag::{DiagnosticBag, Span};

/// Join flavor for `F7` multi-region queries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QueryJoinKind {
    #[default]
    None,
    InnerJoin,
    SemiJoin,
}

/// Execution strategy selected by the `F7` multi-region query planner (`QueryJoinPlan`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum QueryJoinPlan {
    /// Single-region query (no primary `join` or `semi_join`).
    #[default]
    SingleRegion,
    /// O(1) direct foreign-key slot probe (`dk_region_try_get` / `dk_region_try_get_monotonic` /
    /// `dk_region_try_get_slot`) when the join predicate compares `a.FkCol` (`Id<R2>`/`ProvenId<R2>`)
    /// with `b` / `b.Id` (or `b.FkCol` with `a` / `a.Id`, or `.Slot == .Slot`), plus optional
    /// residual `&&` conjuncts checked after the O(1) probe.
    DirectForeignKey {
        /// `true` when LHS owns the FK pointing to RHS (`a.Fk == b` / `a.Fk == b.Id`);
        /// `false` when RHS owns the FK pointing to LHS (`b.Fk == a` / `b.Fk == a.Id`).
        fk_on_lhs: bool,
        /// Physical column name on the FK-owning cursor.
        fk_col: String,
        /// `true` when comparing `.Slot` directly rather than full `DkId` handle identity.
        slot_comparison: bool,
        /// Remaining top-level `&&` predicate conjuncts evaluated on the probed `(a, b)` pair.
        extra_preds: Vec<ExprId>,
    },
    /// Zero-`malloc` hash equi-join (`lhs_key == rhs_key`) over hashable scalar/handle keys,
    /// preserving ascending RHS live-slot order, plus optional residual `&&` conjuncts.
    HashEquiJoin {
        lhs_key_expr: ExprId,
        rhs_key_expr: ExprId,
        extra_preds: Vec<ExprId>,
    },
    /// Bounded zero-`malloc` 64-slot liveness-word (`TZCNT`) scan for arbitrary predicates.
    NestedLiveScan,
}

/// Backwards-compatible alias for `QueryJoinPlan`.
pub type QueryJoinStrategy = QueryJoinPlan;

/// Additional `semi_join` filter plan when a query chains `semi_join` alongside `join`
/// (or chains multiple `semi_join` filters).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraSemiJoinPlan {
    pub stage_index: usize,
    pub rhs_region: String,
    pub join_plan: QueryJoinPlan,
}

/// Grouping strategy for `F7` `group_by(x => key)` queries.
///
/// Group aggregation semantics before terminal aggregate:
/// - `|> group_by(k) |> count()` -> `u32` number of distinct key groups among matching live rows.
/// - `|> group_by(k) |> max(v)` -> `T?` maximum per-group sum (`max_g sum_{x in g} v(x)`).
/// - `|> group_by(k) |> min(v)` -> `T?` minimum per-group sum (`min_g sum_{x in g} v(x)`).
/// - `|> group_by(k) |> sum(v)` -> `T?` total across distinct per-group sums (`sum_g sum_{x in g} v(x)`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum QueryGroupStrategy {
    #[default]
    None,
    /// Zero-`malloc` open-addressing hash table: stack-allocated for static capacities `<= 1024`,
    /// or `dk_vm_reserve`/`dk_vm_commit` virtual-memory slab (released before query completes)
    /// for capacities `> 1024` or `[Resizable]` regions.
    OpenAddressing {
        key_expr: ExprId,
        key_ty: Option<TypeRef>,
        use_vm_slab: bool,
        max_groups: u32,
    },
}

/// Shared DIR plan for an `F7` multi-region or extended `query(...) |> ...` expression.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MultiRegionQueryPlan {
    pub source_region: String,
    pub joined_region: Option<String>,
    pub primary_join_stage_index: Option<usize>,
    pub join_kind: QueryJoinKind,
    pub join_plan: QueryJoinPlan,
    pub pre_semi_joins: Vec<ExtraSemiJoinPlan>,
    pub post_semi_joins: Vec<ExtraSemiJoinPlan>,
    pub group_by_expr: Option<ExprId>,
    pub group_strategy: QueryGroupStrategy,
    pub has_map: bool,
    pub terminal_op: String,
    pub result_ty: Option<TypeRef>,
    pub is_in_return_pos: bool,
}

// ============================================================================
// `F7` Typechecking (`check_query_expr`)
// ============================================================================

fn region_has_column(checker: &Checker<'_>, ctx: &FnCtx<'_>, region: &str, col: &str) -> bool {
    checker
        .regions
        .get(region)
        .is_some_and(|info| info.columns.contains_key(col))
        || ctx
            .schema_bounds
            .get(region)
            .and_then(|schema| checker.schemas.get(schema))
            .is_some_and(|cols| cols.contains_key(col))
}

fn bare_cursor_region(expr_id: ExprId, checker: &Checker<'_>, ctx: &FnCtx<'_>) -> Option<String> {
    let arena = &checker.module.arena;
    let u = unwrap_grouped(expr_id, arena);
    let Expr::Ident(sym) = arena.expr(u) else {
        return None;
    };
    let name = arena.text.resolve(*sym);
    let local = checker.lookup(ctx, name)?;
    let Ty::Cursor { region } = local.ty else {
        return None;
    };
    (!region.is_empty()).then_some(region)
}

fn synthetic_cursor_id_region(
    expr_id: ExprId,
    checker: &Checker<'_>,
    ctx: &FnCtx<'_>,
) -> Option<String> {
    let arena = &checker.module.arena;
    let Expr::Field { base, field } = arena.expr(expr_id) else {
        return None;
    };
    if arena.text.resolve(*field) != "Id" {
        return None;
    }
    let base_u = unwrap_grouped(*base, arena);
    let Expr::Ident(bsym) = arena.expr(base_u) else {
        return None;
    };
    let bname = arena.text.resolve(*bsym);
    let local = checker.lookup(ctx, bname)?;
    let Ty::Cursor { region } = local.ty else {
        return None;
    };
    if !region.is_empty() && !region_has_column(checker, ctx, &region, "Id") {
        Some(region)
    } else {
        None
    }
}

fn expr_has_query_cursor_handle(expr_id: ExprId, checker: &Checker<'_>, ctx: &FnCtx<'_>) -> bool {
    if synthetic_cursor_id_region(expr_id, checker, ctx).is_some() {
        return true;
    }
    let arena = &checker.module.arena;
    match arena.expr(expr_id) {
        Expr::Binary {
            op: BinaryOp::Eq | BinaryOp::Ne,
            lhs,
            rhs,
        } if bare_cursor_region(*lhs, checker, ctx).is_some()
            || bare_cursor_region(*rhs, checker, ctx).is_some() =>
        {
            true
        }
        Expr::Grouped(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Field { base: inner, .. }
        | Expr::OptionalField { base: inner, .. }
        | Expr::NumericConversion {
            receiver: inner, ..
        }
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::Try(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner)
        | Expr::IsPattern {
            scrutinee: inner, ..
        } => expr_has_query_cursor_handle(*inner, checker, ctx),
        Expr::Binary { lhs, rhs, .. } => {
            expr_has_query_cursor_handle(*lhs, checker, ctx)
                || expr_has_query_cursor_handle(*rhs, checker, ctx)
        }
        Expr::BitIndex { base, bit } => {
            expr_has_query_cursor_handle(*base, checker, ctx)
                || expr_has_query_cursor_handle(*bit, checker, ctx)
        }
        Expr::BitSlice { base, hi, lo } => {
            expr_has_query_cursor_handle(*base, checker, ctx)
                || expr_has_query_cursor_handle(*hi, checker, ctx)
                || expr_has_query_cursor_handle(*lo, checker, ctx)
        }
        Expr::Call { callee, args } => {
            expr_has_query_cursor_handle(*callee, checker, ctx)
                || args
                    .iter()
                    .any(|&a| expr_has_query_cursor_handle(a, checker, ctx))
        }
        _ => false,
    }
}

fn extract_handle_region_from_ty(ty: &Ty) -> Option<&str> {
    match ty {
        Ty::Id { region }
        | Ty::ProvenId { region }
        | Ty::OwnedId { region }
        | Ty::OwnedProto { region, .. } => Some(region.as_str()),
        Ty::Optional(inner) => extract_handle_region_from_ty(inner),
        _ => None,
    }
}

fn record_grouped_expr_type(checker: &mut Checker<'_>, mut expr_id: ExprId, ty: &Ty) {
    loop {
        checker.record_expr_type(expr_id, ty);
        match checker.module.arena.expr(expr_id) {
            Expr::Grouped(inner) => expr_id = *inner,
            _ => break,
        }
    }
}

/// Typechecks a query lambda expression, allowing direct foreign-key cursor comparisons
/// (`a.FkCol == b`, `b == a.FkCol`, `a.FkCol == b.Id`) while delegating all standard
/// expressions directly to `Checker::check_expr`.
fn check_query_lambda_expr(checker: &mut Checker<'_>, ctx: &mut FnCtx<'_>, eid: ExprId) -> Ty {
    if !expr_has_query_cursor_handle(eid, checker, ctx) {
        return checker.check_expr(ctx, eid);
    }
    let span = checker.module.arena.expr_span(eid);
    if let Some(reg) = synthetic_cursor_id_region(eid, checker, ctx) {
        let ty = Ty::Id { region: reg };
        checker.record_expr_type(eid, &ty);
        return ty;
    }
    match checker.module.arena.expr(eid).clone() {
        Expr::Grouped(inner) => {
            let ty = check_query_lambda_expr(checker, ctx, inner);
            checker.record_expr_type(eid, &ty);
            ty
        }
        Expr::Unary {
            op: UnaryOp::Not,
            rhs,
        } => {
            let rty = check_query_lambda_expr(checker, ctx, rhs);
            if !matches!(rty, Ty::Bool | Ty::Unknown) {
                checker.err(
                    "DK-E303",
                    format!("logical `!` expects `bool`, found `{}`", rty.display()),
                    span,
                );
            }
            checker.record_expr_type(eid, &Ty::Bool);
            Ty::Bool
        }
        Expr::Binary {
            op: BinaryOp::And | BinaryOp::Or,
            lhs,
            rhs,
        } => {
            let lty = check_query_lambda_expr(checker, ctx, lhs);
            let rty = check_query_lambda_expr(checker, ctx, rhs);
            if !matches!(lty, Ty::Bool | Ty::Unknown) || !matches!(rty, Ty::Bool | Ty::Unknown) {
                checker.err(
                    "DK-E303",
                    format!(
                        "logical operands must be `bool`, found `{}` and `{}`",
                        lty.display(),
                        rty.display()
                    ),
                    span,
                );
            }
            checker.record_expr_type(eid, &Ty::Bool);
            Ty::Bool
        }
        Expr::Binary {
            op: BinaryOp::Eq | BinaryOp::Ne,
            lhs,
            rhs,
        } => {
            let lhs_bare = bare_cursor_region(lhs, checker, ctx);
            let rhs_bare = bare_cursor_region(rhs, checker, ctx);
            if lhs_bare.is_none()
                && rhs_bare.is_none()
                && !expr_has_query_cursor_handle(lhs, checker, ctx)
                && !expr_has_query_cursor_handle(rhs, checker, ctx)
            {
                return checker.check_expr(ctx, eid);
            }
            let lty = if let Some(reg) = lhs_bare {
                let ty = Ty::Id { region: reg };
                record_grouped_expr_type(checker, lhs, &ty);
                ty
            } else {
                check_query_lambda_expr(checker, ctx, lhs)
            };
            let rty = if let Some(reg) = rhs_bare {
                let ty = Ty::Id { region: reg };
                record_grouped_expr_type(checker, rhs, &ty);
                ty
            } else {
                check_query_lambda_expr(checker, ctx, rhs)
            };
            let lhs_is_none = matches!(
                checker
                    .module
                    .arena
                    .expr(unwrap_grouped(lhs, &checker.module.arena)),
                Expr::NoneLit
            );
            let rhs_is_none = matches!(
                checker
                    .module
                    .arena
                    .expr(unwrap_grouped(rhs, &checker.module.arena)),
                Expr::NoneLit
            );
            match (
                extract_handle_region_from_ty(&lty),
                extract_handle_region_from_ty(&rty),
            ) {
                (Some(lr), Some(rr)) => {
                    if !lr.is_empty() && !rr.is_empty() && lr != rr {
                        checker.err(
                            "DK-E303",
                            format!(
                                "comparison operands have incompatible handle regions `{lr}` and `{rr}`"
                            ),
                            span,
                        );
                    }
                }
                (Some(_), None) if !matches!(rty, Ty::Unknown | Ty::IntLit) && !rhs_is_none => {
                    checker.err(
                        "DK-E303",
                        format!(
                            "comparison operands have incompatible types `{}` and `{}`",
                            lty.display(),
                            rty.display()
                        ),
                        span,
                    );
                }
                (None, Some(_)) if !matches!(lty, Ty::Unknown | Ty::IntLit) && !lhs_is_none => {
                    checker.err(
                        "DK-E303",
                        format!(
                            "comparison operands have incompatible types `{}` and `{}`",
                            lty.display(),
                            rty.display()
                        ),
                        span,
                    );
                }
                _ => {}
            }
            checker.record_expr_type(eid, &Ty::Bool);
            Ty::Bool
        }
        _ => checker.check_expr(ctx, eid),
    }
}

fn is_valid_group_by_key_ty(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Int { .. }
            | Ty::IntLit
            | Ty::Bool
            | Ty::Enum(_)
            | Ty::Id { .. }
            | Ty::ProvenId { .. }
            | Ty::TextId
            | Ty::Unknown
    )
}

fn bind_query_cursor(checker: &Checker<'_>, ctx: &mut FnCtx<'_>, param_name: String, region: &str) {
    ctx.scopes.last_mut().unwrap().insert(
        param_name.clone(),
        Local {
            ty: Ty::Cursor {
                region: region.to_string(),
            },
            mode: ParamMode::Default,
            mutable_region: false,
            is_constant: false,
            const_value: None,
            is_ghost: ctx.in_ghost,
        },
    );
    if !region.is_empty() && checker.is_frame_region(region) {
        ctx.mark_frame_handles_in_current_scope(
            param_name.clone(),
            BTreeSet::from([region.to_string()]),
        );
    }
    if !region.is_empty() && checker.is_compactable_region(region) {
        ctx.mark_compact_handles_in_current_scope(param_name, BTreeSet::from([region.to_string()]));
    }
}

fn bind_query_stage_params(
    checker: &Checker<'_>,
    ctx: &mut FnCtx<'_>,
    stage: &QueryStage,
    source_region: &str,
    mapped_ty: Option<&Ty>,
    second_region: Option<&str>,
) {
    let p1 = checker
        .module
        .arena
        .text
        .resolve(stage.lambda_param)
        .to_string();
    if let Some(mty) = mapped_ty {
        ctx.scopes.last_mut().unwrap().insert(
            p1,
            Local {
                ty: mty.clone(),
                mode: ParamMode::Default,
                mutable_region: false,
                is_constant: false,
                const_value: None,
                is_ghost: ctx.in_ghost,
            },
        );
    } else {
        bind_query_cursor(checker, ctx, p1, source_region);
    }
    if let Some(sp) = stage.second_param {
        let p2 = checker.module.arena.text.resolve(sp).to_string();
        bind_query_cursor(checker, ctx, p2, second_region.unwrap_or(""));
    }
}

pub(crate) fn check_query_expr(
    checker: &mut Checker<'_>,
    ctx: &mut FnCtx<'_>,
    _expr_id: ExprId,
    source: ExprId,
    stages: &[QueryStage],
    span: Span,
) -> Ty {
    if ctx.in_derived_expr {
        checker.err(
            "DK-E303",
            "`query(...)` is forbidden inside pure `derived` column expressions".into(),
            span,
        );
        return Ty::Unknown;
    }
    let sty = checker.check_expr(ctx, source);
    let region = match sty {
        Ty::Region(n) => n,
        Ty::Unknown => String::new(),
        other => {
            checker.err(
                "DK-E303",
                format!(
                    "`query(...)` source must be a region, found `{}`",
                    other.display()
                ),
                checker.module.arena.expr_span(source),
            );
            String::new()
        }
    };

    if stages.is_empty() {
        checker.err(
            "DK-E325",
            "`query(...)` requires at least one `|>` stage".into(),
            span,
        );
        return Ty::Unknown;
    }

    let mut joined_region: Option<String> = None;
    let mut mapped_ty: Option<Ty> = None;
    let mut pending_group_by: Option<Span> = None;
    let mut has_group_by = false;
    let mut terminal_op: Option<&str> = None;
    let mut last = Ty::Unknown;

    for stage in stages {
        if let Some(prev_term) = terminal_op {
            checker.err(
                "DK-E325",
                format!(
                    "query stage `{}` cannot appear after terminal aggregate `{}`",
                    stage.op, prev_term
                ),
                stage.span,
            );
        }
        if pending_group_by.is_some()
            && !matches!(stage.op.as_str(), "count" | "sum" | "min" | "max" | "any")
        {
            checker.err(
                "DK-E325",
                "`group_by(...)` must be followed by a terminal aggregate (`count()`, `sum(...)`, `min(...)`, `max(...)`, or `any(...)`)"
                    .into(),
                stage.span,
            );
            pending_group_by = None;
        }

        match stage.op.as_str() {
            "join" | "semi_join" => {
                if mapped_ty.is_some() {
                    checker.err(
                        "DK-E325",
                        format!("`{}` cannot appear after a `map(...)` projection", stage.op),
                        stage.span,
                    );
                }
                if stage.op == "join" && joined_region.is_some() {
                    checker.err(
                        "DK-E325",
                        "at most one active `join(...)` cursor pair is supported per `query`; use `semi_join(...)` for additional filters"
                            .into(),
                        stage.span,
                    );
                }
                if has_group_by {
                    checker.err(
                        "DK-E325",
                        format!("query stage `{}` must appear before `group_by`", stage.op),
                        stage.span,
                    );
                }
                let rhs_region_name = if let Some(rhs) = stage.rhs_region {
                    match checker.check_expr(ctx, rhs) {
                        Ty::Region(rn) => rn,
                        Ty::Unknown => String::new(),
                        other => {
                            checker.err(
                                "DK-E325",
                                format!(
                                    "`{}` target must be a region, found `{}`",
                                    stage.op,
                                    other.display()
                                ),
                                checker.module.arena.expr_span(rhs),
                            );
                            String::new()
                        }
                    }
                } else {
                    checker.err(
                        "DK-E325",
                        format!("`{}` requires a target region argument", stage.op),
                        stage.span,
                    );
                    String::new()
                };

                if stage.second_param.is_none() {
                    checker.err(
                        "DK-E325",
                        format!(
                            "`{}` requires a 2-parameter predicate `(a, b) => pred`",
                            stage.op
                        ),
                        stage.span,
                    );
                }

                ctx.push_scope();
                bind_query_stage_params(
                    checker,
                    ctx,
                    stage,
                    &region,
                    None,
                    Some(rhs_region_name.as_str()),
                );
                let pty = check_query_lambda_expr(checker, ctx, stage.lambda_body);
                if !matches!(pty, Ty::Bool | Ty::Unknown) {
                    checker.err(
                        "DK-E325",
                        format!(
                            "`{}` predicate must evaluate to `bool`, found `{}`",
                            stage.op,
                            pty.display()
                        ),
                        stage.span,
                    );
                }
                ctx.pop_scope();

                if stage.op == "join" && !rhs_region_name.is_empty() {
                    joined_region = Some(rhs_region_name);
                }
                last = Ty::Bool;
            }
            "where" => {
                if stage.is_zero_arg(&checker.module.arena) || stage.rhs_region.is_some() {
                    checker.err(
                        "DK-E325",
                        "`where` expects a single predicate lambda `x => pred` or `(a, b) => pred`"
                            .into(),
                        stage.span,
                    );
                }
                if stage.second_param.is_some() && (joined_region.is_none() || mapped_ty.is_some())
                {
                    checker.err(
                        "DK-E325",
                        "2-parameter `where((a, b) => ...)` requires an active `join` stage (before any `map`)"
                            .into(),
                        stage.span,
                    );
                }
                ctx.push_scope();
                bind_query_stage_params(
                    checker,
                    ctx,
                    stage,
                    &region,
                    mapped_ty.as_ref(),
                    joined_region.as_deref(),
                );
                let pty = check_query_lambda_expr(checker, ctx, stage.lambda_body);
                if !matches!(pty, Ty::Bool | Ty::Unknown) {
                    checker.err(
                        "DK-E325",
                        format!(
                            "`where` predicate must evaluate to `bool`, found `{}`",
                            pty.display()
                        ),
                        stage.span,
                    );
                }
                ctx.pop_scope();
                last = Ty::Bool;
            }
            "map" => {
                if stage.is_zero_arg(&checker.module.arena) || stage.rhs_region.is_some() {
                    checker.err(
                        "DK-E325",
                        "`map` expects a projection lambda `x => expr` or `(a, b) => expr`".into(),
                        stage.span,
                    );
                }
                if stage.second_param.is_some() && (joined_region.is_none() || mapped_ty.is_some())
                {
                    checker.err(
                        "DK-E325",
                        "2-parameter `map((a, b) => ...)` requires an active `join` stage (before any prior `map`)"
                            .into(),
                        stage.span,
                    );
                }
                ctx.push_scope();
                bind_query_stage_params(
                    checker,
                    ctx,
                    stage,
                    &region,
                    mapped_ty.as_ref(),
                    joined_region.as_deref(),
                );
                let mty = check_query_lambda_expr(checker, ctx, stage.lambda_body);
                if matches!(mty, Ty::Void | Ty::Region(_) | Ty::Cursor { .. }) {
                    checker.err(
                        "DK-E325",
                        format!(
                            "`map` projection must produce a value type, found `{}`",
                            mty.display()
                        ),
                        stage.span,
                    );
                }
                ctx.pop_scope();
                mapped_ty = Some(mty.clone());
                last = mty;
            }
            "group_by" => {
                if has_group_by {
                    checker.err(
                        "DK-E325",
                        "duplicate `group_by` stage in `query`".into(),
                        stage.span,
                    );
                }
                if stage.is_zero_arg(&checker.module.arena) || stage.rhs_region.is_some() {
                    checker.err(
                        "DK-E325",
                        "`group_by` expects a key projection lambda `x => key`".into(),
                        stage.span,
                    );
                }
                if stage.second_param.is_some() && (joined_region.is_none() || mapped_ty.is_some())
                {
                    checker.err(
                        "DK-E325",
                        "2-parameter `group_by((a, b) => ...)` requires an active `join` stage (before any `map`)"
                            .into(),
                        stage.span,
                    );
                }
                ctx.push_scope();
                bind_query_stage_params(
                    checker,
                    ctx,
                    stage,
                    &region,
                    mapped_ty.as_ref(),
                    joined_region.as_deref(),
                );
                let kty = check_query_lambda_expr(checker, ctx, stage.lambda_body);
                if !is_valid_group_by_key_ty(&kty) {
                    checker.err(
                        "DK-E325",
                        format!(
                            "`group_by` key must be an integer, `enum`, `bool`, or `Id<R>`/`ProvenId<R>`, found `{}`",
                            kty.display()
                        ),
                        stage.span,
                    );
                }
                ctx.pop_scope();
                has_group_by = true;
                pending_group_by = Some(stage.span);
                last = kty;
            }
            "count" => {
                if !stage.is_zero_arg(&checker.module.arena) || stage.rhs_region.is_some() {
                    checker.err(
                        "DK-E325",
                        "`count()` takes zero arguments".into(),
                        stage.span,
                    );
                }
                pending_group_by = None;
                terminal_op = Some("count");
                last = Ty::Int {
                    signed: false,
                    bits: 32,
                };
            }
            "any" => {
                if stage.rhs_region.is_some() {
                    checker.err(
                        "DK-E325",
                        "`any` does not take a target region argument".into(),
                        stage.span,
                    );
                }
                if !stage.is_zero_arg(&checker.module.arena) {
                    if stage.second_param.is_some()
                        && (joined_region.is_none() || mapped_ty.is_some())
                    {
                        checker.err(
                            "DK-E325",
                            "2-parameter `any((a, b) => ...)` requires an active `join` stage (before any `map`)"
                                .into(),
                            stage.span,
                        );
                    }
                    ctx.push_scope();
                    bind_query_stage_params(
                        checker,
                        ctx,
                        stage,
                        &region,
                        mapped_ty.as_ref(),
                        joined_region.as_deref(),
                    );
                    let pty = check_query_lambda_expr(checker, ctx, stage.lambda_body);
                    if !matches!(pty, Ty::Bool | Ty::Unknown) {
                        checker.err(
                            "DK-E325",
                            format!(
                                "`any` predicate must evaluate to `bool`, found `{}`",
                                pty.display()
                            ),
                            stage.span,
                        );
                    }
                    ctx.pop_scope();
                }
                pending_group_by = None;
                terminal_op = Some("any");
                last = Ty::Bool;
            }
            "sum" | "min" | "max" => {
                if stage.is_zero_arg(&checker.module.arena) || stage.rhs_region.is_some() {
                    checker.err(
                        "DK-E325",
                        format!(
                            "`{}` expects a numeric projection lambda `x => expr`",
                            stage.op
                        ),
                        stage.span,
                    );
                }
                if stage.second_param.is_some() && (joined_region.is_none() || mapped_ty.is_some())
                {
                    checker.err(
                        "DK-E325",
                        format!(
                            "2-parameter `{}`((a, b) => ...) requires an active `join` stage (before any `map`)",
                            stage.op
                        ),
                        stage.span,
                    );
                }
                ctx.push_scope();
                bind_query_stage_params(
                    checker,
                    ctx,
                    stage,
                    &region,
                    mapped_ty.as_ref(),
                    joined_region.as_deref(),
                );
                let vty = check_query_lambda_expr(checker, ctx, stage.lambda_body);
                if !vty.is_numeric() && !matches!(vty, Ty::Unknown) {
                    checker.err(
                        "DK-E325",
                        format!(
                            "`{}` projection must be numeric, found `{}`",
                            stage.op,
                            vty.display()
                        ),
                        stage.span,
                    );
                }
                ctx.pop_scope();
                pending_group_by = None;
                terminal_op = Some(match stage.op.as_str() {
                    "sum" => "sum",
                    "min" => "min",
                    _ => "max",
                });
                last = vty;
            }
            other => {
                checker.err(
                    "DK-E325",
                    format!(
                        "unknown query stage `{other}`; supported stages are `where`, `map`, `join`, `semi_join`, `group_by`, `count`, `any`, `sum`, `min`, and `max`"
                    ),
                    stage.span,
                );
                if !stage.is_zero_arg(&checker.module.arena) {
                    ctx.push_scope();
                    bind_query_stage_params(
                        checker,
                        ctx,
                        stage,
                        &region,
                        mapped_ty.as_ref(),
                        joined_region.as_deref(),
                    );
                    last = check_query_lambda_expr(checker, ctx, stage.lambda_body);
                    ctx.pop_scope();
                }
            }
        }
    }

    if let Some(gb_span) = pending_group_by {
        checker.err(
            "DK-E325",
            "`group_by(...)` must be followed by a terminal aggregate (`count()`, `sum(...)`, `min(...)`, `max(...)`, or `any(...)`)"
                .into(),
            gb_span,
        );
    }

    if matches!(terminal_op, Some("count" | "any")) {
        return last;
    }
    match last {
        Ty::Unknown => Ty::Optional(Box::new(Ty::IntLit)),
        other => Ty::Optional(Box::new(other)),
    }
}

// ============================================================================
// Shared AST Helpers
// ============================================================================

fn unwrap_grouped(mut id: ExprId, arena: &AstArena) -> ExprId {
    while let Expr::Grouped(inner) = arena.expr(id) {
        id = *inner;
    }
    id
}

fn unwrap_grouped_or_ref(mut id: ExprId, arena: &AstArena) -> ExprId {
    loop {
        match arena.expr(id) {
            Expr::Grouped(inner) | Expr::Ref(inner) => id = *inner,
            _ => return id,
        }
    }
}

fn collect_active_stmts(
    stmts: &[StmtId],
    arena: &AstArena,
    comptime_branches: &BTreeMap<StmtId, bool>,
    out: &mut Vec<StmtId>,
) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::If {
                then_body,
                else_body,
                ..
            } if arena.comptime_if_stmts.contains(&sid) => {
                let branch = comptime_branches.get(&sid).copied().unwrap_or(false);
                let chosen = if branch { then_body } else { else_body };
                collect_active_stmts(chosen, arena, comptime_branches, out);
            }
            _ => out.push(sid),
        }
    }
}

// ============================================================================
// `F2` / `U3` Cross-Function Polyhedral Pipeline Fusion
// ============================================================================

struct FusibleWaveInfo {
    pipeline_region_param: String,
    call_expr_id: ExprId,
}

fn region_is_fusion_eligible(reg: &DirRegion) -> bool {
    if reg.is_mte || reg.is_mpk || reg.is_append_delta || reg.aosoa_tile_width.is_some() {
        return false;
    }
    !reg.columns.iter().any(|c| {
        c.is_mpk_protected
            || c.compress_mode.is_some()
            || c.is_bitpacked
            || c.packed_bits.is_some()
            || c.aosoa_tile.is_some()
            || c.fuse_group.is_some()
    })
}

fn expr_is_pure_stage_arg(expr_id: ExprId, arena: &AstArena) -> bool {
    match arena.expr(expr_id) {
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::Ident(_) => true,
        Expr::Grouped(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Field { base: inner, .. }
        | Expr::NumericConversion {
            receiver: inner, ..
        } => expr_is_pure_stage_arg(*inner, arena),
        Expr::Binary { lhs, rhs, .. } => {
            expr_is_pure_stage_arg(*lhs, arena) && expr_is_pure_stage_arg(*rhs, arena)
        }
        Expr::BitIndex { base, bit } => {
            expr_is_pure_stage_arg(*base, arena) && expr_is_pure_stage_arg(*bit, arena)
        }
        Expr::BitSlice { base, hi, lo } => {
            expr_is_pure_stage_arg(*base, arena)
                && expr_is_pure_stage_arg(*hi, arena)
                && expr_is_pure_stage_arg(*lo, arena)
        }
        Expr::StructLit { fields, .. } => fields
            .iter()
            .all(|&(_, v)| expr_is_pure_stage_arg(v, arena)),
        _ => false,
    }
}

fn is_fusible_foreach_expr(
    expr_id: ExprId,
    arena: &AstArena,
    cursor_var: &str,
    target_region: &DirRegion,
    fn_region_params: &BTreeSet<String>,
) -> bool {
    match arena.expr(expr_id) {
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::GenericInst { .. } => true,
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            // Disallow bare cursor mentions (must be `e.Col`) and ANY region parameter mention
            // (eliminates cross-slot indexing `r[other_id]`, `r.Get(...)`, `r.TryGet(...)`, `r.Sum(...)`).
            name != cursor_var && !fn_region_params.contains(name)
        }
        Expr::Field { base, field } => {
            let base_u = unwrap_grouped(*base, arena);
            if let Expr::Ident(bsym) = arena.expr(base_u) {
                let bname = arena.text.resolve(*bsym);
                if bname == cursor_var {
                    let col_name = arena.text.resolve(*field);
                    if col_name == "Slot" || (target_region.is_variant && col_name == "Tag") {
                        return true;
                    }
                    return target_region
                        .columns
                        .iter()
                        .any(|c| c.name == col_name && c.fuse_group.is_none());
                }
                if fn_region_params.contains(bname) {
                    return false;
                }
            }
            is_fusible_foreach_expr(*base, arena, cursor_var, target_region, fn_region_params)
        }
        Expr::Grouped(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::NumericConversion {
            receiver: inner, ..
        }
        | Expr::Ref(inner) => {
            is_fusible_foreach_expr(*inner, arena, cursor_var, target_region, fn_region_params)
        }
        Expr::Binary { lhs, rhs, .. } => {
            is_fusible_foreach_expr(*lhs, arena, cursor_var, target_region, fn_region_params)
                && is_fusible_foreach_expr(*rhs, arena, cursor_var, target_region, fn_region_params)
        }
        Expr::BitIndex { base, bit } => {
            is_fusible_foreach_expr(*base, arena, cursor_var, target_region, fn_region_params)
                && is_fusible_foreach_expr(*bit, arena, cursor_var, target_region, fn_region_params)
        }
        Expr::BitSlice { base, hi, lo } => {
            is_fusible_foreach_expr(*base, arena, cursor_var, target_region, fn_region_params)
                && is_fusible_foreach_expr(*hi, arena, cursor_var, target_region, fn_region_params)
                && is_fusible_foreach_expr(*lo, arena, cursor_var, target_region, fn_region_params)
        }
        Expr::StructLit { fields, .. } => fields.iter().all(|&(_, v)| {
            is_fusible_foreach_expr(v, arena, cursor_var, target_region, fn_region_params)
        }),
        Expr::Switch { scrutinee, arms } => {
            is_fusible_foreach_expr(
                *scrutinee,
                arena,
                cursor_var,
                target_region,
                fn_region_params,
            ) && arms.iter().all(|arm| {
                let pat_ok = match arm.pattern {
                    SwitchPattern::Expr(pe) => is_fusible_foreach_expr(
                        pe,
                        arena,
                        cursor_var,
                        target_region,
                        fn_region_params,
                    ),
                    _ => true,
                };
                pat_ok
                    && is_fusible_foreach_expr(
                        arm.value,
                        arena,
                        cursor_var,
                        target_region,
                        fn_region_params,
                    )
            })
        }
        Expr::InterpStr(parts) => parts.iter().all(|p| match p {
            InterpPart::Literal(_) => true,
            InterpPart::Expr(e) => {
                is_fusible_foreach_expr(*e, arena, cursor_var, target_region, fn_region_params)
            }
        }),
        Expr::IsPattern { scrutinee, .. } => is_fusible_foreach_expr(
            *scrutinee,
            arena,
            cursor_var,
            target_region,
            fn_region_params,
        ),
        Expr::OkVal(Some(inner)) | Expr::ErrVal(inner) => {
            is_fusible_foreach_expr(*inner, arena, cursor_var, target_region, fn_region_params)
        }
        Expr::OkVal(None) => true,
        Expr::Call { .. }
        | Expr::Query { .. }
        | Expr::Lambda { .. }
        | Expr::Try(_)
        | Expr::OptionalField { .. }
        | Expr::OutVar(_)
        | Expr::Move(_) => false,
    }
}

fn root_ident_of_target(expr_id: ExprId, arena: &AstArena) -> Option<&str> {
    match arena.expr(expr_id) {
        Expr::Ident(sym) => Some(arena.text.resolve(*sym)),
        Expr::Field { base, .. }
        | Expr::BitIndex { base, .. }
        | Expr::BitSlice { base, .. }
        | Expr::Grouped(base)
        | Expr::Ref(base) => root_ident_of_target(*base, arena),
        _ => None,
    }
}

fn is_fusible_foreach_stmts(
    stmts: &[StmtId],
    arena: &AstArena,
    cursor_var: &str,
    target_region: &DirRegion,
    fn_all_params: &BTreeSet<String>,
    fn_region_params: &BTreeSet<String>,
    comptime_branches: &BTreeMap<StmtId, bool>,
) -> bool {
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl {
                is_using,
                name,
                init,
                ..
            } => {
                let vname = arena.text.resolve(*name);
                if *is_using
                    || vname == cursor_var
                    || fn_region_params.contains(vname)
                    || !is_fusible_foreach_expr(
                        *init,
                        arena,
                        cursor_var,
                        target_region,
                        fn_region_params,
                    )
                {
                    return false;
                }
            }
            Stmt::Assign { target, value, .. } => {
                if root_ident_of_target(*target, arena)
                    .is_some_and(|root| fn_all_params.contains(root))
                {
                    return false;
                }
                if !is_fusible_foreach_expr(
                    *target,
                    arena,
                    cursor_var,
                    target_region,
                    fn_region_params,
                ) || !is_fusible_foreach_expr(
                    *value,
                    arena,
                    cursor_var,
                    target_region,
                    fn_region_params,
                ) {
                    return false;
                }
            }
            Stmt::ExprStmt(e) => {
                if !is_fusible_foreach_expr(*e, arena, cursor_var, target_region, fn_region_params)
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
                    let branch = comptime_branches.get(&sid).copied().unwrap_or(false);
                    let active = if branch { then_body } else { else_body };
                    if !is_fusible_foreach_stmts(
                        active,
                        arena,
                        cursor_var,
                        target_region,
                        fn_all_params,
                        fn_region_params,
                        comptime_branches,
                    ) {
                        return false;
                    }
                } else if !is_fusible_foreach_expr(
                    *cond,
                    arena,
                    cursor_var,
                    target_region,
                    fn_region_params,
                ) || !is_fusible_foreach_stmts(
                    then_body,
                    arena,
                    cursor_var,
                    target_region,
                    fn_all_params,
                    fn_region_params,
                    comptime_branches,
                ) || !is_fusible_foreach_stmts(
                    else_body,
                    arena,
                    cursor_var,
                    target_region,
                    fn_all_params,
                    fn_region_params,
                    comptime_branches,
                ) {
                    return false;
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                if !is_fusible_foreach_expr(
                    *scrutinee,
                    arena,
                    cursor_var,
                    target_region,
                    fn_region_params,
                ) {
                    return false;
                }
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        if !is_fusible_foreach_expr(
                            pe,
                            arena,
                            cursor_var,
                            target_region,
                            fn_region_params,
                        ) {
                            return false;
                        }
                    }
                    if !is_fusible_foreach_stmts(
                        &arm.body,
                        arena,
                        cursor_var,
                        target_region,
                        fn_all_params,
                        fn_region_params,
                        comptime_branches,
                    ) {
                        return false;
                    }
                }
            }
            Stmt::Break
            | Stmt::Continue
            | Stmt::Return(_)
            | Stmt::While { .. }
            | Stmt::For { .. }
            | Stmt::ForRange { .. }
            | Stmt::Foreach { .. }
            | Stmt::Parallel(_)
            | Stmt::Snapshot { .. }
            | Stmt::With { .. }
            | Stmt::Defer { .. } => return false,
        }
    }
    true
}

fn is_plain_value_param(
    ty: &TypeRef,
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> bool {
    let resolved = unwrap_alias_type_ref(ty, type_aliases);
    if region_index.contains_key(&resolved.name) {
        return false;
    }
    !matches!(
        resolved.name.as_str(),
        "Text"
            | "Arena"
            | "ChunkPool"
            | "ChunkRange"
            | "SliceBuilder"
            | "Channel"
            | "Span"
            | "ReadOnlySpan"
            | "fn"
            | "OwnedRegion"
    )
}

#[allow(clippy::too_many_arguments)]
fn analyze_fusible_wave(
    pipe: &DirPipeline,
    wave_idx: usize,
    pipe_param_region: &BTreeMap<String, String>,
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    functions: &[DirFn],
    fn_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
) -> Option<FusibleWaveInfo> {
    let wave = pipe.waves.get(wave_idx)?;
    if wave.len() != 1 {
        return None;
    }
    let step_idx = wave[0];
    let pipe_ast = module.pipelines.get(pipe.ast_index)?;
    let step_stmt_id = *pipe_ast.steps.get(step_idx)?;
    let arena = &module.arena;
    let Stmt::ExprStmt(raw_expr) = arena.stmt(step_stmt_id) else {
        return None;
    };
    let call_expr_id = unwrap_grouped(*raw_expr, arena);
    let Expr::Call { callee, args } = arena.expr(call_expr_id) else {
        return None;
    };
    let callee_u = unwrap_grouped(*callee, arena);
    let Expr::Ident(fn_sym) = arena.expr(callee_u) else {
        return None;
    };
    let fn_name = arena.text.resolve(*fn_sym);
    let &fn_idx = fn_index.get(fn_name)?;
    let dfn = &functions[fn_idx];
    let f_ast: &FnDecl = module.functions.get(dfn.ast_index)?;

    if !f_ast.type_params.is_empty()
        || !f_ast.generic_params.is_empty()
        || f_ast.params.len() != args.len()
        || f_ast.ret_ty.name != "void"
        || f_ast.ret_ty.optional
        || f_ast.ret_ty.error_ty.is_some()
    {
        return None;
    }

    let FnBody::Block(raw_stmts) = &f_ast.body else {
        return None;
    };
    let mut active_stmts = Vec::new();
    collect_active_stmts(raw_stmts, arena, comptime_branches, &mut active_stmts);
    if active_stmts.len() != 1 {
        return None;
    }
    let Stmt::Foreach {
        var,
        region_expr,
        reductions,
        body,
        ..
    } = arena.stmt(active_stmts[0])
    else {
        return None;
    };
    if !reductions.is_empty() {
        return None;
    }

    let region_expr_u = unwrap_grouped(*region_expr, arena);
    let Expr::Ident(fn_r_sym) = arena.expr(region_expr_u) else {
        return None;
    };
    let fn_region_param = arena.text.resolve(*fn_r_sym);
    let param_pos = f_ast
        .params
        .iter()
        .position(|p| p.name == fn_region_param)?;

    let arg_u = unwrap_grouped_or_ref(args[param_pos], arena);
    let Expr::Ident(pipe_p_sym) = arena.expr(arg_u) else {
        return None;
    };
    let pipe_region_param = arena.text.resolve(*pipe_p_sym).to_string();
    let region_name = pipe_param_region.get(&pipe_region_param)?;
    let &r_idx = region_index.get(region_name)?;
    let target_region = &regions[r_idx];

    if !region_is_fusion_eligible(target_region) {
        return None;
    }

    // Zero Spawn/Destroy, zero wildcard lifecycle effects (`Compact`/`FlipFrame`/`Freeze`/`Reclaim`/`Snapshot`),
    // and zero effects on any other region.
    if dfn.inferred_effects.iter().any(|e| {
        matches!(e.access, ColumnAccess::Spawn | ColumnAccess::Destroy)
            || e.column == "*"
            || e.region != target_region.name
    }) || pipe.step_effects[step_idx].iter().any(|e| {
        matches!(e.access, ColumnAccess::Spawn | ColumnAccess::Destroy)
            || e.column == "*"
            || e.region != target_region.name
    }) {
        return None;
    }

    let mut fn_all_params = BTreeSet::new();
    let mut fn_region_params = BTreeSet::new();
    for (idx, param) in f_ast.params.iter().enumerate() {
        fn_all_params.insert(param.name.clone());
        let resolved_ty = unwrap_alias_type_ref(&param.ty, type_aliases);
        if idx == param_pos {
            if matches!(param.mode, ParamMode::Move | ParamMode::Out) {
                return None;
            }
            fn_region_params.insert(param.name.clone());
            continue;
        }
        if !matches!(param.mode, ParamMode::Default | ParamMode::In) {
            return None;
        }
        if region_index.contains_key(&resolved_ty.name) {
            return None;
        }
        if !is_plain_value_param(&param.ty, region_index, type_aliases)
            || !expr_is_pure_stage_arg(args[idx], arena)
        {
            return None;
        }
    }

    let cursor_var = arena.text.resolve(*var);
    if !is_fusible_foreach_stmts(
        body,
        arena,
        cursor_var,
        target_region,
        &fn_all_params,
        &fn_region_params,
        comptime_branches,
    ) {
        return None;
    }

    Some(FusibleWaveInfo {
        pipeline_region_param: pipe_region_param,
        call_expr_id,
    })
}

/// Returns `true` if the wave boundary `wave_w -> wave_w + 1` has an M8 `[Scratch]` overlay
/// bind (`first_wave == wave_w + 1`) or unbind (`last_wave == wave_w`), preventing fusion
/// across that boundary so scratch overlay buffers are always bound prior to the fused pass
/// and never alias two distinct members simultaneously inside one fused pass.
fn wave_boundary_has_overlay_transition(
    overlay_groups: &[OverlayAliasGroup],
    wave_w: usize,
) -> bool {
    overlay_groups.iter().any(|grp| {
        grp.members.iter().any(|&(_, _, first_wave, last_wave, _)| {
            first_wave == wave_w + 1 || last_wave == wave_w
        })
    })
}

#[allow(clippy::too_many_arguments)]
fn plan_pipeline_fusion(
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    functions: &[DirFn],
    fn_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    pipelines: &mut [DirPipeline],
) {
    for pipe in pipelines.iter_mut() {
        pipe.fused_wave_groups.clear();
        let Some(pipe_ast) = module.pipelines.get(pipe.ast_index) else {
            continue;
        };
        let mut pipe_param_region: BTreeMap<String, String> = BTreeMap::new();
        for p in &pipe_ast.params {
            if matches!(p.mode, ParamMode::Move) {
                continue;
            }
            let resolved = unwrap_alias_type_ref(&p.ty, type_aliases);
            if region_index.contains_key(&resolved.name) {
                pipe_param_region.insert(p.name.clone(), resolved.name);
            }
        }

        let wave_infos: Vec<Option<FusibleWaveInfo>> = (0..pipe.waves.len())
            .map(|w| {
                analyze_fusible_wave(
                    pipe,
                    w,
                    &pipe_param_region,
                    module,
                    regions,
                    region_index,
                    functions,
                    fn_index,
                    type_aliases,
                    comptime_branches,
                )
            })
            .collect();

        let mut i = 0usize;
        while i < pipe.waves.len() {
            let Some(first) = &wave_infos[i] else {
                i += 1;
                continue;
            };
            let mut end = i;
            while end + 1 < pipe.waves.len() {
                let Some(next) = &wave_infos[end + 1] else {
                    break;
                };
                if next.pipeline_region_param != first.pipeline_region_param {
                    break;
                }
                if pipe
                    .post_wave_cascades
                    .get(&end)
                    .is_some_and(|sweeps| !sweeps.is_empty())
                {
                    break;
                }
                if wave_boundary_has_overlay_transition(&pipe.overlay_groups, end) {
                    break;
                }
                end += 1;
            }
            if end > i {
                let stage_calls: Vec<ExprId> = (i..=end)
                    .map(|w| wave_infos[w].as_ref().unwrap().call_expr_id)
                    .collect();
                pipe.fused_wave_groups.push(FusedWaveGroup {
                    start_wave: i,
                    end_wave: end,
                    pipeline_region_param: first.pipeline_region_param.clone(),
                    stage_calls,
                });
                i = end + 1;
            } else {
                i += 1;
            }
        }
    }
}

// ============================================================================
// `F7` Multi-Region Query Planner
// ============================================================================

fn expr_mentions_ident(expr_id: ExprId, arena: &AstArena, target: &str) -> bool {
    match arena.expr(expr_id) {
        Expr::Ident(sym) => arena.text.resolve(*sym) == target,
        Expr::Grouped(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Field { base: inner, .. }
        | Expr::OptionalField { base: inner, .. }
        | Expr::NumericConversion {
            receiver: inner, ..
        }
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::Try(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner)
        | Expr::IsPattern {
            scrutinee: inner, ..
        } => expr_mentions_ident(*inner, arena, target),
        Expr::Binary { lhs, rhs, .. } => {
            expr_mentions_ident(*lhs, arena, target) || expr_mentions_ident(*rhs, arena, target)
        }
        Expr::BitIndex { base, bit } => {
            expr_mentions_ident(*base, arena, target) || expr_mentions_ident(*bit, arena, target)
        }
        Expr::BitSlice { base, hi, lo } => {
            expr_mentions_ident(*base, arena, target)
                || expr_mentions_ident(*hi, arena, target)
                || expr_mentions_ident(*lo, arena, target)
        }
        Expr::Call { callee, args } => {
            expr_mentions_ident(*callee, arena, target)
                || args.iter().any(|&a| expr_mentions_ident(a, arena, target))
        }
        Expr::StructLit { fields, .. } => fields
            .iter()
            .any(|&(_, v)| expr_mentions_ident(v, arena, target)),
        _ => false,
    }
}

/// Returns `true` if `expr_id` references `<cursor>.Id` or a bare `<cursor>` (not as `base` of `.Col`).
fn expr_uses_cursor_handle_syntax(
    expr_id: ExprId,
    arena: &AstArena,
    cursor_names: &[&str],
) -> bool {
    match arena.expr(expr_id) {
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            cursor_names.contains(&name)
        }
        Expr::Field { base, field } => {
            let bu = unwrap_grouped(*base, arena);
            if let Expr::Ident(bsym) = arena.expr(bu) {
                let bname = arena.text.resolve(*bsym);
                if cursor_names.contains(&bname) {
                    return matches!(arena.text.resolve(*field), "Id" | "Slot");
                }
            }
            expr_uses_cursor_handle_syntax(*base, arena, cursor_names)
        }
        Expr::Grouped(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::OptionalField { base: inner, .. }
        | Expr::NumericConversion {
            receiver: inner, ..
        }
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::Try(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner)
        | Expr::IsPattern {
            scrutinee: inner, ..
        } => expr_uses_cursor_handle_syntax(*inner, arena, cursor_names),
        Expr::Binary { lhs, rhs, .. } => {
            expr_uses_cursor_handle_syntax(*lhs, arena, cursor_names)
                || expr_uses_cursor_handle_syntax(*rhs, arena, cursor_names)
        }
        Expr::BitIndex { base, bit } => {
            expr_uses_cursor_handle_syntax(*base, arena, cursor_names)
                || expr_uses_cursor_handle_syntax(*bit, arena, cursor_names)
        }
        Expr::BitSlice { base, hi, lo } => {
            expr_uses_cursor_handle_syntax(*base, arena, cursor_names)
                || expr_uses_cursor_handle_syntax(*hi, arena, cursor_names)
                || expr_uses_cursor_handle_syntax(*lo, arena, cursor_names)
        }
        Expr::Call { callee, args } => {
            expr_uses_cursor_handle_syntax(*callee, arena, cursor_names)
                || args
                    .iter()
                    .any(|&a| expr_uses_cursor_handle_syntax(a, arena, cursor_names))
        }
        _ => false,
    }
}

/// Matches either bare cursor `<cursor>` or synthetic `<cursor>.Id` (when `has_id_col` is false).
fn match_cursor_handle_or_id_expr(
    expr_id: ExprId,
    arena: &AstArena,
    cursor_name: &str,
    has_id_col: bool,
) -> bool {
    let u = unwrap_grouped(expr_id, arena);
    match arena.expr(u) {
        Expr::Ident(s) => arena.text.resolve(*s) == cursor_name,
        Expr::Field { base, field } if !has_id_col && arena.text.resolve(*field) == "Id" => {
            let bu = unwrap_grouped(*base, arena);
            matches!(arena.expr(bu), Expr::Ident(s) if arena.text.resolve(*s) == cursor_name)
        }
        _ => false,
    }
}

/// Matches `<cursor>.Slot` where `cursor` has name `cursor_name` and no explicit `Slot` column.
fn match_cursor_slot_expr(
    expr_id: ExprId,
    arena: &AstArena,
    cursor_name: &str,
    has_slot_col: bool,
) -> bool {
    if has_slot_col {
        return false;
    }
    let u = unwrap_grouped(expr_id, arena);
    let Expr::Field { base, field } = arena.expr(u) else {
        return false;
    };
    if arena.text.resolve(*field) != "Slot" {
        return false;
    }
    let bu = unwrap_grouped(*base, arena);
    matches!(arena.expr(bu), Expr::Ident(s) if arena.text.resolve(*s) == cursor_name)
}

/// Matches `<cursor>.<Col>` returning `Some(Col)` when `<Col>` is a physical FK targeting `target_region`.
fn match_cursor_fk_col(
    expr_id: ExprId,
    arena: &AstArena,
    cursor_name: &str,
    cursor_region: &DirRegion,
    target_region_name: &str,
    module: &Module,
) -> Option<String> {
    let u = unwrap_grouped(expr_id, arena);
    let Expr::Field { base, field } = arena.expr(u) else {
        return None;
    };
    let bu = unwrap_grouped(*base, arena);
    if !matches!(arena.expr(bu), Expr::Ident(s) if arena.text.resolve(*s) == cursor_name) {
        return None;
    }
    let col_name = arena.text.resolve(*field);
    let col = cursor_region.columns.iter().find(|c| c.name == col_name)?;
    col.physical_index?;
    let fk_target = fk_target_region_of_type(&col.ty, &module.type_aliases)?;
    (fk_target == target_region_name).then(|| col_name.to_string())
}

/// Matches `<cursor>.<FkCol>.Slot` returning `Some(FkCol)` when `<FkCol>` targets `target_region`.
fn match_cursor_fk_slot_col(
    expr_id: ExprId,
    arena: &AstArena,
    cursor_name: &str,
    cursor_region: &DirRegion,
    target_region_name: &str,
    module: &Module,
) -> Option<String> {
    let u = unwrap_grouped(expr_id, arena);
    let Expr::Field { base, field } = arena.expr(u) else {
        return None;
    };
    if arena.text.resolve(*field) != "Slot" {
        return None;
    }
    match_cursor_fk_col(
        *base,
        arena,
        cursor_name,
        cursor_region,
        target_region_name,
        module,
    )
}

fn collect_and_conjuncts(expr_id: ExprId, arena: &AstArena, out: &mut Vec<ExprId>) {
    let u = unwrap_grouped(expr_id, arena);
    if let Expr::Binary {
        op: BinaryOp::And,
        lhs,
        rhs,
    } = arena.expr(u)
    {
        collect_and_conjuncts(*lhs, arena, out);
        collect_and_conjuncts(*rhs, arena, out);
    } else {
        out.push(u);
    }
}

fn is_hashable_key_type_ref(
    ty: &TypeRef,
    module: &Module,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> bool {
    let r = unwrap_alias_type_ref(ty, type_aliases);
    if r.error_ty.is_some() || r.optional {
        return false;
    }
    matches!(
        r.name.as_str(),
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
            | "TextId"
            | "Id"
            | "ProvenId"
    ) || module.enums.iter().any(|en| en.name == r.name)
        || module
            .regions
            .iter()
            .any(|reg| reg.is_variant && format!("{}Tag", reg.name) == r.name)
}

#[allow(clippy::too_many_arguments)]
fn match_fk_eq_conjunct(
    lhs: ExprId,
    rhs: ExprId,
    p1: &str,
    p2: &str,
    lhs_reg: &DirRegion,
    lhs_region_name: &str,
    rhs_reg: &DirRegion,
    rhs_region_name: &str,
    arena: &AstArena,
    module: &Module,
) -> Option<(bool, String, bool)> {
    let rhs_has_id = rhs_reg.columns.iter().any(|c| c.name == "Id");
    let lhs_has_id = lhs_reg.columns.iter().any(|c| c.name == "Id");
    let rhs_has_slot = rhs_reg.columns.iter().any(|c| c.name == "Slot");
    let lhs_has_slot = lhs_reg.columns.iter().any(|c| c.name == "Slot");

    match_cursor_fk_col(lhs, arena, p1, lhs_reg, rhs_region_name, module)
        .filter(|_| match_cursor_handle_or_id_expr(rhs, arena, p2, rhs_has_id))
        .map(|col| (true, col, false))
        .or_else(|| {
            match_cursor_fk_col(rhs, arena, p1, lhs_reg, rhs_region_name, module)
                .filter(|_| match_cursor_handle_or_id_expr(lhs, arena, p2, rhs_has_id))
                .map(|col| (true, col, false))
        })
        .or_else(|| {
            match_cursor_fk_col(lhs, arena, p2, rhs_reg, lhs_region_name, module)
                .filter(|_| match_cursor_handle_or_id_expr(rhs, arena, p1, lhs_has_id))
                .map(|col| (false, col, false))
        })
        .or_else(|| {
            match_cursor_fk_col(rhs, arena, p2, rhs_reg, lhs_region_name, module)
                .filter(|_| match_cursor_handle_or_id_expr(lhs, arena, p1, lhs_has_id))
                .map(|col| (false, col, false))
        })
        .or_else(|| {
            match_cursor_fk_slot_col(lhs, arena, p1, lhs_reg, rhs_region_name, module)
                .filter(|_| match_cursor_slot_expr(rhs, arena, p2, rhs_has_slot))
                .map(|col| (true, col, true))
        })
        .or_else(|| {
            match_cursor_fk_slot_col(rhs, arena, p1, lhs_reg, rhs_region_name, module)
                .filter(|_| match_cursor_slot_expr(lhs, arena, p2, rhs_has_slot))
                .map(|col| (true, col, true))
        })
        .or_else(|| {
            match_cursor_fk_slot_col(lhs, arena, p2, rhs_reg, lhs_region_name, module)
                .filter(|_| match_cursor_slot_expr(rhs, arena, p1, lhs_has_slot))
                .map(|col| (false, col, true))
        })
        .or_else(|| {
            match_cursor_fk_slot_col(rhs, arena, p2, rhs_reg, lhs_region_name, module)
                .filter(|_| match_cursor_slot_expr(lhs, arena, p1, lhs_has_slot))
                .map(|col| (false, col, true))
        })
}

#[allow(clippy::too_many_arguments)]
fn classify_join_plan(
    join_stage: &QueryStage,
    lhs_region_name: &str,
    rhs_region_name: &str,
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    expr_types: &BTreeMap<ExprId, TypeRef>,
) -> QueryJoinPlan {
    let arena = &module.arena;
    let p1 = arena.text.resolve(join_stage.lambda_param);
    let Some(p2_sym) = join_stage.second_param else {
        return QueryJoinPlan::NestedLiveScan;
    };
    let p2 = arena.text.resolve(p2_sym);

    let mut conjuncts = Vec::new();
    collect_and_conjuncts(join_stage.lambda_body, arena, &mut conjuncts);

    // 1. Priority 1: Direct Foreign-Key O(1) Probe (`a.FkCol == b`, `a.FkCol == b.Id`, `a.FkCol.Slot == b.Slot`)
    if let (Some(&li), Some(&ri)) = (
        region_index.get(lhs_region_name),
        region_index.get(rhs_region_name),
    ) {
        let lhs_reg = &regions[li];
        let rhs_reg = &regions[ri];
        for (c_idx, &conj) in conjuncts.iter().enumerate() {
            let Expr::Binary {
                op: BinaryOp::Eq,
                lhs,
                rhs,
            } = arena.expr(conj)
            else {
                continue;
            };
            if let Some((fk_on_lhs, fk_col, slot_comparison)) = match_fk_eq_conjunct(
                *lhs,
                *rhs,
                p1,
                p2,
                lhs_reg,
                lhs_region_name,
                rhs_reg,
                rhs_region_name,
                arena,
                module,
            ) {
                let extra_preds = conjuncts
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &e)| (i != c_idx).then_some(e))
                    .collect();
                return QueryJoinPlan::DirectForeignKey {
                    fk_on_lhs,
                    fk_col,
                    slot_comparison,
                    extra_preds,
                };
            }
        }
    }

    // 2. Priority 2: Hash Equi-Join (`lhs_key(a) == rhs_key(b)`)
    for (c_idx, &conj) in conjuncts.iter().enumerate() {
        let Expr::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
        } = arena.expr(conj)
        else {
            continue;
        };
        let lhs_has_p1 = expr_mentions_ident(*lhs, arena, p1);
        let lhs_has_p2 = expr_mentions_ident(*lhs, arena, p2);
        let rhs_has_p1 = expr_mentions_ident(*rhs, arena, p1);
        let rhs_has_p2 = expr_mentions_ident(*rhs, arena, p2);

        let key_pair = if lhs_has_p1 && !lhs_has_p2 && rhs_has_p2 && !rhs_has_p1 {
            Some((*lhs, *rhs))
        } else if lhs_has_p2 && !lhs_has_p1 && rhs_has_p1 && !rhs_has_p2 {
            Some((*rhs, *lhs))
        } else {
            None
        };

        if let Some((lhs_key_expr, rhs_key_expr)) = key_pair {
            let lhs_hashable = expr_types
                .get(&lhs_key_expr)
                .is_some_and(|t| is_hashable_key_type_ref(t, module, type_aliases));
            let rhs_hashable = expr_types
                .get(&rhs_key_expr)
                .is_some_and(|t| is_hashable_key_type_ref(t, module, type_aliases));
            if lhs_hashable && rhs_hashable {
                let extra_preds = conjuncts
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &e)| (i != c_idx).then_some(e))
                    .collect();
                return QueryJoinPlan::HashEquiJoin {
                    lhs_key_expr,
                    rhs_key_expr,
                    extra_preds,
                };
            }
        }
    }

    QueryJoinPlan::NestedLiveScan
}

struct QueryPlanWalker<'a> {
    module: &'a Module,
    regions: &'a [DirRegion],
    region_index: &'a BTreeMap<String, usize>,
    type_aliases: &'a BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &'a BTreeMap<StmtId, bool>,
    expr_types: &'a mut BTreeMap<ExprId, TypeRef>,
    plans: BTreeMap<ExprId, MultiRegionQueryPlan>,
}

impl<'a> QueryPlanWalker<'a> {
    fn resolve_region_of_expr(
        &self,
        expr_id: ExprId,
        var_regions: &BTreeMap<String, String>,
    ) -> String {
        let u = unwrap_grouped_or_ref(expr_id, &self.module.arena);
        if let Some(r) = match self.module.arena.expr(u) {
            Expr::Ident(sym) => var_regions.get(self.module.arena.text.resolve(*sym)),
            _ => None,
        } {
            return r.clone();
        }
        if let Some(ty) = self.expr_types.get(&expr_id) {
            let resolved = unwrap_alias_type_ref(ty, self.type_aliases);
            if self.region_index.contains_key(&resolved.name) {
                return resolved.name;
            }
        }
        String::new()
    }

    fn infer_init_region(&self, init: ExprId) -> Option<String> {
        let arena = &self.module.arena;
        let Expr::Call { callee, .. } = arena.expr(unwrap_grouped(init, arena)) else {
            return None;
        };
        let Expr::Field { base, field } = arena.expr(unwrap_grouped(*callee, arena)) else {
            return None;
        };
        let method = arena.text.resolve(*field);
        if !matches!(method, "Init" | "OpenPersistent" | "OpenShared") {
            return None;
        }
        let Expr::Ident(rsym) = arena.expr(unwrap_grouped(*base, arena)) else {
            return None;
        };
        let rname = arena.text.resolve(*rsym);
        self.region_index
            .contains_key(rname)
            .then(|| rname.to_string())
    }

    fn walk_stmts(&mut self, stmts: &[StmtId], var_regions: &mut BTreeMap<String, String>) {
        for &sid in stmts {
            self.walk_stmt(sid, var_regions);
        }
    }

    fn walk_stmt(&mut self, sid: StmtId, var_regions: &mut BTreeMap<String, String>) {
        if self.module.arena.ghost_stmts.contains(&sid) {
            return;
        }
        let stmt = self.module.arena.stmt(sid).clone();
        match stmt {
            Stmt::VarDecl { ty, name, init, .. } => {
                self.walk_expr(init, var_regions, false);
                let vname = self.module.arena.text.resolve(name).to_string();
                let mut reg = None;
                if let Some(t) = &ty {
                    let resolved = unwrap_alias_type_ref(t, self.type_aliases);
                    if self.region_index.contains_key(&resolved.name) {
                        reg = Some(resolved.name);
                    }
                }
                if reg.is_none() {
                    reg = self.infer_init_region(init);
                }
                if reg.is_none() {
                    let r = self.resolve_region_of_expr(init, var_regions);
                    if !r.is_empty() {
                        reg = Some(r);
                    }
                }
                if let Some(r) = reg {
                    var_regions.insert(vname, r);
                } else {
                    var_regions.remove(&vname);
                }
            }
            Stmt::Assign { target, value, .. } => {
                self.walk_expr(target, var_regions, false);
                self.walk_expr(value, var_regions, false);
            }
            Stmt::ExprStmt(e) => {
                self.walk_expr(e, var_regions, false);
            }
            Stmt::Return(Some(e)) => {
                // Note: `dekker-c23` intercepts bare `return query(...)` and `return query(...) ?? fb`
                // (without outer parentheses around `query(...)`).
                match *self.module.arena.expr(e) {
                    Expr::Query { .. } => {
                        self.walk_expr(e, var_regions, true);
                    }
                    Expr::Binary {
                        op: BinaryOp::Coalesce,
                        lhs,
                        rhs,
                    } if matches!(self.module.arena.expr(lhs), Expr::Query { .. }) => {
                        self.walk_expr(lhs, var_regions, true);
                        self.walk_expr(rhs, var_regions, false);
                    }
                    _ => {
                        self.walk_expr(e, var_regions, false);
                    }
                }
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if self.module.arena.comptime_if_stmts.contains(&sid) {
                    let branch = self.comptime_branches.get(&sid).copied().unwrap_or(false);
                    let mut scoped = var_regions.clone();
                    if branch {
                        self.walk_stmts(&then_body, &mut scoped);
                    } else {
                        self.walk_stmts(&else_body, &mut scoped);
                    }
                } else {
                    self.walk_expr(cond, var_regions, false);
                    let mut s_then = var_regions.clone();
                    self.walk_stmts(&then_body, &mut s_then);
                    let mut s_else = var_regions.clone();
                    self.walk_stmts(&else_body, &mut s_else);
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                self.walk_expr(init, var_regions, false);
                let mut s_body = var_regions.clone();
                self.walk_stmts(&body, &mut s_body);
                let mut s_else = var_regions.clone();
                self.walk_stmts(&else_body, &mut s_else);
            }
            Stmt::Switch { scrutinee, arms } => {
                self.walk_expr(scrutinee, var_regions, false);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        self.walk_expr(pe, var_regions, false);
                    }
                    let mut scoped = var_regions.clone();
                    self.walk_stmts(&arm.body, &mut scoped);
                }
            }
            Stmt::While { cond, body } => {
                self.walk_expr(cond, var_regions, false);
                let mut scoped = var_regions.clone();
                self.walk_stmts(&body, &mut scoped);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut scoped = var_regions.clone();
                if let Some(i) = init {
                    self.walk_stmt(i, &mut scoped);
                }
                if let Some(c) = cond {
                    self.walk_expr(c, &scoped, false);
                }
                if let Some(s) = step {
                    self.walk_stmt(s, &mut scoped);
                }
                self.walk_stmts(&body, &mut scoped);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                self.walk_expr(start, var_regions, false);
                self.walk_expr(end, var_regions, false);
                let mut scoped = var_regions.clone();
                self.walk_stmts(&body, &mut scoped);
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                self.walk_expr(region_expr, var_regions, false);
                let mut scoped = var_regions.clone();
                self.walk_stmts(&body, &mut scoped);
            }
            Stmt::Parallel(body) | Stmt::Defer { body } => {
                let mut scoped = var_regions.clone();
                self.walk_stmts(&body, &mut scoped);
            }
            Stmt::GhostBlock(_) => {}
        }
    }

    fn walk_expr(
        &mut self,
        expr_id: ExprId,
        var_regions: &BTreeMap<String, String>,
        is_in_return_pos: bool,
    ) {
        let expr = self.module.arena.expr(expr_id).clone();
        match expr {
            Expr::Query { source, stages } => {
                self.walk_expr(source, var_regions, false);
                for st in &stages {
                    if let Some(rhs) = st.rhs_region {
                        self.walk_expr(rhs, var_regions, false);
                    }
                    if !st.is_zero_arg(&self.module.arena) {
                        self.walk_expr(st.lambda_body, var_regions, false);
                    }
                }
                self.plan_query(expr_id, source, &stages, var_regions, is_in_return_pos);
            }
            Expr::Grouped(inner)
            | Expr::Unary { rhs: inner, .. }
            | Expr::Field { base: inner, .. }
            | Expr::OptionalField { base: inner, .. }
            | Expr::NumericConversion {
                receiver: inner, ..
            }
            | Expr::Ref(inner)
            | Expr::Move(inner)
            | Expr::Try(inner)
            | Expr::OkVal(Some(inner))
            | Expr::ErrVal(inner)
            | Expr::IsPattern {
                scrutinee: inner, ..
            } => self.walk_expr(inner, var_regions, false),
            Expr::Binary { lhs, rhs, .. } => {
                self.walk_expr(lhs, var_regions, false);
                self.walk_expr(rhs, var_regions, false);
            }
            Expr::BitIndex { base, bit } => {
                self.walk_expr(base, var_regions, false);
                self.walk_expr(bit, var_regions, false);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.walk_expr(base, var_regions, false);
                self.walk_expr(hi, var_regions, false);
                self.walk_expr(lo, var_regions, false);
            }
            Expr::Call { callee, args } => {
                self.walk_expr(callee, var_regions, false);
                for a in args {
                    self.walk_expr(a, var_regions, false);
                }
            }
            Expr::StructLit { fields, .. } => {
                for (_, v) in fields {
                    self.walk_expr(v, var_regions, false);
                }
            }
            Expr::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        self.walk_expr(e, var_regions, false);
                    }
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.walk_expr(scrutinee, var_regions, false);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        self.walk_expr(pe, var_regions, false);
                    }
                    self.walk_expr(arm.value, var_regions, false);
                }
            }
            Expr::Lambda { body, .. } => match body {
                LambdaBody::Expr(e) => self.walk_expr(e, var_regions, false),
                LambdaBody::Block(stmts) => {
                    let mut scoped = var_regions.clone();
                    self.walk_stmts(&stmts, &mut scoped);
                }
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

    fn compute_group_strategy(
        &self,
        group_stage: &QueryStage,
        source_region: &str,
        joined_region: Option<&str>,
        join_kind: QueryJoinKind,
        join_plan: &QueryJoinPlan,
        has_map: bool,
    ) -> QueryGroupStrategy {
        let arena = &self.module.arena;
        let key_expr = group_stage.lambda_body;
        let key_ty = self.expr_types.get(&key_expr).cloned();

        let src_reg = self
            .region_index
            .get(source_region)
            .map(|&i| &self.regions[i]);
        let rhs_reg = joined_region
            .and_then(|r| self.region_index.get(r))
            .map(|&i| &self.regions[i]);

        let src_resizable = src_reg.is_none_or(|r| r.is_resizable);
        let src_cap = src_reg.map_or(1025, |r| r.capacity);

        let (resizable, max_groups) = match (join_kind, rhs_reg) {
            (QueryJoinKind::None | QueryJoinKind::SemiJoin, _) => (src_resizable, src_cap),
            (QueryJoinKind::InnerJoin, Some(r_reg)) => {
                let rhs_resizable = r_reg.is_resizable;
                let rhs_cap = r_reg.capacity;
                if matches!(
                    join_plan,
                    QueryJoinPlan::DirectForeignKey {
                        fk_on_lhs: true,
                        ..
                    }
                ) {
                    (src_resizable, src_cap)
                } else if matches!(
                    join_plan,
                    QueryJoinPlan::DirectForeignKey {
                        fk_on_lhs: false,
                        ..
                    }
                ) {
                    (rhs_resizable, rhs_cap)
                } else if !has_map {
                    let p1 = arena.text.resolve(group_stage.lambda_param);
                    let mentions_p2 = group_stage.second_param.is_some_and(|sp| {
                        expr_mentions_ident(key_expr, arena, arena.text.resolve(sp))
                    });
                    let mentions_p1 = expr_mentions_ident(key_expr, arena, p1);
                    if mentions_p1 && !mentions_p2 {
                        (src_resizable, src_cap)
                    } else if mentions_p2 && !mentions_p1 {
                        (rhs_resizable, rhs_cap)
                    } else {
                        (
                            src_resizable || rhs_resizable,
                            src_cap.saturating_mul(rhs_cap),
                        )
                    }
                } else {
                    (
                        src_resizable || rhs_resizable,
                        src_cap.saturating_mul(rhs_cap),
                    )
                }
            }
            (QueryJoinKind::InnerJoin, None) => (true, 1025),
        };

        let use_vm_slab = resizable || max_groups > 1024;
        QueryGroupStrategy::OpenAddressing {
            key_expr,
            key_ty,
            use_vm_slab,
            max_groups: max_groups.max(1),
        }
    }

    fn plan_query(
        &mut self,
        expr_id: ExprId,
        source: ExprId,
        stages: &[QueryStage],
        var_regions: &BTreeMap<String, String>,
        is_in_return_pos: bool,
    ) {
        let arena = &self.module.arena;
        let source_region = self.resolve_region_of_expr(source, var_regions);

        // Select primary join stage: prefer the `"join"` stage if present, otherwise the first `"semi_join"`.
        let primary_join_stage_index = stages
            .iter()
            .position(|s| s.op == "join")
            .or_else(|| stages.iter().position(|s| s.op == "semi_join"));

        let mut joined_region: Option<String> = None;
        let mut join_kind = QueryJoinKind::None;
        let mut join_plan = QueryJoinPlan::SingleRegion;
        let mut pre_semi_joins = Vec::new();
        let mut post_semi_joins = Vec::new();
        let mut group_by_expr: Option<ExprId> = None;
        let mut group_stage_ref: Option<&QueryStage> = None;
        let mut where_count = 0usize;
        let mut has_map = false;
        let mut uses_cursor_handle = false;

        for (idx, st) in stages.iter().enumerate() {
            if !st.is_zero_arg(arena) && !has_map {
                let p1 = arena.text.resolve(st.lambda_param);
                let stage_uses_handle = match st.second_param {
                    Some(sp) => expr_uses_cursor_handle_syntax(
                        st.lambda_body,
                        arena,
                        &[p1, arena.text.resolve(sp)],
                    ),
                    None => expr_uses_cursor_handle_syntax(st.lambda_body, arena, &[p1]),
                };
                if stage_uses_handle {
                    uses_cursor_handle = true;
                }
            }

            match st.op.as_str() {
                "join" | "semi_join" => {
                    let rhs_name = st
                        .rhs_region
                        .map(|r| self.resolve_region_of_expr(r, var_regions))
                        .unwrap_or_default();
                    let classified = if !rhs_name.is_empty() {
                        classify_join_plan(
                            st,
                            &source_region,
                            &rhs_name,
                            self.module,
                            self.regions,
                            self.region_index,
                            self.type_aliases,
                            self.expr_types,
                        )
                    } else {
                        QueryJoinPlan::NestedLiveScan
                    };

                    if Some(idx) == primary_join_stage_index {
                        join_kind = if st.op == "join" {
                            QueryJoinKind::InnerJoin
                        } else {
                            QueryJoinKind::SemiJoin
                        };
                        join_plan = classified;
                        if !rhs_name.is_empty() {
                            joined_region = Some(rhs_name);
                        }
                    } else if st.op == "semi_join" {
                        let extra = ExtraSemiJoinPlan {
                            stage_index: idx,
                            rhs_region: rhs_name,
                            join_plan: classified,
                        };
                        if primary_join_stage_index.is_some_and(|p_idx| idx < p_idx) {
                            pre_semi_joins.push(extra);
                        } else {
                            post_semi_joins.push(extra);
                        }
                    }
                }
                "group_by" => {
                    group_by_expr = Some(st.lambda_body);
                    group_stage_ref = Some(st);
                }
                "where" => {
                    where_count += 1;
                }
                "map" => {
                    has_map = true;
                }
                _ => {}
            }
        }

        let group_strategy = match group_stage_ref {
            Some(gs) => self.compute_group_strategy(
                gs,
                &source_region,
                joined_region.as_deref(),
                join_kind,
                &join_plan,
                has_map,
            ),
            None => QueryGroupStrategy::None,
        };

        let terminal_op = stages
            .last()
            .map(|s| s.op.clone())
            .unwrap_or_else(|| "count".to_string());

        let span = arena.expr_span(expr_id);
        match terminal_op.as_str() {
            "count" => {
                self.expr_types.insert(
                    expr_id,
                    TypeRef {
                        name: "u32".to_string(),
                        unit: None,
                        optional: false,
                        refinement: None,
                        error_ty: None,
                        span,
                    },
                );
            }
            "any" => {
                self.expr_types.insert(
                    expr_id,
                    TypeRef {
                        name: "bool".to_string(),
                        unit: None,
                        optional: false,
                        refinement: None,
                        error_ty: None,
                        span,
                    },
                );
            }
            _ => {}
        }

        let needs_plan = join_kind != QueryJoinKind::None
            || !pre_semi_joins.is_empty()
            || !post_semi_joins.is_empty()
            || group_by_expr.is_some()
            || matches!(terminal_op.as_str(), "count" | "any")
            || has_map
            || where_count > 1
            || uses_cursor_handle
            || !is_in_return_pos;

        if !needs_plan {
            return;
        }

        let result_ty = self.expr_types.get(&expr_id).cloned();
        self.plans.insert(
            expr_id,
            MultiRegionQueryPlan {
                source_region,
                joined_region,
                primary_join_stage_index,
                join_kind,
                join_plan,
                pre_semi_joins,
                post_semi_joins,
                group_by_expr,
                group_strategy,
                has_map,
                terminal_op,
                result_ty,
                is_in_return_pos,
            },
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub fn plan_pipeline_fusion_and_multi_queries(
    module: &Module,
    _policy: &DirPolicy,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    functions: &[DirFn],
    fn_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    expr_types: &mut BTreeMap<ExprId, TypeRef>,
    pipelines: &mut [DirPipeline],
    _diags: &mut DiagnosticBag,
) -> BTreeMap<ExprId, MultiRegionQueryPlan> {
    // 1. `F2`/`U3` Cross-Function Polyhedral Pipeline Fusion
    plan_pipeline_fusion(
        module,
        regions,
        region_index,
        functions,
        fn_index,
        type_aliases,
        comptime_branches,
        pipelines,
    );

    // 2. `F7` Multi-Region & Extended Query Planner
    let mut walker = QueryPlanWalker {
        module,
        regions,
        region_index,
        type_aliases,
        comptime_branches,
        expr_types,
        plans: BTreeMap::new(),
    };

    for func in module.functions.iter().chain(module.lattices.iter()) {
        let FnBody::Block(stmts) = &func.body else {
            continue;
        };
        let mut var_regions = BTreeMap::new();
        for p in &func.params {
            let resolved = unwrap_alias_type_ref(&p.ty, type_aliases);
            if region_index.contains_key(&resolved.name) {
                var_regions.insert(p.name.clone(), resolved.name);
            }
        }
        walker.walk_stmts(stmts, &mut var_regions);
    }

    for imp in &module.implements {
        for method in &imp.methods {
            let FnBody::Block(stmts) = &method.body else {
                continue;
            };
            let mut var_regions = BTreeMap::new();
            if region_index.contains_key(&imp.target_ty) {
                var_regions.insert("self".to_string(), imp.target_ty.clone());
            }
            for p in &method.params {
                let resolved = unwrap_alias_type_ref(&p.ty, type_aliases);
                if region_index.contains_key(&resolved.name) {
                    var_regions.insert(p.name.clone(), resolved.name);
                }
            }
            walker.walk_stmts(stmts, &mut var_regions);
        }
    }

    for pipe in &module.pipelines {
        let mut var_regions = BTreeMap::new();
        for p in &pipe.params {
            let resolved = unwrap_alias_type_ref(&p.ty, type_aliases);
            if region_index.contains_key(&resolved.name) {
                var_regions.insert(p.name.clone(), resolved.name);
            }
        }
        walker.walk_stmts(&pipe.steps, &mut var_regions);
    }

    walker.plans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    fn lower_ok(src: &str) -> crate::DirModule {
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
        dir
    }

    fn lower_with_diags(src: &str) -> (crate::DirModule, DiagnosticBag) {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        (dir, diags)
    }

    #[test]
    fn f2_fuses_consecutive_self_slot_pipeline_waves() {
        let dir = lower_ok(
            r#"
namespace Test.F2Fuse;

[Monotonic]
region Bodies[128] {
    f32 Pos;
    f32 Vel;
    f32 Acc;
}

void ApplyGravity(Bodies b, f32 g) {
    foreach (var e in b) {
        e.Acc = g;
    }
}

void IntegrateVel(Bodies b, f32 dt) {
    foreach (var e in b) {
        e.Vel = e.Vel + e.Acc * dt;
    }
}

void IntegratePos(Bodies b, f32 dt) {
    parallel foreach (var e in b) {
        e.Pos = e.Pos + e.Vel * dt;
    }
}

pipeline Step(Bodies b, f32 dt) {
    ApplyGravity(b, -9.81f);
    IntegrateVel(b, dt);
    IntegratePos(b, dt);
}
"#,
        );
        let pipe = &dir.pipelines[dir.pipeline_index["Step"]];
        assert_eq!(pipe.waves.len(), 3);
        assert_eq!(pipe.fused_wave_groups.len(), 1);
        let fg = &pipe.fused_wave_groups[0];
        assert_eq!(fg.start_wave, 0);
        assert_eq!(fg.end_wave, 2);
        assert_eq!(fg.pipeline_region_param, "b");
        assert_eq!(fg.stage_calls.len(), 3);
    }

    #[test]
    fn f2_refuses_fusion_on_cross_slot_index_or_call_or_fusebits_or_overlay_transition() {
        // 1. Function call inside loop body blocks fusion
        let dir_call = lower_ok(
            r#"
namespace Test.F2NoCall;

[Monotonic]
region Items[64] { u32 A; u32 B; }

u32 Helper(u32 x) { return x +% 1; }

void Stage1(Items r) {
    foreach (var e in r) { e.A = Helper(e.A); }
}

void Stage2(Items r) {
    foreach (var e in r) { e.B = e.A +% 1; }
}

pipeline Run(Items r) {
    Stage1(r);
    Stage2(r);
}
"#,
        );
        assert!(dir_call.pipelines[0].fused_wave_groups.is_empty());

        // 2. Cross-slot indexing `r[peerId].Val` blocks fusion
        let dir_xslot = lower_ok(
            r#"
namespace Test.F2NoCrossSlot;

[Monotonic]
region Nodes[64] { u32 Val; Id<Nodes> Peer; }

void Stage1(Nodes r) {
    foreach (var e in r) { e.Val = e.Val +% 1; }
}

void Stage2(Nodes r) {
    foreach (var e in r) {
        var peerId = e.Peer;
        e.Val = e.Val +% r[peerId].Val;
    }
}

pipeline Run(Nodes r) {
    Stage1(r);
    Stage2(r);
}
"#,
        );
        assert!(dir_xslot.pipelines[0].fused_wave_groups.is_empty());

        // 3. `[FuseBits]` sub-word column blocks fusion
        let dir_fusebits = lower_ok(
            r#"
namespace Test.F2NoFuseBits;

[Monotonic]
region Flags[64] {
    [FuseBits(Hdr), PackedBits(4)] u8 A;
    [FuseBits(Hdr), PackedBits(4)] u8 B;
}

void Stage1(Flags r) { foreach (var e in r) { e.A = 1; } }
void Stage2(Flags r) { foreach (var e in r) { e.B = e.A; } }

pipeline Run(Flags r) {
    Stage1(r);
    Stage2(r);
}
"#,
        );
        assert!(dir_fusebits.pipelines[0].fused_wave_groups.is_empty());

        // 4. M8 `[Scratch]` OverlayAliasGroup transition splits fusion cleanly at boundary 1 -> 2
        let dir_overlay = lower_ok(
            r#"
namespace Test.F2OverlayBoundary;

region ScratchBuf[1024] {
    u32 Input;
    [Scratch] u32 TmpA;
    [Scratch] u32 TmpB;
    u32 Out;
}

void W0(ScratchBuf r) {
    foreach (var e in r) { e.TmpA = e.Input +% 1; }
}

void W1(ScratchBuf r) {
    foreach (var e in r) { e.Out = e.TmpA +% 2; }
}

void W2(ScratchBuf r) {
    foreach (var e in r) { e.TmpB = e.Out +% 3; }
}

void W3(ScratchBuf r) {
    foreach (var e in r) { e.Out = e.TmpB +% 4; }
}

pipeline Run(ScratchBuf r) {
    W0(r);
    W1(r);
    W2(r);
    W3(r);
}
"#,
        );
        let pipe = &dir_overlay.pipelines[0];
        assert!(!pipe.overlay_groups.is_empty());
        assert_eq!(pipe.fused_wave_groups.len(), 2);
        assert_eq!(
            (
                pipe.fused_wave_groups[0].start_wave,
                pipe.fused_wave_groups[0].end_wave
            ),
            (0, 1)
        );
        assert_eq!(
            (
                pipe.fused_wave_groups[1].start_wave,
                pipe.fused_wave_groups[1].end_wave
            ),
            (2, 3)
        );
    }

    #[test]
    fn f7_plans_direct_fk_bare_and_id_hash_equi_semi_join_map_group_by_and_vm_slab() {
        let dir = lower_ok(
            r#"
namespace Test.F7Plan;

region Users[64] {
    u32 Dept;
    u32 Tier;
    bool Active;
}

region Orders[128] {
    Id<Users> UserId;
    u32 Dept;
    u32 Amount;
}

region BigEvents[2048] {
    u32 Topic;
    u64 Score;
}

u32? TotalActiveByBareCursorFk(in Orders orders, in Users users) {
    return query(orders)
        |> join(users, (o, u) => o.UserId == u && u.Active)
        |> sum((o, u) => o.Amount);
}

u32 CountByHashEqui(in Orders orders, in Users users) {
    return query(orders)
        |> join(users, (o, u) => o.Dept == u.Dept)
        |> count();
}

u32 CountSemi(in Orders orders, in Users users) {
    return query(orders)
        |> semi_join(users, (o, u) => o.UserId == u.Id)
        |> where(o => o.Amount > 10)
        |> count();
}

u32? MappedMax(in Orders orders) {
    return query(orders)
        |> where(o => o.Amount > 0)
        |> map(o => o.Amount * 2)
        |> max(x => x);
}

u32 DistinctDepts(in Orders orders) {
    return query(orders)
        |> group_by(o => o.Dept)
        |> count();
}

u64? BigGroupedMax(in BigEvents evs) {
    return query(evs)
        |> group_by(e => e.Topic)
        |> max(e => e.Score);
}
"#,
        );
        assert_eq!(dir.multi_query_plans.len(), 6);
        let plans: Vec<&MultiRegionQueryPlan> = dir.multi_query_plans.values().collect();

        // 1. Bare cursor FK `o.UserId == u && u.Active` -> `DirectForeignKey` with 1 residual pred
        assert!(plans.iter().any(|p| {
            p.join_kind == QueryJoinKind::InnerJoin
                && matches!(
                    &p.join_plan,
                    QueryJoinPlan::DirectForeignKey {
                        fk_on_lhs: true,
                        fk_col,
                        slot_comparison: false,
                        extra_preds,
                    } if fk_col == "UserId" && extra_preds.len() == 1
                )
                && p.terminal_op == "sum"
        }));

        // 2. Value equi-join -> `HashEquiJoin`
        assert!(plans.iter().any(|p| {
            p.join_kind == QueryJoinKind::InnerJoin
                && matches!(p.join_plan, QueryJoinPlan::HashEquiJoin { .. })
                && p.terminal_op == "count"
                && p.result_ty
                    .as_ref()
                    .is_some_and(|t| t.name == "u32" && !t.optional)
        }));

        // 3. `semi_join` on `o.UserId == u.Id` -> `DirectForeignKey`
        assert!(plans.iter().any(|p| {
            p.join_kind == QueryJoinKind::SemiJoin
                && matches!(
                    &p.join_plan,
                    QueryJoinPlan::DirectForeignKey {
                        fk_on_lhs: true,
                        fk_col,
                        ..
                    } if fk_col == "UserId"
                )
                && p.terminal_op == "count"
        }));

        // 4. `map` stage plan
        assert!(plans.iter().any(|p| p.has_map && p.terminal_op == "max"));

        // 5. `group_by` on `Orders[128]` -> stack `OpenAddressing` (`use_vm_slab == false`)
        assert!(plans.iter().any(|p| {
            matches!(
                p.group_strategy,
                QueryGroupStrategy::OpenAddressing {
                    use_vm_slab: false,
                    max_groups: 128,
                    ..
                }
            ) && p.terminal_op == "count"
        }));

        // 6. `group_by` on `BigEvents[2048]` (> 1024) -> VM slab `OpenAddressing` (`use_vm_slab == true`)
        assert!(plans.iter().any(|p| {
            matches!(
                p.group_strategy,
                QueryGroupStrategy::OpenAddressing {
                    use_vm_slab: true,
                    max_groups: 2048,
                    ..
                }
            ) && p.terminal_op == "max"
        }));
    }

    #[test]
    fn f7_emits_dk_e325_and_dk_e303_on_invalid_queries() {
        // Non-region source -> DK-E303
        let (_, d_src) = lower_with_diags(
            r#"
namespace Test.F7BadSrc;
u32 Bad(u32 x) {
    return query(x) |> count();
}
"#,
        );
        assert!(d_src.items().iter().any(|d| d.code == "DK-E303"));

        // Unknown stage op -> DK-E325
        let (_, d_unknown) = lower_with_diags(
            r#"
namespace Test.F7BadStage;
region R[16] { u32 X; }
u32? Bad(in R r) {
    return query(r) |> bogus(e => e.X);
}
"#,
        );
        assert!(d_unknown.items().iter().any(|d| d.code == "DK-E325"));

        // Stage after terminal aggregate -> DK-E325
        let (_, d_order) = lower_with_diags(
            r#"
namespace Test.F7BadOrder;
region R[16] { u32 X; }
u32? Bad(in R r) {
    return query(r) |> count() |> where(e => e.X > 0);
}
"#,
        );
        assert!(d_order.items().iter().any(|d| d.code == "DK-E325"));

        // Float `group_by` key -> DK-E325
        let (_, d_float_grp) = lower_with_diags(
            r#"
namespace Test.F7BadGroupKey;
region R[16] { f32 X; u32 V; }
u32? Bad(in R r) {
    return query(r) |> group_by(e => e.X) |> sum(e => e.V);
}
"#,
        );
        assert!(d_float_grp.items().iter().any(|d| d.code == "DK-E325"));

        // `group_by` without terminal aggregate -> DK-E325
        let (_, d_unterminated_grp) = lower_with_diags(
            r#"
namespace Test.F7UntermGroup;
region R[16] { u32 K; }
u32? Bad(in R r) {
    return query(r) |> group_by(e => e.K);
}
"#,
        );
        assert!(d_unterminated_grp
            .items()
            .iter()
            .any(|d| d.code == "DK-E325"));

        // 2-parameter stage after `semi_join` without an active `join` -> DK-E325
        let (_, d_semi_2p) = lower_with_diags(
            r#"
namespace Test.F7BadSemi;
region A[16] { u32 K; u32 V; }
region B[16] { u32 K; }
u32? Bad(in A a, in B b) {
    return query(a) |> semi_join(b, (x, y) => x.K == y.K) |> sum((x, y) => x.V);
}
"#,
        );
        assert!(d_semi_2p.items().iter().any(|d| d.code == "DK-E325"));
    }

    #[test]
    fn wave2_mpk_refuses_fusion_struct_key_falls_back_and_any_stage_plans() {
        // 1. [HIGH-5] `[Mpk]` region and `[Mpk]` column refuse pipeline fusion
        let dir_mpk_reg = lower_ok(
            r#"
namespace Test.Wave2MpkReg;

[Mpk]
region Secrets[64] {
    u32 A;
    u32 B;
}

void S1(Secrets r) { foreach (var e in r) { e.A = e.A +% 1; } }
void S2(Secrets r) { foreach (var e in r) { e.B = e.A +% 2; } }

pipeline Run(Secrets r) {
    S1(r);
    S2(r);
}
"#,
        );
        assert!(
            dir_mpk_reg.pipelines[0].fused_wave_groups.is_empty(),
            "[Mpk] region must not fuse pipeline waves"
        );

        let dir_mpk_col = lower_ok(
            r#"
namespace Test.Wave2MpkCol;

region Mixed[64] {
    [Mpk] u32 Secret;
    u32 Public;
}

void S1(Mixed r) { foreach (var e in r) { e.Secret = e.Secret +% 1; } }
void S2(Mixed r) { foreach (var e in r) { e.Public = e.Secret +% 2; } }

pipeline Run(Mixed r) {
    S1(r);
    S2(r);
}
"#,
        );
        assert!(
            dir_mpk_col.pipelines[0].fused_wave_groups.is_empty(),
            "region with [Mpk] column must not fuse pipeline waves"
        );

        // 2. [MED-1] Struct-key equi-join fails closed to `NestedLiveScan` (enum key still uses `HashEquiJoin`)
        let dir_keys = lower_ok(
            r#"
namespace Test.Wave2KeyWhitelist;

enum Kind { Alpha, Beta }
struct Pair { u32 A; u32 B; }

region Left[32] {
    Pair Key;
    Kind Flavor;
    u32 Val;
}

region Right[32] {
    Pair Key;
    Kind Flavor;
    u32 Val;
}

u32 StructJoinCount(in Left l, in Right r) {
    return query(l) |> join(r, (a, b) => a.Key == b.Key) |> count();
}

u32 EnumJoinCount(in Left l, in Right r) {
    return query(l) |> join(r, (a, b) => a.Flavor == b.Flavor) |> count();
}
"#,
        );
        let key_plans: Vec<&MultiRegionQueryPlan> = dir_keys.multi_query_plans.values().collect();
        assert_eq!(key_plans.len(), 2);
        assert!(
            key_plans
                .iter()
                .any(|p| p.join_plan == QueryJoinPlan::NestedLiveScan),
            "struct equi-join must fail closed to NestedLiveScan: {key_plans:?}"
        );
        assert!(
            key_plans
                .iter()
                .any(|p| matches!(p.join_plan, QueryJoinPlan::HashEquiJoin { .. })),
            "enum equi-join must remain whitelisted for HashEquiJoin: {key_plans:?}"
        );

        // 3. [MED-2] `any(pred)` and zero-arg `any()` plan as non-optional `bool`
        let dir_any_pred = lower_ok(
            r#"
namespace Test.Wave2AnyPred;

region Users[32] { u32 Dept; bool Active; }
region Orders[64] { Id<Users> UserId; u32 Amount; }

bool HasBigOrder(in Orders orders) {
    return query(orders) |> where(o => o.Amount > 0) |> any(o => o.Amount > 100);
}

bool HasActiveJoined(in Orders orders, in Users users) {
    return query(orders)
        |> join(users, (o, u) => o.UserId == u)
        |> any((o, u) => u.Active && o.Amount > 50);
}
"#,
        );
        assert_eq!(dir_any_pred.multi_query_plans.len(), 2);
        for plan in dir_any_pred.multi_query_plans.values() {
            assert_eq!(plan.terminal_op, "any");
            assert!(
                plan.result_ty
                    .as_ref()
                    .is_some_and(|t| t.name == "bool" && !t.optional),
                "query |> any(...) must record non-optional bool: {plan:?}"
            );
        }

        // Zero-arg `any()` via AST construction (works independently of parser zero-arg whitelist)
        let mut z_diags = DiagnosticBag::new();
        let mut z_mod = parse_module(
            r#"
namespace Test.Wave2AnyZeroArg;
region Items[32] { u32 Val; }
bool AnyPositive(in Items items) {
    return query(items) |> where(i => i.Val > 0) |> count();
}
"#,
            &mut z_diags,
        );
        assert!(!z_diags.has_errors());
        for expr in &mut z_mod.arena.exprs {
            if let Expr::Query { stages, .. } = expr {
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
        assert_eq!(z_dir.multi_query_plans.len(), 1);
        let z_plan = z_dir.multi_query_plans.values().next().unwrap();
        assert_eq!(z_plan.terminal_op, "any");
        assert!(z_plan
            .result_ty
            .as_ref()
            .is_some_and(|t| t.name == "bool" && !t.optional));
    }
}
