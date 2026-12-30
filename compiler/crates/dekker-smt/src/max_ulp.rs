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
