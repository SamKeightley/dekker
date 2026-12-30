#![forbid(unsafe_code)]

//! `[MaxUlp(N)]` floating-point rounding-error certification and optional
//! `[MaxUlp(N, AutoF64x2 = true)]` / `[AutoF64x2]` Theodorus Dekker double-double
//! (`f64x2`) promotion (`F20`).
//!
//! Propagates outward-rounded real value intervals and rigorous upper-bounded
//! absolute rounding error through `f32`/`f64`/`f64x2` arithmetic, verified
//! calls, region columns (with sound symbolic `Id<R>` slot aliasing), and
//! bounded loops, emitting witness-carrying `QF_LIA` SMT-LIB2 inequality scripts.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use dekker_dir::refinement::unwrap_alias_type_ref;
use dekker_dir::DirModule;
use dekker_front::ast::{
    AssignOp, AstArena, Attr, BinaryOp, ContractKind, Expr, ExprId, FnBody, FnDecl, Module,
    ParamMode, Stmt, StmtId, UnaryOp,
};

use crate::{
    fuel_exhausted_message, push_obligation, sanitize_smt_comment, solve_or_builtin,
    ProofObligation, ProofStatus, SolverCtx, SolverMode, VerifyMode,
};

const MAX_LOOP_TRIPS: u32 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FpPrecision {
    F32,
    F64,
    /// Theodorus Dekker `(hi, lo)` double-double (`106`-bit effective significand).
    F64x2,
}

#[derive(Clone, Copy, Debug)]
struct ErrInterval {
    lo: f64,
    hi: f64,
    abs_err: f64,
}

#[derive(Clone, Copy, Debug)]
struct MaxUlpSpec {
    limit: u32,
    auto_f64x2: bool,
}

struct CertCx<'a> {
    module: &'a Module,
    dir: &'a DirModule,
    stack: Vec<String>,
    deadline: Option<Instant>,
    timed_out: bool,
}

impl CertCx<'_> {
    fn check_deadline(&mut self) -> Result<(), String> {
        if let Some(dl) = self.deadline {
            if Instant::now() >= dl {
                self.timed_out = true;
                return Err("solver fuel exhausted".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
struct CertState {
    locals: BTreeMap<String, ErrInterval>,
    local_precisions: BTreeMap<String, FpPrecision>,
    /// Whole-column bounds keyed by `region.Column`.
    columns: BTreeMap<String, ErrInterval>,
    /// Constant-slot (`region[0].Column`) and symbolic-slot (`region[id].Column`) bounds.
    slots: BTreeMap<String, ErrInterval>,
    /// Foreach or row locals mapped to their region parameter name.
    rows: BTreeMap<String, String>,
    /// Region parameter or local name mapped to the region type name.
    region_tys: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
struct ColumnPlace {
    region: String,
    column: String,
    index: Option<i64>,
    symbol: Option<String>,
}

#[derive(Default)]
struct BlockOutcome {
    joined_return: Option<ErrInterval>,
    return_sites: Vec<ErrInterval>,
    always_returns: bool,
}

pub(crate) fn verify_fn_max_ulp(
    func: &FnDecl,
    subject: &str,
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    obligations: &mut Vec<ProofObligation>,
) {
    let Some(spec_res) = parse_max_ulp_spec(func) else {
        return;
    };
    let spec = match spec_res {
        Ok(s) => s,
        Err(bad_attr_msg) => {
            emit_malformed_attr(obligations, subject, bad_attr_msg);
            return;
        }
    };

    let ret_base = unwrap_alias_type_ref(&func.ret_ty, &dir.type_aliases);
    let ret = ret_base.name.as_str();
    if ret_base.optional || ret_base.error_ty.is_some() || (ret != "f32" && ret != "f64") {
        emit_unquantified_failure(
            obligations,
            subject,
            spec.limit,
            solver,
            mode,
            format!(
                "`[MaxUlp({})]` requires a direct `f32` or `f64` return",
                spec.limit
            ),
        );
        return;
    }
    if spec.auto_f64x2 && ret != "f64" {
        emit_unquantified_failure(
            obligations,
            subject,
            spec.limit,
            solver,
            mode,
            format!(
                "`[MaxUlp({}, AutoF64x2 = true)]` requires an `f64` return",
                spec.limit
            ),
        );
        return;
    }
    if solver.max_solver_ms == Some(0) {
        emit_unquantified_failure(
            obligations,
            subject,
            spec.limit,
            solver,
            mode,
            fuel_exhausted_message(0),
        );
        return;
    }

    let deadline = solver
        .max_solver_ms
        .map(|ms| Instant::now() + Duration::from_millis(u64::from(ms)));
    let mut cx = CertCx {
        module,
        dir,
        stack: vec![func.name.clone()],
        deadline,
        timed_out: false,
    };
    match certify_function(&mut cx, func, spec.auto_f64x2) {
        Ok(cert) => emit_scaled_vc(obligations, subject, spec.limit, cert, solver, mode),
        Err(reason) => {
            let msg = if cx.timed_out {
                fuel_exhausted_message(solver.max_solver_ms.unwrap_or(0))
            } else {
                reason
            };
            emit_unquantified_failure(obligations, subject, spec.limit, solver, mode, msg);
        }
    }
}

fn parse_max_ulp_spec(func: &FnDecl) -> Option<Result<MaxUlpSpec, String>> {
    let max_attrs: Vec<&Attr> = func.attrs.iter().filter(|a| a.name == "MaxUlp").collect();
    if max_attrs.is_empty() {
        return None;
    }
    if max_attrs.len() > 1 {
        return Some(Err(
            "duplicate `[MaxUlp]` attributes on function; specify at most one `[MaxUlp(N)]`".into(),
        ));
    }
    let attr = max_attrs[0];
    let Some(first) = attr.args.first() else {
        return Some(Err(
            "malformed `[MaxUlp]` attribute: missing integer ULP bound `[MaxUlp(N)]`".into(),
        ));
    };
    if first.key.is_some() {
        return Some(Err(
            "malformed `[MaxUlp]` attribute: first argument must be an integer ULP bound `[MaxUlp(N)]`"
                .into(),
        ));
    }
    let Ok(limit) = first.value.trim().replace('_', "").parse::<u32>() else {
        return Some(Err(format!(
            "malformed `[MaxUlp]` attribute: invalid ULP bound `{}`",
            first.value.trim()
        )));
    };

    let mut inline_auto: Option<bool> = None;
    for arg in &attr.args[1..] {
        match arg.key.as_deref() {
            Some("AutoF64x2") => match arg.value.trim() {
                "true" => inline_auto = Some(true),
                "false" => inline_auto = Some(false),
                other => {
                    return Some(Err(format!(
                        "malformed `[MaxUlp]` attribute: `AutoF64x2` expects `true` or `false`, got `{other}`"
                    )));
                }
            },
            Some(other) => {
                return Some(Err(format!(
                    "malformed `[MaxUlp]` attribute: unknown option `{other}`"
                )));
            }
            None => {
                return Some(Err(format!(
                    "malformed `[MaxUlp]` attribute: unexpected positional argument `{}`",
                    arg.value.trim()
                )));
            }
        }
    }

    let standalone_auto = match parse_standalone_auto_f64x2(&func.attrs) {
        Ok(v) => v,
        Err(msg) => return Some(Err(msg)),
    };
    if let (Some(a), Some(b)) = (inline_auto, standalone_auto) {
        if a != b {
            return Some(Err(
                "conflicting `AutoF64x2` settings between `[MaxUlp(...)]` and `[AutoF64x2]`".into(),
            ));
        }
    }
    let auto_f64x2 = inline_auto.or(standalone_auto).unwrap_or(false);
    Some(Ok(MaxUlpSpec { limit, auto_f64x2 }))
}

fn parse_standalone_auto_f64x2(attrs: &[Attr]) -> Result<Option<bool>, String> {
    let auto_attrs: Vec<&Attr> = attrs.iter().filter(|a| a.name == "AutoF64x2").collect();
    if auto_attrs.is_empty() {
        return Ok(None);
    }
    if auto_attrs.len() > 1 {
        return Err("duplicate `[AutoF64x2]` attributes on function".into());
    }
    let attr = auto_attrs[0];
    match attr.args.as_slice() {
        [] => Ok(Some(true)),
        [arg] if arg.key.is_none() => match arg.value.trim() {
            "true" => Ok(Some(true)),
            "false" => Ok(Some(false)),
            other => Err(format!(
                "malformed `[AutoF64x2]` attribute: expected `true` or `false`, got `{other}`"
            )),
        },
        _ => Err("malformed `[AutoF64x2]` attribute: unexpected arguments".into()),
    }
}

fn fn_effective_auto_f64x2(func: &FnDecl, dir: &DirModule) -> bool {
    let ret = unwrap_alias_type_ref(&func.ret_ty, &dir.type_aliases);
    if ret.optional || ret.error_ty.is_some() || ret.name != "f64" {
        return false;
    }
    if let Some(Ok(spec)) = parse_max_ulp_spec(func) {
        return spec.auto_f64x2;
    }
    matches!(parse_standalone_auto_f64x2(&func.attrs), Ok(Some(true)))
}

struct CertifiedUlp {
    worst_ulps_f64: f64,
    worst_abs_err: f64,
    worst_unit: f64,
}

fn certify_function(
    cx: &mut CertCx<'_>,
    func: &FnDecl,
    auto_f64x2: bool,
) -> Result<CertifiedUlp, String> {
    let FnBody::Block(stmts) = &func.body else {
        return Err("cannot certify `[MaxUlp]` on a `todo;` body".into());
    };
    let ret_base = unwrap_alias_type_ref(&func.ret_ty, &cx.dir.type_aliases);
    let body_prec = if ret_base.name == "f32" {
        FpPrecision::F32
    } else if auto_f64x2 {
        FpPrecision::F64x2
    } else {
        FpPrecision::F64
    };
    let ret_target_prec = if ret_base.name == "f32" {
        FpPrecision::F32
    } else {
        FpPrecision::F64
    };

    let mut state = CertState::default();
    let mut raw_param_bounds: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    for param in &func.params {
        if matches!(param.mode, ParamMode::Out | ParamMode::Ref) {
            return Err(format!(
                "cannot certify `[MaxUlp]` with `{}{}` parameter",
                param.mode.as_prefix(),
                param.name
            ));
        }
        let pbase = unwrap_alias_type_ref(&param.ty, &cx.dir.type_aliases);
        if !pbase.optional
            && pbase.error_ty.is_none()
            && (pbase.name == "f32" || pbase.name == "f64")
        {
            raw_param_bounds.insert(param.name.clone(), (f64::NEG_INFINITY, f64::INFINITY));
            let p_prec = if pbase.name == "f32" {
                FpPrecision::F32
            } else if auto_f64x2 {
                FpPrecision::F64x2
            } else {
                FpPrecision::F64
            };
            state.local_precisions.insert(param.name.clone(), p_prec);
        } else if !pbase.optional
            && pbase.error_ty.is_none()
            && region_named(cx.module, &pbase.name)
        {
            state
                .region_tys
                .insert(param.name.clone(), pbase.name.clone());
        }
    }

    seed_entry_requires(cx, func, &mut raw_param_bounds, &mut state);

    for param in &func.params {
        let pbase = unwrap_alias_type_ref(&param.ty, &cx.dir.type_aliases);
        if !pbase.optional
            && pbase.error_ty.is_none()
            && (pbase.name == "f32" || pbase.name == "f64")
        {
            let Some(&(lo, hi)) = raw_param_bounds.get(&param.name) else {
                return Err(format!(
                    "cannot certify `[MaxUlp]` because `{}` has no finite input interval",
                    param.name
                ));
            };
            if !lo.is_finite() || !hi.is_finite() || lo > hi {
                return Err(format!(
                    "cannot certify `[MaxUlp]` because `{}` has no finite input interval",
                    param.name
                ));
            }
            state.locals.insert(
                param.name.clone(),
                ErrInterval {
                    lo,
                    hi,
                    abs_err: 0.0,
                },
            );
        }
    }

    let outcome = eval_block(cx, stmts, &mut state, body_prec, ret_target_prec)?;
    if outcome.return_sites.is_empty() {
        return Err("cannot certify `[MaxUlp]` without a floating-point return".into());
    }

    let ret_is_f32 = ret_target_prec == FpPrecision::F32;
    let mut best: Option<CertifiedUlp> = None;
    for site in outcome.return_sites {
        let unit = return_ulp_unit(site, ret_is_f32);
        let ratio = div_up(site.abs_err, unit);
        if !ratio.is_finite() && site.abs_err > 0.0 {
            return Err(
                "cannot certify `[MaxUlp]` across zero-crossing or unbounded ULP drift".into(),
            );
        }
        let take = match &best {
            None => true,
            Some(prev) => {
                compare_err_over_unit(site.abs_err, unit, prev.worst_abs_err, prev.worst_unit)
            }
        };
        if take {
            best = Some(CertifiedUlp {
                worst_ulps_f64: ratio,
                worst_abs_err: site.abs_err,
                worst_unit: unit,
            });
        }
    }
    best.ok_or_else(|| "cannot certify `[MaxUlp]` without a floating-point return".into())
}

/// Walks ONLY the top-level `BinaryOp::And` spine of `requires(...)` AST expressions.
/// Disjunctions (`||`), implications (`=>`), and negations (`!`) are never split.
fn seed_entry_requires(
    cx: &CertCx<'_>,
    func: &FnDecl,
    param_bounds: &mut BTreeMap<String, (f64, f64)>,
    state: &mut CertState,
) {
    let arena = &cx.module.arena;
    for contract in &func.contracts {
        if contract.kind != ContractKind::Requires {
            continue;
        }
        let Some(expr_id) = contract.expr else {
            continue;
        };
        seed_requires_conjunct(cx, expr_id, arena, param_bounds, state);
    }
}

fn seed_requires_conjunct(
    cx: &CertCx<'_>,
    expr_id: ExprId,
    arena: &AstArena,
    param_bounds: &mut BTreeMap<String, (f64, f64)>,
    state: &mut CertState,
) {
    match arena.expr(expr_id) {
        Expr::Grouped(inner) => seed_requires_conjunct(cx, *inner, arena, param_bounds, state),
        Expr::Binary {
            op: BinaryOp::And,
            lhs,
            rhs,
        } => {
            seed_requires_conjunct(cx, *lhs, arena, param_bounds, state);
            seed_requires_conjunct(cx, *rhs, arena, param_bounds, state);
        }
        Expr::Binary { op, lhs, rhs }
            if matches!(
                op,
                BinaryOp::Ge | BinaryOp::Gt | BinaryOp::Le | BinaryOp::Lt | BinaryOp::Eq
            ) =>
        {
            if let Some(c) = const_contract_float(*rhs, arena) {
                apply_ast_bound(cx, *lhs, *op, c, arena, param_bounds, state);
            } else if let Some(c) = const_contract_float(*lhs, arena) {
                apply_ast_bound(cx, *rhs, flip_cmp(*op), c, arena, param_bounds, state);
            }
        }
        _ => {}
    }
}

fn flip_cmp(op: BinaryOp) -> BinaryOp {
    match op {
        BinaryOp::Lt => BinaryOp::Gt,
        BinaryOp::Le => BinaryOp::Ge,
        BinaryOp::Gt => BinaryOp::Lt,
        BinaryOp::Ge => BinaryOp::Le,
        other => other,
    }
}

fn const_contract_float(expr_id: ExprId, arena: &AstArena) -> Option<f64> {
    match arena.expr(expr_id) {
        Expr::Grouped(inner) => const_contract_float(*inner, arena),
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => const_contract_float(*rhs, arena).map(|v| -v),
        Expr::FloatLit(raw) => {
            let clean = strip_float_lit_decorations(raw).0;
            let v = clean.parse::<f64>().ok()?;
            v.is_finite().then_some(v)
        }
        Expr::IntLit(raw) => {
            let n = parse_u128_literal(raw)?;
            let v = n as f64;
            v.is_finite().then_some(v)
        }
        _ => None,
    }
}

fn apply_ast_bound(
    cx: &CertCx<'_>,
    place_expr: ExprId,
    op: BinaryOp,
    value: f64,
    arena: &AstArena,
    param_bounds: &mut BTreeMap<String, (f64, f64)>,
    state: &mut CertState,
) {
    let target = unwrap_grouped(place_expr, arena);
    if let Expr::Ident(sym) = arena.expr(target) {
        let name = arena.text.resolve(*sym);
        if let Some(entry) = param_bounds.get_mut(name) {
            update_interval_from_cmp(&mut entry.0, &mut entry.1, op, value);
        }
        return;
    }
    let Some(place) = contract_column_place(cx, state, target, arena) else {
        return;
    };
    let key = column_key(&place);
    let entry = if place.index.is_some() || place.symbol.is_some() {
        state.slots.entry(key).or_insert(ErrInterval {
            lo: f64::NEG_INFINITY,
            hi: f64::INFINITY,
            abs_err: 0.0,
        })
    } else {
        state.columns.entry(key).or_insert(ErrInterval {
            lo: f64::NEG_INFINITY,
            hi: f64::INFINITY,
            abs_err: 0.0,
        })
    };
    update_interval_from_cmp(&mut entry.lo, &mut entry.hi, op, value);
}

fn update_interval_from_cmp(lo: &mut f64, hi: &mut f64, op: BinaryOp, value: f64) {
    match op {
        BinaryOp::Ge | BinaryOp::Gt => *lo = lo.max(value),
        BinaryOp::Le | BinaryOp::Lt => *hi = hi.min(value),
        BinaryOp::Eq => {
            *lo = lo.max(value);
            *hi = hi.min(value);
        }
        _ => {}
    }
}

fn contract_column_place(
    cx: &CertCx<'_>,
    state: &CertState,
    expr_id: ExprId,
    arena: &AstArena,
) -> Option<ColumnPlace> {
    let Expr::Field { base, field } = arena.expr(unwrap_grouped(expr_id, arena)) else {
        return None;
    };
    let column = arena.text.resolve(*field).to_string();
    match arena.expr(unwrap_grouped(*base, arena)) {
        Expr::Ident(sym) => {
            let region = arena.text.resolve(*sym);
            if region_ty(state, region).is_some()
                && column_is_float(cx.module, state, region, &column)
            {
                return Some(ColumnPlace {
                    region: region.to_string(),
                    column,
                    index: None,
                    symbol: None,
                });
            }
        }
        Expr::BitIndex { base: rbase, bit } => {
            let Expr::Ident(sym) = arena.expr(unwrap_grouped(*rbase, arena)) else {
                return None;
            };
            let region = arena.text.resolve(*sym);
            if region_ty(state, region).is_none()
                || !column_is_float(cx.module, state, region, &column)
            {
                return None;
            }
            if let Some(idx) = const_contract_int(*bit, arena) {
                return Some(ColumnPlace {
                    region: region.to_string(),
                    column,
                    index: Some(idx),
                    symbol: None,
                });
            }
            if let Expr::Ident(isym) = arena.expr(unwrap_grouped(*bit, arena)) {
                return Some(ColumnPlace {
                    region: region.to_string(),
                    column,
                    index: None,
                    symbol: Some(arena.text.resolve(*isym).to_string()),
                });
            }
        }
        _ => {}
    }
    None
}

fn const_contract_int(expr_id: ExprId, arena: &AstArena) -> Option<i64> {
    match arena.expr(unwrap_grouped(expr_id, arena)) {
        Expr::IntLit(raw) => i64::try_from(parse_u128_literal(raw)?).ok(),
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => {
            let Expr::IntLit(raw) = arena.expr(unwrap_grouped(*rhs, arena)) else {
                return None;
            };
            let u = parse_u128_literal(raw)?;
            let pos = i64::try_from(u).ok()?;
            pos.checked_neg()
        }
        _ => None,
    }
}

fn unwrap_grouped(mut id: ExprId, arena: &AstArena) -> ExprId {
    while let Expr::Grouped(inner) = arena.expr(id) {
        id = *inner;
    }
    id
}

fn eval_block(
    cx: &mut CertCx<'_>,
    stmts: &[StmtId],
    state: &mut CertState,
    body_prec: FpPrecision,
    ret_target_prec: FpPrecision,
) -> Result<BlockOutcome, String> {
    let mut out = BlockOutcome::default();
    for &sid in stmts {
        cx.check_deadline()?;
        if cx.module.arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match cx.module.arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::Return(Some(expr)) => {
                let (raw_bound, expr_prec) = eval_expr(cx, *expr, state, body_prec)?;
                let collapsed = collapse_precision(raw_bound, expr_prec, ret_target_prec)?;
                out.joined_return = Some(join_bound(out.joined_return, collapsed));
                out.return_sites.push(collapsed);
                out.always_returns = true;
                break;
            }
            Stmt::Return(None) => {
                return Err("cannot certify `[MaxUlp]` across a void `return;`".into());
            }
            Stmt::VarDecl { ty, name, init, .. } => {
                let target_prec = ty
                    .as_ref()
                    .and_then(|tr| {
                        let base = unwrap_alias_type_ref(tr, &cx.dir.type_aliases);
                        match base.name.as_str() {
                            "f32" => Some(FpPrecision::F32),
                            "f64" => Some(if body_prec == FpPrecision::F64x2 {
                                FpPrecision::F64x2
                            } else {
                                FpPrecision::F64
                            }),
                            _ => None,
                        }
                    })
                    .unwrap_or(body_prec);
                let (raw_bound, expr_prec) = eval_expr(cx, *init, state, target_prec)?;
                let stored = collapse_precision(raw_bound, expr_prec, target_prec)?;
                let vname = cx.module.arena.text.resolve(*name).to_string();
                state.locals.insert(vname.clone(), stored);
                state.local_precisions.insert(vname, target_prec);
            }
            Stmt::Assign { target, op, value } => {
                assign_place(cx, *target, *op, *value, state, body_prec)?;
            }
            Stmt::ExprStmt(expr) => {
                let _ = eval_expr(cx, *expr, state, body_prec)?;
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                let mut then_state = state.clone();
                let mut else_state = state.clone();
                let then_out =
                    eval_block(cx, then_body, &mut then_state, body_prec, ret_target_prec)?;
                let else_out =
                    eval_block(cx, else_body, &mut else_state, body_prec, ret_target_prec)?;
                merge_outcome(&mut out, then_out.joined_return, &then_out.return_sites);
                merge_outcome(&mut out, else_out.joined_return, &else_out.return_sites);
                match (then_out.always_returns, else_out.always_returns) {
                    (true, true) => {
                        out.always_returns = true;
                        break;
                    }
                    (true, false) => *state = else_state,
                    (false, true) => *state = then_state,
                    (false, false) => join_state(state, &then_state, &else_state),
                }
            }
            Stmt::While { cond, body } => {
                let loop_out = eval_while(cx, *cond, body, state, body_prec, ret_target_prec)?;
                merge_outcome(&mut out, loop_out.joined_return, &loop_out.return_sites);
                if loop_out.always_returns {
                    out.always_returns = true;
                    break;
                }
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                let loop_out = eval_foreach(
                    cx,
                    *var,
                    *region_expr,
                    body,
                    state,
                    body_prec,
                    ret_target_prec,
                )?;
                merge_outcome(&mut out, loop_out.joined_return, &loop_out.return_sites);
                if loop_out.always_returns {
                    out.always_returns = true;
                    break;
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(init_stmt) = init {
                    let init_out =
                        eval_block(cx, &[*init_stmt], state, body_prec, ret_target_prec)?;
                    merge_outcome(&mut out, init_out.joined_return, &init_out.return_sites);
                }
                let Some(cond_expr) = cond else {
                    return Err("cannot certify `[MaxUlp]` through an unbounded `for` loop".into());
                };
                let mut trips = 0u32;
                loop {
                    cx.check_deadline()?;
                    match eval_cond(cx, *cond_expr, state)? {
                        Some(false) => break,
                        Some(true) => {}
                        None => {
                            return Err(
                                "cannot certify `[MaxUlp]` through a `for` loop whose trip count is not constant"
                                    .into(),
                            );
                        }
                    }
                    trips += 1;
                    if trips > MAX_LOOP_TRIPS {
                        return Err(format!(
                            "cannot certify `[MaxUlp]` through a loop longer than {MAX_LOOP_TRIPS} trips"
                        ));
                    }
                    let body_out = eval_block(cx, body, state, body_prec, ret_target_prec)?;
                    merge_outcome(&mut out, body_out.joined_return, &body_out.return_sites);
                    if body_out.always_returns {
                        out.always_returns = true;
                        break;
                    }
                    if let Some(step_stmt) = step {
                        let _ = eval_block(cx, &[*step_stmt], state, body_prec, ret_target_prec)?;
                    }
                }
                if out.always_returns {
                    break;
                }
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                let start_v = const_number(cx, *start, state)?;
                let end_v = const_number(cx, *end, state)?;
                if start_v.fract() != 0.0 || end_v.fract() != 0.0 || end_v < start_v {
                    return Err(
                        "cannot certify `[MaxUlp]` through a non-constant range-for loop".into(),
                    );
                }
                let diff = end_v - start_v;
                if diff > MAX_LOOP_TRIPS as f64 {
                    return Err(format!(
                        "cannot certify `[MaxUlp]` through a loop longer than {MAX_LOOP_TRIPS} trips"
                    ));
                }
                let name = cx.module.arena.text.resolve(*var).to_string();
                let mut i = start_v;
                while i < end_v {
                    cx.check_deadline()?;
                    state.locals.insert(
                        name.clone(),
                        ErrInterval {
                            lo: i,
                            hi: i,
                            abs_err: 0.0,
                        },
                    );
                    state
                        .local_precisions
                        .insert(name.clone(), FpPrecision::F64);
                    let body_out = eval_block(cx, body, state, body_prec, ret_target_prec)?;
                    merge_outcome(&mut out, body_out.joined_return, &body_out.return_sites);
                    if body_out.always_returns {
                        out.always_returns = true;
                        break;
                    }
                    i += 1.0;
                }
                if out.always_returns {
                    break;
                }
            }
            _ => {
                return Err("cannot certify `[MaxUlp]` through this statement".into());
            }
        }
    }
    Ok(out)
}

fn merge_outcome(dst: &mut BlockOutcome, joined: Option<ErrInterval>, sites: &[ErrInterval]) {
    if let Some(b) = joined {
        dst.joined_return = Some(join_bound(dst.joined_return, b));
    }
    dst.return_sites.extend_from_slice(sites);
}

fn eval_while(
    cx: &mut CertCx<'_>,
    cond: ExprId,
    body: &[StmtId],
    state: &mut CertState,
    body_prec: FpPrecision,
    ret_target_prec: FpPrecision,
) -> Result<BlockOutcome, String> {
    let mut out = BlockOutcome::default();
    let mut trips = 0u32;
    loop {
        cx.check_deadline()?;
        match eval_cond(cx, cond, state)? {
            Some(false) => break,
            Some(true) => {}
            None => {
                return Err(
                    "cannot certify `[MaxUlp]` through a `while` loop whose trip count is not constant"
                        .into(),
                );
            }
        }
        trips += 1;
        if trips > MAX_LOOP_TRIPS {
            return Err(format!(
                "cannot certify `[MaxUlp]` through a loop longer than {MAX_LOOP_TRIPS} trips"
            ));
        }
        let body_out = eval_block(cx, body, state, body_prec, ret_target_prec)?;
        merge_outcome(&mut out, body_out.joined_return, &body_out.return_sites);
        if body_out.always_returns {
            out.always_returns = true;
            break;
        }
    }
    Ok(out)
}

fn eval_expr(
    cx: &mut CertCx<'_>,
    expr: ExprId,
    state: &mut CertState,
    ambient_prec: FpPrecision,
) -> Result<(ErrInterval, FpPrecision), String> {
    match cx.module.arena.expr(expr).clone() {
        Expr::FloatLit(text) => eval_float_literal(&text, ambient_prec),
        Expr::IntLit(text) => eval_int_literal(&text, ambient_prec),
        Expr::Ident(sym) => {
            let name = cx.module.arena.text.resolve(sym);
            let bound = state
                .locals
                .get(name)
                .copied()
                .ok_or_else(|| format!("cannot certify `[MaxUlp]` for unbounded `{name}`"))?;
            let prec = state
                .local_precisions
                .get(name)
                .copied()
                .unwrap_or(ambient_prec);
            Ok((bound, prec))
        }
        Expr::Grouped(inner) => eval_expr(cx, inner, state, ambient_prec),
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => {
            let (value, prec) = eval_expr(cx, rhs, state, ambient_prec)?;
            Ok((
                ErrInterval {
                    lo: -value.hi,
                    hi: -value.lo,
                    abs_err: value.abs_err,
                },
                prec,
            ))
        }
        Expr::Binary { op, lhs, rhs } => {
            let (left, lprec) = eval_expr(cx, lhs, state, ambient_prec)?;
            let (right, rprec) = eval_expr(cx, rhs, state, ambient_prec)?;
            let op_prec = join_op_precision(lprec, rprec, ambient_prec);
            let bound = combine(op, left, right, op_prec)?;
            Ok((bound, op_prec))
        }
        Expr::Call { callee, args } => eval_call(cx, callee, &args, state, ambient_prec),
        Expr::Field { .. } | Expr::BitIndex { .. } => read_column(cx, expr, state, ambient_prec),
        _ => Err("cannot certify `[MaxUlp]` for this expression".into()),
    }
}

fn join_op_precision(a: FpPrecision, b: FpPrecision, ambient: FpPrecision) -> FpPrecision {
    if a == FpPrecision::F64x2 || b == FpPrecision::F64x2 || ambient == FpPrecision::F64x2 {
        if a == FpPrecision::F32 && b == FpPrecision::F32 {
            FpPrecision::F32
        } else {
            FpPrecision::F64x2
        }
    } else if a == FpPrecision::F64 || b == FpPrecision::F64 {
        FpPrecision::F64
    } else {
        FpPrecision::F32
    }
}

fn collapse_precision(
    bound: ErrInterval,
    from: FpPrecision,
    to: FpPrecision,
) -> Result<ErrInterval, String> {
    if !bound.lo.is_finite() || !bound.hi.is_finite() || !bound.abs_err.is_finite() {
        return Err("cannot certify `[MaxUlp]` because the value interval is not finite".into());
    }
    let round_is_f32 = match (from, to) {
        (FpPrecision::F64x2, FpPrecision::F64) => Some(false),
        (FpPrecision::F64x2 | FpPrecision::F64, FpPrecision::F32) => Some(true),
        _ => None,
    };
    let Some(is_f32) = round_is_f32 else {
        return Ok(bound);
    };
    let max_mag = bound.lo.abs().max(bound.hi.abs());
    let perturbed = add_up(max_mag, bound.abs_err);
    let round = 0.5 * ulp_upper(perturbed, is_f32);
    let abs_err = add_up(bound.abs_err, round);
    if !abs_err.is_finite() {
        return Err("cannot certify `[MaxUlp]` because rounding error overflowed".into());
    }
    Ok(ErrInterval {
        lo: bound.lo,
        hi: bound.hi,
        abs_err,
    })
}

fn strip_float_lit_decorations(raw: &str) -> (String, bool) {
    let base = raw.split('<').next().unwrap_or(raw).replace('_', "");
    let trimmed = base.trim();
    if let Some(stripped) = trimmed
        .strip_suffix('f')
        .or_else(|| trimmed.strip_suffix('F'))
    {
        (stripped.to_string(), true)
    } else {
        (trimmed.to_string(), false)
    }
}

fn eval_float_literal(
    text: &str,
    ambient_prec: FpPrecision,
) -> Result<(ErrInterval, FpPrecision), String> {
    let (cleaned, has_f32_suffix) = strip_float_lit_decorations(text);
    let val_f64 = cleaned
        .parse::<f64>()
        .map_err(|_| format!("cannot certify non-numeric literal `{text}`"))?;
    if !val_f64.is_finite() {
        return Err(format!("cannot certify non-finite float literal `{text}`"));
    }
    if has_f32_suffix || ambient_prec == FpPrecision::F32 {
        let val_f32 = val_f64 as f32;
        if !val_f32.is_finite() {
            return Err(format!("float literal `{text}` overflows `f32`"));
        }
        let f32_as_f64 = f64::from(val_f32);
        if f32_as_f64 == val_f64 && decimal_is_exact_dyadic(&cleaned) {
            return Ok((
                ErrInterval {
                    lo: f32_as_f64,
                    hi: f32_as_f64,
                    abs_err: 0.0,
                },
                FpPrecision::F32,
            ));
        }
        let lo = next_down_f64(val_f64);
        let hi = next_up_f64(val_f64);
        let f64_parse_err = 0.5 * ulp_upper(val_f64.abs(), false);
        let abs_err = add_up((f32_as_f64 - val_f64).abs(), f64_parse_err);
        return Ok((ErrInterval { lo, hi, abs_err }, FpPrecision::F32));
    }
    let out_prec = if ambient_prec == FpPrecision::F64x2 {
        FpPrecision::F64x2
    } else {
        FpPrecision::F64
    };
    Ok((
        ErrInterval {
            lo: val_f64,
            hi: val_f64,
            abs_err: 0.0,
        },
        out_prec,
    ))
}

/// A decimal literal `d * 10^-k` is an exact binary dyadic rational iff after
/// dividing out factors of 2, no factors of 5 remain in the denominator `10^k`,
/// i.e., `5^k` divides the integer significand `d`.
fn decimal_is_exact_dyadic(cleaned: &str) -> bool {
    let s = cleaned
        .trim()
        .strip_prefix(['+', '-'])
        .unwrap_or(cleaned.trim());
    let (mant, exp10) = match s.split_once(['e', 'E']) {
        Some((m, e)) => {
            let Ok(parsed_e) = e.parse::<i32>() else {
                return false;
            };
            (m, parsed_e)
        }
        None => (s, 0),
    };
    let (digits, frac_len) = match mant.split_once('.') {
        Some((int_part, frac_part)) => {
            let mut combined = String::with_capacity(int_part.len() + frac_part.len());
            combined.push_str(int_part);
            combined.push_str(frac_part);
            (combined, frac_part.len() as i32)
        }
        None => (mant.to_string(), 0),
    };
    let trimmed_digits = digits.trim_start_matches('0');
    if trimmed_digits.is_empty() {
        return true;
    }
    let total_exp10 = exp10.saturating_sub(frac_len);
    if total_exp10 >= 0 {
        return total_exp10 <= 38 && trimmed_digits.len() <= 38;
    }
    let neg_k = (-total_exp10) as u32;
    if neg_k > 50 || trimmed_digits.len() > 38 {
        return false;
    }
    let Ok(mut sig) = trimmed_digits.parse::<u128>() else {
        return false;
    };
    for _ in 0..neg_k {
        if sig % 5 != 0 {
            return false;
        }
        sig /= 5;
    }
    true
}

fn parse_u128_literal(raw: &str) -> Option<u128> {
    let cleaned = raw.trim().replace('_', "");
    if let Some(hex) = cleaned
        .strip_prefix("0x")
        .or_else(|| cleaned.strip_prefix("0X"))
    {
        u128::from_str_radix(hex, 16).ok()
    } else if let Some(bin) = cleaned
        .strip_prefix("0b")
        .or_else(|| cleaned.strip_prefix("0B"))
    {
        u128::from_str_radix(bin, 2).ok()
    } else if let Some(oct) = cleaned
        .strip_prefix("0o")
        .or_else(|| cleaned.strip_prefix("0O"))
    {
        u128::from_str_radix(oct, 8).ok()
    } else {
        cleaned.parse::<u128>().ok()
    }
}

fn eval_int_literal(
    text: &str,
    ambient_prec: FpPrecision,
) -> Result<(ErrInterval, FpPrecision), String> {
    let n = parse_u128_literal(text)
        .ok_or_else(|| format!("cannot certify non-numeric literal `{text}`"))?;
    if ambient_prec == FpPrecision::F32 {
        let f = n as f32;
        if !f.is_finite() {
            return Err(format!("integer literal `{text}` overflows `f32`"));
        }
        let f_as_f64 = f64::from(f);
        if n <= (1u128 << 24) {
            return Ok((
                ErrInterval {
                    lo: f_as_f64,
                    hi: f_as_f64,
                    abs_err: 0.0,
                },
                FpPrecision::F32,
            ));
        }
        let (lo, hi) = u128_to_f64_interval(n);
        let abs_err = if n <= (1u128 << 53) {
            let exact_f64 = n as f64;
            let diff = (f_as_f64 - exact_f64).abs();
            if diff == 0.0 {
                0.5 * ulp_upper(hi, true)
            } else {
                diff
            }
        } else {
            0.5 * ulp_upper(hi, true)
        };
        return Ok((ErrInterval { lo, hi, abs_err }, FpPrecision::F32));
    }

    let out_prec = if ambient_prec == FpPrecision::F64x2 {
        FpPrecision::F64x2
    } else {
        FpPrecision::F64
    };
    let f = n as f64;
    if !f.is_finite() {
        return Err(format!("integer literal `{text}` overflows `f64`"));
    }
    if n <= (1u128 << 53) {
        return Ok((
            ErrInterval {
                lo: f,
                hi: f,
                abs_err: 0.0,
            },
            out_prec,
        ));
    }
    let (lo, hi) = u128_to_f64_interval(n);
    let abs_err = if n < (1u128 << 100) {
        let rounded_u128 = f as u128;
        let diff = n.abs_diff(rounded_u128);
        if diff == 0 {
            0.5 * ulp_upper(hi, false)
        } else {
            next_up_f64(diff as f64)
        }
    } else {
        0.5 * ulp_upper(hi, false)
    };
    Ok((ErrInterval { lo, hi, abs_err }, out_prec))
}

fn u128_to_f64_interval(n: u128) -> (f64, f64) {
    let approx = n as f64;
    if n <= (1u128 << 53) {
        return (approx, approx);
    }
    if n < (1u128 << 127) {
        let approx_u = approx as u128;
        if approx_u == n {
            (approx, approx)
        } else if approx_u < n {
            (approx, next_up_f64(approx))
        } else {
            (next_down_f64(approx), approx)
        }
    } else {
        (next_down_f64(approx), approx)
    }
}

fn eval_call(
    cx: &mut CertCx<'_>,
    callee: ExprId,
    args: &[ExprId],
    state: &mut CertState,
    ambient_prec: FpPrecision,
) -> Result<(ErrInterval, FpPrecision), String> {
    cx.check_deadline()?;
    let Expr::Ident(sym) = cx.module.arena.expr(callee) else {
        return Err("cannot certify `[MaxUlp]` through an indirect call".into());
    };
    let name = cx.module.arena.text.resolve(*sym).to_string();
    if cx.stack.iter().any(|frame| frame == &name) {
        return Err(format!(
            "cannot certify `[MaxUlp]` through recursive call `{name}`"
        ));
    }
    let Some(func) = cx.module.functions.iter().find(|func| func.name == name) else {
        return Err(format!(
            "cannot certify `[MaxUlp]` through unknown call `{name}`"
        ));
    };
    let ret_base = unwrap_alias_type_ref(&func.ret_ty, &cx.dir.type_aliases);
    if ret_base.optional
        || ret_base.error_ty.is_some()
        || (ret_base.name != "f32" && ret_base.name != "f64")
    {
        return Err(format!(
            "cannot certify `[MaxUlp]` through non-float call `{name}`"
        ));
    }
    let FnBody::Block(stmts) = &func.body else {
        return Err(format!(
            "cannot certify `[MaxUlp]` through `todo` callee `{name}`"
        ));
    };
    if args.len() != func.params.len() {
        return Err(format!(
            "cannot certify `[MaxUlp]` because call `{name}` argument count mismatches declaration"
        ));
    }

    let callee_auto_f64x2 = fn_effective_auto_f64x2(func, cx.dir);
    let callee_body_prec = if ret_base.name == "f32" {
        FpPrecision::F32
    } else if callee_auto_f64x2 {
        FpPrecision::F64x2
    } else {
        FpPrecision::F64
    };
    let callee_ret_prec = if ret_base.name == "f32" {
        FpPrecision::F32
    } else {
        FpPrecision::F64
    };

    let mut callee_state = CertState::default();
    let mut mutable_region_bindings: Vec<(String, String)> = Vec::new();
    for (idx, param) in func.params.iter().enumerate() {
        if matches!(param.mode, ParamMode::Ref | ParamMode::Out) {
            return Err(format!(
                "cannot certify `[MaxUlp]` through `{}{}` call parameter",
                param.mode.as_prefix(),
                param.name
            ));
        }
        let arg = args[idx];
        let pbase = unwrap_alias_type_ref(&param.ty, &cx.dir.type_aliases);
        if !pbase.optional
            && pbase.error_ty.is_none()
            && (pbase.name == "f32" || pbase.name == "f64")
        {
            let abi_prec = if pbase.name == "f32" {
                FpPrecision::F32
            } else {
                FpPrecision::F64
            };
            let (raw_bound, arg_prec) = eval_expr(cx, arg, state, ambient_prec)?;
            let bound = collapse_precision(raw_bound, arg_prec, abi_prec)?;
            if !bound.lo.is_finite() || !bound.hi.is_finite() || !bound.abs_err.is_finite() {
                return Err(format!(
                    "cannot certify `[MaxUlp]` because call `{name}` argument `{}` is unbounded",
                    param.name
                ));
            }
            let callee_param_prec = if pbase.name == "f32" {
                FpPrecision::F32
            } else if callee_auto_f64x2 {
                FpPrecision::F64x2
            } else {
                FpPrecision::F64
            };
            callee_state.locals.insert(param.name.clone(), bound);
            callee_state
                .local_precisions
                .insert(param.name.clone(), callee_param_prec);
        } else if !pbase.optional
            && pbase.error_ty.is_none()
            && region_named(cx.module, &pbase.name)
        {
            let Some(caller_region) = region_arg_name(cx, arg, state) else {
                return Err(format!(
                    "cannot certify `[MaxUlp]` because call `{name}` region argument `{}` is not a named region",
                    param.name
                ));
            };
            copy_region_bounds(state, &mut callee_state, &caller_region, &param.name);
            callee_state
                .region_tys
                .insert(param.name.clone(), pbase.name.clone());
            if !matches!(param.mode, ParamMode::In) {
                mutable_region_bindings.push((param.name.clone(), caller_region));
            }
        } else if pbase.name == "Id" || pbase.name.starts_with("Id<") {
            // Row ids are not floating-point values; symbolic alias tracking handles region writes.
        } else {
            return Err(format!(
                "cannot certify `[MaxUlp]` through non-float call argument `{}`",
                param.name
            ));
        }
    }

    // Verify all callee `requires(...)` preconditions against the caller's perturbed state!
    verify_callee_requires(cx, func, &callee_state)?;

    cx.stack.push(name.clone());
    let outcome_res = eval_block(
        cx,
        stmts,
        &mut callee_state,
        callee_body_prec,
        callee_ret_prec,
    );
    cx.stack.pop();
    let outcome = outcome_res?;

    for (callee_reg, caller_reg) in mutable_region_bindings {
        overwrite_caller_region_bounds(&callee_state, state, &callee_reg, &caller_reg);
    }

    let ret_bound = outcome.joined_return.ok_or_else(|| {
        "cannot certify `[MaxUlp]` because the callee has no float return".to_string()
    })?;
    let caller_prec = if callee_ret_prec == FpPrecision::F64 && ambient_prec == FpPrecision::F64x2 {
        FpPrecision::F64x2
    } else {
        callee_ret_prec
    };
    Ok((ret_bound, caller_prec))
}

fn verify_callee_requires(
    cx: &CertCx<'_>,
    callee_fn: &FnDecl,
    callee_state: &CertState,
) -> Result<(), String> {
    let arena = &cx.module.arena;
    for contract in &callee_fn.contracts {
        if contract.kind != ContractKind::Requires {
            continue;
        }
        let Some(expr_id) = contract.expr else {
            return Err(format!(
                "cannot certify `[MaxUlp]` because call `{}` has unparseable precondition `{}`",
                callee_fn.name, contract.expr_text
            ));
        };
        verify_requires_conjunct(
            cx,
            &callee_fn.name,
            expr_id,
            &contract.expr_text,
            arena,
            callee_state,
        )?;
    }
    Ok(())
}

fn verify_requires_conjunct(
    cx: &CertCx<'_>,
    callee_name: &str,
    expr_id: ExprId,
    raw_text: &str,
    arena: &AstArena,
    callee_state: &CertState,
) -> Result<(), String> {
    match arena.expr(expr_id) {
        Expr::Grouped(inner) => {
            verify_requires_conjunct(cx, callee_name, *inner, raw_text, arena, callee_state)
        }
        Expr::Binary {
            op: BinaryOp::And,
            lhs,
            rhs,
        } => {
            verify_requires_conjunct(cx, callee_name, *lhs, raw_text, arena, callee_state)?;
            verify_requires_conjunct(cx, callee_name, *rhs, raw_text, arena, callee_state)
        }
        Expr::Binary { op, lhs, rhs }
            if matches!(
                op,
                BinaryOp::Ge | BinaryOp::Gt | BinaryOp::Le | BinaryOp::Lt | BinaryOp::Eq
            ) =>
        {
            let (l_lo, l_hi) = eval_requires_perturbed_interval(cx, *lhs, arena, callee_state)
                .ok_or_else(|| {
                    format!(
                        "cannot certify `[MaxUlp]` because call `{callee_name}` precondition `{raw_text}` references an unbounded or unsupported operand"
                    )
                })?;
            let (r_lo, r_hi) = eval_requires_perturbed_interval(cx, *rhs, arena, callee_state)
                .ok_or_else(|| {
                    format!(
                        "cannot certify `[MaxUlp]` because call `{callee_name}` precondition `{raw_text}` references an unbounded or unsupported operand"
                    )
                })?;
            let holds = match op {
                BinaryOp::Ge => l_lo >= r_hi,
                BinaryOp::Gt => l_lo > r_hi,
                BinaryOp::Le => l_hi <= r_lo,
                BinaryOp::Lt => l_hi < r_lo,
                BinaryOp::Eq => l_lo == l_hi && r_lo == r_hi && l_lo == r_lo,
                _ => false,
            };
            if holds {
                Ok(())
            } else {
                Err(format!(
                    "cannot certify `[MaxUlp]` because call `{callee_name}` may violate precondition `{raw_text}`"
                ))
            }
        }
        _ => Err(format!(
            "cannot certify `[MaxUlp]` because call `{callee_name}` precondition `{raw_text}` could not be verified"
        )),
    }
}

fn eval_requires_perturbed_interval(
    cx: &CertCx<'_>,
    expr_id: ExprId,
    arena: &AstArena,
    state: &CertState,
) -> Option<(f64, f64)> {
    if let Some(c) = const_contract_float(expr_id, arena) {
        return Some((c, c));
    }
    let target = unwrap_grouped(expr_id, arena);
    let bound = if let Expr::Ident(sym) = arena.expr(target) {
        state.locals.get(arena.text.resolve(*sym)).copied()?
    } else {
        let place = contract_column_place(cx, state, target, arena)?;
        lookup_column_bound_for_requires(state, &place)?
    };
    if !bound.lo.is_finite()
        || !bound.hi.is_finite()
        || !bound.abs_err.is_finite()
        || bound.lo > bound.hi
    {
        return None;
    }
    let lo = sub_down(bound.lo, bound.abs_err);
    let hi = add_up(bound.hi, bound.abs_err);
    (lo.is_finite() && hi.is_finite()).then_some((lo, hi))
}

fn lookup_column_bound_for_requires(state: &CertState, place: &ColumnPlace) -> Option<ErrInterval> {
    if place.index.is_some() || place.symbol.is_some() {
        let slot_key = column_key(place);
        if let Some(b) = state.slots.get(&slot_key).copied() {
            return Some(b);
        }
    }
    state
        .columns
        .get(&format!("{}.{}", place.region, place.column))
        .copied()
}

fn join_bound(prev: Option<ErrInterval>, next: ErrInterval) -> ErrInterval {
    match prev {
        None => next,
        Some(prev) => ErrInterval {
            lo: prev.lo.min(next.lo),
            hi: prev.hi.max(next.hi),
            abs_err: prev.abs_err.max(next.abs_err),
        },
    }
}

fn eval_cond(
    cx: &mut CertCx<'_>,
    cond: ExprId,
    state: &mut CertState,
) -> Result<Option<bool>, String> {
    let Expr::Binary { op, lhs, rhs } = cx.module.arena.expr(cond).clone() else {
        return Ok(None);
    };
    let (left, _) = eval_expr(cx, lhs, state, FpPrecision::F64)?;
    let (right, _) = eval_expr(cx, rhs, state, FpPrecision::F64)?;
    if left.lo != left.hi || right.lo != right.hi || left.abs_err != 0.0 || right.abs_err != 0.0 {
        return Ok(None);
    }
    Ok(Some(match op {
        BinaryOp::Lt => left.lo < right.lo,
        BinaryOp::Le => left.lo <= right.lo,
        BinaryOp::Gt => left.lo > right.lo,
        BinaryOp::Ge => left.lo >= right.lo,
        BinaryOp::Eq => left.lo == right.lo,
        BinaryOp::Ne => left.lo != right.lo,
        _ => return Ok(None),
    }))
}

fn const_number(cx: &mut CertCx<'_>, expr: ExprId, state: &mut CertState) -> Result<f64, String> {
    let (bound, _) = eval_expr(cx, expr, state, FpPrecision::F64)?;
    if bound.lo == bound.hi && bound.abs_err == 0.0 && bound.lo.is_finite() {
        Ok(bound.lo)
    } else {
        Err("cannot certify `[MaxUlp]` through a non-constant loop bound".into())
    }
}

fn assign_place(
    cx: &mut CertCx<'_>,
    target: ExprId,
    op: AssignOp,
    value: ExprId,
    state: &mut CertState,
    body_prec: FpPrecision,
) -> Result<(), String> {
    if let Expr::Ident(sym) = cx.module.arena.expr(target) {
        let name = cx.module.arena.text.resolve(*sym).to_string();
        let target_prec = state
            .local_precisions
            .get(&name)
            .copied()
            .unwrap_or(body_prec);
        let (raw_rhs, rhs_prec) = eval_expr(cx, value, state, target_prec)?;
        let rhs = collapse_precision(raw_rhs, rhs_prec, target_prec)?;
        let bound = apply_assign(
            op,
            state.locals.get(&name).copied(),
            rhs,
            &name,
            target_prec,
        )?;
        state.locals.insert(name.clone(), bound);
        state.local_precisions.entry(name).or_insert(target_prec);
        return Ok(());
    }
    let Some(place) = column_place(cx, target, state) else {
        return Err("cannot certify `[MaxUlp]` through a non-local assignment".into());
    };
    if !matches!(op, AssignOp::Assign) {
        return Err("cannot certify `[MaxUlp]` through a region-column compound assignment".into());
    }
    let col_prec =
        column_precision(cx.module, state, &place.region, &place.column).ok_or_else(|| {
            format!(
                "cannot certify `[MaxUlp]` for non-float region column `{}.{}`",
                place.region, place.column
            )
        })?;
    let (raw_rhs, rhs_prec) = eval_expr(cx, value, state, body_prec)?;
    let stored = collapse_precision(raw_rhs, rhs_prec, col_prec)?;
    write_column(state, &place, stored);
    Ok(())
}

fn apply_assign(
    op: AssignOp,
    left: Option<ErrInterval>,
    rhs: ErrInterval,
    name: &str,
    prec: FpPrecision,
) -> Result<ErrInterval, String> {
    match op {
        AssignOp::Assign => Ok(rhs),
        AssignOp::AddAssign | AssignOp::SubAssign | AssignOp::MulAssign | AssignOp::DivAssign => {
            let left =
                left.ok_or_else(|| format!("cannot certify `[MaxUlp]` for unbounded `{name}`"))?;
            let bin = match op {
                AssignOp::AddAssign => BinaryOp::Add,
                AssignOp::SubAssign => BinaryOp::Sub,
                AssignOp::MulAssign => BinaryOp::Mul,
                _ => BinaryOp::Div,
            };
            combine(bin, left, rhs, prec)
        }
    }
}

/// Sound region-column write accounting for potential `Id<R>` handle aliasing:
/// - Writing constant slot `r[k].Col` overwrites `r[k].Col`, widens any symbolic
///   `r[sym].Col` slot (which could alias `k`), and widens `r.Col` if present.
/// - Writing symbolic slot `r[sym].Col` overwrites `r[sym].Col`, widens EVERY
///   other slot (`r[sym2].Col` and `r[k].Col`, which could alias `sym`), and
///   widens `r.Col` if present.
/// - Writing through a cursor or non-ident expression widens all existing slots
///   for `(r, Col)` and widens `r.Col` if present (or removes `r.Col` if absent).
fn write_column(state: &mut CertState, place: &ColumnPlace, bound: ErrInterval) {
    let column = format!("{}.{}", place.region, place.column);
    let prefix = format!("{}[", place.region);
    let suffix = format!("].{}", place.column);

    if let Some(index) = place.index {
        let exact_key = format!("{}[{index}].{}", place.region, place.column);
        let symbolic_keys: Vec<String> = state
            .slots
            .keys()
            .filter(|k| {
                k.as_str() != exact_key
                    && slot_key_belongs_to(k, &prefix, &suffix)
                    && !slot_key_is_const_index(k, &prefix, &suffix)
            })
            .cloned()
            .collect();
        for key in symbolic_keys {
            if let Some(prev) = state.slots.get(&key).copied() {
                state.slots.insert(key, join_bound(Some(prev), bound));
            }
        }
        state.slots.insert(exact_key, bound);
        if let Some(existing) = state.columns.get(&column).copied() {
            state
                .columns
                .insert(column, join_bound(Some(existing), bound));
        }
    } else if let Some(symbol) = &place.symbol {
        let exact_key = format!("{}[{symbol}].{}", place.region, place.column);
        let alias_keys: Vec<String> = state
            .slots
            .keys()
            .filter(|k| k.as_str() != exact_key && slot_key_belongs_to(k, &prefix, &suffix))
            .cloned()
            .collect();
        for key in alias_keys {
            if let Some(prev) = state.slots.get(&key).copied() {
                state.slots.insert(key, join_bound(Some(prev), bound));
            }
        }
        state.slots.insert(exact_key, bound);
        if let Some(existing) = state.columns.get(&column).copied() {
            state
                .columns
                .insert(column, join_bound(Some(existing), bound));
        }
    } else {
        let all_keys: Vec<String> = state
            .slots
            .keys()
            .filter(|k| slot_key_belongs_to(k, &prefix, &suffix))
            .cloned()
            .collect();
        for key in all_keys {
            if let Some(prev) = state.slots.get(&key).copied() {
                state.slots.insert(key, join_bound(Some(prev), bound));
            }
        }
        if let Some(existing) = state.columns.get(&column).copied() {
            state
                .columns
                .insert(column, join_bound(Some(existing), bound));
        } else {
            state.columns.remove(&column);
        }
    }
}

fn slot_key_belongs_to(key: &str, prefix: &str, suffix: &str) -> bool {
    key.starts_with(prefix) && key.ends_with(suffix) && key.len() > prefix.len() + suffix.len()
}

fn slot_key_is_const_index(key: &str, prefix: &str, suffix: &str) -> bool {
    let Some(mid) = key
        .strip_prefix(prefix)
        .and_then(|r| r.strip_suffix(suffix))
    else {
        return false;
    };
    mid.parse::<i64>().is_ok()
}

fn read_column(
    cx: &mut CertCx<'_>,
    expr: ExprId,
    state: &mut CertState,
    ambient_prec: FpPrecision,
) -> Result<(ErrInterval, FpPrecision), String> {
    let Some(place) = column_place(cx, expr, state) else {
        return Err("cannot certify `[MaxUlp]` for this expression".into());
    };
    let Some(col_prec) = column_precision(cx.module, state, &place.region, &place.column) else {
        return Err(format!(
            "cannot certify `[MaxUlp]` for non-float region column `{}.{}`",
            place.region, place.column
        ));
    };
    let out_prec = if col_prec == FpPrecision::F64 && ambient_prec == FpPrecision::F64x2 {
        FpPrecision::F64x2
    } else {
        col_prec
    };
    if let Some(index) = place.index {
        let slot = format!("{}[{index}].{}", place.region, place.column);
        if let Some(bound) = state.slots.get(&slot).copied() {
            return Ok((finite_column(bound, &place)?, out_prec));
        }
    }
    if let Some(symbol) = &place.symbol {
        let slot = format!("{}[{symbol}].{}", place.region, place.column);
        if let Some(bound) = state.slots.get(&slot).copied() {
            return Ok((finite_column(bound, &place)?, out_prec));
        }
    }
    let key = format!("{}.{}", place.region, place.column);
    match state.columns.get(&key).copied() {
        Some(bound) => Ok((finite_column(bound, &place)?, out_prec)),
        None => Err(format!(
            "cannot certify `[MaxUlp]` for unbounded region column `{}.{}`",
            place.region, place.column
        )),
    }
}

fn finite_column(bound: ErrInterval, place: &ColumnPlace) -> Result<ErrInterval, String> {
    if bound.lo.is_finite()
        && bound.hi.is_finite()
        && bound.abs_err.is_finite()
        && bound.lo <= bound.hi
    {
        Ok(bound)
    } else {
        Err(format!(
            "cannot certify `[MaxUlp]` for unbounded region column `{}.{}`",
            place.region, place.column
        ))
    }
}

fn column_place(cx: &mut CertCx<'_>, expr: ExprId, state: &mut CertState) -> Option<ColumnPlace> {
    let Expr::Field { base, field } = cx.module.arena.expr(expr).clone() else {
        return None;
    };
    let column = cx.module.arena.text.resolve(field).to_string();
    match cx.module.arena.expr(base).clone() {
        Expr::Ident(sym) => {
            let name = cx.module.arena.text.resolve(sym).to_string();
            let region = state
                .rows
                .get(&name)
                .cloned()
                .or_else(|| region_ty(state, &name).map(|_| name))?;
            Some(ColumnPlace {
                region,
                column,
                index: None,
                symbol: None,
            })
        }
        Expr::BitIndex {
            base: reg_base,
            bit,
        } => {
            let Expr::Ident(sym) = cx.module.arena.expr(reg_base) else {
                return None;
            };
            let region = cx.module.arena.text.resolve(*sym).to_string();
            region_ty(state, &region)?;
            let index = const_index(cx, bit, state);
            let symbol = if index.is_none() {
                match cx.module.arena.expr(unwrap_grouped(bit, &cx.module.arena)) {
                    Expr::Ident(sym) => Some(cx.module.arena.text.resolve(*sym).to_string()),
                    _ => None,
                }
            } else {
                None
            };
            Some(ColumnPlace {
                region,
                column,
                index,
                symbol,
            })
        }
        _ => None,
    }
}

fn const_index(cx: &mut CertCx<'_>, expr: ExprId, state: &mut CertState) -> Option<i64> {
    let (bound, _) = eval_expr(cx, expr, state, FpPrecision::F64).ok()?;
    if bound.lo == bound.hi
        && bound.abs_err == 0.0
        && bound.lo.is_finite()
        && bound.lo.fract() == 0.0
        && bound.lo >= i64::MIN as f64
        && bound.lo < i64::MAX as f64
    {
        Some(bound.lo as i64)
    } else {
        None
    }
}

fn eval_foreach(
    cx: &mut CertCx<'_>,
    var: dekker_front::ast::SymId,
    region_expr: ExprId,
    body: &[StmtId],
    state: &mut CertState,
    body_prec: FpPrecision,
    ret_target_prec: FpPrecision,
) -> Result<BlockOutcome, String> {
    let Some(region) = region_arg_name(cx, region_expr, state) else {
        return Err("cannot certify `[MaxUlp]` through a foreach over a non-region".into());
    };
    let Some(ty) = region_ty(state, &region) else {
        return Err(format!(
            "cannot certify `[MaxUlp]` because `{region}` is not a region"
        ));
    };
    let Some(capacity) = region_capacity(cx, &ty) else {
        return Err(format!(
            "cannot certify `[MaxUlp]` because region `{region}` has no fixed capacity"
        ));
    };
    if capacity > MAX_LOOP_TRIPS {
        return Err(format!(
            "cannot certify `[MaxUlp]` through a loop longer than {MAX_LOOP_TRIPS} trips"
        ));
    }
    let row = cx.module.arena.text.resolve(var).to_string();
    state.rows.insert(row, region);
    let mut exit_state = state.clone();
    let mut iter_state = state.clone();
    let mut out = BlockOutcome::default();
    for _ in 0..capacity {
        cx.check_deadline()?;
        let body_out = eval_block(cx, body, &mut iter_state, body_prec, ret_target_prec)?;
        merge_outcome(&mut out, body_out.joined_return, &body_out.return_sites);
        if body_out.always_returns {
            break;
        }
        let prev_exit = exit_state.clone();
        join_state(&mut exit_state, &prev_exit, &iter_state);
    }
    *state = exit_state;
    Ok(out)
}

fn join_state(dst: &mut CertState, left: &CertState, right: &CertState) {
    join_map(&mut dst.columns, &left.columns, &right.columns);
    join_map(&mut dst.slots, &left.slots, &right.slots);
    join_map(&mut dst.locals, &left.locals, &right.locals);
    dst.local_precisions = left.local_precisions.clone();
    for (k, &p) in &right.local_precisions {
        if dst.locals.contains_key(k) {
            let merged = dst
                .local_precisions
                .get(k)
                .copied()
                .map_or(p, |lp| join_op_precision(lp, p, lp));
            dst.local_precisions.insert(k.clone(), merged);
        } else {
            dst.local_precisions.remove(k);
        }
    }
    dst.rows = left.rows.clone();
    dst.rows.extend(right.rows.clone());
    dst.region_tys = left.region_tys.clone();
    dst.region_tys.extend(right.region_tys.clone());
}

fn join_map(
    dst: &mut BTreeMap<String, ErrInterval>,
    left: &BTreeMap<String, ErrInterval>,
    right: &BTreeMap<String, ErrInterval>,
) {
    dst.clear();
    for (key, bound) in left {
        if let Some(other) = right.get(key) {
            dst.insert(key.clone(), join_bound(Some(*bound), *other));
        }
    }
}

fn copy_region_bounds(src: &CertState, dst: &mut CertState, from: &str, to: &str) {
    let prefix = format!("{from}.");
    for (key, bound) in &src.columns {
        if let Some(rest) = key.strip_prefix(&prefix) {
            dst.columns.insert(format!("{to}.{rest}"), *bound);
        }
    }
    let slot_prefix = format!("{from}[");
    for (key, bound) in &src.slots {
        if let Some(rest) = key.strip_prefix(&slot_prefix) {
            dst.slots.insert(format!("{to}[{rest}"), *bound);
        }
    }
}

fn overwrite_caller_region_bounds(
    callee_state: &CertState,
    caller_state: &mut CertState,
    from_callee: &str,
    to_caller: &str,
) {
    let caller_col_prefix = format!("{to_caller}.");
    caller_state
        .columns
        .retain(|k, _| !k.starts_with(&caller_col_prefix));
    let caller_slot_prefix = format!("{to_caller}[");
    caller_state
        .slots
        .retain(|k, _| !k.starts_with(&caller_slot_prefix));
    copy_region_bounds(callee_state, caller_state, from_callee, to_caller);
}

fn region_arg_name(cx: &CertCx<'_>, expr: ExprId, state: &CertState) -> Option<String> {
    let Expr::Ident(sym) = cx.module.arena.expr(unwrap_grouped(expr, &cx.module.arena)) else {
        return None;
    };
    let name = cx.module.arena.text.resolve(*sym).to_string();
    if let Some(region) = state.rows.get(&name) {
        Some(region.clone())
    } else if state.region_tys.contains_key(&name) {
        Some(name)
    } else {
        None
    }
}

fn region_ty(state: &CertState, name: &str) -> Option<String> {
    state.region_tys.get(name).cloned()
}

fn region_named(module: &Module, name: &str) -> bool {
    module.regions.iter().any(|region| region.name == name)
}

fn region_capacity(cx: &CertCx<'_>, name: &str) -> Option<u32> {
    if let Some(&idx) = cx.dir.region_index.get(name) {
        let dir_reg = &cx.dir.regions[idx];
        if dir_reg.is_resizable {
            return None;
        }
        return Some(dir_reg.capacity);
    }
    cx.module
        .regions
        .iter()
        .find(|region| region.name == name && !region.attrs.iter().any(|a| a.name == "Resizable"))
        .map(|region| region.capacity)
}

fn column_is_float(module: &Module, state: &CertState, region: &str, column: &str) -> bool {
    column_precision(module, state, region, column).is_some()
}

fn column_precision(
    module: &Module,
    state: &CertState,
    region: &str,
    column: &str,
) -> Option<FpPrecision> {
    let ty = region_ty(state, region)?;
    match column_ty(module, &ty, column)? {
        "f32" => Some(FpPrecision::F32),
        "f64" => Some(FpPrecision::F64),
        _ => None,
    }
}

fn column_ty<'a>(module: &'a Module, region: &str, column: &str) -> Option<&'a str> {
    let decl = module
        .regions
        .iter()
        .find(|region_decl| region_decl.name == region)?;
    for member in &decl.members {
        match member {
            dekker_front::ast::RegionMember::Column(col) if col.name == column => {
                return Some(col.ty.name.as_str());
            }
            dekker_front::ast::RegionMember::Include { schema, .. } => {
                if let Some(cols) = module.columns.iter().find(|cols| cols.name == *schema) {
                    if let Some(col) = cols.columns.iter().find(|col| col.name == column) {
                        return Some(col.ty.name.as_str());
                    }
                }
            }
            dekker_front::ast::RegionMember::Column(_) => {}
        }
    }
    None
}

fn column_key(place: &ColumnPlace) -> String {
    if let Some(index) = place.index {
        format!("{}[{index}].{}", place.region, place.column)
    } else if let Some(ref sym) = place.symbol {
        format!("{}[{sym}].{}", place.region, place.column)
    } else {
        format!("{}.{}", place.region, place.column)
    }
}

// ---------------------------------------------------------------------------
// Outward-rounded IEEE-754 interval + rounding error arithmetic
// ---------------------------------------------------------------------------

fn next_up_f64(x: f64) -> f64 {
    if x.is_nan() || x == f64::INFINITY {
        return x;
    }
    if x == 0.0 {
        return f64::from_bits(1);
    }
    if x == f64::NEG_INFINITY {
        return -f64::MAX;
    }
    if x > 0.0 {
        f64::from_bits(x.to_bits() + 1)
    } else {
        f64::from_bits(x.to_bits() - 1)
    }
}

fn next_down_f64(x: f64) -> f64 {
    -next_up_f64(-x)
}

fn two_sum_f64(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let v = s - a;
    let e = (a - (s - v)) + (b - v);
    (s, e)
}

fn split_f64(a: f64) -> (f64, f64) {
    let c = 134_217_729.0 * a;
    let a_big = c - a;
    let a_hi = c - a_big;
    let a_lo = a - a_hi;
    (a_hi, a_lo)
}

fn two_prod_f64(a: f64, b: f64) -> Option<(f64, f64)> {
    let p = a * b;
    if !p.is_finite() {
        return None;
    }
    if p == 0.0 && (a == 0.0 || b == 0.0) {
        return Some((0.0, 0.0));
    }
    let min_split = 2.0_f64.powi(-969);
    let max_split = 2.0_f64.powi(996);
    if p.abs() < min_split || a.abs() > max_split || b.abs() > max_split {
        return None;
    }
    let (a_hi, a_lo) = split_f64(a);
    let (b_hi, b_lo) = split_f64(b);
    let err = ((a_hi * b_hi - p) + a_hi * b_lo + a_lo * b_hi) + a_lo * b_lo;
    err.is_finite().then_some((p, err))
}

fn exact_add_interval(a: f64, b: f64) -> (f64, f64) {
    let (s, e) = two_sum_f64(a, b);
    if !s.is_finite() || !e.is_finite() {
        let raw = a + b;
        return (next_down_f64(raw), next_up_f64(raw));
    }
    if e == 0.0 {
        (s, s)
    } else if e > 0.0 {
        (s, next_up_f64(s))
    } else {
        (next_down_f64(s), s)
    }
}

fn exact_sub_interval(a: f64, b: f64) -> (f64, f64) {
    exact_add_interval(a, -b)
}

fn exact_mul_interval(a: f64, b: f64) -> (f64, f64) {
    if let Some((p, e)) = two_prod_f64(a, b) {
        if e == 0.0 {
            (p, p)
        } else if e > 0.0 {
            (p, next_up_f64(p))
        } else {
            (next_down_f64(p), p)
        }
    } else {
        let p = a * b;
        if p == 0.0 && a != 0.0 && b != 0.0 {
            if (a > 0.0) == (b > 0.0) {
                (0.0, f64::from_bits(1))
            } else {
                (-f64::from_bits(1), 0.0)
            }
        } else {
            (next_down_f64(p), next_up_f64(p))
        }
    }
}

fn exact_div_interval(a: f64, b: f64) -> (f64, f64) {
    let q = a / b;
    if !q.is_finite() {
        return (q, q);
    }
    if a == 0.0 {
        return (0.0, 0.0);
    }
    if let Some((p, ep)) = two_prod_f64(q, b) {
        let (r, er) = two_sum_f64(a, -p);
        if r.is_finite() && er == 0.0 {
            if r == ep {
                return (q, q);
            }
            if (r > ep) == (b > 0.0) {
                return (q, next_up_f64(q));
            }
            return (next_down_f64(q), q);
        }
    }
    if q == 0.0 {
        if (a > 0.0) == (b > 0.0) {
            (0.0, f64::from_bits(1))
        } else {
            (-f64::from_bits(1), 0.0)
        }
    } else {
        (next_down_f64(q), next_up_f64(q))
    }
}

fn add_up(a: f64, b: f64) -> f64 {
    exact_add_interval(a, b).1
}

fn sub_down(a: f64, b: f64) -> f64 {
    exact_sub_interval(a, b).0
}

fn mul_up(a: f64, b: f64) -> f64 {
    exact_mul_interval(a, b).1
}

fn mul_down(a: f64, b: f64) -> f64 {
    exact_mul_interval(a, b).0
}

fn div_up(a: f64, b: f64) -> f64 {
    exact_div_interval(a, b).1
}

fn combine(
    op: BinaryOp,
    left: ErrInterval,
    right: ErrInterval,
    precision: FpPrecision,
) -> Result<ErrInterval, String> {
    let (lo, hi) = match op {
        BinaryOp::Add => (
            exact_add_interval(left.lo, right.lo).0,
            exact_add_interval(left.hi, right.hi).1,
        ),
        BinaryOp::Sub => (
            exact_sub_interval(left.lo, right.hi).0,
            exact_sub_interval(left.hi, right.lo).1,
        ),
        BinaryOp::Mul => {
            let corners = [
                exact_mul_interval(left.lo, right.lo),
                exact_mul_interval(left.lo, right.hi),
                exact_mul_interval(left.hi, right.lo),
                exact_mul_interval(left.hi, right.hi),
            ];
            (
                corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min),
                corners
                    .iter()
                    .map(|c| c.1)
                    .fold(f64::NEG_INFINITY, f64::max),
            )
        }
        BinaryOp::Div => {
            if right.lo <= 0.0 && right.hi >= 0.0 {
                return Err("cannot certify `[MaxUlp]` across a possible division by zero".into());
            }
            let min_den = right.lo.abs().min(right.hi.abs());
            let min_den_perturbed = sub_down(min_den, right.abs_err);
            if !min_den_perturbed.is_finite() || min_den_perturbed <= 0.0 {
                return Err("cannot certify `[MaxUlp]` across a possible division by zero".into());
            }
            let corners = [
                exact_div_interval(left.lo, right.lo),
                exact_div_interval(left.lo, right.hi),
                exact_div_interval(left.hi, right.lo),
                exact_div_interval(left.hi, right.hi),
            ];
            (
                corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min),
                corners
                    .iter()
                    .map(|c| c.1)
                    .fold(f64::NEG_INFINITY, f64::max),
            )
        }
        _ => return Err("cannot certify `[MaxUlp]` for this operator".into()),
    };
    if !lo.is_finite() || !hi.is_finite() {
        return Err("cannot certify `[MaxUlp]` because the result interval is not finite".into());
    }

    let mag_l = left.lo.abs().max(left.hi.abs());
    let mag_r = right.lo.abs().max(right.hi.abs());
    let propagated = match op {
        BinaryOp::Add | BinaryOp::Sub => add_up(left.abs_err, right.abs_err),
        BinaryOp::Mul => {
            let t1 = mul_up(mag_l, right.abs_err);
            let t2 = mul_up(mag_r, left.abs_err);
            let t3 = mul_up(left.abs_err, right.abs_err);
            add_up(add_up(t1, t2), t3)
        }
        BinaryOp::Div => {
            let min_den = right.lo.abs().min(right.hi.abs());
            let min_den_perturbed = sub_down(min_den, right.abs_err);
            if !min_den_perturbed.is_finite() || min_den_perturbed <= 0.0 {
                return Err("cannot certify `[MaxUlp]` across a possible division by zero".into());
            }
            let num = add_up(mul_up(left.abs_err, min_den), mul_up(mag_l, right.abs_err));
            let den = mul_down(min_den, min_den_perturbed);
            if !den.is_finite() || den <= 0.0 {
                return Err("cannot certify `[MaxUlp]` across a possible division by zero".into());
            }
            div_up(num, den)
        }
        _ => 0.0,
    };
    if !propagated.is_finite() {
        return Err("cannot certify `[MaxUlp]` because propagated error is not finite".into());
    }

    let max_mag = lo.abs().max(hi.abs());
    let perturbed_mag = add_up(max_mag, propagated);
    let round = match precision {
        FpPrecision::F32 => 0.5 * ulp_upper(perturbed_mag, true),
        FpPrecision::F64 => 0.5 * ulp_upper(perturbed_mag, false),
        FpPrecision::F64x2 => {
            if matches!(op, BinaryOp::Mul | BinaryOp::Div)
                && perturbed_mag > 0.0
                && perturbed_mag < 2.0_f64.powi(-969)
            {
                return Err(
                    "cannot certify `[MaxUlp]` on `AutoF64x2` `Mul`/`Div` in subnormal-loss range (< 2^-969)"
                        .into(),
                );
            }
            // Rigorous Joldes-Muller-Popescu (ACM TOMS 2017) double-double error bounds
            // for Hida-Li-Bailey `dk_f64x2` arithmetic (`3u^2` add/sub, `7u^2` mul, `16u^2` div).
            let u_dd = match op {
                BinaryOp::Add | BinaryOp::Sub => 3.0 * 2.0_f64.powi(-106),
                BinaryOp::Mul => 7.0 * 2.0_f64.powi(-106),
                BinaryOp::Div => 16.0 * 2.0_f64.powi(-106),
                _ => 3.0 * 2.0_f64.powi(-106),
            };
            add_up(mul_up(perturbed_mag, u_dd), f64::MIN_POSITIVE)
        }
    };
    let abs_err = add_up(propagated, round);
    if !abs_err.is_finite() {
        return Err("cannot certify `[MaxUlp]` because rounding error is not finite".into());
    }
    Ok(ErrInterval { lo, hi, abs_err })
}

fn return_ulp_unit(bound: ErrInterval, is_f32: bool) -> f64 {
    if bound.lo <= 0.0 && bound.hi >= 0.0 {
        ulp_lower(0.0, is_f32)
    } else {
        ulp_lower(bound.lo.abs().min(bound.hi.abs()), is_f32)
    }
}

fn ulp_upper(mag: f64, is_f32: bool) -> f64 {
    let a = mag.abs();
    if !a.is_finite() {
        return f64::INFINITY;
    }
    if is_f32 {
        let mut v = a as f32;
        if !v.is_finite() {
            return f64::INFINITY;
        }
        if f64::from(v) < a {
            v = f32::from_bits(v.to_bits().saturating_add(1));
        }
        if !v.is_finite() {
            return f64::INFINITY;
        }
        let bits = v.to_bits();
        let next = f32::from_bits(bits.saturating_add(1));
        if !next.is_finite() {
            let prev = f32::from_bits(bits.saturating_sub(1));
            return f64::from(v - prev);
        }
        return f64::from(next - v);
    }
    let bits = a.to_bits();
    let next = f64::from_bits(bits.saturating_add(1));
    if !next.is_finite() {
        let prev = f64::from_bits(bits.saturating_sub(1));
        a - prev
    } else {
        next - a
    }
}

fn ulp_lower(mag: f64, is_f32: bool) -> f64 {
    let a = mag.abs();
    if !a.is_finite() {
        return f64::INFINITY;
    }
    if is_f32 {
        let mut v = a as f32;
        if !v.is_finite() {
            v = f32::MAX;
        } else if v > 0.0 && f64::from(v) > a {
            v = f32::from_bits(v.to_bits().saturating_sub(1));
        }
        let bits = v.to_bits();
        let next = f32::from_bits(bits.saturating_add(1));
        if !next.is_finite() {
            let prev = f32::from_bits(bits.saturating_sub(1));
            return f64::from(v - prev);
        }
        return f64::from(next - v);
    }
    ulp_upper(a, false)
}

// ---------------------------------------------------------------------------
// Exact scaled integer rational encoding & witness-carrying QF_LIA emission
// ---------------------------------------------------------------------------

fn decompose_nonneg_f64(x: f64) -> (u64, i32) {
    let bits = x.abs().to_bits();
    let raw_exp = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    if raw_exp == 0 {
        if frac == 0 {
            return (0, 0);
        }
        let tz = frac.trailing_zeros();
        (frac >> tz, -1074 + tz as i32)
    } else {
        let sig = (1u64 << 52) | frac;
        let tz = sig.trailing_zeros();
        (sig >> tz, raw_exp - 1023 - 52 + tz as i32)
    }
}

fn compare_err_over_unit(err_a: f64, unit_a: f64, err_b: f64, unit_b: f64) -> bool {
    let (ma, ea) = decompose_nonneg_f64(err_a);
    let (_, eua) = decompose_nonneg_f64(unit_a);
    let (mb, eb) = decompose_nonneg_f64(err_b);
    let (_, eub) = decompose_nonneg_f64(unit_b);
    if mb == 0 {
        return ma > 0;
    }
    if ma == 0 {
        return false;
    }
    let da = ea - eua;
    let db = eb - eub;
    let diff = da - db;
    if diff > 60 {
        true
    } else if diff < -60 {
        false
    } else if diff >= 0 {
        ((ma as u128) << (diff as u32)) > (mb as u128)
    } else {
        (ma as u128) > ((mb as u128) << ((-diff) as u32))
    }
}

/// Converts `(abs_err, unit)` (where `unit = 2^k` is a positive IEEE-754 ULP)
/// into scaled non-negative integers `(computed_ulp_num, ulp_den)` such that
/// `computed_ulp_num <= limit * ulp_den` iff `abs_err <= limit * unit` (with
/// sound upper-bounding on extreme exponents outside `[-90, 60]`), without
/// `i128` overflow for any `limit: u32`.
fn scale_ulp_ratio(abs_err: f64, unit: f64) -> (i128, i128) {
    if !abs_err.is_finite() || !unit.is_finite() || unit <= 0.0 {
        return (1_i128 << 62, 1);
    }
    if abs_err <= 0.0 {
        return (0, 1);
    }
    let (m_err, e_err) = decompose_nonneg_f64(abs_err);
    let (m_unit, e_unit) = decompose_nonneg_f64(unit);
    if m_err == 0 {
        return (0, 1);
    }
    let de = e_err - e_unit;
    if de > 60 {
        (1_i128 << 62, 1)
    } else if de >= 0 {
        ((m_err as i128) << (de as u32), m_unit as i128)
    } else if de >= -90 && m_unit == 1 {
        (m_err as i128, 1_i128 << ((-de) as u32))
    } else if de >= -38 {
        (m_err as i128, (m_unit as i128) << ((-de) as u32))
    } else {
        // `abs_err / unit < 2^53 * 2^-39 <= 2^-38 < 1`: strictly > 0 (fails limit == 0)
        // and strictly < 1 (proves limit >= 1).
        (1, 1_i128 << 38)
    }
}

fn emit_scaled_vc(
    obligations: &mut Vec<ProofObligation>,
    subject: &str,
    limit: u32,
    cert: CertifiedUlp,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
) {
    let (num, den) = scale_ulp_ratio(cert.worst_abs_err, cert.worst_unit);
    let holds = num <= (limit as i128) * den;
    let detail = if holds {
        format!(
            "certified maximum drift {:.3} ULP within `[MaxUlp({limit})]`",
            cert.worst_ulps_f64
        )
    } else {
        format!(
            "maximum drift {:.3} ULP exceeds `[MaxUlp({limit})]`",
            cert.worst_ulps_f64
        )
    };
    let smt2 = format!(
        "; Dekker MaxUlp VC in `{}`: {}\n(set-logic QF_LIA)\n(declare-const computed_ulp_num Int)\n(declare-const ulp_den Int)\n(declare-const max_ulp_limit Int)\n(assert (= computed_ulp_num {}))\n(assert (= ulp_den {}))\n(assert (= max_ulp_limit {}))\n(assert (> computed_ulp_num (* {} ulp_den)))\n(check-sat)\n",
        sanitize_smt_comment(subject),
        sanitize_smt_comment(&detail),
        num,
        den,
        limit,
        limit
    );
    let (raw_status, solver_name, raw_cex) =
        solve_or_builtin(&smt2, holds, solver, || detail.clone());
    let (status, cex) = if mode == VerifyMode::Dev
        && solver.mode != SolverMode::Z3Missing
        && raw_status != ProofStatus::Proven
    {
        (ProofStatus::CheckedTrap, raw_cex)
    } else {
        (raw_status, raw_cex)
    };
    push_obligation(
        obligations,
        subject.to_string(),
        "max_ulp".to_string(),
        format!("`{subject}` satisfies `[MaxUlp({limit})]`"),
        smt2,
        status,
        solver_name,
        cex,
    );
}

fn emit_unquantified_failure(
    obligations: &mut Vec<ProofObligation>,
    subject: &str,
    limit: u32,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    reason: String,
) {
    let smt2 = format!(
        "; Dekker MaxUlp VC in `{}`: {}\n(set-logic QF_LIA)\n(declare-const max_ulp_certified Bool)\n(assert (not max_ulp_certified))\n(check-sat)\n",
        sanitize_smt_comment(subject),
        sanitize_smt_comment(&reason)
    );
    let (raw_status, solver_name, raw_cex) =
        solve_or_builtin(&smt2, false, solver, || reason.clone());
    let (status, cex) = if mode == VerifyMode::Dev
        && solver.mode != SolverMode::Z3Missing
        && raw_status != ProofStatus::Proven
    {
        (ProofStatus::CheckedTrap, Some(reason))
    } else {
        (raw_status, raw_cex.or(Some(reason)))
    };
    push_obligation(
        obligations,
        subject.to_string(),
        "max_ulp".to_string(),
        format!("`{subject}` satisfies `[MaxUlp({limit})]`"),
        smt2,
        status,
        solver_name,
        cex,
    );
}

fn emit_malformed_attr(obligations: &mut Vec<ProofObligation>, subject: &str, reason: String) {
    let smt2 = format!(
        "; Dekker MaxUlp malformed attribute in `{}`: {}\n(set-logic QF_LIA)\n(declare-const max_ulp_attr_valid Bool)\n(assert (not max_ulp_attr_valid))\n(check-sat)\n",
        sanitize_smt_comment(subject),
        sanitize_smt_comment(&reason)
    );
    push_obligation(
        obligations,
        subject.to_string(),
        "max_ulp".to_string(),
        format!("`{subject}` has valid `[MaxUlp]` attribute"),
        smt2,
        ProofStatus::Failed,
        "dekker_smt_builtin".to_string(),
        Some(reason),
    );
}

#[cfg(test)]
mod tests {
    use crate::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    fn prove_mode(src: &str, mode: VerifyMode) -> crate::VerificationReport {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected parse/dir errors:\n{}",
            diags.to_human("max_ulp_test.dk")
        );
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, mode)
    }

    #[test]
    fn malformed_max_ulp_attributes_fail_closed() {
        for (label, attr) in [
            ("empty_max_ulp", "[MaxUlp]"),
            ("non_numeric", "[MaxUlp(abc)]"),
            ("bad_opt", "[MaxUlp(2, AutoF64x2 = maybe)]"),
            ("unknown_opt", "[MaxUlp(2, Foo = true)]"),
        ] {
            let src = format!(
                "namespace Proof.BadAttr;\n{attr}\nf64 Id(f64 x) requires(x >= 1.0 && x <= 2.0) {{ return x; }}\n"
            );
            for mode in [VerifyMode::Release, VerifyMode::Dev] {
                let rep = prove_mode(&src, mode);
                assert!(
                    rep.obligations.iter().any(|o| {
                        o.subject == "Id" && o.kind == "max_ulp" && o.status == ProofStatus::Failed
                    }),
                    "malformed `{label}` ({attr}) must emit Failed max_ulp in {mode:?}:\n{}",
                    rep.to_human(label)
                );
            }
        }
    }

    #[test]
    fn requires_disjunction_and_implication_do_not_leak_intervals() {
        let disj = r#"
namespace Proof.UlpDisj;
[MaxUlp(1)]
f64 BadDisj(f64 x)
    requires((x >= 1.0 && x <= 2.0) || x >= 1000.0)
{
    return x + 1.0;
}
"#;
        let rep = prove_mode(disj, VerifyMode::Release);
        assert!(
            rep.obligations.iter().any(|o| {
                o.subject == "BadDisj" && o.kind == "max_ulp" && o.status == ProofStatus::Failed
            }),
            "disjunction requires must NOT extract conjunctive bounds:\n{}",
            rep.to_human("disj.dk")
        );

        let imp = r#"
namespace Proof.UlpImp;
[MaxUlp(1)]
f64 BadImp(bool okFlag, f64 x)
    requires(okFlag => (x >= 1.0 && x <= 2.0))
{
    return x + 1.0;
}
"#;
        let rep_imp = prove_mode(imp, VerifyMode::Release);
        assert!(
            rep_imp.obligations.iter().any(|o| {
                o.subject == "BadImp" && o.kind == "max_ulp" && o.status == ProofStatus::Failed
            }),
            "implication requires must NOT extract unconditional bounds:\n{}",
            rep_imp.to_human("imp.dk")
        );
    }

    #[test]
    fn callee_branch_errors_and_callee_requires_are_enforced() {
        let branch_div_zero = r#"
namespace Proof.UlpBranchErr;
f64 Helper(f64 x)
    requires(x >= 1.0 && x <= 2.0)
{
    if (x > 1.5) {
        return 1.0 / (x - x);
    }
    return x;
}
[MaxUlp(2)]
f64 Caller(f64 x)
    requires(x >= 1.0 && x <= 2.0)
{
    return Helper(x);
}
"#;
        let rep_branch = prove_mode(branch_div_zero, VerifyMode::Release);
        assert!(
            rep_branch.obligations.iter().any(|o| {
                o.subject == "Caller" && o.kind == "max_ulp" && o.status == ProofStatus::Failed
            }),
            "callee branch division-by-zero error must NOT be swallowed:\n{}",
            rep_branch.to_human("branch_err.dk")
        );

        let bad_callee_req = r#"
namespace Proof.UlpCalleeReq;
f64 Narrow(f64 x)
    requires(x >= 1.0 && x <= 2.0)
{
    return x + 1.0;
}
[MaxUlp(2)]
f64 WideCaller(f64 x)
    requires(x >= 0.5 && x <= 2.0)
{
    return Narrow(x);
}
"#;
        let rep_req = prove_mode(bad_callee_req, VerifyMode::Release);
        assert!(
            rep_req.obligations.iter().any(|o| {
                o.subject == "WideCaller" && o.kind == "max_ulp" && o.status == ProofStatus::Failed
            }),
            "violated callee requires must fail `[MaxUlp]`:\n{}",
            rep_req.to_human("callee_req.dk")
        );
    }

    #[test]
    fn symbolic_region_slot_aliasing_joins_noisy_writes() {
        let src = r#"
namespace Proof.UlpAlias;
[Monotonic]
region Samples[4] {
    f64 Value;
}
[MaxUlp(0)]
f64 AliasExploit(Samples s, Id<Samples> id1, Id<Samples> id2, f64 x)
    requires(x >= 1.0 && x <= 2.0)
{
    s[id1].Value = x;
    s[id2].Value = x + 1.0;
    return s[id1].Value;
}
"#;
        let rep = prove_mode(src, VerifyMode::Release);
        assert!(
            rep.obligations.iter().any(|o| {
                o.subject == "AliasExploit"
                    && o.kind == "max_ulp"
                    && o.status == ProofStatus::Failed
            }),
            "s[id2] write must alias s[id1] and prevent `[MaxUlp(0)]`:\n{}",
            rep.to_human("alias.dk")
        );
    }

    #[test]
    fn f32_and_large_int_literals_and_perturbed_div_zero_are_sound() {
        let f32_inexact = r#"
namespace Proof.UlpLit;
[MaxUlp(0)]
f32 Tenth() {
    return 0.1f;
}
[MaxUlp(0)]
f32 BigIntF32() {
    return 16777217;
}
[MaxUlp(0)]
f64 BigIntF64() {
    return 9007199254740993;
}
"#;
        let rep = prove_mode(f32_inexact, VerifyMode::Release);
        for name in ["Tenth", "BigIntF32", "BigIntF64"] {
            assert!(
                rep.obligations.iter().any(|o| {
                    o.subject == name && o.kind == "max_ulp" && o.status == ProofStatus::Failed
                }),
                "{name} has non-zero literal rounding error and must fail `[MaxUlp(0)]`:\n{}",
                rep.to_human("lit.dk")
            );
        }

        let cancelled_div = r#"
namespace Proof.UlpCancelDiv;
[MaxUlp(100)]
f64 DivNearCancelled(f64 a, f64 b, f64 c, f64 d)
    requires(a >= 1.0000000000000002 && a <= 1.0000000000000004
          && b >= 1.0000000000000002 && b <= 1.0000000000000004
          && c >= 1.0 && c <= 1.0
          && d >= 1.0000000000000002 && d <= 1.0000000000000004)
{
    return 1.0 / (a * b - c * d);
}
"#;
        let rep_div = prove_mode(cancelled_div, VerifyMode::Release);
        assert!(
            rep_div.obligations.iter().any(|o| {
                o.subject == "DivNearCancelled"
                    && o.kind == "max_ulp"
                    && o.status == ProofStatus::Failed
            }),
            "post-cancellation denominator perturbed by abs_err across zero must fail closed:\n{}",
            rep_div.to_human("cancel_div.dk")
        );
    }

    #[test]
    fn catastrophic_cancellation_fails_plain_f64_and_passes_auto_f64x2() {
        let src = r#"
namespace Proof.AutoF64x2;

[MaxUlp(2)]
f64 PlainDiscriminant(f64 a, f64 b, f64 c, f64 d)
    requires(a >= 1.000000001 && a <= 1.0000000011
          && b >= 1.000000001 && b <= 1.0000000011
          && c >= 1.0 && c <= 1.0
          && d >= 1.0 && d <= 1.000000001)
{
    return a * b - c * d;
}

[MaxUlp(2, AutoF64x2 = true)]
f64 DekkerDiscriminant(f64 a, f64 b, f64 c, f64 d)
    requires(a >= 1.000000001 && a <= 1.0000000011
          && b >= 1.000000001 && b <= 1.0000000011
          && c >= 1.0 && c <= 1.0
          && d >= 1.0 && d <= 1.000000001)
{
    return a * b - c * d;
}

[MaxUlp(2), AutoF64x2]
f64 StandaloneAttrDiscriminant(f64 a, f64 b, f64 c, f64 d)
    requires(a >= 1.000000001 && a <= 1.0000000011
          && b >= 1.000000001 && b <= 1.0000000011
          && c >= 1.0 && c <= 1.0
          && d >= 1.0 && d <= 1.000000001)
{
    return a * b - c * d;
}
"#;
        let rep = prove_mode(src, VerifyMode::Release);
        let plain = rep
            .obligations
            .iter()
            .find(|o| o.subject == "PlainDiscriminant" && o.kind == "max_ulp")
            .expect("PlainDiscriminant obligation");
        assert_eq!(
            plain.status,
            ProofStatus::Failed,
            "plain f64 must fail `[MaxUlp(2)]` on ~30-bit cancellation:\n{}",
            rep.to_human("auto_f64x2.dk")
        );
        assert!(
            plain.smt2_script.contains("computed_ulp_num")
                && plain.smt2_script.contains("(* 2 ulp_den)"),
            "expected real QF_LIA inequality script, got:\n{}",
            plain.smt2_script
        );

        for promoted in ["DekkerDiscriminant", "StandaloneAttrDiscriminant"] {
            let ob = rep
                .obligations
                .iter()
                .find(|o| o.subject == promoted && o.kind == "max_ulp")
                .expect("promoted obligation");
            assert_eq!(
                ob.status,
                ProofStatus::Proven,
                "{promoted} with AutoF64x2 must prove `[MaxUlp(2)]`:\n{}",
                rep.to_human("auto_f64x2.dk")
            );
            assert!(
                ob.smt2_script.contains("computed_ulp_num")
                    && ob.smt2_script.contains("(* 2 ulp_den)"),
                "expected real QF_LIA inequality script, got:\n{}",
                ob.smt2_script
            );
        }
    }
}
