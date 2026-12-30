#![forbid(unsafe_code)]

//! `ProvenOps` harvester, `verify equivalence(RefFn, OptFn)` (`F1`), and
//! SMT-certified `QF_BV` / `QF_LIA` superoptimization & division strength reduction (`U4`, `U5`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use dekker_dir::comptime::{evaluate_expr, ConstValue};
use dekker_dir::proven_ops::{DivStrengthPlan, ProvenOps, ProvenTrapKind, SuperoptRewrite};
use dekker_dir::refinement::{effective_refinement_predicates, unwrap_alias_type_ref};
use dekker_dir::sha256::sha256_hex;
use dekker_dir::{ColumnAccess, DirModule};
use dekker_front::ast::{
    AssignOp, AstArena, BinaryOp, ContractKind, Expr, ExprId, FnBody, FnDecl, InterpPart,
    LambdaBody, Module, ParamMode, Stmt, StmtId, SwitchPattern, TypeRef, UnaryOp,
};
use dekker_front::diag::DiagnosticBag;
use dekker_front::parser::parse_standalone_expr;

use crate::solver::bv_lia::SmtAnswer;
use crate::{
    call_z3_limited, fuel_exhausted_message, interpret_smt2_limited, push_obligation,
    ProofObligation, ProofStatus, SolverCtx, SolverMode, VerifyMode,
};

const MAX_EQUIV_UNROLL: usize = 64;
const MAX_EQUIV_CALL_DEPTH: usize = 16;

// ============================================================================
// Shared Fail-Closed SMT Query Helper
// ============================================================================

struct SolvedQuery {
    answer: SmtAnswer,
    solver_name: String,
    model: Option<BTreeMap<String, String>>,
    detail: Option<String>,
}

fn solve_smt2_query(smt2: &str, solver: SolverCtx<'_>) -> SolvedQuery {
    match solver.mode {
        SolverMode::Z3Missing => {
            return SolvedQuery {
                answer: SmtAnswer::Unknown,
                solver_name: "z3_missing".to_string(),
                model: None,
                detail: Some("`--solver=z3` was requested but z3 is not available".to_string()),
            };
        }
        SolverMode::Z3 => {
            if solver.max_solver_ms == Some(0) {
                return SolvedQuery {
                    answer: SmtAnswer::Unknown,
                    solver_name: "z3_smtlib2".to_string(),
                    model: None,
                    detail: Some(fuel_exhausted_message(0)),
                };
            }
            if let Some((is_unsat, model_str)) = call_z3_limited(solver, smt2) {
                let model = if is_unsat {
                    None
                } else {
                    model_str.as_deref().and_then(|raw| {
                        let parsed = crate::counterexample::parse_z3_get_model(raw);
                        if parsed.is_empty() {
                            None
                        } else {
                            Some(parsed)
                        }
                    })
                };
                return SolvedQuery {
                    answer: if is_unsat {
                        SmtAnswer::Unsat
                    } else {
                        SmtAnswer::Sat
                    },
                    solver_name: "z3_smtlib2".to_string(),
                    model,
                    detail: model_str,
                };
            }
            let detail = match solver.max_solver_ms {
                Some(limit) => fuel_exhausted_message(limit),
                None => "z3 invocation failed".to_string(),
            };
            return SolvedQuery {
                answer: SmtAnswer::Unknown,
                solver_name: "z3_smtlib2".to_string(),
                model: None,
                detail: Some(detail),
            };
        }
        SolverMode::AutoZ3 => {
            if solver.max_solver_ms != Some(0) {
                if let Some((is_unsat, model_str)) = call_z3_limited(solver, smt2) {
                    let model = if is_unsat {
                        None
                    } else {
                        model_str.as_deref().and_then(|raw| {
                            let parsed = crate::counterexample::parse_z3_get_model(raw);
                            if parsed.is_empty() {
                                None
                            } else {
                                Some(parsed)
                            }
                        })
                    };
                    return SolvedQuery {
                        answer: if is_unsat {
                            SmtAnswer::Unsat
                        } else {
                            SmtAnswer::Sat
                        },
                        solver_name: "z3_smtlib2".to_string(),
                        model,
                        detail: model_str,
                    };
                }
            }
            // Auto may fall back to the builtin SMT-LIB checker.
        }
        SolverMode::Builtin => {}
    }

    match interpret_smt2_limited(smt2, solver.max_solver_ms) {
        (_, _, true) => SolvedQuery {
            answer: SmtAnswer::Unknown,
            solver_name: "dekker_smt_builtin".to_string(),
            model: None,
            detail: Some(fuel_exhausted_message(solver.max_solver_ms.unwrap_or(0))),
        },
        (answer, model, false) => SolvedQuery {
            answer,
            solver_name: "dekker_smt_builtin".to_string(),
            model,
            detail: None,
        },
    }
}

fn certify_unsat(smt2: &str, solver: SolverCtx<'_>) -> bool {
    matches!(solve_smt2_query(smt2, solver).answer, SmtAnswer::Unsat)
}

fn sanitize_smt_comment(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ")
}

fn sanitize_smt_ident(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "x".to_string()
    } else {
        out
    }
}

fn parse_int_type_name(name: &str) -> Option<(bool, u8)> {
    match name {
        "u8" | "byte" => Some((false, 8)),
        "u16" => Some((false, 16)),
        "u32" => Some((false, 32)),
        "u64" | "usize" => Some((false, 64)),
        "i8" => Some((true, 8)),
        "i16" => Some((true, 16)),
        "i32" => Some((true, 32)),
        "i64" | "isize" => Some((true, 64)),
        _ => None,
    }
}

fn parse_int_lit_i128(raw: &str) -> Option<i128> {
    let cleaned = raw.trim().replace('_', "");
    let stripped = cleaned
        .trim_end_matches("u8")
        .trim_end_matches("u16")
        .trim_end_matches("u32")
        .trim_end_matches("u64")
        .trim_end_matches("usize")
        .trim_end_matches("i8")
        .trim_end_matches("i16")
        .trim_end_matches("i32")
        .trim_end_matches("i64")
        .trim_end_matches("isize");
    if let Some(hex) = stripped
        .strip_prefix("0x")
        .or_else(|| stripped.strip_prefix("0X"))
    {
        i128::from_str_radix(hex, 16).ok()
    } else if let Some(bin) = stripped
        .strip_prefix("0b")
        .or_else(|| stripped.strip_prefix("0B"))
    {
        i128::from_str_radix(bin, 2).ok()
    } else if let Some(oct) = stripped
        .strip_prefix("0o")
        .or_else(|| stripped.strip_prefix("0O"))
    {
        i128::from_str_radix(oct, 8).ok()
    } else {
        stripped.parse::<i128>().ok()
    }
}

fn bv_const(val: i128, bits: u32) -> String {
    let mask: u128 = if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    };
    let u = (val as u128) & mask;
    if bits.is_multiple_of(4) {
        let digits = (bits / 4) as usize;
        format!("#x{:0width$x}", u, width = digits)
    } else {
        let mut s = String::with_capacity(2 + bits as usize);
        s.push_str("#b");
        for i in (0..bits).rev() {
            s.push(if ((u >> i) & 1) == 1 { '1' } else { '0' });
        }
        s
    }
}

fn trunc_int(val: i128, signed: bool, bits: u32) -> i128 {
    let mask: u128 = if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    };
    let u = (val as u128) & mask;
    if signed && bits > 0 && bits < 128 {
        let sign_bit = 1u128 << (bits - 1);
        if (u & sign_bit) != 0 {
            (u | !mask) as i128
        } else {
            u as i128
        }
    } else {
        u as i128
    }
}

fn parse_bv_model_value(raw: &str, signed: bool, bits: u32) -> Option<i128> {
    let trimmed = raw.trim();
    let u = if let Some(hex) = trimmed.strip_prefix("#x") {
        u128::from_str_radix(hex, 16).ok()?
    } else if let Some(bin) = trimmed.strip_prefix("#b") {
        u128::from_str_radix(bin, 2).ok()?
    } else if let Some(inner) = trimmed
        .strip_prefix("(_ bv")
        .and_then(|s| s.strip_suffix(')'))
    {
        let val_str = inner.split_whitespace().next()?;
        val_str.parse::<u128>().ok()?
    } else {
        return trimmed.parse::<i128>().ok();
    };
    Some(trunc_int(u as i128, signed, bits))
}

// ============================================================================
// Part 1: Fail-Closed `ProvenOps` Harvester (`harvest_proven_ops_and_superopt`)
// ============================================================================

fn vc_kind_to_trap_kind(kind: &str) -> Option<ProvenTrapKind> {
    match kind {
        "overflow_guard" | "underflow_guard" => Some(ProvenTrapKind::ArithOverflow),
        "div_by_zero" => Some(ProvenTrapKind::DivByZero),
        "shift_bounds" => Some(ProvenTrapKind::ShiftBounds),
        "slice_bounds" | "wire_bounds" => Some(ProvenTrapKind::SliceBounds),
        "bit_bounds" => Some(ProvenTrapKind::BitBounds),
        _ => None,
    }
}

/// Harvests fail-closed `ProvenOps` trap elisions and SMT-certified division/superopt
/// rewrites from verified obligations (`P3.5`: `U4`, `U5`, `R036`).
pub(crate) fn harvest_proven_ops_and_superopt(
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    obligations: &[ProofObligation],
    proven_ops: &mut ProvenOps,
) {
    if mode != VerifyMode::Release {
        return;
    }

    // Key: (subject, kind, description, smt2_sha256) -> true iff seen AND every matching
    // obligation is `ProofStatus::Proven`.
    let mut ob_proven: BTreeMap<(String, String, String, String), bool> = BTreeMap::new();
    for ob in obligations {
        let key = (
            ob.subject.clone(),
            ob.kind.clone(),
            ob.description.clone(),
            ob.smt2_sha256.clone(),
        );
        let is_proven = ob.status == ProofStatus::Proven;
        ob_proven
            .entry(key)
            .and_modify(|prev| *prev = *prev && is_proven)
            .or_insert(is_proven);
    }

    // Small per-invocation memo for pure algebraic SMT certificates (`smt2 -> unsat?`).
    let mut cert_cache: BTreeMap<String, bool> = BTreeMap::new();

    for func in &module.functions {
        harvest_function(
            func,
            &func.name,
            None,
            module,
            dir,
            solver,
            &ob_proven,
            &mut cert_cache,
            proven_ops,
        );
    }
    for imp in &module.implements {
        for method in &imp.methods {
            let subject = format!("{}.{}", imp.target_ty, method.name);
            harvest_function(
                method,
                &subject,
                Some(imp.target_ty.as_str()),
                module,
                dir,
                solver,
                &ob_proven,
                &mut cert_cache,
                proven_ops,
            );
        }
    }
}

