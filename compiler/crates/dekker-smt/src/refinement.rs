#![forbid(unsafe_code)]

//! Lowering of dependent refinement types (`type NonZeroU64 = u64 where self != 0;`
//! and inline `u32 where self < cap`) into fail-closed `QF_LIA` SMT-LIB2 proof
//! obligations.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use dekker_dir::comptime::ConstValue;
use dekker_dir::refinement::{
    effective_payload_refinement_predicates, effective_refinement_predicates, unwrap_alias_type_ref,
};
use dekker_dir::DirModule;
use dekker_front::ast::{
    AstArena, BinaryOp, ContractKind, Expr, ExprId, FnBody, FnDecl, LambdaBody, Module, ParamMode,
    Stmt, StmtId, SwitchPattern, TypeRef, UnaryOp,
};
use dekker_front::diag::{DiagnosticBag, Span};
use dekker_front::parser::{parse_standalone_expr, parse_standalone_type};

use crate::{
    integer_literal, integer_range, push_obligation, sanitize_smt_comment, smt_integer,
    solve_or_builtin, ProofObligation, ProofStatus, SolverCtx, VerifyMode,
};

#[derive(Debug, Clone)]
pub(crate) struct RefinementPremise {
    pub smt: String,
    pub vars: BTreeSet<String>,
}

/// Active path-sensitive refinement environment for a single function body.
#[derive(Debug, Clone, Default)]
pub(crate) struct RefinementEnv {
    /// Logical premises currently guaranteed to hold (`QF_LIA` assertions).
    pub premises: Vec<RefinementPremise>,
    /// Declared refinement `TypeRef` per local variable / parameter (preserving `?` / `! E`).
    pub var_declared_tys: BTreeMap<String, TypeRef>,
    /// Underlying scalar type name (`u8`..`u64`, `i8`..`i64`, `bool`) per variable.
    pub var_scalar_types: BTreeMap<String, String>,
    /// Underlying integer/bool sort of each SMT variable (`true` = Bool, `false` = Int).
    pub var_is_bool: BTreeMap<String, bool>,
    /// Declared `fn(...) -> R` type per local/param for indirect call refinement checking.
    pub var_fn_types: BTreeMap<String, TypeRef>,
    /// Variables treated as unbounded mathematical `Int` (e.g. erased `ghost` integers whose
    /// arithmetic skips runtime overflow/underflow checks) so finite bit-width bounds never
    /// create vacuous UNSAT contradictions.
    pub unbounded_int_vars: BTreeSet<String>,
    /// Variables whose upper bit-width bound is omitted (e.g. unchecked `+= 1` idioms) while
    /// preserving their lower bound (`>= 0`).
    pub unbounded_upper_vars: BTreeSet<String>,
}

impl RefinementEnv {
    pub fn record_var_type(&mut self, name: &str, ty: &TypeRef, dir: &DirModule) {
        self.var_declared_tys.insert(name.to_string(), ty.clone());
        let base = unwrap_alias_type_ref(ty, &dir.type_aliases);
        if !base.optional && base.error_ty.is_none() {
            if base.name == "bool" {
                self.var_scalar_types
                    .insert(name.to_string(), "bool".to_string());
                self.var_is_bool.insert(name.to_string(), true);
                self.var_fn_types.remove(name);
            } else if integer_range(&base.name).is_some() {
                self.var_scalar_types
                    .insert(name.to_string(), base.name.clone());
                self.var_is_bool.insert(name.to_string(), false);
                self.var_fn_types.remove(name);
            } else if base.name == "fn" {
                self.var_scalar_types.remove(name);
                self.var_is_bool.remove(name);
                self.var_fn_types.insert(name.to_string(), base);
            } else {
                self.var_scalar_types.remove(name);
                self.var_is_bool.remove(name);
                self.var_fn_types.remove(name);
            }
        } else {
            self.var_scalar_types.remove(name);
            self.var_is_bool.remove(name);
            self.var_fn_types.remove(name);
        }
    }

    pub fn record_inferred_type(&mut self, name: &str, ty_name: &str) {
        if ty_name == "bool" {
            self.var_scalar_types
                .insert(name.to_string(), "bool".to_string());
            self.var_is_bool.insert(name.to_string(), true);
        } else if integer_range(ty_name).is_some() {
            self.var_scalar_types
                .insert(name.to_string(), ty_name.to_string());
            self.var_is_bool.insert(name.to_string(), false);
        } else {
            self.var_scalar_types.remove(name);
            self.var_is_bool.remove(name);
        }
    }

    pub fn assume_predicate_for_var(&mut self, var_name: &str, pred: &str, dir: &DirModule) {
        let mut subst = BTreeMap::new();
        subst.insert("self".to_string(), smt_var_name(var_name));
        let mut vars = BTreeSet::new();
        vars.insert(var_name.to_string());
        if let Some(smt) = lower_predicate_str(
            pred,
            dir,
            &subst,
            &self.var_scalar_types,
            &self.var_is_bool,
            &mut vars,
        ) {
            self.premises.push(RefinementPremise { smt, vars });
        }
    }

    /// Assumes a callee's return-type refinement predicates onto `var_name`,
    /// simultaneously substituting the callee's parameter names with the lowered
    /// call arguments (or fresh unconstrained variables so caller locals are never captured).
    pub fn assume_callee_return_refinements(
        &mut self,
        var_name: &str,
        callee_fn: &FnDecl,
        args: &[ExprId],
        module: &Module,
        arena: &AstArena,
        dir: &DirModule,
    ) {
        let preds = propagated_return_predicates(callee_fn, module, arena, dir);
        if preds.is_empty() {
            return;
        }
        let mut base_subst = BTreeMap::new();
        let mut base_vars = BTreeSet::new();
        base_subst.insert("self".to_string(), smt_var_name(var_name));
        base_vars.insert(var_name.to_string());

        let empty = BTreeMap::new();
        for (j, p) in callee_fn.params.iter().enumerate() {
            let p_is_bool = unwrap_alias_type_ref(&p.ty, &dir.type_aliases).name == "bool";
            let lowered = args.get(j).and_then(|&arg_id| {
                let mut vs = BTreeSet::new();
                let s = if p_is_bool {
                    lower_bool_expr(
                        arg_id,
                        arena,
                        dir,
                        &empty,
                        &self.var_scalar_types,
                        &self.var_is_bool,
                        &mut vs,
                    )
                } else {
                    lower_int_expr(arg_id, arena, dir, &empty, &self.var_scalar_types, &mut vs)
                };
                s.map(|expr_s| (expr_s, vs))
            });
            if let Some((s, vs)) = lowered {
                base_subst.insert(p.name.clone(), s);
                base_vars.extend(vs);
            } else {
                // Bind to a fresh unmentioned symbol so a caller local with the same
                // name as the callee parameter is NEVER captured.
                let fresh = format!("__dk_ret_arg_{j}");
                base_subst.insert(p.name.clone(), smt_var_name(&fresh));
                base_vars.insert(fresh);
            }
        }

        for pred in &preds {
            let mut vars = base_vars.clone();
            if let Some(smt) = lower_predicate_str(
                pred,
                dir,
                &base_subst,
                &self.var_scalar_types,
                &self.var_is_bool,
                &mut vars,
            ) {
                self.premises.push(RefinementPremise { smt, vars });
            }
        }
    }

    pub fn assume_cond_expr(
        &mut self,
        cond: ExprId,
        truth: bool,
        arena: &AstArena,
        dir: &DirModule,
    ) {
        let empty = BTreeMap::new();
        let mut vars = BTreeSet::new();
        if let Some(smt) = lower_bool_expr(
            cond,
            arena,
            dir,
            &empty,
            &self.var_scalar_types,
            &self.var_is_bool,
            &mut vars,
        ) {
            let final_smt = if truth { smt } else { format!("(not {smt})") };
            self.premises.push(RefinementPremise {
                smt: final_smt,
                vars,
            });
        }
    }

    pub fn invalidate_var(&mut self, name: &str) {
        self.premises.retain(|p| !p.vars.contains(name));
    }

    pub fn invalidate_vars(&mut self, names: &BTreeSet<String>) {
        self.premises
            .retain(|p| !p.vars.iter().any(|v| names.contains(v)));
    }

    pub fn clear_premises(&mut self) {
        self.premises.clear();
    }

    pub fn forget_var(&mut self, name: &str) {
        self.invalidate_var(name);
        self.var_declared_tys.remove(name);
        self.var_scalar_types.remove(name);
        self.var_is_bool.remove(name);
        self.var_fn_types.remove(name);
        self.unbounded_int_vars.remove(name);
        self.unbounded_upper_vars.remove(name);
    }
}

/// Extracts simple constant integer bounds from a refinement predicate (e.g.,
/// `self != 0` on unsigned -> `(1, MAX)`, `self <= 100` -> `(MIN, 100)`) so
/// existing `ProvenTo<T>()` range checks also benefit from refined parameters.
pub(crate) fn extract_refinement_bounds(
    pred: &str,
    base_ty: &str,
    dir: &DirModule,
) -> Option<(i128, i128)> {
    let (type_lo, type_hi) = integer_range(base_ty)?;
    let mut diags = DiagnosticBag::new();
    let (arena, root) = parse_standalone_expr(pred, &mut diags)?;
    if diags.has_errors() {
        return None;
    }
    let mut lo = type_lo;
    let mut hi = type_hi;
    collect_self_bounds(root, &arena, dir, type_lo, type_hi, &mut lo, &mut hi);
    if lo != type_lo || hi != type_hi {
        Some((lo, hi))
    } else {
        None
    }
}

fn collect_self_bounds(
    id: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    type_lo: i128,
    type_hi: i128,
    lo: &mut i128,
    hi: &mut i128,
) {
    match arena.expr(id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            collect_self_bounds(*inner, arena, dir, type_lo, type_hi, lo, hi);
        }
        Expr::Binary {
            op: BinaryOp::And,
            lhs,
            rhs,
        } => {
            collect_self_bounds(*lhs, arena, dir, type_lo, type_hi, lo, hi);
            collect_self_bounds(*rhs, arena, dir, type_lo, type_hi, lo, hi);
        }
        Expr::Binary { op, lhs, rhs } => {
            let lhs_is_self = matches!(
                arena.expr(*lhs),
                Expr::Ident(sym) if arena.text.resolve(*sym) == "self"
            );
            let rhs_is_self = matches!(
                arena.expr(*rhs),
                Expr::Ident(sym) if arena.text.resolve(*sym) == "self"
            );
            if lhs_is_self {
                if let Some(n) = const_int_value(*rhs, arena, dir) {
                    apply_bound(*op, n, type_lo, type_hi, lo, hi);
                }
            } else if rhs_is_self {
                if let Some(n) = const_int_value(*lhs, arena, dir) {
                    let flipped = match op {
                        BinaryOp::Lt => BinaryOp::Gt,
                        BinaryOp::Le => BinaryOp::Ge,
                        BinaryOp::Gt => BinaryOp::Lt,
                        BinaryOp::Ge => BinaryOp::Le,
                        other => *other,
                    };
                    apply_bound(flipped, n, type_lo, type_hi, lo, hi);
                }
            }
        }
        _ => {}
    }
}

fn apply_bound(op: BinaryOp, n: i128, type_lo: i128, type_hi: i128, lo: &mut i128, hi: &mut i128) {
    match op {
        BinaryOp::Lt => {
            if let Some(v) = n.checked_sub(1) {
                *hi = (*hi).min(v);
            }
        }
        BinaryOp::Le => *hi = (*hi).min(n),
        BinaryOp::Gt => {
            if let Some(v) = n.checked_add(1) {
                *lo = (*lo).max(v);
            }
        }
        BinaryOp::Ge => *lo = (*lo).max(n),
        BinaryOp::Eq => {
            *lo = (*lo).max(n);
            *hi = (*hi).min(n);
        }
        BinaryOp::Ne => {
            if n == type_lo {
                if let Some(v) = n.checked_add(1) {
                    *lo = (*lo).max(v);
                }
            } else if n == type_hi {
                if let Some(v) = n.checked_sub(1) {
                    *hi = (*hi).min(v);
                }
            }
        }
        _ => {}
    }
}

fn const_int_value(id: ExprId, arena: &AstArena, dir: &DirModule) -> Option<i128> {
    if let Some(v) = integer_literal(id, arena) {
        return Some(v);
    }
    match arena.expr(id) {
        Expr::Ident(sym) => match dir.const_values.get(arena.text.resolve(*sym)) {
            Some(ConstValue::Int(n)) => Some(*n),
            _ => None,
        },
        Expr::Field { base, field } => {
            if let Expr::Ident(bsym) = arena.expr(*base) {
                let bname = arena.text.resolve(*bsym);
                let fname = arena.text.resolve(*field);
                let (lo, hi) = integer_range(bname)?;
                match fname {
                    "MinValue" => Some(lo),
                    "MaxValue" => Some(hi),
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Unwraps `Expr::Grouped` and `Expr::Ref` layers around an expression.
pub(crate) fn unwrap_grouped(mut id: ExprId, arena: &AstArena) -> ExprId {
    while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) = arena.expr(id) {
        id = *inner;
    }
    id
}

/// Verifies a list of refinement predicates for an expression value under a
/// simultaneous substitution (`self -> val_smt`, plus any dependent bindings).
#[allow(clippy::too_many_arguments)]
pub(crate) fn verify_refinement_predicates(
    subject: &str,
    kind: &str,
    context_label: &str,
    preds: &[String],
    subst: &BTreeMap<String, String>,
    subst_vars: &BTreeSet<String>,
    env: &RefinementEnv,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    obligations: &mut Vec<ProofObligation>,
) {
    for pred in preds {
        let mut mentioned_vars: BTreeSet<String> = subst_vars.clone();
        let goal_smt = lower_predicate_str(
            pred,
            dir,
            subst,
            &env.var_scalar_types,
            &env.var_is_bool,
            &mut mentioned_vars,
        );

        let mut smt2 = String::new();
        let _ = writeln!(
            smt2,
            "; Dekker Refinement VC ({}) in `{}`: {} satisfies `where {}`",
            sanitize_smt_comment(kind),
            sanitize_smt_comment(subject),
            sanitize_smt_comment(context_label),
            sanitize_smt_comment(pred)
        );
        smt2.push_str("(set-logic QF_LIA)\n");

        let mut all_vars = mentioned_vars;
        for p in &env.premises {
            all_vars.extend(p.vars.iter().cloned());
        }

        for v in &all_vars {
            let is_bool = env.var_is_bool.get(v).copied().unwrap_or(false);
            let sort = if is_bool { "Bool" } else { "Int" };
            let _ = writeln!(smt2, "(declare-const {} {})", smt_var_name(v), sort);
        }

        for v in &all_vars {
            if env.unbounded_int_vars.contains(v) {
                continue;
            }
            if let Some(ty_name) = env.var_scalar_types.get(v) {
                if let Some((lo, hi)) = integer_range(ty_name) {
                    let sv = smt_var_name(v);
                    if env.unbounded_upper_vars.contains(v) {
                        let _ = writeln!(
                            smt2,
                            "(assert (>= {} {})) ; lower domain of `{}: {}`",
                            sv,
                            smt_integer(lo),
                            sanitize_smt_comment(v),
                            sanitize_smt_comment(ty_name)
                        );
                    } else {
                        let _ = writeln!(
                            smt2,
                            "(assert (and (>= {} {}) (<= {} {}))) ; domain of `{}: {}`",
                            sv,
                            smt_integer(lo),
                            sv,
                            smt_integer(hi),
                            sanitize_smt_comment(v),
                            sanitize_smt_comment(ty_name)
                        );
                    }
                }
            }
        }

        for p in &env.premises {
            let _ = writeln!(smt2, "(assert {})", p.smt);
        }

        if let Some(goal) = goal_smt {
            let _ = writeln!(smt2, "(assert (not {})) ; negated refinement", goal);
        } else {
            smt2.push_str("(assert true) ; fail-closed: unlowerable refinement expression\n");
        }
        smt2.push_str("(check-sat)\n");

        let (raw_status, solver_name, raw_cex) = solve_or_builtin(&smt2, false, solver, || {
            format!(
                "cannot prove {} satisfies refinement `where {}`",
                context_label, pred
            )
        });
        let (status, cex) = if mode == VerifyMode::Dev && raw_status != ProofStatus::Proven {
            (ProofStatus::CheckedTrap, raw_cex)
        } else {
            (raw_status, raw_cex)
        };
        push_obligation(
            obligations,
            subject.to_string(),
            kind.to_string(),
            format!("{} satisfies `where {}`", context_label, pred),
            smt2,
            status,
            solver_name,
            cex,
        );
    }
}

/// Checks a value expression against a target `TypeRef`, properly handling
/// optional (`T?` skips `none`) and fallible (`T ! E` skips `err`, checks `ok inner`)
/// wrappers.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_typed_value_refinements(
    subject: &str,
    kind: &str,
    label: &str,
    target_ty: &TypeRef,
    val_expr: ExprId,
    arena: &AstArena,
    module: &Module,
    env: &RefinementEnv,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    obligations: &mut Vec<ProofObligation>,
) {
    let preds = effective_payload_refinement_predicates(target_ty, &dir.type_aliases);
    if preds.is_empty() {
        return;
    }
    let base = unwrap_alias_type_ref(target_ty, &dir.type_aliases);
    let unwrapped_expr = unwrap_grouped(val_expr, arena);

    if base.error_ty.is_some() {
        match arena.expr(unwrapped_expr) {
            Expr::ErrVal(_) => return,
            Expr::OkVal(Some(inner)) => {
                check_value_refinements(
                    subject,
                    kind,
                    label,
                    &preds,
                    *inner,
                    base.name == "bool",
                    arena,
                    module,
                    env,
                    dir,
                    solver,
                    mode,
                    obligations,
                );
            }
            Expr::Ident(sym) => {
                // Passing an already-verified variable of the same Result type is allowed if its
                // declared type carries the exact same predicates; otherwise fail closed.
                let name = arena.text.resolve(*sym);
                if env.var_declared_tys.get(name).is_some_and(|vty| {
                    effective_payload_refinement_predicates(vty, &dir.type_aliases) == preds
                }) {
                    return;
                }
                emit_unlowerable_refinement(
                    subject,
                    kind,
                    label,
                    &preds,
                    solver,
                    mode,
                    obligations,
                );
            }
            _ => {
                emit_unlowerable_refinement(
                    subject,
                    kind,
                    label,
                    &preds,
                    solver,
                    mode,
                    obligations,
                );
            }
        }
        return;
    }

    if base.optional {
        match arena.expr(unwrapped_expr) {
            Expr::NoneLit => return,
            Expr::Ident(sym) => {
                let name = arena.text.resolve(*sym);
                // If `name` is an optional local/param of the same refined optional type, allow;
                // if `name` is a direct scalar being implicitly wrapped as `some`, check its value.
                if let Some(vty) = env.var_declared_tys.get(name) {
                    let vbase = unwrap_alias_type_ref(vty, &dir.type_aliases);
                    if vbase.optional {
                        if effective_payload_refinement_predicates(vty, &dir.type_aliases) == preds
                        {
                            return;
                        }
                        emit_unlowerable_refinement(
                            subject,
                            kind,
                            label,
                            &preds,
                            solver,
                            mode,
                            obligations,
                        );
                        return;
                    }
                }
            }
            _ => {}
        }
    }

    check_value_refinements(
        subject,
        kind,
        label,
        &preds,
        unwrapped_expr,
        base.name == "bool",
        arena,
        module,
        env,
        dir,
        solver,
        mode,
        obligations,
    );
}

/// Checks refinement obligations on a call `Callee(arg0, arg1, ...)` for every
/// refined parameter of `callee_fn`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_call_arg_refinements(
    subject: &str,
    callee_name: &str,
    callee_fn: &FnDecl,
    args: &[ExprId],
    arena: &AstArena,
    module: &Module,
    env: &RefinementEnv,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    obligations: &mut Vec<ProofObligation>,
) {
    let mut arg_smts: Vec<Option<(String, BTreeSet<String>)>> = Vec::with_capacity(args.len());
    for (idx, &arg_id) in args.iter().enumerate() {
        let param_base = callee_fn
            .params
            .get(idx)
            .map(|p| unwrap_alias_type_ref(&p.ty, &dir.type_aliases));
        let param_is_bool = param_base.as_ref().is_some_and(|b| b.name == "bool");
        let is_wrapped = param_base
            .as_ref()
            .is_some_and(|b| b.optional || b.error_ty.is_some());
        if is_wrapped {
            arg_smts.push(None);
            continue;
        }
        let mut vars = BTreeSet::new();
        let empty = BTreeMap::new();
        let lowered = if param_is_bool {
            lower_bool_expr(
                arg_id,
                arena,
                dir,
                &empty,
                &env.var_scalar_types,
                &env.var_is_bool,
                &mut vars,
            )
        } else {
            lower_int_expr(arg_id, arena, dir, &empty, &env.var_scalar_types, &mut vars)
        };
        arg_smts.push(lowered.map(|s| (s, vars)));
    }

    for (idx, param) in callee_fn.params.iter().enumerate() {
        if matches!(param.mode, ParamMode::Out) {
            continue;
        }
        let base = unwrap_alias_type_ref(&param.ty, &dir.type_aliases);
        let label = format!("call `{callee_name}` argument `{}`", param.name);
        if base.optional || base.error_ty.is_some() {
            if let Some(&arg_id) = args.get(idx) {
                check_typed_value_refinements(
                    subject,
                    "refinement_arg",
                    &label,
                    &param.ty,
                    arg_id,
                    arena,
                    module,
                    env,
                    dir,
                    solver,
                    mode,
                    obligations,
                );
            }
            continue;
        }
        let preds = effective_refinement_predicates(&param.ty, &dir.type_aliases);
        if preds.is_empty() {
            continue;
        }
        let mut subst = BTreeMap::new();
        let mut subst_vars = BTreeSet::new();
        let mut all_ok = true;
        if let Some(Some((s, vs))) = arg_smts.get(idx) {
            subst.insert("self".to_string(), s.clone());
            subst_vars.extend(vs.iter().cloned());
        } else {
            all_ok = false;
        }
        for (j, other_p) in callee_fn.params.iter().enumerate() {
            if let Some(Some((s, vs))) = arg_smts.get(j) {
                subst.insert(other_p.name.clone(), s.clone());
                subst_vars.extend(vs.iter().cloned());
            } else {
                let fresh = format!("__dk_unlowered_arg_{j}");
                subst.insert(other_p.name.clone(), smt_var_name(&fresh));
                subst_vars.insert(fresh);
            }
        }
        if all_ok {
            verify_refinement_predicates(
                subject,
                "refinement_arg",
                &label,
                &preds,
                &subst,
                &subst_vars,
                env,
                dir,
                solver,
                mode,
                obligations,
            );
        } else if let Some(&arg_id) = args.get(idx) {
            check_value_refinements(
                subject,
                "refinement_arg",
                &label,
                &preds,
                arg_id,
                false,
                arena,
                module,
                env,
                dir,
                solver,
                mode,
                obligations,
            );
        } else {
            emit_unlowerable_refinement(
                subject,
                "refinement_arg",
                &label,
                &preds,
                solver,
                mode,
                obligations,
            );
        }
    }
}

/// Checks refinement obligations on an indirect `fn(P1, P2) -> R` call.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_indirect_fn_call_refinements(
    subject: &str,
    callee_name: &str,
    fn_ty: &TypeRef,
    args: &[ExprId],
    arena: &AstArena,
    module: &Module,
    env: &RefinementEnv,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    obligations: &mut Vec<ProofObligation>,
) {
    let Some((param_strs, _)) = fn_ty.split_fn_sig() else {
        return;
    };
    for (idx, p_str) in param_strs.iter().enumerate() {
        let Some(p_ty) = parse_standalone_type(p_str, Span::default()) else {
            continue;
        };
        if let Some(&arg_id) = args.get(idx) {
            let label = format!("indirect call `{callee_name}` argument #{idx}");
            check_typed_value_refinements(
                subject,
                "refinement_arg",
                &label,
                &p_ty,
                arg_id,
                arena,
                module,
                env,
                dir,
                solver,
                mode,
                obligations,
            );
        }
    }
}

/// Checks refinement obligations for a single direct value expression.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_value_refinements(
    subject: &str,
    kind: &str,
    label: &str,
    preds: &[String],
    val_expr: ExprId,
    is_bool_target: bool,
    arena: &AstArena,
    module: &Module,
    env: &RefinementEnv,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    obligations: &mut Vec<ProofObligation>,
) {
    if preds.is_empty() {
        return;
    }
    let empty = BTreeMap::new();
    let mut vars = BTreeSet::new();
    let lowered = if is_bool_target {
        lower_bool_expr(
            val_expr,
            arena,
            dir,
            &empty,
            &env.var_scalar_types,
            &env.var_is_bool,
            &mut vars,
        )
    } else {
        lower_int_expr(
            val_expr,
            arena,
            dir,
            &empty,
            &env.var_scalar_types,
            &mut vars,
        )
    };
    if let Some(val_smt) = lowered {
        let mut subst = BTreeMap::new();
        subst.insert("self".to_string(), val_smt);
        verify_refinement_predicates(
            subject,
            kind,
            label,
            preds,
            &subst,
            &vars,
            env,
            dir,
            solver,
            mode,
            obligations,
        );
    } else if !check_call_result_refinements(
        subject,
        kind,
        label,
        preds,
        val_expr,
        arena,
        module,
        env,
        dir,
        solver,
        mode,
        obligations,
    ) {
        emit_unlowerable_refinement(subject, kind, label, preds, solver, mode, obligations);
    }
}

#[allow(clippy::too_many_arguments)]
fn check_call_result_refinements(
    subject: &str,
    kind: &str,
    label: &str,
    preds: &[String],
    val_expr: ExprId,
    arena: &AstArena,
    module: &Module,
    env: &RefinementEnv,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    obligations: &mut Vec<ProofObligation>,
) -> bool {
    let Expr::Call { callee, args } = arena.expr(unwrap_grouped(val_expr, arena)) else {
        return false;
    };
    let Expr::Ident(sym) = arena.expr(unwrap_grouped(*callee, arena)) else {
        return false;
    };
    let callee_name = arena.text.resolve(*sym);
    let Some(callee_fn) = module.functions.iter().find(|f| f.name == callee_name) else {
        return false;
    };
    if propagated_return_predicates(callee_fn, module, arena, dir).is_empty() {
        return false;
    }
    let base = unwrap_alias_type_ref(&callee_fn.ret_ty, &dir.type_aliases);
    if base.optional || base.error_ty.is_some() || integer_range(&base.name).is_none() {
        return false;
    }
    let fresh = format!("__dk_call_ret_{}", obligations.len());
    let mut local = env.clone();
    local
        .var_scalar_types
        .insert(fresh.clone(), base.name.clone());
    local.var_is_bool.insert(fresh.clone(), false);
    local.assume_callee_return_refinements(&fresh, callee_fn, args, module, arena, dir);
    let mut subst = BTreeMap::new();
    let mut subst_vars = BTreeSet::new();
    subst.insert("self".to_string(), smt_var_name(&fresh));
    subst_vars.insert(fresh);
    verify_refinement_predicates(
        subject,
        kind,
        label,
        preds,
        &subst,
        &subst_vars,
        &local,
        dir,
        solver,
        mode,
        obligations,
    );
    true
}

/// Return predicates a caller may assume: the declared return refinements, plus
/// the refinements of a parameter that every return path yields unchanged.
pub(crate) fn propagated_return_predicates(
    callee_fn: &FnDecl,
    module: &Module,
    arena: &AstArena,
    dir: &DirModule,
) -> Vec<String> {
    let mut preds = effective_refinement_predicates(&callee_fn.ret_ty, &dir.type_aliases);
    if let Some(param_name) = returned_parameter(callee_fn, module, arena) {
        if let Some(param) = callee_fn.params.iter().find(|p| p.name == param_name) {
            for pred in effective_refinement_predicates(&param.ty, &dir.type_aliases) {
                if !preds.iter().any(|existing| existing == &pred) {
                    preds.push(pred);
                }
            }
        }
    }
    for pred in synthesize_return_predicates(callee_fn, module, arena, dir) {
        if !preds.iter().any(|existing| existing == &pred) {
            preds.push(pred);
        }
    }
    preds
}

fn synthesize_return_predicates(
    callee_fn: &FnDecl,
    module: &Module,
    arena: &AstArena,
    dir: &DirModule,
) -> Vec<String> {
    let base = unwrap_alias_type_ref(&callee_fn.ret_ty, &dir.type_aliases);
    if base.optional || base.error_ty.is_some() || integer_range(&base.name).is_none() {
        return Vec::new();
    }
    let FnBody::Block(stmts) = &callee_fn.body else {
        return Vec::new();
    };
    let mut returns = Vec::new();
    if collect_guarded_returns(stmts, arena, &[], &mut returns).is_err() || returns.is_empty() {
        return Vec::new();
    }
    let mut candidates = vec![
        "self != 0".to_string(),
        "self > 0".to_string(),
        "self >= 1".to_string(),
    ];
    for c in body_integer_constants(&returns, arena, dir) {
        candidates.push(format!("self <= {c}"));
        candidates.push(format!("self < {c}"));
        candidates.push(format!("self >= {c}"));
        candidates.push(format!("self == {c}"));
    }
    for param in &callee_fn.params {
        if matches!(param.mode, ParamMode::Out) {
            continue;
        }
        let pbase = unwrap_alias_type_ref(&param.ty, &dir.type_aliases);
        if integer_range(&pbase.name).is_some() {
            candidates.push(format!("self == {}", param.name));
            candidates.push(format!("self < {}", param.name));
            candidates.push(format!("self <= {}", param.name));
        }
    }
    candidates.retain(|pred| {
        returns.iter().all(|(expr, guards)| {
            return_satisfies_pred(*expr, guards, pred, callee_fn, stmts, module, arena, dir)
        })
    });
    candidates
}

fn collect_guarded_returns(
    stmts: &[StmtId],
    arena: &AstArena,
    guards: &[(ExprId, bool)],
    out: &mut Vec<(ExprId, Vec<(ExprId, bool)>)>,
) -> Result<(), ()> {
    let mut live = guards.to_vec();
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::Return(Some(expr)) => {
                out.push((*expr, live));
                return Ok(());
            }
            Stmt::Return(None) => return Err(()),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let mut then_guards = live.clone();
                then_guards.push((*cond, true));
                collect_guarded_returns(then_body, arena, &then_guards, out)?;
                let mut else_guards = live.clone();
                else_guards.push((*cond, false));
                collect_guarded_returns(else_body, arena, &else_guards, out)?;
                let then_returns = block_always_returns(then_body, arena);
                let else_returns = block_always_returns(else_body, arena);
                if then_returns && else_returns {
                    return Ok(());
                }
                if then_returns {
                    live.push((*cond, false));
                } else if else_returns {
                    live.push((*cond, true));
                }
            }
            _ => {
                if stmt_contains_return(sid, arena) {
                    return Err(());
                }
            }
        }
    }
    Ok(())
}

fn stmts_contain_return(stmts: &[StmtId], arena: &AstArena) -> bool {
    stmts.iter().any(|&sid| stmt_contains_return(sid, arena))
}

fn stmt_contains_return(sid: StmtId, arena: &AstArena) -> bool {
    match arena.stmt(sid) {
        Stmt::Return(_) => true,
        Stmt::If {
            then_body,
            else_body,
            ..
        } => stmts_contain_return(then_body, arena) || stmts_contain_return(else_body, arena),
        Stmt::With {
            body, else_body, ..
        } => stmts_contain_return(body, arena) || stmts_contain_return(else_body, arena),
        Stmt::Switch { arms, .. } => arms
            .iter()
            .any(|arm| stmts_contain_return(&arm.body, arena)),
        Stmt::While { body, .. }
        | Stmt::For { body, .. }
        | Stmt::ForRange { body, .. }
        | Stmt::Defer { body }
        | Stmt::Parallel(body)
        | Stmt::Foreach { body, .. }
        | Stmt::Snapshot { body, .. }
        | Stmt::GhostBlock(body) => stmts_contain_return(body, arena),
        Stmt::VarDecl { .. }
        | Stmt::Assign { .. }
        | Stmt::ExprStmt(_)
        | Stmt::Break
        | Stmt::Continue => false,
    }
}

fn block_always_returns(stmts: &[StmtId], arena: &AstArena) -> bool {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::Return(_) => return true,
            Stmt::If {
                then_body,
                else_body,
                ..
            } if block_always_returns(then_body, arena)
                && block_always_returns(else_body, arena) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn body_integer_constants(
    returns: &[(ExprId, Vec<(ExprId, bool)>)],
    arena: &AstArena,
    dir: &DirModule,
) -> Vec<i128> {
    let mut out = Vec::new();
    for (expr, guards) in returns {
        if let Some(n) = integer_literal(*expr, arena) {
            out.push(n);
        }
        for (cond, _) in guards {
            collect_cond_constants(*cond, arena, dir, &mut out);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn collect_cond_constants(cond: ExprId, arena: &AstArena, dir: &DirModule, out: &mut Vec<i128>) {
    match arena.expr(unwrap_grouped(cond, arena)) {
        Expr::Binary { lhs, rhs, .. } => {
            if let Some(n) = const_int_value(*lhs, arena, dir) {
                out.push(n);
            }
            if let Some(n) = const_int_value(*rhs, arena, dir) {
                out.push(n);
            }
        }
        Expr::Unary { rhs, .. } => collect_cond_constants(*rhs, arena, dir, out),
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn return_satisfies_pred(
    expr: ExprId,
    guards: &[(ExprId, bool)],
    pred: &str,
    callee_fn: &FnDecl,
    stmts: &[StmtId],
    module: &Module,
    arena: &AstArena,
    dir: &DirModule,
) -> bool {
    if let Some(n) = integer_literal(unwrap_grouped(expr, arena), arena)
        .or_else(|| folded_constant_arith(expr, arena, dir))
    {
        return literal_satisfies_pred(n, pred, callee_fn, arena, dir);
    }
    if let Some(delta) = bounded_increment(expr, guards, callee_fn, stmts, module, arena, dir) {
        return increment_satisfies_pred(expr, delta, pred, arena, dir);
    }
    let Some(name) = returned_ident(expr, arena) else {
        return false;
    };
    if !callee_fn
        .params
        .iter()
        .any(|p| p.name == name && !matches!(p.mode, ParamMode::Out))
    {
        return false;
    }
    if param_is_assigned(stmts, module, arena, &name) {
        return false;
    }
    if ident_satisfies_pred(&name, pred, callee_fn, dir) {
        return true;
    }
    if callee_fn.contracts.iter().any(|contract| {
        contract.kind == ContractKind::Requires
            && requires_implies_pred(&contract.expr_text, &name, pred)
    }) {
        return true;
    }
    guards.iter().any(|(cond, truth)| {
        guard_implies_pred(
            *cond, *truth, &name, pred, callee_fn, stmts, module, arena, dir,
        )
    })
}

fn requires_implies_pred(requires: &str, name: &str, pred: &str) -> bool {
    let have = requires.replace(' ', "");
    let want = pred.replace(' ', "").replace("self", name);
    have == want
}

fn literal_satisfies_pred(
    n: i128,
    pred: &str,
    callee_fn: &FnDecl,
    arena: &AstArena,
    dir: &DirModule,
) -> bool {
    let _ = (callee_fn, arena, dir);
    if pred == "self != 0" {
        return n != 0;
    }
    if pred == "self > 0" || pred == "self >= 1" {
        return n > 0;
    }
    if let Some(c) = pred.strip_prefix("self <= ").and_then(|s| s.parse().ok()) {
        return n <= c;
    }
    if let Some(c) = pred.strip_prefix("self < ").and_then(|s| s.parse().ok()) {
        return n < c;
    }
    if let Some(c) = pred.strip_prefix("self >= ").and_then(|s| s.parse().ok()) {
        return n >= c;
    }
    if let Some(c) = pred.strip_prefix("self == ").and_then(|s| s.parse().ok()) {
        return n == c;
    }
    false
}

fn ident_satisfies_pred(name: &str, pred: &str, callee_fn: &FnDecl, dir: &DirModule) -> bool {
    let Some(param) = callee_fn
        .params
        .iter()
        .find(|p| p.name == name && !matches!(p.mode, ParamMode::Out))
    else {
        return false;
    };
    if pred == format!("self == {name}") {
        return true;
    }
    effective_refinement_predicates(&param.ty, &dir.type_aliases)
        .iter()
        .any(|p| predicate_implies(p, pred, name))
}

fn predicate_implies(have: &str, want: &str, name: &str) -> bool {
    let have = have.replace(' ', "");
    let want = want.replace(' ', "");
    if have == want || have == want.replace("self", name) {
        return true;
    }
    let have = have.replace(name, "self");
    have == want
}

#[allow(clippy::too_many_arguments)]
fn guard_implies_pred(
    cond: ExprId,
    truth: bool,
    name: &str,
    pred: &str,
    callee_fn: &FnDecl,
    stmts: &[StmtId],
    module: &Module,
    arena: &AstArena,
    dir: &DirModule,
) -> bool {
    let Expr::Binary { op, lhs, rhs } = arena.expr(unwrap_grouped(cond, arena)) else {
        return false;
    };
    let left = returned_ident(*lhs, arena);
    let right = returned_ident(*rhs, arena);
    let left_c = const_int_value(*lhs, arena, dir);
    let right_c = const_int_value(*rhs, arena, dir);
    let other_is_unmodified_param = |other: &str| {
        callee_fn
            .params
            .iter()
            .any(|p| p.name == other && !matches!(p.mode, ParamMode::Out))
            && !param_is_assigned(stmts, module, arena, other)
    };
    if truth {
        if left.as_deref() == Some(name) {
            if let Some(other) = right.as_deref() {
                if other_is_unmodified_param(other) {
                    if pred == format!("self < {other}") && *op == BinaryOp::Lt {
                        return true;
                    }
                    if pred == format!("self <= {other}")
                        && matches!(*op, BinaryOp::Lt | BinaryOp::Le)
                    {
                        return true;
                    }
                }
            }
        } else if right.as_deref() == Some(name) {
            if let Some(other) = left.as_deref() {
                if other_is_unmodified_param(other) {
                    if pred == format!("self < {other}") && *op == BinaryOp::Gt {
                        return true;
                    }
                    if pred == format!("self <= {other}")
                        && matches!(*op, BinaryOp::Gt | BinaryOp::Ge)
                    {
                        return true;
                    }
                }
            }
        }
    }
    let (var, konst, op) = if left.as_deref() == Some(name) {
        (name, right_c, *op)
    } else if right.as_deref() == Some(name) {
        (name, left_c, flip_cmp(*op))
    } else {
        return false;
    };
    let is_unsigned = callee_fn
        .params
        .iter()
        .find(|p| p.name == var && !matches!(p.mode, ParamMode::Out))
        .is_some_and(|p| {
            let base = unwrap_alias_type_ref(&p.ty, &dir.type_aliases);
            integer_range(&base.name).is_some_and(|(lo, _)| lo >= 0)
        });
    match (pred, truth, op, konst) {
        ("self != 0", true, BinaryOp::Ne, Some(0))
        | ("self != 0", false, BinaryOp::Eq, Some(0))
        | ("self != 0", true, BinaryOp::Gt, Some(0))
        | ("self != 0", true, BinaryOp::Lt, Some(0))
        | ("self > 0" | "self >= 1", true, BinaryOp::Gt, Some(0))
        | ("self > 0" | "self >= 1", false, BinaryOp::Le, Some(0)) => true,
        ("self > 0" | "self >= 1", true, BinaryOp::Ne, Some(0))
        | ("self > 0" | "self >= 1", false, BinaryOp::Eq, Some(0)) => is_unsigned,
        (p, true, BinaryOp::Le, Some(c)) if p == format!("self <= {c}") => true,
        (p, true, BinaryOp::Lt, Some(c)) if p == format!("self < {c}") => true,
        (p, false, BinaryOp::Gt, Some(c)) if p == format!("self <= {c}") => true,
        (p, false, BinaryOp::Ge, Some(c)) if p == format!("self < {c}") => true,
        (p, true, BinaryOp::Eq, Some(c)) if p == format!("self == {c}") => true,
        (p, true, BinaryOp::Ge, Some(c)) if p == format!("self >= {c}") => true,
        _ => false,
    }
}

fn folded_constant_arith(expr: ExprId, arena: &AstArena, dir: &DirModule) -> Option<i128> {
    let Expr::Binary { op, lhs, rhs } = arena.expr(unwrap_grouped(expr, arena)) else {
        return None;
    };
    let l = const_int_value(*lhs, arena, dir)?;
    let r = const_int_value(*rhs, arena, dir)?;
    match op {
        BinaryOp::Add => l.checked_add(r),
        BinaryOp::Sub if l >= r => l.checked_sub(r),
        BinaryOp::Mul => l.checked_mul(r),
        _ => None,
    }
}

fn bounded_increment(
    expr: ExprId,
    guards: &[(ExprId, bool)],
    callee_fn: &FnDecl,
    stmts: &[StmtId],
    module: &Module,
    arena: &AstArena,
    dir: &DirModule,
) -> Option<i128> {
    let Expr::Binary {
        op: BinaryOp::Add,
        lhs,
        rhs,
    } = arena.expr(unwrap_grouped(expr, arena))
    else {
        return None;
    };
    let (name, delta) = if let Some(name) = returned_ident(*lhs, arena) {
        (name, const_int_value(*rhs, arena, dir)?)
    } else {
        let name = returned_ident(*rhs, arena)?;
        (name, const_int_value(*lhs, arena, dir)?)
    };
    if delta < 0 {
        return None;
    }
    let param = callee_fn
        .params
        .iter()
        .find(|p| p.name == name && !matches!(p.mode, ParamMode::Out))?;
    if param_is_assigned(stmts, module, arena, &name) {
        return None;
    }
    let base = unwrap_alias_type_ref(&param.ty, &dir.type_aliases);
    let (_, hi) = integer_range(&base.name)?;
    let limit = hi.checked_sub(delta)?;
    let mut bound_preds: Vec<String> =
        effective_refinement_predicates(&param.ty, &dir.type_aliases);
    for contract in &callee_fn.contracts {
        if contract.kind == ContractKind::Requires {
            bound_preds.push(contract.expr_text.clone());
        }
    }
    let bounded = guards.iter().any(|(cond, truth)| {
        guard_implies_pred(
            *cond,
            *truth,
            &name,
            &format!("self <= {limit}"),
            callee_fn,
            stmts,
            module,
            arena,
            dir,
        ) || guard_implies_pred(
            *cond,
            *truth,
            &name,
            &format!("self < {}", limit + 1),
            callee_fn,
            stmts,
            module,
            arena,
            dir,
        )
    }) || bound_preds
        .iter()
        .any(|pred| predicate_upper_bound(pred, &name).is_some_and(|hi_bound| hi_bound <= limit));
    let unsigned = integer_range(&base.name).is_some_and(|(lo, _)| lo >= 0);
    if bounded && unsigned && delta > 0 {
        Some(delta)
    } else {
        None
    }
}

fn predicate_upper_bound(pred: &str, name: &str) -> Option<i128> {
    let compact = pred.replace(' ', "");
    for prefix in [format!("{name}<="), "self<=".to_string()] {
        if let Some(rest) = compact.strip_prefix(&prefix) {
            return rest.parse().ok();
        }
    }
    for prefix in [format!("{name}<"), "self<".to_string()] {
        if let Some(rest) = compact.strip_prefix(&prefix) {
            let bound: i128 = rest.parse().ok()?;
            return bound.checked_sub(1);
        }
    }
    None
}

fn increment_satisfies_pred(
    expr: ExprId,
    delta: i128,
    pred: &str,
    arena: &AstArena,
    dir: &DirModule,
) -> bool {
    let _ = (expr, arena, dir);
    if delta <= 0 {
        return false;
    }
    pred == "self != 0"
        || pred == "self > 0"
        || pred == "self >= 1"
        || pred == format!("self >= {delta}")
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

fn returned_parameter(callee_fn: &FnDecl, module: &Module, arena: &AstArena) -> Option<String> {
    let FnBody::Block(stmts) = &callee_fn.body else {
        return None;
    };
    let mut returns = Vec::new();
    collect_return_exprs(stmts, arena, &mut returns);
    if returns.is_empty() {
        return None;
    }
    let mut chosen: Option<String> = None;
    for expr in returns {
        let name = returned_ident(expr, arena)?;
        if !callee_fn
            .params
            .iter()
            .any(|p| p.name == name && !matches!(p.mode, ParamMode::Out))
        {
            return None;
        }
        match &chosen {
            None => chosen = Some(name),
            Some(prev) if prev == &name => {}
            Some(_) => return None,
        }
    }
    let name = chosen?;
    if param_is_assigned(stmts, module, arena, &name) {
        return None;
    }
    Some(name)
}

fn returned_ident(expr: ExprId, arena: &AstArena) -> Option<String> {
    match arena.expr(unwrap_grouped(expr, arena)) {
        Expr::Ident(sym) => Some(arena.text.resolve(*sym).to_string()),
        _ => None,
    }
}

fn collect_return_exprs(stmts: &[StmtId], arena: &AstArena, out: &mut Vec<ExprId>) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::Return(Some(expr)) => out.push(*expr),
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                collect_return_exprs(then_body, arena, out);
                collect_return_exprs(else_body, arena, out);
            }
            Stmt::While { body, .. }
            | Stmt::For { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. }
            | Stmt::GhostBlock(body) => collect_return_exprs(body, arena, out),
            Stmt::With {
                body, else_body, ..
            } => {
                collect_return_exprs(body, arena, out);
                collect_return_exprs(else_body, arena, out);
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    collect_return_exprs(&arm.body, arena, out);
                }
            }
            _ => {}
        }
    }
}

fn expr_roots_at_ident(mut expr_id: ExprId, arena: &AstArena, name: &str) -> bool {
    loop {
        match arena.expr(expr_id) {
            Expr::Ident(sym) => return arena.text.resolve(*sym) == name,
            Expr::Grouped(inner)
            | Expr::Ref(inner)
            | Expr::Move(inner)
            | Expr::Field { base: inner, .. }
            | Expr::OptionalField { base: inner, .. }
            | Expr::BitIndex { base: inner, .. }
            | Expr::BitSlice { base: inner, .. } => expr_id = *inner,
            _ => return false,
        }
    }
}

fn call_mutates_arg_at(callee: ExprId, idx: usize, module: &Module, arena: &AstArena) -> bool {
    match arena.expr(unwrap_grouped(callee, arena)) {
        Expr::Ident(sym) => {
            let fn_name = arena.text.resolve(*sym);
            if let Some(f) = module.functions.iter().find(|f| f.name == fn_name) {
                return f.params.get(idx).is_some_and(|p| {
                    matches!(p.mode, ParamMode::Ref | ParamMode::Out | ParamMode::Move)
                });
            }
            // Builtins (`Assert`, `Print`, `StrLen`, ...) do not mutate scalar integer args;
            // indirect callable parameters/locals could accept `ref`/`out`, so check known builtins.
            !matches!(
                fn_name,
                "Assert"
                    | "Print"
                    | "PrintStr"
                    | "PrintU64"
                    | "PrintI64"
                    | "PrintF32"
                    | "StrLen"
                    | "StrByteAt"
                    | "StrEq"
                    | "CliArgCount"
                    | "CliArgAt"
            )
        }
        Expr::Field { field, .. } => {
            let method_name = arena.text.resolve(*field);
            module.implements.iter().any(|imp| {
                imp.methods.iter().any(|m| {
                    m.name == method_name
                        && m.params.get(idx).is_some_and(|p| {
                            matches!(p.mode, ParamMode::Ref | ParamMode::Out | ParamMode::Move)
                        })
                })
            }) || module.interfaces.iter().any(|iface| {
                iface.methods.iter().any(|m| {
                    m.name == method_name
                        && m.params.get(idx).is_some_and(|p| {
                            matches!(p.mode, ParamMode::Ref | ParamMode::Out | ParamMode::Move)
                        })
                })
            })
        }
        _ => true,
    }
}

fn expr_mutates_or_shadows_param(
    expr_id: ExprId,
    module: &Module,
    arena: &AstArena,
    name: &str,
) -> bool {
    match arena.expr(expr_id) {
        Expr::OutVar(sym) => arena.text.resolve(*sym) == name,
        Expr::Ref(inner) | Expr::Move(inner) => {
            expr_roots_at_ident(*inner, arena, name)
                || expr_mutates_or_shadows_param(*inner, module, arena, name)
        }
        Expr::Grouped(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Try(inner)
        | Expr::Field { base: inner, .. }
        | Expr::OptionalField { base: inner, .. }
        | Expr::NumericConversion {
            receiver: inner, ..
        }
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner) => expr_mutates_or_shadows_param(*inner, module, arena, name),
        Expr::IsPattern {
            scrutinee, binding, ..
        } => {
            binding.is_some_and(|s| arena.text.resolve(s) == name)
                || expr_mutates_or_shadows_param(*scrutinee, module, arena, name)
        }
        Expr::BitIndex { base, bit } => {
            expr_mutates_or_shadows_param(*base, module, arena, name)
                || expr_mutates_or_shadows_param(*bit, module, arena, name)
        }
        Expr::BitSlice { base, hi, lo } => {
            expr_mutates_or_shadows_param(*base, module, arena, name)
                || expr_mutates_or_shadows_param(*hi, module, arena, name)
                || expr_mutates_or_shadows_param(*lo, module, arena, name)
        }
        Expr::Binary { lhs, rhs, .. } => {
            expr_mutates_or_shadows_param(*lhs, module, arena, name)
                || expr_mutates_or_shadows_param(*rhs, module, arena, name)
        }
        Expr::Call { callee, args } => {
            if expr_mutates_or_shadows_param(*callee, module, arena, name) {
                return true;
            }
            for (idx, &arg) in args.iter().enumerate() {
                if expr_mutates_or_shadows_param(arg, module, arena, name) {
                    return true;
                }
                if expr_roots_at_ident(arg, arena, name)
                    && call_mutates_arg_at(*callee, idx, module, arena)
                {
                    return true;
                }
            }
            false
        }
        Expr::StructLit { fields, .. } => fields
            .iter()
            .any(|&(_, val)| expr_mutates_or_shadows_param(val, module, arena, name)),
        Expr::Switch { scrutinee, arms } => {
            expr_mutates_or_shadows_param(*scrutinee, module, arena, name)
                || arms.iter().any(|arm| {
                    let pat_hits = match arm.pattern {
                        SwitchPattern::Expr(p) => {
                            expr_mutates_or_shadows_param(p, module, arena, name)
                        }
                        _ => arm
                            .pattern
                            .binding()
                            .is_some_and(|s| arena.text.resolve(s) == name),
                    };
                    pat_hits || expr_mutates_or_shadows_param(arm.value, module, arena, name)
                })
        }
        Expr::InterpStr(parts) => parts.iter().any(|part| match part {
            dekker_front::ast::InterpPart::Expr(e) => {
                expr_mutates_or_shadows_param(*e, module, arena, name)
            }
            dekker_front::ast::InterpPart::Literal(_) => false,
        }),
        Expr::Query { source, stages } => {
            expr_mutates_or_shadows_param(*source, module, arena, name)
                || stages.iter().any(|st| {
                    arena.text.resolve(st.lambda_param) == name
                        || st
                            .second_param
                            .is_some_and(|s| arena.text.resolve(s) == name)
                        || st
                            .rhs_region
                            .is_some_and(|r| expr_mutates_or_shadows_param(r, module, arena, name))
                        || expr_mutates_or_shadows_param(st.lambda_body, module, arena, name)
                })
        }
        Expr::Lambda { params, body } => {
            if params.iter().any(|p| arena.text.resolve(p.name) == name) {
                return true;
            }
            match body {
                LambdaBody::Expr(e) => expr_mutates_or_shadows_param(*e, module, arena, name),
                LambdaBody::Block(stmts) => param_is_assigned(stmts, module, arena, name),
            }
        }
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::Ident(_)
        | Expr::GenericInst { .. }
        | Expr::OkVal(None) => false,
    }
}

fn param_is_assigned(stmts: &[StmtId], module: &Module, arena: &AstArena, name: &str) -> bool {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl {
                name: decl_sym,
                init,
                ..
            } => {
                if arena.text.resolve(*decl_sym) == name
                    || expr_mutates_or_shadows_param(*init, module, arena, name)
                {
                    return true;
                }
            }
            Stmt::Assign { target, value, .. } => {
                if expr_roots_at_ident(*target, arena, name)
                    || expr_mutates_or_shadows_param(*target, module, arena, name)
                    || expr_mutates_or_shadows_param(*value, module, arena, name)
                {
                    return true;
                }
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                if expr_mutates_or_shadows_param(*e, module, arena, name) {
                    return true;
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if expr_mutates_or_shadows_param(*cond, module, arena, name)
                    || param_is_assigned(then_body, module, arena, name)
                    || param_is_assigned(else_body, module, arena, name)
                {
                    return true;
                }
            }
            Stmt::While { cond, body } => {
                if expr_mutates_or_shadows_param(*cond, module, arena, name)
                    || param_is_assigned(body, module, arena, name)
                {
                    return true;
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if init.is_some_and(|i| param_is_assigned(&[i], module, arena, name))
                    || cond.is_some_and(|c| expr_mutates_or_shadows_param(c, module, arena, name))
                    || step.is_some_and(|s| param_is_assigned(&[s], module, arena, name))
                    || param_is_assigned(body, module, arena, name)
                {
                    return true;
                }
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                if arena.text.resolve(*var) == name
                    || expr_mutates_or_shadows_param(*start, module, arena, name)
                    || expr_mutates_or_shadows_param(*end, module, arena, name)
                    || param_is_assigned(body, module, arena, name)
                {
                    return true;
                }
            }
            Stmt::Foreach {
                var,
                region_expr,
                reductions,
                body,
                ..
            } => {
                if arena.text.resolve(*var) == name
                    || reductions.iter().any(|r| arena.text.resolve(r.acc) == name)
                    || expr_mutates_or_shadows_param(*region_expr, module, arena, name)
                    || param_is_assigned(body, module, arena, name)
                {
                    return true;
                }
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                if arena.text.resolve(*var) == name
                    || expr_mutates_or_shadows_param(*init, module, arena, name)
                    || param_is_assigned(body, module, arena, name)
                    || param_is_assigned(else_body, module, arena, name)
                {
                    return true;
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                if expr_mutates_or_shadows_param(*scrutinee, module, arena, name)
                    || arms.iter().any(|arm| {
                        let pat_hits = match arm.pattern {
                            SwitchPattern::Expr(p) => {
                                expr_mutates_or_shadows_param(p, module, arena, name)
                            }
                            _ => arm
                                .pattern
                                .binding()
                                .is_some_and(|s| arena.text.resolve(s) == name),
                        };
                        pat_hits || param_is_assigned(&arm.body, module, arena, name)
                    })
                {
                    return true;
                }
            }
            Stmt::Snapshot { region_expr, body } => {
                if expr_mutates_or_shadows_param(*region_expr, module, arena, name)
                    || param_is_assigned(body, module, arena, name)
                {
                    return true;
                }
            }
            Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::GhostBlock(body) => {
                if param_is_assigned(body, module, arena, name) {
                    return true;
                }
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
    false
}

/// Checks refinement obligations for a compound assignment (`x += delta` or `x -= delta`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_compound_assign_refinements(
    subject: &str,
    var_name: &str,
    op_smt: Option<&str>,
    rhs_expr: ExprId,
    preds: &[String],
    arena: &AstArena,
    env: &RefinementEnv,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    obligations: &mut Vec<ProofObligation>,
) {
    if preds.is_empty() {
        return;
    }
    let label = format!("assignment to `{var_name}`");
    let Some(op) = op_smt else {
        emit_unlowerable_refinement(
            subject,
            "refinement_assign",
            &label,
            preds,
            solver,
            mode,
            obligations,
        );
        return;
    };
    let empty = BTreeMap::new();
    let mut vars = BTreeSet::new();
    vars.insert(var_name.to_string());
    if let Some(rhs_smt) = lower_int_expr(
        rhs_expr,
        arena,
        dir,
        &empty,
        &env.var_scalar_types,
        &mut vars,
    ) {
        let mut subst = BTreeMap::new();
        subst.insert(
            "self".to_string(),
            format!("({op} {} {rhs_smt})", smt_var_name(var_name)),
        );
        verify_refinement_predicates(
            subject,
            "refinement_assign",
            &label,
            preds,
            &subst,
            &vars,
            env,
            dir,
            solver,
            mode,
            obligations,
        );
    } else {
        emit_unlowerable_refinement(
            subject,
            "refinement_assign",
            &label,
            preds,
            solver,
            mode,
            obligations,
        );
    }
}

pub(crate) fn emit_unlowerable_refinement(
    subject: &str,
    kind: &str,
    label: &str,
    preds: &[String],
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    obligations: &mut Vec<ProofObligation>,
) {
    for pred in preds {
        let smt2 = format!(
            "; Dekker Refinement VC ({}) in `{}`: {} satisfies `where {}`\n(set-logic QF_LIA)\n(assert true) ; fail-closed: expression outside QF_LIA fragment\n(check-sat)\n",
            sanitize_smt_comment(kind),
            sanitize_smt_comment(subject),
            sanitize_smt_comment(label),
            sanitize_smt_comment(pred)
        );
        let (raw_status, solver_name, raw_cex) = solve_or_builtin(&smt2, false, solver, || {
            format!(
                "cannot prove {} satisfies refinement `where {}`",
                label, pred
            )
        });
        let (status, cex) = if mode == VerifyMode::Dev && raw_status != ProofStatus::Proven {
            (ProofStatus::CheckedTrap, raw_cex)
        } else {
            (raw_status, raw_cex)
        };
        push_obligation(
            obligations,
            subject.to_string(),
            kind.to_string(),
            format!("{} satisfies `where {}`", label, pred),
            smt2,
            status,
            solver_name,
            cex,
        );
    }
}

/// Strictly injective encoding of arbitrary variable/location keys into valid
/// SMT-LIB2 simple identifiers (`[A-Za-z0-9_]+`).
///
/// Encoding: ASCII alphanumeric bytes pass through verbatim, `_` becomes `__`,
/// and every other byte `b` becomes `_xHH_`. Because the codeword set is
/// prefix-free, distinct keys never collide (e.g. `r[a].G` vs `r_a__G`).
pub(crate) fn smt_var_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 2);
    out.push_str("v_");
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() {
            out.push(b as char);
        } else if b == b'_' {
            out.push_str("__");
        } else {
            let _ = write!(out, "_x{b:02x}_");
        }
    }
    out
}

fn lower_predicate_str(
    pred: &str,
    dir: &DirModule,
    subst: &BTreeMap<String, String>,
    var_scalar_types: &BTreeMap<String, String>,
    var_is_bool: &BTreeMap<String, bool>,
    vars_out: &mut BTreeSet<String>,
) -> Option<String> {
    let mut diags = DiagnosticBag::new();
    let (arena, root) = parse_standalone_expr(pred, &mut diags)?;
    if diags.has_errors() {
        return None;
    }
    lower_bool_expr(
        root,
        &arena,
        dir,
        subst,
        var_scalar_types,
        var_is_bool,
        vars_out,
    )
}

pub(crate) fn lower_bool_expr(
    id: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    subst: &BTreeMap<String, String>,
    var_scalar_types: &BTreeMap<String, String>,
    var_is_bool: &BTreeMap<String, bool>,
    vars_out: &mut BTreeSet<String>,
) -> Option<String> {
    match arena.expr(id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => lower_bool_expr(
            *inner,
            arena,
            dir,
            subst,
            var_scalar_types,
            var_is_bool,
            vars_out,
        ),
        Expr::BoolLit(b) => Some(if *b { "true" } else { "false" }.to_string()),
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            if let Some(rep) = subst.get(name) {
                return Some(rep.clone());
            }
            if let Some(ConstValue::Bool(b)) = dir.const_values.get(name) {
                return Some(if *b { "true" } else { "false" }.to_string());
            }
            if var_is_bool.get(name).copied().unwrap_or(false) {
                vars_out.insert(name.to_string());
                return Some(smt_var_name(name));
            }
            None
        }
        Expr::Unary {
            op: UnaryOp::Not,
            rhs,
        } => {
            let inner = lower_bool_expr(
                *rhs,
                arena,
                dir,
                subst,
                var_scalar_types,
                var_is_bool,
                vars_out,
            )?;
            Some(format!("(not {inner})"))
        }
        Expr::Binary { op, lhs, rhs } => match op {
            BinaryOp::And => {
                let l = lower_bool_expr(
                    *lhs,
                    arena,
                    dir,
                    subst,
                    var_scalar_types,
                    var_is_bool,
                    vars_out,
                )?;
                let r = lower_bool_expr(
                    *rhs,
                    arena,
                    dir,
                    subst,
                    var_scalar_types,
                    var_is_bool,
                    vars_out,
                )?;
                Some(format!("(and {l} {r})"))
            }
            BinaryOp::Or => {
                let l = lower_bool_expr(
                    *lhs,
                    arena,
                    dir,
                    subst,
                    var_scalar_types,
                    var_is_bool,
                    vars_out,
                )?;
                let r = lower_bool_expr(
                    *rhs,
                    arena,
                    dir,
                    subst,
                    var_scalar_types,
                    var_is_bool,
                    vars_out,
                )?;
                Some(format!("(or {l} {r})"))
            }
            BinaryOp::Implies => {
                let l = lower_bool_expr(
                    *lhs,
                    arena,
                    dir,
                    subst,
                    var_scalar_types,
                    var_is_bool,
                    vars_out,
                )?;
                let r = lower_bool_expr(
                    *rhs,
                    arena,
                    dir,
                    subst,
                    var_scalar_types,
                    var_is_bool,
                    vars_out,
                )?;
                Some(format!("(=> {l} {r})"))
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let l = lower_int_expr(*lhs, arena, dir, subst, var_scalar_types, vars_out)?;
                let r = lower_int_expr(*rhs, arena, dir, subst, var_scalar_types, vars_out)?;
                let sym = match op {
                    BinaryOp::Lt => "<",
                    BinaryOp::Le => "<=",
                    BinaryOp::Gt => ">",
                    BinaryOp::Ge => ">=",
                    _ => unreachable!(),
                };
                Some(format!("({sym} {l} {r})"))
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let pair = if let (Some(l), Some(r)) = (
                    lower_int_expr(*lhs, arena, dir, subst, var_scalar_types, vars_out),
                    lower_int_expr(*rhs, arena, dir, subst, var_scalar_types, vars_out),
                ) {
                    Some((l, r))
                } else {
                    match (
                        lower_bool_expr(
                            *lhs,
                            arena,
                            dir,
                            subst,
                            var_scalar_types,
                            var_is_bool,
                            vars_out,
                        ),
                        lower_bool_expr(
                            *rhs,
                            arena,
                            dir,
                            subst,
                            var_scalar_types,
                            var_is_bool,
                            vars_out,
                        ),
                    ) {
                        (Some(l), Some(r)) => Some((l, r)),
                        _ => None,
                    }
                };
                let (l, r) = pair?;
                if matches!(op, BinaryOp::Eq) {
                    Some(format!("(= {l} {r})"))
                } else {
                    Some(format!("(not (= {l} {r}))"))
                }
            }
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn lower_int_expr(
    id: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    subst: &BTreeMap<String, String>,
    var_scalar_types: &BTreeMap<String, String>,
    vars_out: &mut BTreeSet<String>,
) -> Option<String> {
    if let Some(n) = integer_literal(id, arena) {
        return Some(smt_integer(n));
    }
    match arena.expr(id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            lower_int_expr(*inner, arena, dir, subst, var_scalar_types, vars_out)
        }
        Expr::CharLit(b, _) => Some(smt_integer(i128::from(*b))),
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            if let Some(rep) = subst.get(name) {
                return Some(rep.clone());
            }
            if let Some(ConstValue::Int(n)) = dir.const_values.get(name) {
                return Some(smt_integer(*n));
            }
            // Soundness: ONLY lower identifiers known to have an integer scalar type!
            // Floats (`f32`/`f64` with NaN), structs, strings, etc. must return None.
            if var_scalar_types
                .get(name)
                .is_some_and(|ty| integer_range(ty).is_some())
            {
                vars_out.insert(name.to_string());
                Some(smt_var_name(name))
            } else {
                None
            }
        }
        Expr::Field { base, field } => {
            if let Expr::Ident(bsym) = arena.expr(*base) {
                let bname = arena.text.resolve(*bsym);
                let fname = arena.text.resolve(*field);
                let (lo, hi) = integer_range(bname)?;
                match fname {
                    "MinValue" => Some(smt_integer(lo)),
                    "MaxValue" => Some(smt_integer(hi)),
                    _ => None,
                }
            } else {
                None
            }
        }
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => {
            let inner = lower_int_expr(*rhs, arena, dir, subst, var_scalar_types, vars_out)?;
            Some(format!("(- {inner})"))
        }
        Expr::Binary { op, lhs, rhs } => match op {
            BinaryOp::Add => {
                let l = lower_int_expr(*lhs, arena, dir, subst, var_scalar_types, vars_out)?;
                let r = lower_int_expr(*rhs, arena, dir, subst, var_scalar_types, vars_out)?;
                Some(format!("(+ {l} {r})"))
            }
            BinaryOp::Sub => {
                let l = lower_int_expr(*lhs, arena, dir, subst, var_scalar_types, vars_out)?;
                let r = lower_int_expr(*rhs, arena, dir, subst, var_scalar_types, vars_out)?;
                Some(format!("(- {l} {r})"))
            }
            BinaryOp::Mul => {
                // Keep strictly linear (QF_LIA): at least one side must be a constant integer.
                let lc = const_int_value(*lhs, arena, dir);
                let rc = const_int_value(*rhs, arena, dir);
                if lc.is_some() || rc.is_some() {
                    let l = lower_int_expr(*lhs, arena, dir, subst, var_scalar_types, vars_out)?;
                    let r = lower_int_expr(*rhs, arena, dir, subst, var_scalar_types, vars_out)?;
                    Some(format!("(* {l} {r})"))
                } else {
                    None
                }
            }
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    fn prove_release(src: &str) -> crate::VerificationReport {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected parse/dir errors:\n{}",
            diags.to_human("test.dk")
        );
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release)
    }

    #[test]
    fn proves_non_zero_and_dependent_inline_refinements() {
        let src = r#"
namespace Smt.RefinedPass;

pub type NonZeroU64 = u64 where self != 0;
type Percent = u32 where self <= 100;
type PositivePercent = NonZeroU64 where self <= 100;

const NonZeroU64 DefaultDiv = 8;

enum MathErr : u8 {
    ZeroDiv = 1,
}

u64 SafeDiv(u64 a, NonZeroU64 b) {
    return a / b;
}

u32 CheckedIdx(u32 cap, u32 where self < cap idx) {
    return idx;
}

u64 UseSafeDiv(u64 x, u64 y) {
    if (y == 0) {
        return 0;
    }
    return SafeDiv(x, y);
}

u32 UseCheckedIdx(u32 n, u32 i) {
    if (i < n) {
        return CheckedIdx(n, i);
    }
    return 0;
}

NonZeroU64 NextPositive(u64 x) {
    if (x < 1000) {
        return x + 1;
    }
    return DefaultDiv;
}

u8 PercentToByte(Percent p) {
    return p.ProvenTo<u8>();
}

PositivePercent MakeMid() {
    PositivePercent p = 50;
    return p;
}

NonZeroU64? MaybeNz(u64 x) {
    NonZeroU64? empty = none;
    if (x == 0) {
        return empty;
    }
    return x;
}

NonZeroU64 ! MathErr TryNz(u64 x) {
    NonZeroU64 ! MathErr fail = err MathErr.ZeroDiv;
    if (x == 0) {
        return fail;
    }
    return ok x;
}
"#;
        let report = prove_release(src);
        assert!(
            !report.has_failures() && !report.has_unimplemented(),
            "expected all refinement obligations to prove:\n{}",
            report.to_human("pass.dk")
        );
        assert!(
            report
                .obligations
                .iter()
                .any(|o| o.kind == "refinement_arg" && o.status == ProofStatus::Proven),
            "expected proven refinement_arg obligation"
        );
        assert!(
            report
                .obligations
                .iter()
                .any(|o| o.kind == "refinement_return" && o.status == ProofStatus::Proven),
            "expected proven refinement_return obligation"
        );
        assert!(
            report
                .obligations
                .iter()
                .any(|o| o.kind == "numeric_conversion_range" && o.status == ProofStatus::Proven),
            "expected Percent refinement to prove ProvenTo<u8>()"
        );
    }

    #[test]
    fn propagates_dependent_refinement_through_returned_parameter() {
        let src = r#"
namespace Smt.F6Propagate;
u32 IdIdx(u32 cap, u32 where self < cap idx) {
    return idx;
}
u32 Need(u32 cap, u32 where self < cap idx) {
    return idx;
}
u32 Drive(u32 n, u32 i) {
    if (i < n) {
        u32 j = IdIdx(n, i);
        return Need(n, j);
    }
    return 0;
}
u32 DriveAssign(u32 n, u32 i) {
    if (i < n) {
        u32 j = 0;
        j = IdIdx(n, i);
        return Need(n, j);
    }
    return 0;
}
"#;
        let report = prove_release(src);
        assert!(
            !report.has_failures() && !report.has_unimplemented(),
            "dependent refinement should propagate through a returned parameter:\n{}",
            report.to_human("f6.dk")
        );
    }

    #[test]
    fn synthesizes_return_refinement_from_guarded_arithmetic_free_body() {
        let src = r#"
namespace Smt.F6Synth;
type NonZeroU64 = u64 where self != 0;
u64 Positive(u64 x) {
    if (x == 0) { return 1; }
    return x;
}
u32 Clamp(u32 x) {
    if (x > 100) { return 100; }
    return x;
}
NonZeroU64 NeedNz(NonZeroU64 x) { return x; }
u32 NeedClamp(u32 where self <= 100 v) { return v; }
u64 DriveNz(u64 y) {
    u64 z = Positive(y);
    return NeedNz(z);
}
u32 DriveClamp(u32 x) {
    u32 y = Clamp(x);
    return NeedClamp(y);
}
"#;
        let report = prove_release(src);
        assert!(
            !report.has_failures() && !report.has_unimplemented(),
            "liquid inference should synthesize return refinements:\n{}",
            report.to_human("f6-synth.dk")
        );
    }

    #[test]
    fn synthesizes_nonzero_for_bounded_increment() {
        let src = r#"
namespace Smt.F6Inc;
type NonZeroU64 = u64 where self != 0;
u64 Inc(u64 x)
    requires(x < 1000)
{
    return x + 1;
}
NonZeroU64 Need(NonZeroU64 x) { return x; }
u64 Drive() {
    u64 z = Inc(3);
    return Need(z);
}
u64 ConstSum() {
    return 2 + 3;
}
NonZeroU64 UseConst() {
    return ConstSum();
}
"#;
        let report = prove_release(src);
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "Drive"
                    && o.kind == "refinement_arg"
                    && o.status == ProofStatus::Proven
            }),
            "bounded increment should synthesize a nonzero return:\n{}",
            report.to_human("f6-inc.dk")
        );
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "UseConst"
                    && o.kind == "refinement_return"
                    && o.status == ProofStatus::Proven
            }),
            "constant arithmetic should synthesize a nonzero return:\n{}",
            report.to_human("f6-inc.dk")
        );
    }

    #[test]
    fn synthesizes_dependent_return_refinement_from_requires() {
        let src = r#"
namespace Smt.F6Dep;
u32 Keep(u32 cap, u32 idx)
    requires(idx < cap)
{
    return idx;
}
u32 Need(u32 cap, u32 where self < cap idx) {
    return idx;
}
u32 Drive(u32 n, u32 i) {
    if (i < n) {
        u32 j = Keep(n, i);
        return Need(n, j);
    }
    return 0;
}
"#;
        let report = prove_release(src);
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "Drive"
                    && o.kind == "refinement_arg"
                    && o.status == ProofStatus::Proven
            }),
            "requires should synthesize a dependent return refinement:\n{}",
            report.to_human("f6-dep.dk")
        );
    }

    #[test]
    fn does_not_synthesize_nonzero_for_wrapping_increment() {
        let src = r#"
namespace Smt.F6NoWrap;
type NonZeroU64 = u64 where self != 0;
u64 Inc(u64 x) {
    return x + 1;
}
NonZeroU64 Need(NonZeroU64 x) { return x; }
u64 Drive(u64 y) {
    u64 z = Inc(y);
    return Need(z);
}
"#;
        let report = prove_release(src);
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "Drive"
                    && o.kind == "refinement_arg"
                    && o.status == ProofStatus::Failed
            }),
            "x + 1 must not be inferred nonzero across unsigned wrap"
        );
    }

    #[test]
    fn does_not_propagate_refinement_after_parameter_write() {
        let src = r#"
namespace Smt.F6StaleParam;
u32 IdIdx(u32 cap, u32 where self < cap idx) {
    idx = 0;
    return idx;
}
u32 Need(u32 cap, u32 where self < cap idx) {
    return idx;
}
u32 Drive(u32 n, u32 i) {
    if (i < n) {
        u32 j = IdIdx(n, i);
        return Need(n, j);
    }
    return 0;
}
"#;
        let report = prove_release(src);
        assert!(
            report.has_failures(),
            "a written parameter must not keep its entry refinement"
        );
    }

    #[test]
    fn fails_closed_on_unguarded_stale_or_violated_refinements() {
        let cases = [
            (
                "unguarded",
                r#"
namespace Smt.Unguarded;
type NonZeroU64 = u64 where self != 0;
u64 SafeDiv(u64 a, NonZeroU64 b) { return a / b; }
u64 Bad(u64 x, u64 y) { return SafeDiv(x, y); }
"#,
            ),
            (
                "stale_after_assign",
                r#"
namespace Smt.Stale;
type NonZeroU64 = u64 where self != 0;
u64 SafeDiv(u64 a, NonZeroU64 b) { return a / b; }
u64 Bad(u64 x, u64 y) {
    if (y == 0) { return 0; }
    y = x;
    return SafeDiv(x, y);
}
"#,
            ),
            (
                "dependent_violation",
                r#"
namespace Smt.DepBad;
u32 CheckedIdx(u32 cap, u32 where self < cap idx) { return idx; }
u32 Bad(u32 n, u32 i) { return CheckedIdx(n, i); }
"#,
            ),
            (
                "bad_const",
                r#"
namespace Smt.BadConst;
type NonZeroU64 = u64 where self != 0;
const NonZeroU64 Zero = 0;
"#,
            ),
            (
                "wrapping_add",
                r#"
namespace Smt.WrapBad;
type NonZeroU64 = u64 where self != 0;
NonZeroU64 BadWrap(u64 x) { return x +% 1; }
"#,
            ),
            // Regression tests for every soundness finding from fresh-context review:
            (
                "callee_return_var_capture",
                r#"
namespace Smt.RetCapture;
type NonZeroU64 = u64 where self != 0;
u64 SafeDiv(u64 a, NonZeroU64 b) { return a / b; }
u32 where self < cap GetLess(u32 where self > 0 cap) { return cap - 1; }
u64 Exploit() {
    u32 cap = 0;
    var x = GetLess(10);
    return SafeDiv(1, 0);
}
"#,
            ),
            (
                "struct_lit_default_rest_capture",
                r#"
namespace Smt.StructCapture;
const u32 Cap = 100;
struct Range {
    u32 Cap;
    u32 where self < Cap Idx;
}
Range Bad() {
    return Range { Idx = 5, .. };
}
"#,
            ),
            (
                "float_nan_not_int",
                r#"
namespace Smt.NanExploit;
type NonZeroU64 = u64 where self != 0;
u64 SafeDiv(u64 a, NonZeroU64 b) { return a / b; }
u64 Exploit(f64 f) {
    if (f != f) { return SafeDiv(10, 0); }
    return 1;
}
"#,
            ),
            (
                "while_cond_stale_preloop",
                r#"
namespace Smt.WhileCond;
type NonZeroU64 = u64 where self != 0;
bool CheckDiv(u64 a, NonZeroU64 b) { return (a / b) > 0; }
void Bad(u64 x) {
    u64 y = 1;
    while (CheckDiv(x, y)) { y = 0; }
}
"#,
            ),
            (
                "defer_body_post_mutation",
                r#"
namespace Smt.DeferStale;
type NonZeroU64 = u64 where self != 0;
u64 SafeDiv(u64 a, NonZeroU64 b) { return a / b; }
void Bad() {
    u64 y = 1;
    defer { Print(SafeDiv(10, y)); }
    y = 0;
}
"#,
            ),
            (
                "for_range_mutated_start",
                r#"
namespace Smt.ForRangeMut;
type NonZeroU64 = u64 where self != 0;
u64 SafeDiv(u64 a, NonZeroU64 b) { return a / b; }
u64 Bad() {
    u32 s = 1;
    for (var i in s..10) {
        if (i == 2 && s == 5) { return SafeDiv(1, 0); }
        s = 5;
    }
    return 1;
}
"#,
            ),
            (
                "ref_call_invalidates_guard",
                r#"
namespace Smt.RefMut;
type NonZeroU64 = u64 where self != 0;
u64 SafeDiv(u64 a, NonZeroU64 b) { return a / b; }
void ZeroOut(ref u64 v) { v = 0; }
u64 Bad(u64 x, u64 y) {
    if (y == 0) { return 0; }
    ZeroOut(y);
    return SafeDiv(x, y);
}
"#,
            ),
            (
                "grouped_assign_checked",
                r#"
namespace Smt.GroupedAssign;
type NonZeroU64 = u64 where self != 0;
void Bad() {
    NonZeroU64 x = 5;
    (x) = 0;
}
"#,
            ),
            (
                "indirect_fn_call_checked",
                r#"
namespace Smt.IndirectFn;
type NonZeroU64 = u64 where self != 0;
u64 CallIt(fn(NonZeroU64) -> u64 cb, u64 y) {
    return cb(y);
}
"#,
            ),
        ];

        for (name, src) in cases {
            let report = prove_release(src);
            assert!(
                report.has_failures(),
                "case `{name}` must fail closed:\n{}",
                report.to_human(name)
            );
        }
    }

    #[test]
    fn proves_ref_arg_passing_to_refined_param() {
        let ok_src = r#"
namespace Smt.RefArgRefinedPass;

type PosU32 = u32 where self > 0;

void Bump(ref PosU32 v) {
    v = 2;
}

void CallFromRefinedLocal() {
    PosU32 n = 1;
    Bump(ref n);
}

void CallFromGuardedParam(u32 x) {
    if (x == 0) {
        return;
    }
    Bump(ref x);
}
"#;
        let report = prove_release(ok_src);
        assert!(
            !report.has_failures(),
            "ref-arg call to refined param must prove cleanly:\n{}",
            report.to_human("ref_arg_refined_pass.dk")
        );
        let call_obs: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.kind == "refinement_arg")
            .collect();
        assert_eq!(call_obs.len(), 2);
        for ob in call_obs {
            assert_eq!(
                ob.status,
                ProofStatus::Proven,
                "expected Proven refinement_arg for `Bump(ref ...)`: {:?}",
                ob.counterexample
            );
        }

        let bad_src = r#"
namespace Smt.RefArgRefinedFail;

type PosU32 = u32 where self > 0;

void Bump(ref PosU32 v) {
    v = 2;
}

void CallUnguarded(u32 x) {
    Bump(ref x);
}
"#;
        let bad_report = prove_release(bad_src);
        assert!(
            bad_report.has_failures(),
            "unguarded Bump(ref x) must fail closed:\n{}",
            bad_report.to_human("ref_arg_refined_fail.dk")
        );
    }

    #[test]
    fn f6_signed_ne_zero_does_not_synthesize_positive() {
        let src = r#"
namespace Smt.F6SignedNeZero;
type PosI32 = i32 where self > 0;
i32 NonZeroSigned(i32 x) {
    if (x == 0) {
        return 1;
    }
    return x;
}
PosI32 NeedPos(PosI32 v) { return v; }
i32 Bad(i32 a) {
    i32 y = NonZeroSigned(a);
    return NeedPos(y);
}
"#;
        let report = prove_release(src);
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == "Bad" && o.kind == "refinement_arg" && o.status == ProofStatus::Failed
            }),
            "signed `i32` `x != 0` can be negative (-1) and must NOT synthesize `self > 0`:\n{}",
            report.to_human("f6_signed_ne_zero.dk")
        );
    }

    #[test]
    fn f6_nested_loop_and_switch_returns_abort_guarded_synthesis() {
        let loop_ret = r#"
namespace Smt.F6LoopReturn;
type NonZeroU64 = u64 where self != 0;
u64 LoopZero(u64 n) {
    while (n > 0) {
        return 0;
    }
    return 1;
}
NonZeroU64 NeedNz(NonZeroU64 v) { return v; }
u64 DriveLoop(u64 n) {
    u64 z = LoopZero(n);
    return NeedNz(z);
}
"#;
        let loop_rep = prove_release(loop_ret);
        assert!(
            loop_rep.obligations.iter().any(|o| {
                o.subject == "DriveLoop"
                    && o.kind == "refinement_arg"
                    && o.status == ProofStatus::Failed
            }),
            "loop `return 0;` must prevent synthesizing `self != 0`:\n{}",
            loop_rep.to_human("f6_loop_ret.dk")
        );

        let switch_ret = r#"
namespace Smt.F6SwitchReturn;
type NonZeroU64 = u64 where self != 0;
u64 SwitchZero(u64 n) {
    switch (n) {
        case 0: { return 0; }
        default: {}
    }
    return 1;
}
NonZeroU64 NeedNz(NonZeroU64 v) { return v; }
u64 DriveSwitch(u64 n) {
    u64 z = SwitchZero(n);
    return NeedNz(z);
}
"#;
        let switch_rep = prove_release(switch_ret);
        assert!(
            switch_rep.obligations.iter().any(|o| {
                o.subject == "DriveSwitch"
                    && o.kind == "refinement_arg"
                    && o.status == ProofStatus::Failed
            }),
            "switch `return 0;` must prevent synthesizing `self != 0`:\n{}",
            switch_rep.to_human("f6_switch_ret.dk")
        );
    }

    #[test]
    fn f6_rejects_ref_out_and_mutated_rhs_parameter_synthesis() {
        let ref_mut = r#"
namespace Smt.F6RefParamMut;
type NonZeroU64 = u64 where self != 0;
void ClobberRef(ref u64 v) { v = 0; }
u64 BadRef(u64 x) {
    if (x == 0) {
        return 1;
    }
    ClobberRef(ref x);
    return x;
}
NonZeroU64 NeedNz(NonZeroU64 v) { return v; }
u64 DriveRef(u64 y) {
    u64 z = BadRef(y);
    return NeedNz(z);
}
"#;
        let ref_rep = prove_release(ref_mut);
        assert!(
            ref_rep.obligations.iter().any(|o| {
                o.subject == "DriveRef"
                    && o.kind == "refinement_arg"
                    && o.status == ProofStatus::Failed
            }),
            "`ref` mutation of parameter must reject F6 synthesis:\n{}",
            ref_rep.to_human("f6_ref_mut.dk")
        );

        let out_mut = r#"
namespace Smt.F6OutParamMut;
type NonZeroU64 = u64 where self != 0;
void WriteZero(out u64 v) { v = 0; }
u64 BadOut(u64 x) {
    if (x == 0) {
        return 1;
    }
    WriteZero(out var x);
    return x;
}
NonZeroU64 NeedNz(NonZeroU64 v) { return v; }
u64 DriveOut(u64 y) {
    u64 z = BadOut(y);
    return NeedNz(z);
}
"#;
        let out_rep = prove_release(out_mut);
        assert!(
            out_rep.obligations.iter().any(|o| {
                o.subject == "DriveOut"
                    && o.kind == "refinement_arg"
                    && o.status == ProofStatus::Failed
            }),
            "`out` mutation of parameter must reject F6 synthesis:\n{}",
            out_rep.to_human("f6_out_mut.dk")
        );

        let rhs_mut = r#"
namespace Smt.F6RhsParamMut;
u32 FakeBound(u32 a, u32 b) {
    b = 100;
    if (a < b) {
        return a;
    }
    return 0;
}
u32 NeedLt(u32 cap, u32 where self < cap idx) { return idx; }
u32 DriveRhs() {
    u32 idx = FakeBound(50, 10);
    return NeedLt(10, idx);
}
"#;
        let rhs_rep = prove_release(rhs_mut);
        assert!(
            rhs_rep.obligations.iter().any(|o| {
                o.subject == "DriveRhs"
                    && o.kind == "refinement_arg"
                    && o.status == ProofStatus::Failed
            }),
            "mutated RHS parameter `b` must NOT synthesize `self < b`:\n{}",
            rhs_rep.to_human("f6_rhs_mut.dk")
        );
    }
}
