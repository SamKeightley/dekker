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
