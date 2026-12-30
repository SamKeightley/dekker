//! P2.7 Silicon & Layout Memory Engine SMT Verification Conditions (`M8`, `M9`, `M24`, `F17`).
//!
//! Generates fail-closed `QF_LIA` / `QF_BOOL` SMT-LIB2 proof obligations for:
//! - `M8`: Pipeline physical page overlay disjointness and shared-buffer sizing (`verify_pipeline_overlays`)
//! - `M9`/`M24`: `[PackedBits(W)]` sub-word bit-width range proofs on column writes (`verify_packed_bits_write`)
//! - `F17`: Verifiable live schema evolution (`migrate region Old -> New`) non-vacuous `requires`,
//!   lossless widening / intermediate `.ProvenTo<T>()` / arithmetic overflow checks,
//!   `add` column range proofs, and `ensures(...)` sum conservation proofs (`verify_migrations`)

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use dekker_dir::comptime::ConstValue;
use dekker_dir::refinement::unwrap_alias_type_ref;
use dekker_dir::{DirColumn, DirModule, DirRegion};
use dekker_front::ast::{
    AssignOp, AstArena, BinaryOp, ContractClause, ContractKind, Expr, ExprId, MigrateClause,
    MigrateDecl, Module, UnaryOp,
};
use dekker_front::diag::DiagnosticBag;
use dekker_front::parser::parse_standalone_expr;

use crate::refinement;
use crate::solver::bv_lia::SmtAnswer;
use crate::{
    conversion_source_range, expr_key, integer_literal, integer_range, push_obligation,
    push_unknown_contract, resolve_column_target, sanitize_smt_comment, smt_integer,
    solve_or_builtin, FnWalk, GuardFact, ProofObligation, ProofStatus, SolverCtx, SolverMode,
};

/// Intermediate conversion or checked-arithmetic range obligation collected while
/// lowering a migration `transform` / `add` expression into `QF_LIA`.
#[derive(Debug, Clone)]
struct MigrationSubCheck {
    expr_smt: String,
    target_lo: i128,
    target_hi: i128,
    label: String,
    kind: &'static str,
}

/// Returns `(natural_bit_width, is_signed)` for built-in Dekker integer types.
fn natural_int_bits(ty_name: &str) -> Option<(u8, bool)> {
    match ty_name {
        "u8" | "byte" => Some((8, false)),
        "u16" => Some((16, false)),
        "u32" => Some((32, false)),
        "u64" => Some((64, false)),
        "i8" => Some((8, true)),
        "i16" => Some((16, true)),
        "i32" => Some((32, true)),
        "i64" => Some((64, true)),
        _ => None,
    }
}

/// Computes the exact representable `[min, max]` integer range for a `width`-bit integer
/// (`1..=64`), unsigned `[0, 2^w - 1]` or two's-complement signed `[-2^(w-1), 2^(w-1) - 1]`.
fn packed_bit_range(width: u8, is_signed: bool) -> Option<(i128, i128)> {
    if width == 0 || width > 64 {
        return None;
    }
    if is_signed {
        let half = 1i128 << (width - 1);
        Some((-half, half - 1))
    } else if width == 64 {
        Some((0, i128::from(u64::MAX)))
    } else {
        Some((0, (1i128 << width) - 1))
    }
}

/// Returns the effective integer `[min, max]` range of a column, tightening to `[PackedBits(W)]`
/// when `col.packed_bits` is narrower than the column's natural integer type.
fn column_effective_range(col: &DirColumn, dir: &DirModule) -> Option<(i128, i128)> {
    let base_ty = unwrap_alias_type_ref(&col.ty, &dir.type_aliases);
    if base_ty.optional || base_ty.error_ty.is_some() {
        return None;
    }
    let (nat_bits, is_signed) = natural_int_bits(&base_ty.name)?;
    let (mut lo, mut hi) = integer_range(&base_ty.name)?;
    if let Some(w) = col.packed_bits {
        if w < nat_bits {
            let (p_lo, p_hi) = packed_bit_range(w, is_signed)?;
            lo = lo.max(p_lo);
            hi = hi.min(p_hi);
        }
    }
    Some((lo, hi))
}

fn column_is_bool(col: &DirColumn, dir: &DirModule) -> bool {
    let base_ty = unwrap_alias_type_ref(&col.ty, &dir.type_aliases);
    !base_ty.optional && base_ty.error_ty.is_none() && base_ty.name == "bool"
}

/// Checks that an SMT-LIB2 script is **satisfiable** (used for non-vacuity checks on
/// `migrate region ... requires(P)`). Fails closed on `unsat`, `unknown`, or solver failure.
fn check_smt2_satisfiable(
    smt2: &str,
    solver: SolverCtx<'_>,
    unsat_reason: &str,
) -> (ProofStatus, String, Option<String>) {
    match solver.mode {
        SolverMode::Z3Missing => {
            return (
                ProofStatus::Failed,
                "z3_missing".to_string(),
                Some("`--solver=z3` was requested but z3 is not available".to_string()),
            );
        }
        SolverMode::Z3 => {
            if solver.max_solver_ms == Some(0) {
                return (
                    ProofStatus::Failed,
                    "z3_smtlib2".to_string(),
                    Some(crate::fuel_exhausted_message(0)),
                );
            }
            if let Some((is_unsat, _)) = crate::call_z3_limited(solver, smt2) {
                if !is_unsat {
                    return (ProofStatus::Proven, "z3_smtlib2".to_string(), None);
                }
                return (
                    ProofStatus::Failed,
                    "z3_smtlib2".to_string(),
                    Some(unsat_reason.to_string()),
                );
            }
            if let Some(limit) = solver.max_solver_ms {
                return (
                    ProofStatus::Failed,
                    "z3_smtlib2".to_string(),
                    Some(crate::fuel_exhausted_message(limit)),
                );
            }
            return (
                ProofStatus::Failed,
                "z3_smtlib2".to_string(),
                Some("z3 invocation failed".to_string()),
            );
        }
        SolverMode::AutoZ3 => {
            if solver.max_solver_ms != Some(0) {
                if let Some((is_unsat, _)) = crate::call_z3_limited(solver, smt2) {
                    if !is_unsat {
                        return (ProofStatus::Proven, "z3_smtlib2".to_string(), None);
                    }
                    return (
                        ProofStatus::Failed,
                        "z3_smtlib2".to_string(),
                        Some(unsat_reason.to_string()),
                    );
                }
            }
        }
        SolverMode::Builtin => {}
    }

    match crate::interpret_smt2_limited(smt2, solver.max_solver_ms) {
        (_, _, true) => (
            ProofStatus::Failed,
            "dekker_smt_builtin".to_string(),
            Some(crate::fuel_exhausted_message(
                solver.max_solver_ms.unwrap_or(0),
            )),
        ),
        (SmtAnswer::Sat, _, _) => (ProofStatus::Proven, "dekker_smt_builtin".to_string(), None),
        (SmtAnswer::Unsat, _, _) => (
            ProofStatus::Failed,
            "dekker_smt_builtin".to_string(),
            Some(unsat_reason.to_string()),
        ),
        (SmtAnswer::Unknown, _, _) => (
            ProofStatus::Failed,
            "dekker_smt_builtin".to_string(),
            Some("builtin SMT-LIB checker could not verify satisfiability of query".to_string()),
        ),
    }
}

/// `M8` Pipeline Physical Page Overlay Proof Obligations.
///
/// For every `OverlayAliasGroup` in every `DirPipeline`, emits a fail-closed `QF_LIA`
/// obligation proving:
/// - Every member's wave interval is well-formed (`first_wave <= last_wave`),
/// - Every pair `(m_i, m_j)` has strictly disjoint wave intervals
///   (`last_wave_i < first_wave_j || last_wave_j < first_wave_i`), and
/// - `shared_bytes >= member_bytes` for every member in the alias group.
pub(crate) fn verify_pipeline_overlays(
    dir: &DirModule,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    for pipe in &dir.pipelines {
        for group in &pipe.overlay_groups {
            let mut smt2 = String::new();
            let _ = writeln!(
                smt2,
                "; Dekker M8 Pipeline Overlay VC: pipeline `{}` alias group #{} ({} members, shared_bytes={})",
                sanitize_smt_comment(&pipe.name),
                group.group_id,
                group.members.len(),
                group.shared_bytes
            );
            smt2.push_str("(set-logic QF_LIA)\n");
            smt2.push_str("(declare-const shared_bytes Int)\n");
            let _ = writeln!(smt2, "(assert (= shared_bytes {}))", group.shared_bytes);

            let mut safety_terms: Vec<String> = Vec::new();
            let mut first_violation: Option<String> = None;

            for (i, (reg, col, first_w, last_w, byte_size)) in group.members.iter().enumerate() {
                let _ = writeln!(
                    smt2,
                    "; member {i}: {}.{} waves [{}..={}], {} bytes",
                    sanitize_smt_comment(reg),
                    sanitize_smt_comment(col),
                    first_w,
                    last_w,
                    byte_size
                );
                let _ = writeln!(smt2, "(declare-const first_{i} Int)");
                let _ = writeln!(smt2, "(declare-const last_{i} Int)");
                let _ = writeln!(smt2, "(declare-const bytes_{i} Int)");
                let _ = writeln!(smt2, "(assert (= first_{i} {first_w}))");
                let _ = writeln!(smt2, "(assert (= last_{i} {last_w}))");
                let _ = writeln!(smt2, "(assert (= bytes_{i} {byte_size}))");

                safety_terms.push(format!("(<= first_{i} last_{i})"));
                safety_terms.push(format!("(>= shared_bytes bytes_{i})"));

                if first_w > last_w && first_violation.is_none() {
                    first_violation = Some(format!(
                        "overlay group #{} member `{}.{}` has malformed wave interval [{}..={}]",
                        group.group_id, reg, col, first_w, last_w
                    ));
                }
                if group.shared_bytes < *byte_size && first_violation.is_none() {
                    first_violation = Some(format!(
                        "overlay group #{} `shared_bytes` ({}) < member `{}.{}` size ({})",
                        group.group_id, group.shared_bytes, reg, col, byte_size
                    ));
                }
            }

            for i in 0..group.members.len() {
                let (reg_i, col_i, first_i, last_i, _) = &group.members[i];
                for j in (i + 1)..group.members.len() {
                    let (reg_j, col_j, first_j, last_j, _) = &group.members[j];
                    safety_terms.push(format!(
                        "(or (< last_{i} first_{j}) (< last_{j} first_{i}))"
                    ));
                    if !(*last_i < *first_j || *last_j < *first_i) && first_violation.is_none() {
                        first_violation = Some(format!(
                            "overlay group #{} members `{}.{}` [{}..={}] and `{}.{}` [{}..={}] have overlapping wave intervals",
                            group.group_id, reg_i, col_i, first_i, last_i, reg_j, col_j, first_j, last_j
                        ));
                    }
                }
            }

            let safety_conj = match safety_terms.len() {
                0 => "true".to_string(),
                1 => safety_terms[0].clone(),
                _ => format!("(and {})", safety_terms.join(" ")),
            };
            let _ = writeln!(smt2, "(assert (not {safety_conj}))");
            smt2.push_str("(check-sat)\n");

            let all_ok = first_violation.is_none();
            let member_labels: Vec<String> = group
                .members
                .iter()
                .map(|(r, c, f, l, _)| format!("{r}.{c}[{f}..={l}]"))
                .collect();
            let desc = format!(
                "overlay group #{} ({}) has disjoint wave intervals and shared_bytes ({}) >= member sizes",
                group.group_id,
                member_labels.join(", "),
                group.shared_bytes
            );
            let fallback_cex = first_violation.unwrap_or_else(|| {
                format!(
                    "pipeline `{}` overlay group #{} failed disjointness/size check",
                    pipe.name, group.group_id
                )
            });

            let (status, solver_name, cex) =
                solve_or_builtin(&smt2, all_ok, solver, || fallback_cex);
            push_obligation(
                obligations,
                pipe.name.clone(),
                "pipeline_overlay_disjoint".to_string(),
                desc,
                smt2,
                status,
                solver_name,
                cex,
            );
        }
    }
}

/// `M9` / `M24` `[PackedBits(W)]` Bit-Width Range Proof Obligation.
///
/// Whenever a function/method assigns to a column with `packed_bits: Some(w)` where
/// `w < natural_type_bits`, emits a fail-closed `QF_LIA` obligation proving the assigned
/// value fits in `[0, 2^w - 1]` (unsigned) or `[-2^(w-1), 2^(w-1) - 1]` (signed) under
/// the current dominating guards, conversion bounds, and refinement premises.
#[allow(clippy::too_many_arguments)]
pub(crate) fn verify_packed_bits_write(
    reg_name: &str,
    col: &DirColumn,
    op: AssignOp,
    target_key: &str,
    value: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    walk: &FnWalk<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let Some(width) = col.packed_bits else {
        return;
    };
    let base_ty = unwrap_alias_type_ref(&col.ty, &dir.type_aliases);
    if base_ty.optional || base_ty.error_ty.is_some() {
        return;
    }

    // Invalid 0-bit packed width fails closed.
    if width == 0 {
        let smt2 = format!(
            "; Dekker M9/M24 PackedBits(0) VC in `{}` on `{}.{}`\n(set-logic QF_LIA)\n(assert true)\n(check-sat)\n",
            sanitize_smt_comment(&walk.subject),
            sanitize_smt_comment(reg_name),
            sanitize_smt_comment(&col.name)
        );
        let (status, solver_name, cex) = solve_or_builtin(&smt2, false, walk.solver, || {
            format!(
                "column `{reg_name}.{}` has invalid `[PackedBits(0)]` width",
                col.name
            )
        });
        push_obligation(
            obligations,
            walk.subject.clone(),
            "packed_bits_range".to_string(),
            format!(
                "write to `[PackedBits(0)]` column `{reg_name}.{}`",
                col.name
            ),
            smt2,
            status,
            solver_name,
            cex,
        );
        return;
    }

    let Some((nat_bits, is_signed)) = natural_int_bits(&base_ty.name) else {
        return;
    };
    if width >= nat_bits {
        return;
    }
    let Some((target_lo, target_hi)) = packed_bit_range(width, is_signed) else {
        return;
    };

    let val_key = expr_key(value, arena);
    let mut smt2 = String::new();
    let _ = writeln!(
        smt2,
        "; Dekker M9/M24 PackedBits({}) range VC in `{}`: `{}` ({} -> [{}..={}])",
        width,
        sanitize_smt_comment(&walk.subject),
        sanitize_smt_comment(target_key),
        sanitize_smt_comment(&base_ty.name),
        target_lo,
        target_hi
    );
    smt2.push_str("(set-logic QF_LIA)\n");

    let empty = BTreeMap::new();
    let mut rhs_vars = BTreeSet::new();
    let lowered_rhs = refinement::lower_int_expr(
        value,
        arena,
        dir,
        &empty,
        &walk.ref_env.var_scalar_types,
        &mut rhs_vars,
    );

    match op {
        AssignOp::Assign => {
            if let Some(rhs_smt) = lowered_rhs {
                let mut all_vars = rhs_vars;
                for p in &walk.ref_env.premises {
                    all_vars.extend(p.vars.iter().cloned());
                }
                emit_walk_var_decls_and_domains(&mut smt2, &all_vars, walk);
                for p in &walk.ref_env.premises {
                    let _ = writeln!(smt2, "(assert {})", p.smt);
                }
                let _ = writeln!(
                    smt2,
                    "(assert (or (< {} {}) (> {} {}))) ; negated [PackedBits({})] range",
                    rhs_smt,
                    smt_integer(target_lo),
                    rhs_smt,
                    smt_integer(target_hi),
                    width
                );
            } else if let Some((src_lo, src_hi)) = resolve_column_target(value, arena, dir, walk)
                .and_then(|(sreg, scol, _)| {
                    dir.regions
                        .iter()
                        .find(|r| r.name == sreg)
                        .and_then(|r| r.columns.iter().find(|c| c.name == scol))
                        .and_then(|c| column_effective_range(c, dir))
                })
                .or_else(|| conversion_source_range(value, arena, dir, walk))
            {
                smt2.push_str("(declare-const rhs_val Int)\n");
                let _ = writeln!(
                    smt2,
                    "(assert (and (>= rhs_val {}) (<= rhs_val {})))",
                    smt_integer(src_lo),
                    smt_integer(src_hi)
                );
                let _ = writeln!(
                    smt2,
                    "(assert (or (< rhs_val {}) (> rhs_val {}))) ; negated [PackedBits({})] range",
                    smt_integer(target_lo),
                    smt_integer(target_hi),
                    width
                );
            } else {
                smt2.push_str(
                    "(assert true) ; fail-closed: cannot statically bound RHS for [PackedBits]\n",
                );
            }
        }
        AssignOp::AddAssign | AssignOp::SubAssign => {
            if let Some(rhs_smt) = lowered_rhs {
                let mut all_vars = rhs_vars;
                for p in &walk.ref_env.premises {
                    all_vars.extend(p.vars.iter().cloned());
                }
                smt2.push_str("(declare-const old_val Int)\n");
                let _ = writeln!(
                    smt2,
                    "(assert (and (>= old_val {}) (<= old_val {})))",
                    smt_integer(target_lo),
                    smt_integer(target_hi)
                );
                emit_walk_var_decls_and_domains(&mut smt2, &all_vars, walk);
                for p in &walk.ref_env.premises {
                    let _ = writeln!(smt2, "(assert {})", p.smt);
                }
                if matches!(op, AssignOp::SubAssign)
                    && !is_signed
                    && walk
                        .guards
                        .contains(&GuardFact::Ge(target_key.to_string(), val_key.clone()))
                {
                    let _ = writeln!(
                        smt2,
                        "(assert (>= old_val {})) ; dominating subtraction guard",
                        rhs_smt
                    );
                }
                let combined = if matches!(op, AssignOp::AddAssign) {
                    format!("(+ old_val {rhs_smt})")
                } else {
                    format!("(- old_val {rhs_smt})")
                };
                let _ = writeln!(
                    smt2,
                    "(assert (or (< {} {}) (> {} {}))) ; negated [PackedBits({})] range",
                    combined,
                    smt_integer(target_lo),
                    combined,
                    smt_integer(target_hi),
                    width
                );
            } else {
                smt2.push_str(
                    "(assert true) ; fail-closed: cannot statically bound compound RHS for [PackedBits]\n",
                );
            }
        }
        AssignOp::MulAssign | AssignOp::DivAssign => {
            smt2.push_str(
                "(assert true) ; fail-closed: nonlinear compound assignment to [PackedBits] column\n",
            );
        }
    }
    smt2.push_str("(check-sat)\n");

    let (status, solver_name, cex) = solve_or_builtin(&smt2, false, walk.solver, || {
        format!(
            "cannot prove `{}` fits in `[PackedBits({})]` range [{}..={}] for `{}.{}`",
            val_key, width, target_lo, target_hi, reg_name, col.name
        )
    });

    push_obligation(
        obligations,
        walk.subject.clone(),
        "packed_bits_range".to_string(),
        format!(
            "`{}` fits in `[PackedBits({})]` range [{}..={}] on `{}.{}`",
            val_key, width, target_lo, target_hi, reg_name, col.name
        ),
        smt2,
        status,
        solver_name,
        cex,
    );
}

fn emit_walk_var_decls_and_domains(
    smt2: &mut String,
    all_vars: &BTreeSet<String>,
    walk: &FnWalk<'_>,
) {
    for v in all_vars {
        let is_bool = walk.ref_env.var_is_bool.get(v).copied().unwrap_or(false);
        let sort = if is_bool { "Bool" } else { "Int" };
        let _ = writeln!(
            smt2,
            "(declare-const {} {})",
            refinement::smt_var_name(v),
            sort
        );
    }
    for v in all_vars {
        if walk.ref_env.var_is_bool.get(v).copied().unwrap_or(false) {
            continue;
        }
        let ty_name = walk
            .ref_env
            .var_scalar_types
            .get(v)
            .or_else(|| walk.var_types.get(v));
        if let Some(ty) = ty_name {
            if let Some((type_lo, type_hi)) = integer_range(ty) {
                let mut lo = type_lo;
                let mut hi = type_hi;
                if let Some(&(g_lo, g_hi)) = walk.conversion_bounds.get(v) {
                    lo = lo.max(g_lo);
                    hi = hi.min(g_hi);
                }
                let sv = refinement::smt_var_name(v);
                let _ = writeln!(
                    smt2,
                    "(assert (and (>= {} {}) (<= {} {}))) ; domain/bounds of `{}: {}`",
                    sv,
                    smt_integer(lo),
                    sv,
                    smt_integer(hi),
                    sanitize_smt_comment(v),
                    sanitize_smt_comment(ty)
                );
            }
        }
    }
}

/// `F17` Verifiable Live Schema Evolution Proof Obligations (`migrate region Old -> New`).
///
/// For every `MigrateDecl` in `module.migrations`:
/// - Checks that all `requires(P)` clauses are lowerable and jointly satisfiable (non-vacuous)
///   under source column bounds (`migrate_requires_sat`) before assuming `P` in downstream VCs,
/// - Verifies every `keep`, `rename`, and `transform` clause proves lossless widening,
///   intermediate `.ProvenTo<T>()` safety, and checked arithmetic overflow freedom,
/// - Verifies every `add` clause expression fits within its target column's domain
///   (including `[PackedBits(W)]` bounds), and
/// - Verifies `ensures(...)` conservation predicates (e.g. `New.Sum(NewCol) == Old.Sum(OldCol)`).
pub(crate) fn verify_migrations(
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    for decl in &module.migrations {
        let subject = format!("migrate {} -> {}", decl.from_region, decl.to_region);
        let Some(&old_idx) = dir.region_index.get(&decl.from_region) else {
            push_migration_missing_region(&subject, &decl.from_region, solver, obligations);
            continue;
        };
        let Some(&new_idx) = dir.region_index.get(&decl.to_region) else {
            push_migration_missing_region(&subject, &decl.to_region, solver, obligations);
            continue;
        };
        let old_reg = &dir.regions[old_idx];
        let new_reg = &dir.regions[new_idx];

        // Lower and verify non-vacuity of all `requires(...)` clauses before assuming them.
        let req_contracts: Vec<&ContractClause> = decl
            .contracts
            .iter()
            .filter(|c| c.kind == ContractKind::Requires)
            .collect();

        let effective_premises: Vec<(String, BTreeSet<String>)> = if req_contracts.is_empty() {
            Vec::new()
        } else {
            verify_migration_requires_sat(
                &subject,
                &req_contracts,
                &module.arena,
                old_reg,
                &decl.from_region,
                dir,
                solver,
                obligations,
            )
        };

        // 1. Verify every `keep` / `rename` / `transform` / `add` clause.
        for clause in &decl.clauses {
            match clause {
                MigrateClause::Keep { col, .. } => {
                    verify_migration_clause(
                        decl,
                        &subject,
                        old_reg,
                        new_reg,
                        col,
                        col,
                        None,
                        &effective_premises,
                        module,
                        dir,
                        solver,
                        obligations,
                    );
                }
                MigrateClause::Rename { from, to, .. } => {
                    verify_migration_clause(
                        decl,
                        &subject,
                        old_reg,
                        new_reg,
                        from,
                        to,
                        None,
                        &effective_premises,
                        module,
                        dir,
                        solver,
                        obligations,
                    );
                }
                MigrateClause::Transform { from, to, expr, .. } => {
                    verify_migration_clause(
                        decl,
                        &subject,
                        old_reg,
                        new_reg,
                        from,
                        to,
                        Some(*expr),
                        &effective_premises,
                        module,
                        dir,
                        solver,
                        obligations,
                    );
                }
                MigrateClause::Add { col, expr, .. } => {
                    verify_migration_add(
                        decl,
                        &subject,
                        old_reg,
                        new_reg,
                        col,
                        *expr,
                        &effective_premises,
                        module,
                        dir,
                        solver,
                        obligations,
                    );
                }
                MigrateClause::Drop { .. } => {}
            }
        }

        // 2. Verify `ensures(...)` conservation predicates (fail closed on unrecognized contracts).
        for contract in &decl.contracts {
            match contract.kind {
                ContractKind::Requires => {}
                ContractKind::Ensures => {
                    let compact = contract.expr_text.replace(' ', "");
                    if let Some((old_col_name, new_col_name)) =
                        parse_migration_conservation(&compact, &decl.from_region, &decl.to_region)
                    {
                        verify_migration_conservation(
                            decl,
                            &subject,
                            old_reg,
                            new_reg,
                            &old_col_name,
                            &new_col_name,
                            &effective_premises,
                            module,
                            dir,
                            solver,
                            obligations,
                        );
                    } else {
                        push_unknown_contract(
                            obligations,
                            &subject,
                            "ensures",
                            &contract.expr_text,
                            solver,
                        );
                    }
                }
                ContractKind::Invariant => {
                    push_unknown_contract(
                        obligations,
                        &subject,
                        "invariant",
                        &contract.expr_text,
                        solver,
                    );
                }
                ContractKind::Decreases => {
                    push_unknown_contract(
                        obligations,
                        &subject,
                        "decreases",
                        &contract.expr_text,
                        solver,
                    );
                }
            }
        }
    }
}

/// Verifies that all `requires(P)` clauses on a `migrate region` declaration are lowerable
/// to `QF_LIA` and jointly satisfiable (non-vacuous) under source column bounds.
/// Returns the verified premises only when satisfiability is `Proven`; otherwise returns
/// an empty list so unsatisfiable/unlowerable `requires` can never vacuously prove `ensures`.
#[allow(clippy::too_many_arguments)]
fn verify_migration_requires_sat(
    subject: &str,
    req_contracts: &[&ContractClause],
    arena: &AstArena,
    old_reg: &DirRegion,
    from_reg: &str,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) -> Vec<(String, BTreeSet<String>)> {
    let mut lowered_premises: Vec<(String, BTreeSet<String>)> = Vec::new();
    let mut all_vars: BTreeSet<String> = BTreeSet::new();
    let mut extra_sub_checks: Vec<MigrationSubCheck> = Vec::new();

    for contract in req_contracts {
        let expr_text = contract.expr_text.as_str();
        let lowered = if let Some(root) = contract.expr {
            let mut vars = BTreeSet::new();
            lower_migration_bool_expr(
                root,
                arena,
                dir,
                old_reg,
                from_reg,
                None,
                &mut vars,
                &mut extra_sub_checks,
            )
            .map(|smt| (smt, vars))
        } else {
            let mut parse_diags = DiagnosticBag::new();
            parse_standalone_expr(expr_text, &mut parse_diags).and_then(|(req_arena, root)| {
                if parse_diags.has_errors() {
                    return None;
                }
                let mut vars = BTreeSet::new();
                let smt = lower_migration_bool_expr(
                    root,
                    &req_arena,
                    dir,
                    old_reg,
                    from_reg,
                    None,
                    &mut vars,
                    &mut extra_sub_checks,
                )?;
                Some((smt, vars))
            })
        };
        match lowered {
            Some((smt, vars)) => {
                all_vars.extend(vars.iter().cloned());
                lowered_premises.push((smt, vars));
            }
            None => {
                let smt2 = format!(
                    "; Dekker F17 Migration Requires Non-Vacuity Check: unlowerable `requires({})` in `{}`\n(set-logic QF_LIA)\n(assert false) ; fail-closed: unlowerable requires predicate\n(check-sat)\n",
                    sanitize_smt_comment(expr_text),
                    sanitize_smt_comment(subject)
                );
                let reason = format!(
                    "cannot lower `requires({expr_text})` in `{subject}` to QF_LIA (fail-closed)"
                );
                let (status, solver_name, cex) = check_smt2_satisfiable(&smt2, solver, &reason);
                push_obligation(
                    obligations,
                    subject.to_string(),
                    "migrate_requires_sat".to_string(),
                    format!("`requires({expr_text})` is lowerable and satisfiable"),
                    smt2,
                    status,
                    solver_name,
                    cex,
                );
                return Vec::new();
            }
        }
    }

    let mut smt2 = String::new();
    let joined = req_contracts
        .iter()
        .map(|c| c.expr_text.as_str())
        .collect::<Vec<_>>()
        .join(" && ");
    let _ = writeln!(
        smt2,
        "; Dekker F17 Migration Requires Non-Vacuity Check in `{}`: requires({})",
        sanitize_smt_comment(subject),
        sanitize_smt_comment(&joined)
    );
    smt2.push_str("(set-logic QF_LIA)\n");
    emit_migration_var_decls_and_domains(&mut smt2, &all_vars, old_reg, dir);
    for sub in &extra_sub_checks {
        let _ = writeln!(
            smt2,
            "(assert (and (>= {} {}) (<= {} {}))) ; well-defined {}",
            sub.expr_smt,
            smt_integer(sub.target_lo),
            sub.expr_smt,
            smt_integer(sub.target_hi),
            sanitize_smt_comment(&sub.label)
        );
    }
    for (psmt, _) in &lowered_premises {
        let _ = writeln!(smt2, "(assert {psmt})");
    }
    smt2.push_str("(check-sat)\n");

    let reason = format!(
        "`requires({joined})` in `{subject}` is unsatisfiable (vacuous) under source column bounds"
    );
    let (status, solver_name, cex) = check_smt2_satisfiable(&smt2, solver, &reason);
    push_obligation(
        obligations,
        subject.to_string(),
        "migrate_requires_sat".to_string(),
        format!("`requires({joined})` is satisfiable (non-vacuous)"),
        smt2,
        status,
        solver_name,
        cex,
    );

    if status == ProofStatus::Proven {
        lowered_premises
    } else {
        Vec::new()
    }
}

fn push_migration_missing_region(
    subject: &str,
    missing_region: &str,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let smt2 = format!(
        "; Dekker F17 Migration VC: missing region `{}` in `{}`\n(set-logic QF_UF)\n(declare-const region_exists Bool)\n(assert (= region_exists false))\n(assert (not region_exists))\n(check-sat)\n",
        sanitize_smt_comment(missing_region),
        sanitize_smt_comment(subject)
    );
    let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
        format!("migration `{subject}` references unknown region `{missing_region}`")
    });
    push_obligation(
        obligations,
        subject.to_string(),
        "migrate_region_missing".to_string(),
        format!("region `{missing_region}` exists for `{subject}`"),
        smt2,
        status,
        solver_name,
        cex,
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_migration_sub_checks(
    subject: &str,
    clause_label: &str,
    sub_checks: &[MigrationSubCheck],
    skip_duplicate: Option<(&str, i128, i128)>,
    all_vars: &BTreeSet<String>,
    old_reg: &DirRegion,
    req_premises: &[(String, BTreeSet<String>)],
    dir: &DirModule,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let mut emitted: BTreeSet<(String, i128, i128)> = BTreeSet::new();
    for sub in sub_checks {
        if let Some((outer_smt, outer_lo, outer_hi)) = skip_duplicate {
            if sub.expr_smt == outer_smt && sub.target_lo == outer_lo && sub.target_hi == outer_hi {
                continue;
            }
        }
        let key = (sub.expr_smt.clone(), sub.target_lo, sub.target_hi);
        if !emitted.insert(key) {
            continue;
        }
        let mut smt2 = String::new();
        let _ = writeln!(
            smt2,
            "; Dekker F17 Migration Sub-Check ({}) in `{}`: {} ({} in [{}..={}])",
            sanitize_smt_comment(sub.kind),
            sanitize_smt_comment(subject),
            sanitize_smt_comment(clause_label),
            sanitize_smt_comment(&sub.label),
            sub.target_lo,
            sub.target_hi
        );
        smt2.push_str("(set-logic QF_LIA)\n");
        emit_migration_var_decls_and_domains(&mut smt2, all_vars, old_reg, dir);
        for (psmt, _) in req_premises {
            let _ = writeln!(smt2, "(assert {psmt}) ; requires premise");
        }
        let _ = writeln!(
            smt2,
            "(assert (or (< {} {}) (> {} {}))) ; negated intermediate range check",
            sub.expr_smt,
            smt_integer(sub.target_lo),
            sub.expr_smt,
            smt_integer(sub.target_hi)
        );
        smt2.push_str("(check-sat)\n");

        let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
            format!(
                "{} in `{}` may overflow/truncate outside [{}..={}]",
                sub.label, clause_label, sub.target_lo, sub.target_hi
            )
        });
        push_obligation(
            obligations,
            subject.to_string(),
            sub.kind.to_string(),
            format!(
                "{} in `{}` fits in [{}..={}]",
                sub.label, clause_label, sub.target_lo, sub.target_hi
            ),
            smt2,
            status,
            solver_name,
            cex,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn verify_migration_add(
    decl: &MigrateDecl,
    subject: &str,
    old_reg: &DirRegion,
    new_reg: &DirRegion,
    dst_col: &str,
    expr: ExprId,
    req_premises: &[(String, BTreeSet<String>)],
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let clause_label = format!("add {}.{}", decl.to_region, dst_col);
    let Some(new_c) = new_reg.columns.iter().find(|c| c.name == dst_col) else {
        let smt2 = format!(
            "; Dekker F17 Migration Add VC: missing target column `{}.{}`\n(set-logic QF_UF)\n(declare-const col_ok Bool)\n(assert (= col_ok false))\n(assert (not col_ok))\n(check-sat)\n",
            sanitize_smt_comment(&decl.to_region),
            sanitize_smt_comment(dst_col)
        );
        let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
            format!(
                "target column `{}.{}` not found for `add` in `{subject}`",
                decl.to_region, dst_col
            )
        });
        push_obligation(
            obligations,
            subject.to_string(),
            "migrate_add_range".to_string(),
            format!("`{clause_label}` fits in target column domain"),
            smt2,
            status,
            solver_name,
            cex,
        );
        return;
    };

    if new_c.packed_bits == Some(0) {
        let smt2 = format!(
            "; Dekker F17 Migration Add PackedBits(0) VC on `{}.{}`\n(set-logic QF_LIA)\n(assert true)\n(check-sat)\n",
            sanitize_smt_comment(&decl.to_region),
            sanitize_smt_comment(dst_col)
        );
        let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
            format!(
                "column `{}.{}` has invalid `[PackedBits(0)]` width",
                decl.to_region, dst_col
            )
        });
        push_obligation(
            obligations,
            subject.to_string(),
            "packed_bits_range".to_string(),
            format!("`{clause_label}` fits in `[PackedBits(0)]`"),
            smt2,
            status,
            solver_name,
            cex,
        );
        return;
    }

    let Some((new_lo, new_hi)) = column_effective_range(new_c, dir) else {
        return;
    };

    let new_ty = unwrap_alias_type_ref(&new_c.ty, &dir.type_aliases);
    let narrow_packed_bits = match (new_c.packed_bits, natural_int_bits(&new_ty.name)) {
        (Some(w), Some((nat, _))) if w < nat => Some(w),
        _ => None,
    };
    let kind = if narrow_packed_bits.is_some() {
        "packed_bits_range"
    } else {
        "migrate_add_range"
    };

    let mut used_vars = BTreeSet::new();
    let mut sub_checks = Vec::new();
    let val_smt = lower_migration_int_expr(
        expr,
        &module.arena,
        dir,
        old_reg,
        &decl.from_region,
        None,
        Some(&new_ty.name),
        &mut used_vars,
        &mut sub_checks,
    )
    .map(|(s, _)| s);

    let mut all_vars = used_vars;
    for (_, pvars) in req_premises {
        all_vars.extend(pvars.iter().cloned());
    }

    emit_migration_sub_checks(
        subject,
        &clause_label,
        &sub_checks,
        val_smt.as_deref().map(|s| (s, new_lo, new_hi)),
        &all_vars,
        old_reg,
        req_premises,
        dir,
        solver,
        obligations,
    );

    let val_key = expr_key(expr, &module.arena);
    let mut smt2 = String::new();
    let _ = writeln!(
        smt2,
        "; Dekker F17 Migration Add Range VC: `{}.{} ({})` = `{}` in [{}..={}]",
        sanitize_smt_comment(&decl.to_region),
        sanitize_smt_comment(dst_col),
        sanitize_smt_comment(&new_ty.format_dekker()),
        sanitize_smt_comment(&val_key),
        new_lo,
        new_hi
    );
    smt2.push_str("(set-logic QF_LIA)\n");
    emit_migration_var_decls_and_domains(&mut smt2, &all_vars, old_reg, dir);
    for (psmt, _) in req_premises {
        let _ = writeln!(smt2, "(assert {psmt}) ; requires premise");
    }
    if let Some(vs) = val_smt {
        let _ = writeln!(
            smt2,
            "(assert (or (< {} {}) (> {} {}))) ; negated add column range",
            vs,
            smt_integer(new_lo),
            vs,
            smt_integer(new_hi)
        );
    } else {
        smt2.push_str("(assert true) ; fail-closed: unlowerable `add` expression\n");
    }
    smt2.push_str("(check-sat)\n");

    let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
        if let Some(w) = narrow_packed_bits {
            format!(
                "cannot prove `add {dst_col} = {val_key}` fits in `[PackedBits({w})]` range [{}..={}] on `{}.{}`",
                new_lo, new_hi, decl.to_region, dst_col
            )
        } else {
            format!(
                "cannot prove `add {dst_col} = {val_key}` fits in `{}` range [{}..={}] on `{}.{}`",
                new_ty.format_dekker(),
                new_lo,
                new_hi,
                decl.to_region,
                dst_col
            )
        }
    });
    let desc = if let Some(w) = narrow_packed_bits {
        format!(
            "`add {dst_col} = {val_key}` fits in `[PackedBits({w})]` range [{}..={}] on `{}.{}`",
            new_lo, new_hi, decl.to_region, dst_col
        )
    } else {
        format!(
            "`add {dst_col} = {val_key}` fits in `{}` range [{}..={}] on `{}.{}`",
            new_ty.format_dekker(),
            new_lo,
            new_hi,
            decl.to_region,
            dst_col
        )
    };
    push_obligation(
        obligations,
        subject.to_string(),
        kind.to_string(),
        desc,
        smt2,
        status,
        solver_name,
        cex,
    );
}

#[allow(clippy::too_many_arguments)]
fn verify_migration_clause(
    decl: &MigrateDecl,
    subject: &str,
    old_reg: &DirRegion,
    new_reg: &DirRegion,
    from_col: &str,
    to_col: &str,
    transform_expr: Option<ExprId>,
    req_premises: &[(String, BTreeSet<String>)],
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let Some(old_c) = old_reg.columns.iter().find(|c| c.name == from_col) else {
        let smt2 = format!(
            "; Dekker F17 Migration Lossless VC: missing source column `{}.{}`\n(set-logic QF_UF)\n(declare-const col_ok Bool)\n(assert (= col_ok false))\n(assert (not col_ok))\n(check-sat)\n",
            sanitize_smt_comment(&decl.from_region),
            sanitize_smt_comment(from_col)
        );
        let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
            format!(
                "source column `{}.{}` not found in `{subject}`",
                decl.from_region, from_col
            )
        });
        push_obligation(
            obligations,
            subject.to_string(),
            "migrate_lossless".to_string(),
            format!(
                "`{}.{}` -> `{}.{}` is lossless",
                decl.from_region, from_col, decl.to_region, to_col
            ),
            smt2,
            status,
            solver_name,
            cex,
        );
        return;
    };
    let Some(new_c) = new_reg.columns.iter().find(|c| c.name == to_col) else {
        let smt2 = format!(
            "; Dekker F17 Migration Lossless VC: missing target column `{}.{}`\n(set-logic QF_UF)\n(declare-const col_ok Bool)\n(assert (= col_ok false))\n(assert (not col_ok))\n(check-sat)\n",
            sanitize_smt_comment(&decl.to_region),
            sanitize_smt_comment(to_col)
        );
        let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
            format!(
                "target column `{}.{}` not found in `{subject}`",
                decl.to_region, to_col
            )
        });
        push_obligation(
            obligations,
            subject.to_string(),
            "migrate_lossless".to_string(),
            format!(
                "`{}.{}` -> `{}.{}` is lossless",
                decl.from_region, from_col, decl.to_region, to_col
            ),
            smt2,
            status,
            solver_name,
            cex,
        );
        return;
    };

    let old_ty = unwrap_alias_type_ref(&old_c.ty, &dir.type_aliases);
    let new_ty = unwrap_alias_type_ref(&new_c.ty, &dir.type_aliases);
    let clause_label = format!(
        "{}.{} -> {}.{}",
        decl.from_region, from_col, decl.to_region, to_col
    );

    if let (Some(_), Some((new_lo, new_hi))) = (
        column_effective_range(old_c, dir),
        column_effective_range(new_c, dir),
    ) {
        let mut used_vars = BTreeSet::new();
        let mut sub_checks = Vec::new();
        let val_smt = if let Some(expr_id) = transform_expr {
            lower_migration_int_expr(
                expr_id,
                &module.arena,
                dir,
                old_reg,
                &decl.from_region,
                Some(from_col),
                Some(&new_ty.name),
                &mut used_vars,
                &mut sub_checks,
            )
            .map(|(s, _)| s)
        } else {
            used_vars.insert(from_col.to_string());
            Some(refinement::smt_var_name(from_col))
        };

        let mut all_vars = used_vars;
        for (_, pvars) in req_premises {
            all_vars.extend(pvars.iter().cloned());
        }

        emit_migration_sub_checks(
            subject,
            &clause_label,
            &sub_checks,
            val_smt.as_deref().map(|s| (s, new_lo, new_hi)),
            &all_vars,
            old_reg,
            req_premises,
            dir,
            solver,
            obligations,
        );

        let mut smt2 = String::new();
        let _ = writeln!(
            smt2,
            "; Dekker F17 Migration Lossless VC: `{}.{} ({})` -> `{}.{} ({})`",
            sanitize_smt_comment(&decl.from_region),
            sanitize_smt_comment(from_col),
            sanitize_smt_comment(&old_ty.format_dekker()),
            sanitize_smt_comment(&decl.to_region),
            sanitize_smt_comment(to_col),
            sanitize_smt_comment(&new_ty.format_dekker())
        );
        smt2.push_str("(set-logic QF_LIA)\n");
        emit_migration_var_decls_and_domains(&mut smt2, &all_vars, old_reg, dir);
        for (psmt, _) in req_premises {
            let _ = writeln!(smt2, "(assert {psmt}) ; requires premise");
        }
        if let Some(vs) = val_smt {
            let _ = writeln!(
                smt2,
                "(assert (or (< {} {}) (> {} {}))) ; negated no-truncation property",
                vs,
                smt_integer(new_lo),
                vs,
                smt_integer(new_hi)
            );
        } else {
            smt2.push_str(
                "(assert true) ; fail-closed: unlowerable migration transform expression\n",
            );
        }
        smt2.push_str("(check-sat)\n");

        let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
            format!(
                "migration `{}.{} ({})` -> `{}.{} ({})` may truncate without a proving `requires` guard",
                decl.from_region,
                from_col,
                old_ty.format_dekker(),
                decl.to_region,
                to_col,
                new_ty.format_dekker()
            )
        });
        push_obligation(
            obligations,
            subject.to_string(),
            "migrate_lossless".to_string(),
            format!(
                "`{}.{} ({})` -> `{}.{} ({})` is lossless",
                decl.from_region,
                from_col,
                old_ty.format_dekker(),
                decl.to_region,
                to_col,
                new_ty.format_dekker()
            ),
            smt2,
            status,
            solver_name,
            cex,
        );
    } else {
        // Non-integer columns: allow exact same type or lossless `f32 -> f64` widening
        // on `keep` / `rename` (or identity `transform`), fail closed on all others.
        let same_type = old_ty.format_dekker() == new_ty.format_dekker();
        let lossless_float_widen = old_ty.name == "f32"
            && new_ty.name == "f64"
            && !old_ty.optional
            && !new_ty.optional
            && old_ty.error_ty.is_none()
            && new_ty.error_ty.is_none();
        let is_identity_expr = transform_expr.is_none_or(|e| {
            is_migration_identity_expr(e, &module.arena, &decl.from_region, from_col)
        });
        let lossless = is_identity_expr && (same_type || lossless_float_widen);
        let smt2 = format!(
            "; Dekker F17 Migration Lossless VC (non-integer): `{}.{} ({})` -> `{}.{} ({})`\n(set-logic QF_UF)\n(declare-const lossless Bool)\n(assert (= lossless {}))\n(assert (not lossless))\n(check-sat)\n",
            sanitize_smt_comment(&decl.from_region),
            sanitize_smt_comment(from_col),
            sanitize_smt_comment(&old_ty.format_dekker()),
            sanitize_smt_comment(&decl.to_region),
            sanitize_smt_comment(to_col),
            sanitize_smt_comment(&new_ty.format_dekker()),
            if lossless { "true" } else { "false" }
        );
        let (status, solver_name, cex) = solve_or_builtin(&smt2, lossless, solver, || {
            format!(
                "non-integer migration `{}.{} ({})` -> `{}.{} ({})` is not provably lossless",
                decl.from_region,
                from_col,
                old_ty.format_dekker(),
                decl.to_region,
                to_col,
                new_ty.format_dekker()
            )
        });
        push_obligation(
            obligations,
            subject.to_string(),
            "migrate_lossless".to_string(),
            format!(
                "`{}.{} ({})` -> `{}.{} ({})` is lossless",
                decl.from_region,
                from_col,
                old_ty.format_dekker(),
                decl.to_region,
                to_col,
                new_ty.format_dekker()
            ),
            smt2,
            status,
            solver_name,
            cex,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn verify_migration_conservation(
    decl: &MigrateDecl,
    subject: &str,
    old_reg: &DirRegion,
    new_reg: &DirRegion,
    old_col_name: &str,
    new_col_name: &str,
    req_premises: &[(String, BTreeSet<String>)],
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let desc = format!(
        "`{}.Sum({}) == {}.Sum({})`",
        decl.to_region, new_col_name, decl.from_region, old_col_name
    );

    let old_col = old_reg.columns.iter().find(|c| c.name == old_col_name);
    let new_col = new_reg.columns.iter().find(|c| c.name == new_col_name);

    let dropped_old = decl
        .clauses
        .iter()
        .any(|c| matches!(c, MigrateClause::Drop { col, .. } if col == old_col_name));

    let producers: Vec<&MigrateClause> = decl
        .clauses
        .iter()
        .filter(|c| match c {
            MigrateClause::Keep { col, .. } => col == new_col_name,
            MigrateClause::Rename { to, .. } => to == new_col_name,
            MigrateClause::Add { col, .. } => col == new_col_name,
            MigrateClause::Transform { to, .. } => to == new_col_name,
            MigrateClause::Drop { .. } => false,
        })
        .collect();

    if dropped_old || producers.len() != 1 || old_col.is_none() || new_col.is_none() {
        let smt2 = format!(
            "; Dekker F17 Migration Conservation VC: {}\n(set-logic QF_LIA)\n(declare-const old_sum Int)\n(declare-const new_sum Int)\n(assert (not (= new_sum old_sum)))\n(check-sat)\n",
            sanitize_smt_comment(&desc)
        );
        let reason = if old_col.is_none() {
            format!(
                "source column `{}.{}` does not exist",
                decl.from_region, old_col_name
            )
        } else if new_col.is_none() {
            format!(
                "target column `{}.{}` does not exist",
                decl.to_region, new_col_name
            )
        } else if dropped_old {
            format!("column `{old_col_name}` is dropped by migration `{subject}`")
        } else if producers.is_empty() {
            format!("target column `{new_col_name}` has no migration mapping from `{old_col_name}`")
        } else {
            format!("target column `{new_col_name}` has ambiguous multiple migration clauses")
        };
        let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || reason);
        push_obligation(
            obligations,
            subject.to_string(),
            "migrate_conservation".to_string(),
            desc,
            smt2,
            status,
            solver_name,
            cex,
        );
        return;
    }

    let old_c = old_col.unwrap();
    let new_c = new_col.unwrap();
    if column_effective_range(old_c, dir).is_none() {
        let smt2 = format!(
            "; Dekker F17 Migration Conservation VC (non-integer): {}\n(set-logic QF_LIA)\n(declare-const old_sum Int)\n(declare-const new_sum Int)\n(assert (not (= new_sum old_sum)))\n(check-sat)\n",
            sanitize_smt_comment(&desc)
        );
        let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
            format!("source column `{old_col_name}` is not a summable integer column")
        });
        push_obligation(
            obligations,
            subject.to_string(),
            "migrate_conservation".to_string(),
            desc,
            smt2,
            status,
            solver_name,
            cex,
        );
        return;
    }
    let Some((new_lo, new_hi)) = column_effective_range(new_c, dir) else {
        let smt2 = format!(
            "; Dekker F17 Migration Conservation VC (non-integer target): {}\n(set-logic QF_LIA)\n(declare-const old_sum Int)\n(declare-const new_sum Int)\n(assert (not (= new_sum old_sum)))\n(check-sat)\n",
            sanitize_smt_comment(&desc)
        );
        let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
            format!("target column `{new_col_name}` is not a summable integer column")
        });
        push_obligation(
            obligations,
            subject.to_string(),
            "migrate_conservation".to_string(),
            desc,
            smt2,
            status,
            solver_name,
            cex,
        );
        return;
    };

    let new_ty = unwrap_alias_type_ref(&new_c.ty, &dir.type_aliases);
    let mut used_vars = BTreeSet::new();
    let mut sub_checks = Vec::new();
    used_vars.insert(old_col_name.to_string());
    let old_var = refinement::smt_var_name(old_col_name);

    let new_row_smt: Option<String> = match producers[0] {
        MigrateClause::Keep { col, .. } if col == old_col_name => Some(old_var.clone()),
        MigrateClause::Rename { from, .. } if from == old_col_name => Some(old_var.clone()),
        MigrateClause::Transform { from, expr, .. } if from == old_col_name => {
            lower_migration_int_expr(
                *expr,
                &module.arena,
                dir,
                old_reg,
                &decl.from_region,
                Some(from),
                Some(&new_ty.name),
                &mut used_vars,
                &mut sub_checks,
            )
            .map(|(s, _)| s)
        }
        _ => None,
    };

    let mut all_vars = used_vars;
    for (_, pvars) in req_premises {
        all_vars.extend(pvars.iter().cloned());
    }

    let mut smt2 = String::new();
    let _ = writeln!(
        smt2,
        "; Dekker F17 Migration Conservation VC: {} in `{}`",
        sanitize_smt_comment(&desc),
        sanitize_smt_comment(subject)
    );
    smt2.push_str("(set-logic QF_LIA)\n");
    emit_migration_var_decls_and_domains(&mut smt2, &all_vars, old_reg, dir);
    for (psmt, _) in req_premises {
        let _ = writeln!(smt2, "(assert {psmt}) ; requires premise");
    }
    if let Some(new_expr) = new_row_smt {
        let _ = writeln!(smt2, "(define-fun new_row () Int {new_expr})");
        let mut fail_disjuncts = vec![
            format!("(not (= new_row {old_var}))"),
            format!("(< new_row {})", smt_integer(new_lo)),
            format!("(> new_row {})", smt_integer(new_hi)),
        ];
        for sub in &sub_checks {
            fail_disjuncts.push(format!(
                "(< {} {})",
                sub.expr_smt,
                smt_integer(sub.target_lo)
            ));
            fail_disjuncts.push(format!(
                "(> {} {})",
                sub.expr_smt,
                smt_integer(sub.target_hi)
            ));
        }
        let _ = writeln!(
            smt2,
            "(assert (or {})) ; per-row identity, no-truncation, and intermediate safety",
            fail_disjuncts.join(" ")
        );
    } else {
        smt2.push_str("(declare-const old_sum Int)\n(declare-const new_sum Int)\n");
        smt2.push_str("(assert (not (= new_sum old_sum))) ; column not preserved from source\n");
    }
    smt2.push_str("(check-sat)\n");

    let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
        format!(
            "migration `{subject}` does not preserve `Sum({old_col_name})` into `Sum({new_col_name})`"
        )
    });
    push_obligation(
        obligations,
        subject.to_string(),
        "migrate_conservation".to_string(),
        desc,
        smt2,
        status,
        solver_name,
        cex,
    );
}

fn emit_migration_var_decls_and_domains(
    smt2: &mut String,
    all_vars: &BTreeSet<String>,
    old_reg: &DirRegion,
    dir: &DirModule,
) {
    for v in all_vars {
        let is_bool = old_reg
            .columns
            .iter()
            .find(|c| c.name == *v)
            .is_some_and(|c| column_is_bool(c, dir));
        let sort = if is_bool { "Bool" } else { "Int" };
        let _ = writeln!(
            smt2,
            "(declare-const {} {})",
            refinement::smt_var_name(v),
            sort
        );
    }
    for v in all_vars {
        if let Some(col) = old_reg.columns.iter().find(|c| c.name == *v) {
            if let Some((lo, hi)) = column_effective_range(col, dir) {
                let sv = refinement::smt_var_name(v);
                let _ = writeln!(
                    smt2,
                    "(assert (and (>= {} {}) (<= {} {}))) ; domain of `{}`",
                    sv,
                    smt_integer(lo),
                    sv,
                    smt_integer(hi),
                    sanitize_smt_comment(v)
                );
            }
        }
    }
}

fn is_migration_identity_expr(
    id: ExprId,
    arena: &AstArena,
    from_reg: &str,
    from_col: &str,
) -> bool {
    match arena.expr(refinement::unwrap_grouped(id, arena)) {
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            name == from_col || name == "self"
        }
        Expr::Field { base, field } => {
            let fname = arena.text.resolve(*field);
            if fname != from_col {
                return false;
            }
            matches!(
                arena.expr(refinement::unwrap_grouped(*base, arena)),
                Expr::Ident(bsym) if matches!(arena.text.resolve(*bsym), "Old" | "old") || arena.text.resolve(*bsym) == from_reg
            )
        }
        _ => false,
    }
}

fn migration_const_int(id: ExprId, arena: &AstArena, dir: &DirModule) -> Option<i128> {
    if let Some(n) = integer_literal(id, arena) {
        return Some(n);
    }
    match arena.expr(refinement::unwrap_grouped(id, arena)) {
        Expr::Ident(sym) => match dir.const_values.get(arena.text.resolve(*sym)) {
            Some(ConstValue::Int(n)) => Some(*n),
            _ => None,
        },
        Expr::Field { base, field } => {
            if let Expr::Ident(bsym) = arena.expr(refinement::unwrap_grouped(*base, arena)) {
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

fn resolve_binary_op_scalar_type(
    l_ty: Option<String>,
    r_ty: Option<String>,
    target_ty_hint: Option<&str>,
) -> Option<String> {
    match (l_ty, r_ty) {
        (Some(lt), Some(rt)) => {
            if lt == rt {
                Some(lt)
            } else {
                None
            }
        }
        (Some(t), None) | (None, Some(t)) => Some(t),
        (None, None) => target_ty_hint.map(str::to_string),
    }
}

#[allow(clippy::too_many_arguments)]
fn lower_migration_int_expr(
    id: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    old_reg: &DirRegion,
    from_reg: &str,
    default_col: Option<&str>,
    target_ty_hint: Option<&str>,
    vars_out: &mut BTreeSet<String>,
    sub_checks: &mut Vec<MigrationSubCheck>,
) -> Option<(String, Option<String>)> {
    if let Some(n) = integer_literal(id, arena) {
        return Some((smt_integer(n), None));
    }
    match arena.expr(refinement::unwrap_grouped(id, arena)) {
        Expr::NumericConversion {
            receiver,
            method,
            target,
        } => {
            let m = arena.text.resolve(*method);
            if !matches!(m, "ProvenTo" | "To" | "WidenTo") {
                return None;
            }
            let target_ty = arena.text.resolve(*target);
            let (t_lo, t_hi) = integer_range(target_ty)?;
            let (inner_smt, _) = lower_migration_int_expr(
                *receiver,
                arena,
                dir,
                old_reg,
                from_reg,
                default_col,
                None,
                vars_out,
                sub_checks,
            )?;
            sub_checks.push(MigrationSubCheck {
                expr_smt: inner_smt.clone(),
                target_lo: t_lo,
                target_hi: t_hi,
                label: format!("intermediate `.{m}<{target_ty}>()`"),
                kind: "migrate_lossless",
            });
            Some((inner_smt, Some(target_ty.to_string())))
        }
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            if name == "self" {
                let col_name = default_col?;
                let col = old_reg.columns.iter().find(|c| c.name == col_name)?;
                column_effective_range(col, dir)?;
                let base_ty = unwrap_alias_type_ref(&col.ty, &dir.type_aliases);
                vars_out.insert(col_name.to_string());
                return Some((refinement::smt_var_name(col_name), Some(base_ty.name)));
            }
            if let Some(col) = old_reg.columns.iter().find(|c| c.name == name) {
                if column_effective_range(col, dir).is_some() {
                    let base_ty = unwrap_alias_type_ref(&col.ty, &dir.type_aliases);
                    vars_out.insert(name.to_string());
                    return Some((refinement::smt_var_name(name), Some(base_ty.name)));
                }
                return None;
            }
            if let Some(ConstValue::Int(n)) = dir.const_values.get(name) {
                return Some((smt_integer(*n), None));
            }
            None
        }
        Expr::Field { base, field } => {
            let fname = arena.text.resolve(*field);
            let Expr::Ident(bsym) = arena.expr(refinement::unwrap_grouped(*base, arena)) else {
                return None;
            };
            let bname = arena.text.resolve(*bsym);
            if bname == "Old" || bname == "old" || bname == from_reg {
                let col = old_reg.columns.iter().find(|c| c.name == fname)?;
                column_effective_range(col, dir)?;
                let base_ty = unwrap_alias_type_ref(&col.ty, &dir.type_aliases);
                vars_out.insert(fname.to_string());
                return Some((refinement::smt_var_name(fname), Some(base_ty.name)));
            }
            if let Some((lo, hi)) = integer_range(bname) {
                return match fname {
                    "MinValue" => Some((smt_integer(lo), Some(bname.to_string()))),
                    "MaxValue" => Some((smt_integer(hi), Some(bname.to_string()))),
                    _ => None,
                };
            }
            None
        }
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => {
            let (inner, inner_ty) = lower_migration_int_expr(
                *rhs,
                arena,
                dir,
                old_reg,
                from_reg,
                default_col,
                target_ty_hint,
                vars_out,
                sub_checks,
            )?;
            let op_ty = inner_ty.or_else(|| target_ty_hint.map(str::to_string));
            let combined = format!("(- {inner})");
            if let Some(ref ty_name) = op_ty {
                if let Some((op_lo, op_hi)) = integer_range(ty_name) {
                    sub_checks.push(MigrationSubCheck {
                        expr_smt: combined.clone(),
                        target_lo: op_lo,
                        target_hi: op_hi,
                        label: format!("checked unary `-` in `{ty_name}`"),
                        kind: "migrate_arith_overflow",
                    });
                }
            }
            Some((combined, op_ty))
        }
        Expr::Binary { op, lhs, rhs } => match op {
            BinaryOp::Add | BinaryOp::Sub => {
                let (l, l_ty) = lower_migration_int_expr(
                    *lhs,
                    arena,
                    dir,
                    old_reg,
                    from_reg,
                    default_col,
                    target_ty_hint,
                    vars_out,
                    sub_checks,
                )?;
                let (r, r_ty) = lower_migration_int_expr(
                    *rhs,
                    arena,
                    dir,
                    old_reg,
                    from_reg,
                    default_col,
                    target_ty_hint,
                    vars_out,
                    sub_checks,
                )?;
                let op_ty = resolve_binary_op_scalar_type(l_ty, r_ty, target_ty_hint)?;
                let (op_lo, op_hi) = integer_range(&op_ty)?;
                let sym = if matches!(op, BinaryOp::Add) {
                    "+"
                } else {
                    "-"
                };
                let combined = format!("({sym} {l} {r})");
                sub_checks.push(MigrationSubCheck {
                    expr_smt: combined.clone(),
                    target_lo: op_lo,
                    target_hi: op_hi,
                    label: format!("checked `{sym}` in `{op_ty}`"),
                    kind: "migrate_arith_overflow",
                });
                Some((combined, Some(op_ty)))
            }
            BinaryOp::Mul => {
                let lc = migration_const_int(*lhs, arena, dir);
                let rc = migration_const_int(*rhs, arena, dir);
                if lc.is_some() || rc.is_some() {
                    let (l, l_ty) = lower_migration_int_expr(
                        *lhs,
                        arena,
                        dir,
                        old_reg,
                        from_reg,
                        default_col,
                        target_ty_hint,
                        vars_out,
                        sub_checks,
                    )?;
                    let (r, r_ty) = lower_migration_int_expr(
                        *rhs,
                        arena,
                        dir,
                        old_reg,
                        from_reg,
                        default_col,
                        target_ty_hint,
                        vars_out,
                        sub_checks,
                    )?;
                    let op_ty = resolve_binary_op_scalar_type(l_ty, r_ty, target_ty_hint)?;
                    let (op_lo, op_hi) = integer_range(&op_ty)?;
                    let combined = format!("(* {l} {r})");
                    sub_checks.push(MigrationSubCheck {
                        expr_smt: combined.clone(),
                        target_lo: op_lo,
                        target_hi: op_hi,
                        label: format!("checked `*` in `{op_ty}`"),
                        kind: "migrate_arith_overflow",
                    });
                    Some((combined, Some(op_ty)))
                } else {
                    None
                }
            }
            _ => None,
        },
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn lower_migration_bool_expr(
    id: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    old_reg: &DirRegion,
    from_reg: &str,
    default_col: Option<&str>,
    vars_out: &mut BTreeSet<String>,
    sub_checks: &mut Vec<MigrationSubCheck>,
) -> Option<String> {
    match arena.expr(refinement::unwrap_grouped(id, arena)) {
        Expr::BoolLit(b) => Some(if *b { "true" } else { "false" }.to_string()),
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            if let Some(col) = old_reg.columns.iter().find(|c| c.name == name) {
                if column_is_bool(col, dir) {
                    vars_out.insert(name.to_string());
                    return Some(refinement::smt_var_name(name));
                }
                return None;
            }
            if let Some(ConstValue::Bool(b)) = dir.const_values.get(name) {
                return Some(if *b { "true" } else { "false" }.to_string());
            }
            None
        }
        Expr::Field { base, field } => {
            let fname = arena.text.resolve(*field);
            let Expr::Ident(bsym) = arena.expr(refinement::unwrap_grouped(*base, arena)) else {
                return None;
            };
            let bname = arena.text.resolve(*bsym);
            if bname == "Old" || bname == "old" || bname == from_reg {
                let col = old_reg.columns.iter().find(|c| c.name == fname)?;
                if column_is_bool(col, dir) {
                    vars_out.insert(fname.to_string());
                    return Some(refinement::smt_var_name(fname));
                }
            }
            None
        }
        Expr::Unary {
            op: UnaryOp::Not,
            rhs,
        } => {
            let inner = lower_migration_bool_expr(
                *rhs,
                arena,
                dir,
                old_reg,
                from_reg,
                default_col,
                vars_out,
                sub_checks,
            )?;
            Some(format!("(not {inner})"))
        }
        Expr::Binary { op, lhs, rhs } => match op {
            BinaryOp::And => {
                let l = lower_migration_bool_expr(
                    *lhs,
                    arena,
                    dir,
                    old_reg,
                    from_reg,
                    default_col,
                    vars_out,
                    sub_checks,
                )?;
                let r = lower_migration_bool_expr(
                    *rhs,
                    arena,
                    dir,
                    old_reg,
                    from_reg,
                    default_col,
                    vars_out,
                    sub_checks,
                )?;
                Some(format!("(and {l} {r})"))
            }
            BinaryOp::Or => {
                let l = lower_migration_bool_expr(
                    *lhs,
                    arena,
                    dir,
                    old_reg,
                    from_reg,
                    default_col,
                    vars_out,
                    sub_checks,
                )?;
                let r = lower_migration_bool_expr(
                    *rhs,
                    arena,
                    dir,
                    old_reg,
                    from_reg,
                    default_col,
                    vars_out,
                    sub_checks,
                )?;
                Some(format!("(or {l} {r})"))
            }
            BinaryOp::Implies => {
                let l = lower_migration_bool_expr(
                    *lhs,
                    arena,
                    dir,
                    old_reg,
                    from_reg,
                    default_col,
                    vars_out,
                    sub_checks,
                )?;
                let r = lower_migration_bool_expr(
                    *rhs,
                    arena,
                    dir,
                    old_reg,
                    from_reg,
                    default_col,
                    vars_out,
                    sub_checks,
                )?;
                Some(format!("(=> {l} {r})"))
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let (l, _) = lower_migration_int_expr(
                    *lhs,
                    arena,
                    dir,
                    old_reg,
                    from_reg,
                    default_col,
                    None,
                    vars_out,
                    sub_checks,
                )?;
                let (r, _) = lower_migration_int_expr(
                    *rhs,
                    arena,
                    dir,
                    old_reg,
                    from_reg,
                    default_col,
                    None,
                    vars_out,
                    sub_checks,
                )?;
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
                let pair = if let (Some((l, _)), Some((r, _))) = (
                    lower_migration_int_expr(
                        *lhs,
                        arena,
                        dir,
                        old_reg,
                        from_reg,
                        default_col,
                        None,
                        vars_out,
                        sub_checks,
                    ),
                    lower_migration_int_expr(
                        *rhs,
                        arena,
                        dir,
                        old_reg,
                        from_reg,
                        default_col,
                        None,
                        vars_out,
                        sub_checks,
                    ),
                ) {
                    Some((l, r))
                } else {
                    match (
                        lower_migration_bool_expr(
                            *lhs,
                            arena,
                            dir,
                            old_reg,
                            from_reg,
                            default_col,
                            vars_out,
                            sub_checks,
                        ),
                        lower_migration_bool_expr(
                            *rhs,
                            arena,
                            dir,
                            old_reg,
                            from_reg,
                            default_col,
                            vars_out,
                            sub_checks,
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

/// Parses migration conservation predicates of the form:
/// - `New.Sum(NewCol) == Old.Sum(OldCol)` (or reversed)
/// - `TargetRegion.Sum(NewCol) == SourceRegion.Sum(OldCol)` (or reversed)
///
/// Returns `Some((old_col, new_col))`.
fn parse_migration_conservation(
    compact: &str,
    from_reg: &str,
    to_reg: &str,
) -> Option<(String, String)> {
    let (lhs, rhs) = compact.split_once("==")?;
    let (lp, lc) = extract_sum_target(lhs)?;
    let (rp, rc) = extract_sum_target(rhs)?;
    let is_new = |p: &str| p == "New" || p == "new" || p == to_reg;
    let is_old = |p: &str| p == "Old" || p == "old" || p == from_reg;
    if is_new(lp) && is_old(rp) {
        Some((rc.to_string(), lc.to_string()))
    } else if is_old(lp) && is_new(rp) {
        Some((lc.to_string(), rc.to_string()))
    } else {
        None
    }
}

fn extract_sum_target(side: &str) -> Option<(&str, &str)> {
    let inner = side
        .strip_prefix("old(")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(side);
    let (prefix, rest) = inner.split_once(".Sum(")?;
    let col = rest.strip_suffix(')')?;
    if prefix.is_empty() || col.is_empty() || col.contains(')') {
        return None;
    }
    Some((prefix, col))
}

#[cfg(test)]
mod tests {
    use crate::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};
    use dekker_dir::{lower_to_dir, OverlayAliasGroup};
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    #[test]
    fn m8_pipeline_overlay_disjoint_passes_and_overlap_or_undersized_fails() {
        let src = r#"
namespace Smt.M8Overlay;
region Work[64] {
    [Scratch] u64 TmpA;
    [Scratch] u64 TmpB;
    u64 Mid;
    u64 Out;
}
void Step1(Work w) {
    foreach (var e in w) { e.TmpA = 1; e.Mid = e.TmpA; }
}
void Step2(Work w) {
    foreach (var e in w) { e.TmpB = e.Mid; e.Out = e.TmpB; }
}
pipeline Run(Work w) {
    Step1(w);
    Step2(w);
}
"#;
        let mut parse_diags = DiagnosticBag::new();
        let module = parse_module(src, &mut parse_diags);
        assert!(
            !parse_diags.has_errors(),
            "{}",
            parse_diags.to_human("m8.dk")
        );
        let mut dir_diags = DiagnosticBag::new();
        let mut dir = lower_to_dir(&module, &mut dir_diags);
        assert!(!dir_diags.has_errors(), "{}", dir_diags.to_human("m8.dk"));

        // Case 1: Disjoint waves [0..=0] and [1..=1], shared_bytes = 512 >= 512 -> Proven.
        if dir.pipelines[0].overlay_groups.is_empty() {
            dir.pipelines[0].overlay_groups.push(OverlayAliasGroup {
                group_id: 0,
                members: vec![
                    ("Work".to_string(), "TmpA".to_string(), 0, 0, 512),
                    ("Work".to_string(), "TmpB".to_string(), 1, 1, 512),
                ],
                shared_bytes: 512,
                saved_bytes: 512,
            });
        }
        let pass_report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        let pass_obs: Vec<_> = pass_report
            .obligations
            .iter()
            .filter(|o| o.kind == "pipeline_overlay_disjoint")
            .collect();
        assert!(
            !pass_obs.is_empty(),
            "expected M8 pipeline_overlay_disjoint obligation"
        );
        for ob in pass_obs {
            assert_eq!(
                ob.status,
                ProofStatus::Proven,
                "disjoint overlay must prove: {:?}",
                ob.counterexample
            );
        }

        // Case 2: Overlapping waves [0..=1] and [1..=2] -> fail closed!
        let mut overlap_dir = dir.clone();
        overlap_dir.pipelines[0].overlay_groups = vec![OverlayAliasGroup {
            group_id: 0,
            members: vec![
                ("Work".to_string(), "TmpA".to_string(), 0, 1, 512),
                ("Work".to_string(), "TmpB".to_string(), 1, 2, 512),
            ],
            shared_bytes: 512,
            saved_bytes: 512,
        }];
        let overlap_report = verify_module_with_mode(
            &module,
            &overlap_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        let overlap_ob = overlap_report
            .obligations
            .iter()
            .find(|o| o.kind == "pipeline_overlay_disjoint")
            .expect("expected M8 overlay obligation");
        assert_eq!(overlap_ob.status, ProofStatus::Failed);
        assert!(overlap_ob.counterexample.is_some());

        // Case 3: Disjoint waves but undersized shared_bytes (256 < 512) -> fail closed!
        let mut small_dir = dir;
        small_dir.pipelines[0].overlay_groups = vec![OverlayAliasGroup {
            group_id: 0,
            members: vec![
                ("Work".to_string(), "TmpA".to_string(), 0, 0, 512),
                ("Work".to_string(), "TmpB".to_string(), 1, 1, 512),
            ],
            shared_bytes: 256,
            saved_bytes: 512,
        }];
        let small_report = verify_module_with_mode(
            &module,
            &small_dir,
            SolverBackend::Builtin,
            VerifyMode::Release,
        );
        let small_ob = small_report
            .obligations
            .iter()
            .find(|o| o.kind == "pipeline_overlay_disjoint")
            .expect("expected M8 overlay obligation");
        assert_eq!(small_ob.status, ProofStatus::Failed);
        assert!(small_ob.counterexample.is_some());
    }

    #[test]
    fn m9_packed_bits_range_proves_guarded_and_literals_and_rejects_overflow_or_unguarded() {
        let src = r#"
namespace Smt.M9PackedBits;
region Units[64] {
    [PackedBits(4)] u32 Team;
    [PackedBits(8)] u32 Level;
    [PackedBits(4)] i32 Delta;
}
void GoodLiteral(Units u, ProvenId<Units> id) {
    u[id].Team = 15;
    u[id].Delta = -8;
    u[id].Delta = 7;
}
void GoodGuarded(Units u, ProvenId<Units> id, u32 t, i32 d) {
    if (t < 16) {
        u[id].Team = t;
    }
    if (d >= -8 && d <= 7) {
        u[id].Delta = d;
    }
}
void GoodEarlyReturnGuard(Units u, ProvenId<Units> id, u32 lvl) {
    if (lvl > 255) {
        return;
    }
    u[id].Level = lvl;
}
void BadLiteralOverflow(Units u, ProvenId<Units> id) {
    u[id].Level = 300;
}
void BadSignedOverflow(Units u, ProvenId<Units> id) {
    u[id].Delta = 8;
}
void BadUnguardedVar(Units u, ProvenId<Units> id, u32 t) {
    u[id].Team = t;
}
"#;
        let mut parse_diags = DiagnosticBag::new();
        let module = parse_module(src, &mut parse_diags);
        assert!(
            !parse_diags.has_errors(),
            "{}",
            parse_diags.to_human("m9.dk")
        );
        let mut dir_diags = DiagnosticBag::new();
        let mut dir = lower_to_dir(&module, &mut dir_diags);
        assert!(!dir_diags.has_errors(), "{}", dir_diags.to_human("m9.dk"));

        // Ensure packed_bits metadata is present regardless of merge ordering.
        for col in &mut dir.regions[0].columns {
            match col.name.as_str() {
                "Team" | "Delta" if col.packed_bits.is_none() => col.packed_bits = Some(4),
                "Level" if col.packed_bits.is_none() => col.packed_bits = Some(8),
                _ => {}
            }
        }

        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

        for good_fn in ["GoodLiteral", "GoodGuarded", "GoodEarlyReturnGuard"] {
            let obs: Vec<_> = report
                .obligations
                .iter()
                .filter(|o| o.subject == good_fn && o.kind == "packed_bits_range")
                .collect();
            assert!(
                !obs.is_empty(),
                "expected packed_bits_range VCs for {good_fn}"
            );
            for ob in obs {
                assert_eq!(
                    ob.status,
                    ProofStatus::Proven,
                    "{good_fn} should prove: {:?}",
                    ob.counterexample
                );
            }
        }

        for bad_fn in ["BadLiteralOverflow", "BadSignedOverflow", "BadUnguardedVar"] {
            let obs: Vec<_> = report
                .obligations
                .iter()
                .filter(|o| o.subject == bad_fn && o.kind == "packed_bits_range")
                .collect();
            assert!(
                !obs.is_empty(),
                "expected packed_bits_range VCs for {bad_fn}"
            );
            assert!(
                obs.iter()
                    .all(|o| o.status == ProofStatus::Failed && o.counterexample.is_some()),
                "{bad_fn} must fail closed with counterexample: {obs:?}"
            );
        }
    }

    #[test]
    fn f17_migrations_prove_lossless_widening_and_conservation_and_reject_narrowing_or_bias() {
        let src = r#"
namespace Smt.F17Migrate;

[Persistent]
region V1[64] {
    u32 Id;
    u32 Balance;
    u8 Tier;
    i32 Offset;
    u32 Score;
    u32 Points;
}

[Persistent]
region V2[64] {
    u32 Id;
    u64 Balance;
    u32 Tier;
    i64 Offset;
    u32 Total;
    u64 NewPoints;
    [PackedBits(4)] u32 Flags;
}

[Persistent]
region WideV1[64] {
    u64 BigId;
}

[Persistent]
region NarrowV2[64] {
    u32 SmallId;
}

migrate region V1 -> V2
    ensures(New.Sum(Balance) == Old.Sum(Balance))
    ensures(V2.Sum(Total) == V1.Sum(Score))
    ensures(New.Sum(NewPoints) == Old.Sum(Points))
{
    keep Id;
    transform Balance -> Balance = Balance.ProvenTo<u64>();
    transform Tier -> Tier = Tier.ProvenTo<u32>();
    transform Offset -> Offset = Offset.ProvenTo<i64>();
    rename Score -> Total;
    transform Points -> NewPoints = Points.ProvenTo<u64>();
    add Flags = 12;
}

migrate region WideV1 -> NarrowV2
    requires(BigId <= 4294967295)
{
    transform BigId -> SmallId = BigId.ProvenTo<u32>();
}
"#;
        let mut parse_diags = DiagnosticBag::new();
        let module = parse_module(src, &mut parse_diags);
        assert!(
            !parse_diags.has_errors(),
            "{}",
            parse_diags.to_human("f17_ok.dk")
        );
        let mut dir_diags = DiagnosticBag::new();
        let dir = lower_to_dir(&module, &mut dir_diags);
        assert!(
            !dir_diags.has_errors(),
            "{}",
            dir_diags.to_human("f17_ok.dk")
        );

        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            !report.has_failures() && !report.has_unimplemented(),
            "expected all valid F17 migrations to prove:\n{}",
            report.to_human("f17_ok.dk")
        );
        assert!(report
            .obligations
            .iter()
            .any(|o| o.kind == "migrate_lossless" && o.status == ProofStatus::Proven));
        assert!(report
            .obligations
            .iter()
            .any(|o| o.kind == "migrate_conservation" && o.status == ProofStatus::Proven));
        assert!(report
            .obligations
            .iter()
            .any(|o| o.kind == "migrate_requires_sat" && o.status == ProofStatus::Proven));
        assert!(report
            .obligations
            .iter()
            .any(|o| o.kind == "packed_bits_range" && o.status == ProofStatus::Proven));

        // Negative 1: unguarded narrowing (u64 -> u32) fails closed.
        let bad_narrow = r#"
namespace Smt.F17BadNarrow;
[Persistent] region Wide[64] { u64 Balance; }
[Persistent] region Narrow[64] { u32 Balance; }
migrate region Wide -> Narrow {
    transform Balance -> Balance = Balance.ProvenTo<u32>();
}
"#;
        let mut d1 = DiagnosticBag::new();
        let m1 = parse_module(bad_narrow, &mut d1);
        assert!(!d1.has_errors(), "{}", d1.to_human("narrow.dk"));
        let mut l1 = DiagnosticBag::new();
        let dir1 = lower_to_dir(&m1, &mut l1);
        assert!(!l1.has_errors(), "{}", l1.to_human("narrow.dk"));
        let r1 = verify_module_with_mode(&m1, &dir1, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            r1.obligations
                .iter()
                .any(|o| o.kind == "migrate_lossless" && o.status == ProofStatus::Failed),
            "unguarded u64 -> u32 narrowing must fail closed:\n{}",
            r1.to_human("narrow.dk")
        );

        // Negative 2: transform with non-zero bias fails conservation.
        let bad_bias = r#"
namespace Smt.F17BadBias;
[Persistent] region OldR[64] { u32 Balance; }
[Persistent] region NewR[64] { u64 Balance; }
migrate region OldR -> NewR
    ensures(New.Sum(Balance) == Old.Sum(Balance))
{
    transform Balance -> Balance = Balance.ProvenTo<u64>() + 10;
}
"#;
        let mut d2 = DiagnosticBag::new();
        let m2 = parse_module(bad_bias, &mut d2);
        assert!(!d2.has_errors(), "{}", d2.to_human("bias.dk"));
        let mut l2 = DiagnosticBag::new();
        let dir2 = lower_to_dir(&m2, &mut l2);
        assert!(!l2.has_errors(), "{}", l2.to_human("bias.dk"));
        let r2 = verify_module_with_mode(&m2, &dir2, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            r2.obligations
                .iter()
                .any(|o| o.kind == "migrate_conservation" && o.status == ProofStatus::Failed),
            "transform with non-zero bias must fail conservation:\n{}",
            r2.to_human("bias.dk")
        );

        // Negative 3: dropping a conserved column fails conservation.
        let bad_drop = r#"
namespace Smt.F17BadDrop;
[Persistent] region OldR[64] { u32 Balance; }
[Persistent] region NewR[64] { u64 Balance; }
migrate region OldR -> NewR
    ensures(New.Sum(Balance) == Old.Sum(Balance))
{
    drop Balance;
    add Balance = 0;
}
"#;
        let mut d3 = DiagnosticBag::new();
        let m3 = parse_module(bad_drop, &mut d3);
        assert!(!d3.has_errors(), "{}", d3.to_human("drop.dk"));
        let mut l3 = DiagnosticBag::new();
        let dir3 = lower_to_dir(&m3, &mut l3);
        assert!(!l3.has_errors(), "{}", l3.to_human("drop.dk"));
        let r3 = verify_module_with_mode(&m3, &dir3, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            r3.obligations
                .iter()
                .any(|o| o.kind == "migrate_conservation" && o.status == ProofStatus::Failed),
            "dropping a conserved column must fail conservation:\n{}",
            r3.to_human("drop.dk")
        );
    }

    #[test]
    fn f17_regression_add_packed_bits_intermediate_narrowing_overflow_and_vacuous_requires() {
        // 1. `add Flags = 9999;` into `[PackedBits(4)]` FAILS closed; `add Flags = 12;` PROVES.
        let add_bad = r#"
namespace Smt.F17AddBad;
[Persistent] region OldR[64] { u32 Id; }
[Persistent] region NewR[64] { u32 Id; [PackedBits(4)] u32 Flags; }
migrate region OldR -> NewR {
    keep Id;
    add Flags = 9999;
}
"#;
        let mut d = DiagnosticBag::new();
        let m = parse_module(add_bad, &mut d);
        assert!(!d.has_errors(), "{}", d.to_human("add_bad.dk"));
        let mut ld = DiagnosticBag::new();
        let dir = lower_to_dir(&m, &mut ld);
        assert!(!ld.has_errors(), "{}", ld.to_human("add_bad.dk"));
        let rep = verify_module_with_mode(&m, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            rep.obligations
                .iter()
                .any(|o| o.kind == "packed_bits_range" && o.status == ProofStatus::Failed),
            "add Flags = 9999 into [PackedBits(4)] must fail closed:\n{}",
            rep.to_human("add_bad.dk")
        );

        let add_ok = r#"
namespace Smt.F17AddOk;
[Persistent] region OldR[64] { u32 Id; }
[Persistent] region NewR[64] { u32 Id; [PackedBits(4)] u32 Flags; }
migrate region OldR -> NewR {
    keep Id;
    add Flags = 12;
}
"#;
        let mut d = DiagnosticBag::new();
        let m = parse_module(add_ok, &mut d);
        assert!(!d.has_errors(), "{}", d.to_human("add_ok.dk"));
        let mut ld = DiagnosticBag::new();
        let dir = lower_to_dir(&m, &mut ld);
        assert!(!ld.has_errors(), "{}", ld.to_human("add_ok.dk"));
        let rep = verify_module_with_mode(&m, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            !rep.has_failures()
                && rep
                    .obligations
                    .iter()
                    .any(|o| o.kind == "packed_bits_range" && o.status == ProofStatus::Proven),
            "add Flags = 12 into [PackedBits(4)] must prove:\n{}",
            rep.to_human("add_ok.dk")
        );

        // 2. Intermediate narrowing `BigU64.ProvenTo<u8>().ProvenTo<u64>()` FAILS closed!
        let inter_narrow = r#"
namespace Smt.F17InterNarrow;
[Persistent] region OldR[64] { u64 BigU64; }
[Persistent] region NewR[64] { u64 BigU64; }
migrate region OldR -> NewR
    ensures(New.Sum(BigU64) == Old.Sum(BigU64))
{
    transform BigU64 -> BigU64 = BigU64.ProvenTo<u8>().ProvenTo<u64>();
}
"#;
        let mut d = DiagnosticBag::new();
        let m = parse_module(inter_narrow, &mut d);
        assert!(!d.has_errors(), "{}", d.to_human("inter_narrow.dk"));
        let mut ld = DiagnosticBag::new();
        let dir = lower_to_dir(&m, &mut ld);
        assert!(!ld.has_errors(), "{}", ld.to_human("inter_narrow.dk"));
        let rep = verify_module_with_mode(&m, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            rep.obligations
                .iter()
                .any(|o| o.kind == "migrate_lossless" && o.status == ProofStatus::Failed),
            "intermediate BigU64.ProvenTo<u8>().ProvenTo<u64>() must fail lossless check:\n{}",
            rep.to_human("inter_narrow.dk")
        );
        assert!(
            rep.obligations
                .iter()
                .any(|o| o.kind == "migrate_conservation" && o.status == ProofStatus::Failed),
            "intermediate BigU64.ProvenTo<u8>().ProvenTo<u64>() must also fail conservation:\n{}",
            rep.to_human("inter_narrow.dk")
        );

        // 3. Checked arithmetic overflow in `transform` (`u8 + 1` widened to `u64`) FAILS closed!
        let arith_ovf = r#"
namespace Smt.F17ArithOvf;
[Persistent] region OldR[64] { u8 Small; }
[Persistent] region NewR[64] { u64 Wide; }
migrate region OldR -> NewR {
    transform Small -> Wide = (Small + 1).ProvenTo<u64>();
}
"#;
        let mut d = DiagnosticBag::new();
        let m = parse_module(arith_ovf, &mut d);
        assert!(!d.has_errors(), "{}", d.to_human("arith_ovf.dk"));
        let mut ld = DiagnosticBag::new();
        let dir = lower_to_dir(&m, &mut ld);
        assert!(!ld.has_errors(), "{}", ld.to_human("arith_ovf.dk"));
        let rep = verify_module_with_mode(&m, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            rep.obligations
                .iter()
                .any(|o| o.kind == "migrate_arith_overflow" && o.status == ProofStatus::Failed),
            "unguarded u8 `Small + 1` in transform must fail overflow check:\n{}",
            rep.to_human("arith_ovf.dk")
        );

        // 4. `requires(false)` FAILS closed and NEVER vacuously proves bogus `ensures`!
        let vacuous_req = r#"
namespace Smt.F17VacuousReq;
[Persistent] region OldR[64] { u32 Balance; }
[Persistent] region NewR[64] { u64 Balance; }
migrate region OldR -> NewR
    requires(false)
    ensures(New.Sum(Balance) == Old.Sum(Balance))
{
    transform Balance -> Balance = Balance.ProvenTo<u64>() + 10;
}
"#;
        let mut d = DiagnosticBag::new();
        let m = parse_module(vacuous_req, &mut d);
        assert!(!d.has_errors(), "{}", d.to_human("vacuous_req.dk"));
        let mut ld = DiagnosticBag::new();
        let dir = lower_to_dir(&m, &mut ld);
        assert!(!ld.has_errors(), "{}", ld.to_human("vacuous_req.dk"));
        let rep = verify_module_with_mode(&m, &dir, SolverBackend::Builtin, VerifyMode::Release);
        assert!(
            rep.obligations
                .iter()
                .any(|o| o.kind == "migrate_requires_sat" && o.status == ProofStatus::Failed),
            "requires(false) must fail migrate_requires_sat:\n{}",
            rep.to_human("vacuous_req.dk")
        );
        assert!(
            rep.obligations
                .iter()
                .any(|o| o.kind == "migrate_conservation" && o.status == ProofStatus::Failed),
            "requires(false) must NOT vacuously prove bogus conservation:\n{}",
            rep.to_human("vacuous_req.dk")
        );
    }

    #[test]
    fn p27_method_invalidations_preserve_reads_and_invalidate_reclaim_and_migrate_target() {
        let src = r#"
namespace Smt.P27Methods;

region Accounts[64] {
    u64 Balance;
}

region AccountsV2[64] {
    u64 Balance;
}

void ReadOnlyMethodsPreserveGuard(Accounts a, ProvenId<Accounts> id, u64 amt) {
    if (a[id].Balance < amt) {
        return;
    }
    a.Freeze();
    a.AdvancePhase();
    a.Sync();
    a.Commit();
    a.AdviseCold();
    a[id].Balance -= amt;
}

void ReclaimInvalidatesRegion(Accounts a, ProvenId<Accounts> id, u64 amt) {
    if (a[id].Balance < amt) {
        return;
    }
    a.Reclaim();
    a[id].Balance -= amt;
}

void MigrateToInvalidatesTarget(Accounts src, AccountsV2 dst, ProvenId<Accounts> sid, ProvenId<AccountsV2> did, u64 amt) {
    if (src[sid].Balance < amt) {
        return;
    }
    if (dst[did].Balance < amt) {
        return;
    }
    src.MigrateTo(ref dst);
    src[sid].Balance -= amt;
    dst[did].Balance -= amt;
}
"#;
        let mut parse_diags = DiagnosticBag::new();
        let module = parse_module(src, &mut parse_diags);
        assert!(
            !parse_diags.has_errors(),
            "{}",
            parse_diags.to_human("p27_methods.dk")
        );
        let mut dir_diags = DiagnosticBag::new();
        let dir = lower_to_dir(&module, &mut dir_diags);
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

        let ro_ob = report
            .obligations
            .iter()
            .find(|o| o.subject == "ReadOnlyMethodsPreserveGuard" && o.kind == "underflow_guard")
            .expect("expected underflow_guard in ReadOnlyMethodsPreserveGuard");
        assert_eq!(
            ro_ob.status,
            ProofStatus::Proven,
            "Freeze/AdvancePhase/Sync/Commit/AdviseCold must preserve column guards: {:?}",
            ro_ob.counterexample
        );

        let reclaim_ob = report
            .obligations
            .iter()
            .find(|o| o.subject == "ReclaimInvalidatesRegion" && o.kind == "underflow_guard")
            .expect("expected underflow_guard in ReclaimInvalidatesRegion");
        assert_eq!(
            reclaim_ob.status,
            ProofStatus::Failed,
            "Reclaim must invalidate all region facts"
        );

        let mig_obs: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == "MigrateToInvalidatesTarget" && o.kind == "underflow_guard")
            .collect();
        assert_eq!(mig_obs.len(), 2);
        assert_eq!(
            mig_obs[0].status,
            ProofStatus::Proven,
            "MigrateTo must preserve source region facts"
        );
        assert_eq!(
            mig_obs[1].status,
            ProofStatus::Failed,
            "MigrateTo must invalidate target region facts"
        );
    }
}
