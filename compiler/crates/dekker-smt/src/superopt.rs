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

#[allow(clippy::too_many_arguments)]
fn harvest_function(
    func: &FnDecl,
    subject: &str,
    self_ty: Option<&str>,
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    ob_proven: &BTreeMap<(String, String, String, String), bool>,
    cert_cache: &mut BTreeMap<String, bool>,
    proven_ops: &mut ProvenOps,
) {
    let FnBody::Block(stmts) = &func.body else {
        return;
    };
    let Some(cfg) = crate::ssa_cfg::lower_fn_to_ssa_cfg(func, subject, self_ty, module, dir) else {
        return;
    };
    let tier0 = crate::tier0_bounds::analyze_tier0_bounds(&cfg);
    let vcs = crate::wp_vcgen::generate_ssa_wp_vcs(&cfg, &tier0);

    let mut expr_vc_results: BTreeMap<(ExprId, ProvenTrapKind), Vec<bool>> = BTreeMap::new();
    let mut stmt_vc_results: BTreeMap<(StmtId, ProvenTrapKind), Vec<bool>> = BTreeMap::new();
    let mut div_by_zero_vcs: BTreeMap<ExprId, (String, u32)> = BTreeMap::new();

    for vc in &vcs {
        let Some(trap_kind) = vc_kind_to_trap_kind(&vc.kind) else {
            continue;
        };
        let key = (
            vc.subject.clone(),
            vc.kind.clone(),
            format!("SSA WP check `{}`", vc.expr),
            sha256_hex(vc.smt2.as_bytes()),
        );
        let is_proven = ob_proven.get(&key).copied().unwrap_or(false);

        if let Some(eid) = vc.expr_id {
            expr_vc_results
                .entry((eid, trap_kind))
                .or_default()
                .push(is_proven);
            if vc.kind == "div_by_zero" && is_proven {
                let bits = vc.arith_witness_meta.as_ref().map_or(32, |m| m.bits);
                div_by_zero_vcs.insert(eid, (vc.smt2.clone(), bits));
            }
        }
        if let Some(sid) = vc.stmt_id {
            stmt_vc_results
                .entry((sid, trap_kind))
                .or_default()
                .push(is_proven);
        }
    }

    for ((eid, trap_kind), results) in expr_vc_results {
        if !results.is_empty() && results.iter().all(|&ok| ok) {
            let sp = module.arena.expr_span(eid);
            let sp_opt = (sp.end > sp.start).then_some((sp.start, sp.end));
            proven_ops.record_expr_trap(eid, Some(subject), sp_opt, trap_kind);
        }
    }
    for ((sid, trap_kind), results) in stmt_vc_results {
        if !results.is_empty() && results.iter().all(|&ok| ok) {
            let sp = module.arena.stmt_span(sid);
            let sp_opt = (sp.end > sp.start).then_some((sp.start, sp.end));
            proven_ops.record_stmt_trap(sid, Some(subject), sp_opt, trap_kind);
        }
    }

    // Seed lexical local integer types so U4/U5 work identically in `.dk` and `.bck`.
    let mut local_int_types: BTreeMap<String, (bool, u8)> = BTreeMap::new();
    for p in &func.params {
        let base = unwrap_alias_type_ref(&p.ty, &dir.type_aliases);
        if let Some(it) = parse_int_type_name(&base.name) {
            local_int_types.insert(p.name.clone(), it);
        }
    }

    let mut ctx = SuperoptWalkCtx {
        module,
        dir,
        subject,
        solver,
        div_by_zero_vcs: &div_by_zero_vcs,
        cert_cache,
        proven_ops,
        local_int_types,
    };
    ctx.walk_stmts(stmts);
}

// ============================================================================
// Part 3: Self-Certifying Division Strength Reduction (`U5`) & Peephole (`U4`)
// ============================================================================

/// Computes Hacker's Delight (Ch. 10, `magicu`) unsigned 32-bit division magic parameters
/// `(magic, add_indicator, post_shift)` for non-power-of-two `divisor > 1`.
///
/// - When `add_indicator == false`: `q = floor((x * magic) / 2^(32 + post_shift))`.
/// - When `add_indicator == true`: `t = floor((x * magic) / 2^32)`,
///   `q = floor((t + floor((x - t) / 2)) / 2^(post_shift - 1))`.
pub fn compute_u32_div_magic(divisor: u32) -> Option<(u64, bool, u8)> {
    if divisor <= 1 || divisor.is_power_of_two() {
        return None;
    }
    let d = u128::from(divisor);
    let two32: u128 = 1u128 << 32;
    let rem32 = two32 % d;
    let nc = two32 - 1 - rem32;

    for p in 32u32..=64u32 {
        let two_p = 1u128 << p;
        let r = two_p % d;
        // Since `divisor` is not a power of two, `r` is in `1..d`.
        if r == 0 {
            continue;
        }
        let delta = d - r;
        if nc.checked_mul(delta).is_some_and(|lhs| lhs < two_p) {
            let m = (two_p + delta) / d;
            let post_shift = (p - 32) as u8;
            if m < two32 {
                return Some((m as u64, false, post_shift));
            } else if m < (two32 << 1) && post_shift >= 1 {
                return Some(((m - two32) as u64, true, post_shift));
            }
        }
    }
    None
}

/// Builds a pure `QF_LIA` SMT-LIB2 certificate asserting that there exists some
/// `x in [0, 2^32 - 1]` for which the Granlund-Montgomery quotient `q` differs from
/// `floor(x / divisor)` (i.e., `q * divisor > x` or `(q + 1) * divisor <= x`).
///
/// The certificate is `UNSAT` if and only if the magic parameters are exact for all
/// `4,294,967,296` `u32` inputs.
pub fn build_u32_div_magic_lia_smt2(
    divisor: u32,
    magic: u64,
    add_indicator: bool,
    post_shift: u8,
) -> Option<String> {
    if divisor <= 1 || magic >= (1u64 << 32) {
        return None;
    }
    if add_indicator && (post_shift == 0 || post_shift > 32) {
        return None;
    }
    if !add_indicator && post_shift > 32 {
        return None;
    }

    let d = i128::from(divisor);
    let m = i128::from(magic);
    let two32: i128 = 1i128 << 32;
    let max_u32: i128 = two32 - 1;

    let mut smt = String::new();
    let _ = writeln!(
        smt,
        "; Granlund-Montgomery u32 division certificate: d={divisor}, M={magic}, add={add_indicator}, s={post_shift}"
    );
    smt.push_str("(set-logic QF_LIA)\n");
    smt.push_str("(declare-const x Int)\n");
    smt.push_str("(declare-const t Int)\n");
    smt.push_str("(declare-const q Int)\n");
    if add_indicator {
        smt.push_str("(declare-const h Int)\n");
    }
    // Domain: 0 <= x <= 2^32 - 1
    smt.push_str("(assert (<= 0 x))\n");
    let _ = writeln!(smt, "(assert (<= x {max_u32}))");
    // t = floor((x * M) / 2^32)
    let _ = writeln!(smt, "(assert (<= (* {two32} t) (* {m} x)))");
    let _ = writeln!(smt, "(assert (<= (* {m} x) (- (* {two32} (+ t 1)) 1)))");

    if add_indicator {
        // h = floor((x - t) / 2)
        smt.push_str("(assert (<= (* 2 h) (- x t)))\n");
        smt.push_str("(assert (<= (- x t) (+ (* 2 h) 1)))\n");
        // q = floor((t + h) / 2^(post_shift - 1))
        let shift_pow = 1i128 << u32::from(post_shift - 1);
        let _ = writeln!(smt, "(assert (<= (* {shift_pow} q) (+ t h)))");
        let _ = writeln!(smt, "(assert (<= (+ t h) (- (* {shift_pow} (+ q 1)) 1)))");
    } else {
        // q = floor(t / 2^post_shift) == floor((x * M) / 2^(32 + post_shift))
        let shift_pow = 1i128 << u32::from(post_shift);
        let _ = writeln!(smt, "(assert (<= (* {shift_pow} q) t))");
        let _ = writeln!(smt, "(assert (<= t (- (* {shift_pow} (+ q 1)) 1)))");
    }

    // Negated quotient correctness: q * d > x  OR  (q + 1) * d <= x
    let _ = writeln!(smt, "(assert (or (> (* {d} q) x) (<= (* {d} (+ q 1)) x)))");
    smt.push_str("(check-sat)\n");
    Some(smt)
}

/// Self-certifies unsigned 32-bit Granlund-Montgomery division constants using our
/// builtin `QF_LIA` solver. Returns `true` ONLY when `UNSAT` is genuinely proved.
pub fn certify_u32_div_magic_lia(
    divisor: u32,
    magic: u64,
    add_indicator: bool,
    post_shift: u8,
    max_solver_ms: Option<u32>,
) -> bool {
    let Some(smt) = build_u32_div_magic_lia_smt2(divisor, magic, add_indicator, post_shift) else {
        return false;
    };
    let (ans, _, timed_out) = interpret_smt2_limited(&smt, max_solver_ms);
    !timed_out && matches!(ans, SmtAnswer::Unsat)
}

fn certify_cached(
    smt2: &str,
    solver: SolverCtx<'_>,
    cert_cache: &mut BTreeMap<String, bool>,
) -> bool {
    if let Some(&cached) = cert_cache.get(smt2) {
        return cached;
    }
    let ok = certify_unsat(smt2, solver);
    cert_cache.insert(smt2.to_string(), ok);
    ok
}

fn build_unsigned_pow2_div_cert(bits: u8, k: u8, is_rem: bool) -> String {
    let w = u32::from(bits);
    let ku = u32::from(k);
    let ext = ku + 1;
    let w_ext = w + ext;
    let d = 1i128 << ku;
    let mask = d - 1;
    let mut smt = String::new();
    smt.push_str("(set-logic QF_BV)\n");
    let _ = writeln!(smt, "(declare-const x (_ BitVec {w}))");
    let _ = writeln!(smt, "(declare-const q (_ BitVec {w}))");
    let _ = writeln!(
        smt,
        "(assert (= q (bvlshr x {})))",
        bv_const(i128::from(k), w)
    );
    let _ = writeln!(smt, "(declare-const xe (_ BitVec {w_ext}))");
    let _ = writeln!(smt, "(assert (= xe ((_ zero_extend {ext}) x)))");
    let _ = writeln!(smt, "(declare-const qd (_ BitVec {w_ext}))");
    let _ = writeln!(
        smt,
        "(assert (= qd (bvshl ((_ zero_extend {ext}) q) {})))",
        bv_const(i128::from(k), w_ext)
    );
    if is_rem {
        let _ = writeln!(smt, "(declare-const rem (_ BitVec {w}))");
        let _ = writeln!(smt, "(assert (= rem (bvand x {})))", bv_const(mask, w));
        let _ = writeln!(smt, "(declare-const reme (_ BitVec {w_ext}))");
        let _ = writeln!(smt, "(assert (= reme ((_ zero_extend {ext}) rem)))");
        let _ = writeln!(
            smt,
            "(assert (not (and (bvult reme {}) (= xe (bvadd qd reme)))))",
            bv_const(d, w_ext)
        );
    } else {
        let _ = writeln!(
            smt,
            "(assert (not (and (bvuge xe qd) (bvult (bvsub xe qd) {}))))",
            bv_const(d, w_ext)
        );
    }
    smt.push_str("(check-sat)\n");
    smt
}

fn build_signed_nonneg_pow2_div_cert(bits: u8, k: u8) -> String {
    let w = u32::from(bits);
    let ku = u32::from(k);
    let ext = ku + 2;
    let w_ext = w + ext;
    let d = 1i128 << ku;
    let mut smt = String::new();
    smt.push_str("(set-logic QF_BV)\n");
    let _ = writeln!(smt, "(declare-const x (_ BitVec {w}))");
    let _ = writeln!(smt, "(assert (bvsge x {}))", bv_const(0, w));
    let _ = writeln!(smt, "(declare-const q (_ BitVec {w}))");
    let _ = writeln!(
        smt,
        "(assert (= q (bvashr x {})))",
        bv_const(i128::from(k), w)
    );
    let _ = writeln!(smt, "(declare-const r (_ BitVec {w_ext}))");
    let _ = writeln!(
        smt,
        "(assert (= r (bvsub ((_ sign_extend {ext}) x) (bvshl ((_ sign_extend {ext}) q) {}))))",
        bv_const(i128::from(k), w_ext)
    );
    let _ = writeln!(
        smt,
        "(assert (not (and (bvsge r {}) (bvslt r {}))))",
        bv_const(0, w_ext),
        bv_const(d, w_ext)
    );
    smt.push_str("(check-sat)\n");
    smt
}

fn build_signed_branchless_pow2_div_cert(bits: u8, k: u8) -> String {
    let w = u32::from(bits);
    let ku = u32::from(k);
    let ext = ku + 2;
    let w_ext = w + ext;
    let d = 1i128 << ku;
    let sign_shift = i128::from(bits - 1);
    let bias_shift = i128::from(bits - k);
    let mut smt = String::new();
    smt.push_str("(set-logic QF_BV)\n");
    let _ = writeln!(smt, "(declare-const x (_ BitVec {w}))");
    let _ = writeln!(smt, "(declare-const q (_ BitVec {w}))");
    let _ = writeln!(
        smt,
        "(assert (= q (bvashr (bvadd x (bvlshr (bvashr x {}) {})) {})))",
        bv_const(sign_shift, w),
        bv_const(bias_shift, w),
        bv_const(i128::from(k), w)
    );
    let _ = writeln!(smt, "(declare-const xe (_ BitVec {w_ext}))");
    let _ = writeln!(smt, "(assert (= xe ((_ sign_extend {ext}) x)))");
    let _ = writeln!(smt, "(declare-const r (_ BitVec {w_ext}))");
    let _ = writeln!(
        smt,
        "(assert (= r (bvsub xe (bvshl ((_ sign_extend {ext}) q) {}))))",
        bv_const(i128::from(k), w_ext)
    );
    let zero_e = bv_const(0, w_ext);
    let _ = writeln!(
        smt,
        "(assert (not (ite (bvsge xe {zero_e}) (and (bvsge r {zero_e}) (bvslt r {})) (and (bvsgt r {}) (bvsle r {zero_e})))))",
        bv_const(d, w_ext),
        bv_const(-d, w_ext)
    );
    smt.push_str("(check-sat)\n");
    smt
}

fn prove_div_lhs_nonneg(div_vc_smt2: &str, bits: u32, solver: SolverCtx<'_>) -> bool {
    let zero_idx = format!("(_ bv0 {bits})");
    let zero_hex = bv_const(0, bits);
    let prefix = div_vc_smt2
        .strip_suffix(&format!("(assert (= rhs {zero_idx}))\n(check-sat)\n"))
        .or_else(|| {
            div_vc_smt2.strip_suffix(&format!("(assert (= rhs {zero_hex}))\n(check-sat)\n"))
        });
    let Some(prefix) = prefix else {
        return false;
    };
    let query = format!("{prefix}(assert (bvslt lhs {zero_idx}))\n(check-sat)\n");
    certify_unsat(&query, solver)
}

fn build_bitor_from_and_plus_xor_cert(bits: u8, signed: bool, checked_add: bool) -> String {
    let w = u32::from(bits);
    let mut smt = String::new();
    smt.push_str("(set-logic QF_BV)\n");
    let _ = writeln!(smt, "(declare-const a (_ BitVec {w}))");
    let _ = writeln!(smt, "(declare-const b (_ BitVec {w}))");
    let _ = writeln!(smt, "(declare-const x (_ BitVec {w}))");
    let _ = writeln!(smt, "(declare-const y (_ BitVec {w}))");
    smt.push_str("(assert (= x (bvand a b)))\n");
    smt.push_str("(assert (= y (bvxor a b)))\n");
    if checked_add {
        if signed {
            let _ = writeln!(
                smt,
                "(assert (or (distinct (bvadd x y) (bvor a b)) (distinct (bvadd ((_ sign_extend 1) x) ((_ sign_extend 1) y)) ((_ sign_extend 1) (bvadd x y)))))"
            );
        } else {
            smt.push_str("(assert (or (distinct (bvadd x y) (bvor a b)) (bvult (bvadd x y) x)))\n");
        }
    } else {
        smt.push_str("(assert (distinct (bvadd x y) (bvor a b)))\n");
    }
    smt.push_str("(check-sat)\n");
    smt
}

fn build_wrap_add_from_and_plus_or_cert(bits: u8) -> String {
    let w = u32::from(bits);
    let mut smt = String::new();
    smt.push_str("(set-logic QF_BV)\n");
    let _ = writeln!(smt, "(declare-const a (_ BitVec {w}))");
    let _ = writeln!(smt, "(declare-const b (_ BitVec {w}))");
    smt.push_str("(assert (distinct (bvadd (bvand a b) (bvor a b)) (bvadd a b)))\n");
    smt.push_str("(check-sat)\n");
    smt
}

fn build_overflow_free_floor_avg_cert(bits: u8) -> String {
    let w = u32::from(bits);
    let one = bv_const(1, w);
    let one_ext = bv_const(1, w + 1);
    let mut smt = String::new();
    smt.push_str("(set-logic QF_BV)\n");
    let _ = writeln!(smt, "(declare-const a (_ BitVec {w}))");
    let _ = writeln!(smt, "(declare-const b (_ BitVec {w}))");
    let _ = writeln!(smt, "(declare-const avg (_ BitVec {w}))");
    let _ = writeln!(
        smt,
        "(assert (= avg (bvadd (bvlshr (bvxor a b) {one}) (bvand a b))))"
    );
    let _ = writeln!(
        smt,
        "(assert (or (bvult avg (bvand a b)) (distinct ((_ zero_extend 1) avg) (bvlshr (bvadd ((_ zero_extend 1) a) ((_ zero_extend 1) b)) {one_ext}))))"
    );
    smt.push_str("(check-sat)\n");
    smt
}

struct SuperoptWalkCtx<'a> {
    module: &'a Module,
    dir: &'a DirModule,
    subject: &'a str,
    solver: SolverCtx<'a>,
    div_by_zero_vcs: &'a BTreeMap<ExprId, (String, u32)>,
    cert_cache: &'a mut BTreeMap<String, bool>,
    proven_ops: &'a mut ProvenOps,
    local_int_types: BTreeMap<String, (bool, u8)>,
}

impl<'a> SuperoptWalkCtx<'a> {
    fn walk_stmts(&mut self, stmts: &[StmtId]) {
        for &sid in stmts {
            self.walk_stmt(sid);
        }
    }

    fn walk_stmt(&mut self, sid: StmtId) {
        let arena = &self.module.arena;
        match arena.stmt(sid) {
            Stmt::VarDecl { ty, name, init, .. } => {
                self.walk_expr(*init);
                let vname = arena.text.resolve(*name).to_string();
                let inferred = ty
                    .as_ref()
                    .and_then(|t| {
                        let base = unwrap_alias_type_ref(t, &self.dir.type_aliases);
                        parse_int_type_name(&base.name)
                    })
                    .or_else(|| self.infer_expr_int_type(*init));
                if let Some(it) = inferred {
                    self.local_int_types.insert(vname, it);
                }
            }
            Stmt::Assign { target, value, .. } => {
                self.walk_expr(*target);
                self.walk_expr(*value);
            }
            Stmt::ExprStmt(eid) => self.walk_expr(*eid),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                self.walk_expr(*cond);
                let saved = self.local_int_types.clone();
                self.walk_stmts(then_body);
                self.local_int_types = saved.clone();
                self.walk_stmts(else_body);
                self.local_int_types = saved;
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                self.walk_expr(*init);
                let saved = self.local_int_types.clone();
                self.walk_stmts(body);
                self.local_int_types = saved.clone();
                self.walk_stmts(else_body);
                self.local_int_types = saved;
            }
            Stmt::Switch { scrutinee, arms } => {
                self.walk_expr(*scrutinee);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        self.walk_expr(pe);
                    }
                    let saved = self.local_int_types.clone();
                    self.walk_stmts(&arm.body);
                    self.local_int_types = saved;
                }
            }
            Stmt::While { cond, body } => {
                self.walk_expr(*cond);
                let saved = self.local_int_types.clone();
                self.walk_stmts(body);
                self.local_int_types = saved;
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let saved = self.local_int_types.clone();
                if let Some(i) = init {
                    self.walk_stmt(*i);
                }
                if let Some(c) = cond {
                    self.walk_expr(*c);
                }
                self.walk_stmts(body);
                if let Some(s) = step {
                    self.walk_stmt(*s);
                }
                self.local_int_types = saved;
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                self.walk_expr(*start);
                self.walk_expr(*end);
                let saved = self.local_int_types.clone();
                if let Some(it) = self
                    .infer_expr_int_type(*start)
                    .or_else(|| self.infer_expr_int_type(*end))
                {
                    self.local_int_types
                        .insert(arena.text.resolve(*var).to_string(), it);
                }
                self.walk_stmts(body);
                self.local_int_types = saved;
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                let saved = self.local_int_types.clone();
                self.walk_stmts(body);
                self.local_int_types = saved;
            }
            Stmt::Foreach {
                region_expr, body, ..
            } => {
                self.walk_expr(*region_expr);
                let saved = self.local_int_types.clone();
                self.walk_stmts(body);
                self.local_int_types = saved;
            }
            Stmt::Snapshot { region_expr, body } => {
                self.walk_expr(*region_expr);
                let saved = self.local_int_types.clone();
                self.walk_stmts(body);
                self.local_int_types = saved;
            }
            Stmt::Return(Some(e)) => self.walk_expr(*e),
            Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::GhostBlock(_) => {}
        }
    }

    fn walk_expr(&mut self, eid: ExprId) {
        let arena = &self.module.arena;
        match arena.expr(eid) {
            Expr::Grouped(inner)
            | Expr::Unary { rhs: inner, .. }
            | Expr::Try(inner)
            | Expr::Ref(inner)
            | Expr::Move(inner) => {
                self.walk_expr(*inner);
            }
            Expr::Binary { op, lhs, rhs } => {
                self.walk_expr(*lhs);
                self.walk_expr(*rhs);
                self.try_div_strength_reduce(eid, *op, *lhs, *rhs);
                self.try_peephole_superopt(eid, *op, *lhs, *rhs);
            }
            Expr::Call { callee, args } => {
                self.walk_expr(*callee);
                for &a in args {
                    self.walk_expr(a);
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::NumericConversion { receiver: base, .. } => {
                self.walk_expr(*base);
            }
            Expr::BitIndex { base, bit } => {
                self.walk_expr(*base);
                self.walk_expr(*bit);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.walk_expr(*base);
                self.walk_expr(*hi);
                self.walk_expr(*lo);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, fe) in fields {
                    self.walk_expr(fe);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.walk_expr(*scrutinee);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        self.walk_expr(pe);
                    }
                    self.walk_expr(arm.value);
                }
            }
            Expr::IsPattern { scrutinee, .. } => self.walk_expr(*scrutinee),
            Expr::Query { source, stages } => {
                self.walk_expr(*source);
                for st in stages {
                    if let Some(r) = st.rhs_region {
                        self.walk_expr(r);
                    }
                    self.walk_expr(st.lambda_body);
                }
            }
            Expr::Lambda { body, .. } => match body {
                LambdaBody::Expr(e) => self.walk_expr(*e),
                LambdaBody::Block(stmts) => {
                    let saved = self.local_int_types.clone();
                    self.walk_stmts(stmts);
                    self.local_int_types = saved;
                }
            },
            Expr::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        self.walk_expr(*e);
                    }
                }
            }
            Expr::OkVal(Some(e)) | Expr::ErrVal(e) => self.walk_expr(*e),
            Expr::OkVal(None)
            | Expr::IntLit(_)
            | Expr::FloatLit(_)
            | Expr::StrLit(_)
            | Expr::CharLit(_, _)
            | Expr::BoolLit(_)
            | Expr::NoneLit
            | Expr::Ident(_)
            | Expr::GenericInst { .. }
            | Expr::OutVar(_) => {}
        }
    }

    fn infer_expr_int_type(&self, eid: ExprId) -> Option<(bool, u8)> {
        if let Some(tr) = self.dir.expr_types.get(&eid) {
            let base = unwrap_alias_type_ref(tr, &self.dir.type_aliases);
            if let Some(it) = parse_int_type_name(&base.name) {
                return Some(it);
            }
        }
        let arena = &self.module.arena;
        match arena.expr(eid) {
            Expr::Grouped(inner) => self.infer_expr_int_type(*inner),
            Expr::Ident(sym) => {
                let name = arena.text.resolve(*sym);
                self.local_int_types.get(name).copied()
            }
            Expr::Unary {
                op: UnaryOp::Neg,
                rhs,
            } => self.infer_expr_int_type(*rhs),
            Expr::Binary { op, lhs, rhs } => {
                if matches!(
                    op,
                    BinaryOp::Eq
                        | BinaryOp::Ne
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge
                        | BinaryOp::And
                        | BinaryOp::Or
                        | BinaryOp::Implies
                ) {
                    return None;
                }
                self.infer_expr_int_type(*lhs)
                    .or_else(|| self.infer_expr_int_type(*rhs))
            }
            Expr::NumericConversion { target, .. } => {
                parse_int_type_name(arena.text.resolve(*target))
            }
            _ => None,
        }
    }

    fn eval_const_int(&self, eid: ExprId) -> Option<i128> {
        if let Ok(ConstValue::Int(v)) = evaluate_expr(self.module, eid, &self.dir.const_values) {
            return Some(v);
        }
        let arena = &self.module.arena;
        match arena.expr(eid) {
            Expr::Grouped(inner) => self.eval_const_int(*inner),
            Expr::IntLit(raw) => parse_int_lit_i128(raw),
            Expr::Unary {
                op: UnaryOp::Neg,
                rhs,
            } => self.eval_const_int(*rhs)?.checked_neg(),
            _ => None,
        }
    }

    fn try_div_strength_reduce(&mut self, eid: ExprId, op: BinaryOp, lhs: ExprId, rhs: ExprId) {
        if !matches!(op, BinaryOp::Div | BinaryOp::Rem) {
            return;
        }
        let Some((signed, bits)) = self
            .infer_expr_int_type(eid)
            .or_else(|| self.infer_expr_int_type(lhs))
        else {
            return;
        };
        let Some(d) = self.eval_const_int(rhs) else {
            return;
        };
        if d <= 0 {
            return;
        }
        let sp = self.module.arena.expr_span(eid);
        let sp_opt = (sp.end > sp.start).then_some((sp.start, sp.end));

        // Fail closed: required trap(s) at this site must already be proven in `proven_ops`.
        if !self.proven_ops.has_expr_trap(
            eid,
            Some(self.subject),
            sp_opt,
            ProvenTrapKind::DivByZero,
        ) {
            return;
        }
        if signed
            && !self.proven_ops.has_expr_trap(
                eid,
                Some(self.subject),
                sp_opt,
                ProvenTrapKind::ArithOverflow,
            )
        {
            return;
        }

        let Ok(d_u64) = u64::try_from(d) else {
            return;
        };
        let max_domain: u128 = if signed {
            (1u128 << (u32::from(bits) - 1)) - 1
        } else {
            (1u128 << u32::from(bits)) - 1
        };
        if u128::from(d_u64) > max_domain {
            return;
        }

        let plan = if !signed && d_u64.is_power_of_two() {
            let k = d_u64.trailing_zeros() as u8;
            if k >= bits {
                return;
            }
            let cert = build_unsigned_pow2_div_cert(bits, k, op == BinaryOp::Rem);
            if !certify_cached(&cert, self.solver, self.cert_cache) {
                return;
            }
            DivStrengthPlan::UnsignedShift { k }
        } else if signed && op == BinaryOp::Div && d_u64.is_power_of_two() {
            let k = d_u64.trailing_zeros() as u8;
            if k >= bits - 1 {
                return;
            }
            let lhs_nonneg = self
                .div_by_zero_vcs
                .get(&eid)
                .is_some_and(|(vc_smt2, vc_bits)| {
                    prove_div_lhs_nonneg(vc_smt2, *vc_bits, self.solver)
                });
            if lhs_nonneg {
                let cert = build_signed_nonneg_pow2_div_cert(bits, k);
                if certify_cached(&cert, self.solver, self.cert_cache) {
                    DivStrengthPlan::SignedNonNegShift { k }
                } else {
                    return;
                }
            } else if k >= 1 {
                let cert = build_signed_branchless_pow2_div_cert(bits, k);
                if certify_cached(&cert, self.solver, self.cert_cache) {
                    DivStrengthPlan::SignedPow2Branchless { k, bits }
                } else {
                    return;
                }
            } else {
                return;
            }
        } else if !signed
            && op == BinaryOp::Div
            && bits <= 32
            && d_u64 > 1
            && !d_u64.is_power_of_two()
        {
            let Ok(d_u32) = u32::try_from(d_u64) else {
                return;
            };
            let Some((magic, add_indicator, post_shift)) = compute_u32_div_magic(d_u32) else {
                return;
            };
            let Some(cert) = build_u32_div_magic_lia_smt2(d_u32, magic, add_indicator, post_shift)
            else {
                return;
            };
            if !certify_cached(&cert, self.solver, self.cert_cache) {
                return;
            }
            DivStrengthPlan::UnsignedMagicMulU32 {
                divisor: d_u32,
                magic,
                add_indicator,
                post_shift,
            }
        } else {
            return;
        };

        self.proven_ops.div_plans.insert(eid, plan.clone());
        if let Some(sp_pair) = sp_opt {
            self.proven_ops
                .span_div_plans
                .insert((self.subject.to_string(), sp_pair), plan);
        }
    }

    fn try_peephole_superopt(&mut self, eid: ExprId, op: BinaryOp, lhs: ExprId, rhs: ExprId) {
        if !matches!(op, BinaryOp::Add | BinaryOp::AddWrap) {
            return;
        }
        let Some((signed, bits)) = self
            .infer_expr_int_type(eid)
            .or_else(|| self.infer_expr_int_type(lhs))
            .or_else(|| self.infer_expr_int_type(rhs))
        else {
            return;
        };
        let arena = &self.module.arena;
        let sp = arena.expr_span(eid);
        let sp_opt = (sp.end > sp.start).then_some((sp.start, sp.end));

        // Pattern 1: `(a & b) + (a ^ b)` or `(a & b) +% (a ^ b)` -> `a | b`.
        if let Some((a, b)) =
            match_commutative_pair_ops(arena, lhs, rhs, BinaryOp::BitAnd, BinaryOp::BitXor)
        {
            if is_pure_side_effect_free(arena, a) && is_pure_side_effect_free(arena, b) {
                let checked = op == BinaryOp::Add;
                let cert = build_bitor_from_and_plus_xor_cert(bits, signed, checked);
                if certify_cached(&cert, self.solver, self.cert_cache) {
                    self.proven_ops
                        .superopt_rewrites
                        .insert(eid, SuperoptRewrite::BitOrFromAndPlusXor { lhs: a, rhs: b });
                    if checked {
                        self.proven_ops.record_expr_trap(
                            eid,
                            Some(self.subject),
                            sp_opt,
                            ProvenTrapKind::ArithOverflow,
                        );
                    }
                    return;
                }
            }
        }

        // Pattern 2: `(a & b) +% (a | b)` -> `a +% b` (wrapping addition only!).
        if op == BinaryOp::AddWrap {
            if let Some((a, b)) =
                match_commutative_pair_ops(arena, lhs, rhs, BinaryOp::BitAnd, BinaryOp::BitOr)
            {
                if is_pure_side_effect_free(arena, a) && is_pure_side_effect_free(arena, b) {
                    let cert = build_wrap_add_from_and_plus_or_cert(bits);
                    if certify_cached(&cert, self.solver, self.cert_cache) {
                        self.proven_ops.superopt_rewrites.insert(
                            eid,
                            SuperoptRewrite::WrapAddFromAndPlusOr { lhs: a, rhs: b },
                        );
                        return;
                    }
                }
            }
        }

        // Pattern 3: `((a ^ b) >> 1) + (a & b)` (unsigned) -> overflow-free floor average.
        if !signed {
            if let Some((a, b)) = self.match_floor_avg_pair(lhs, rhs) {
                if is_pure_side_effect_free(arena, a) && is_pure_side_effect_free(arena, b) {
                    let cert = build_overflow_free_floor_avg_cert(bits);
                    if certify_cached(&cert, self.solver, self.cert_cache) {
                        self.proven_ops.superopt_rewrites.insert(
                            eid,
                            SuperoptRewrite::OverflowFreeFloorAvg { lhs: a, rhs: b },
                        );
                        self.proven_ops.record_expr_trap(
                            eid,
                            Some(self.subject),
                            sp_opt,
                            ProvenTrapKind::ArithOverflow,
                        );
                    }
                }
            }
        }
    }

    fn match_floor_avg_pair(&self, lhs: ExprId, rhs: ExprId) -> Option<(ExprId, ExprId)> {
        self.match_floor_avg_ordered(lhs, rhs)
            .or_else(|| self.match_floor_avg_ordered(rhs, lhs))
    }

    fn match_floor_avg_ordered(
        &self,
        shr_side: ExprId,
        and_side: ExprId,
    ) -> Option<(ExprId, ExprId)> {
        let arena = &self.module.arena;
        let Expr::Binary {
            op: BinaryOp::Shr,
            lhs: xor_expr,
            rhs: shift_amt,
        } = arena.expr(unwrap_grouped(arena, shr_side))
        else {
            return None;
        };
        if self.eval_const_int(*shift_amt) != Some(1) {
            return None;
        }
        let Expr::Binary {
            op: BinaryOp::BitXor,
            lhs: a1,
            rhs: b1,
        } = arena.expr(unwrap_grouped(arena, *xor_expr))
        else {
            return None;
        };
        let Expr::Binary {
            op: BinaryOp::BitAnd,
            lhs: a2,
            rhs: b2,
        } = arena.expr(unwrap_grouped(arena, and_side))
        else {
            return None;
        };
        if same_unordered_pair(arena, *a1, *b1, *a2, *b2) {
            Some((unwrap_grouped(arena, *a1), unwrap_grouped(arena, *b1)))
        } else {
            None
        }
    }
}

fn unwrap_grouped(arena: &AstArena, mut eid: ExprId) -> ExprId {
    while let Expr::Grouped(inner) = arena.expr(eid) {
        eid = *inner;
    }
    eid
}

fn match_commutative_pair_ops(
    arena: &AstArena,
    lhs: ExprId,
    rhs: ExprId,
    op_a: BinaryOp,
    op_b: BinaryOp,
) -> Option<(ExprId, ExprId)> {
    match_ordered_pair_ops(arena, lhs, rhs, op_a, op_b)
        .or_else(|| match_ordered_pair_ops(arena, rhs, lhs, op_a, op_b))
}

fn match_ordered_pair_ops(
    arena: &AstArena,
    first: ExprId,
    second: ExprId,
    op_a: BinaryOp,
    op_b: BinaryOp,
) -> Option<(ExprId, ExprId)> {
    let Expr::Binary {
        op: f_op,
        lhs: a1,
        rhs: b1,
    } = arena.expr(unwrap_grouped(arena, first))
    else {
        return None;
    };
    let Expr::Binary {
        op: s_op,
        lhs: a2,
        rhs: b2,
    } = arena.expr(unwrap_grouped(arena, second))
    else {
        return None;
    };
    if *f_op == op_a && *s_op == op_b && same_unordered_pair(arena, *a1, *b1, *a2, *b2) {
        Some((unwrap_grouped(arena, *a1), unwrap_grouped(arena, *b1)))
    } else {
        None
    }
}

fn same_unordered_pair(arena: &AstArena, a1: ExprId, b1: ExprId, a2: ExprId, b2: ExprId) -> bool {
    (exprs_structurally_equal(arena, a1, a2) && exprs_structurally_equal(arena, b1, b2))
        || (exprs_structurally_equal(arena, a1, b2) && exprs_structurally_equal(arena, b1, a2))
}

fn exprs_structurally_equal(arena: &AstArena, a: ExprId, b: ExprId) -> bool {
    let a = unwrap_grouped(arena, a);
    let b = unwrap_grouped(arena, b);
    if a == b {
        return true;
    }
    match (arena.expr(a), arena.expr(b)) {
        (Expr::Ident(s1), Expr::Ident(s2)) => arena.text.resolve(*s1) == arena.text.resolve(*s2),
        (Expr::IntLit(l1), Expr::IntLit(l2)) => {
            parse_int_lit_i128(l1).is_some() && parse_int_lit_i128(l1) == parse_int_lit_i128(l2)
        }
        (Expr::BoolLit(x), Expr::BoolLit(y)) => x == y,
        (
            Expr::Field {
                base: b1,
                field: f1,
            },
            Expr::Field {
                base: b2,
                field: f2,
            },
        ) => {
            arena.text.resolve(*f1) == arena.text.resolve(*f2)
                && exprs_structurally_equal(arena, *b1, *b2)
        }
        (Expr::Unary { op: o1, rhs: r1 }, Expr::Unary { op: o2, rhs: r2 }) => {
            o1 == o2 && exprs_structurally_equal(arena, *r1, *r2)
        }
        (
            Expr::Binary {
                op: o1,
                lhs: l1,
                rhs: r1,
            },
            Expr::Binary {
                op: o2,
                lhs: l2,
                rhs: r2,
            },
        ) => {
            o1 == o2
                && exprs_structurally_equal(arena, *l1, *l2)
                && exprs_structurally_equal(arena, *r1, *r2)
        }
        (Expr::BitIndex { base: b1, bit: k1 }, Expr::BitIndex { base: b2, bit: k2 }) => {
            exprs_structurally_equal(arena, *b1, *b2) && exprs_structurally_equal(arena, *k1, *k2)
        }
        (
            Expr::BitSlice {
                base: b1,
                hi: h1,
                lo: l1,
            },
            Expr::BitSlice {
                base: b2,
                hi: h2,
                lo: l2,
            },
        ) => {
            exprs_structurally_equal(arena, *b1, *b2)
                && exprs_structurally_equal(arena, *h1, *h2)
                && exprs_structurally_equal(arena, *l1, *l2)
        }
        _ => false,
    }
}

fn is_pure_side_effect_free(arena: &AstArena, eid: ExprId) -> bool {
    match arena.expr(unwrap_grouped(arena, eid)) {
        Expr::Ident(_) | Expr::IntLit(_) | Expr::BoolLit(_) => true,
        Expr::Field { base, .. } => is_pure_side_effect_free(arena, *base),
        Expr::Unary { rhs, .. } => is_pure_side_effect_free(arena, *rhs),
        Expr::Binary { lhs, rhs, .. } => {
            is_pure_side_effect_free(arena, *lhs) && is_pure_side_effect_free(arena, *rhs)
        }
        Expr::BitIndex { base, bit } => {
            is_pure_side_effect_free(arena, *base) && is_pure_side_effect_free(arena, *bit)
        }
        Expr::BitSlice { base, hi, lo } => {
            is_pure_side_effect_free(arena, *base)
                && is_pure_side_effect_free(arena, *hi)
                && is_pure_side_effect_free(arena, *lo)
        }
        _ => false,
    }
}

// ============================================================================
// Part 2: `verify equivalence(RefFn, OptFn)` (`F1`) — `.dk` & `.bck`
// ============================================================================

/// Verifies `.bck` `verify "..." { check equivalence(ref_fn, opt_fn) }` blocks.
pub(crate) fn verify_bck_equivalence_blocks(
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let arena = &module.arena;
    for ver in &module.verifies {
        for &sid in &ver.body {
            if !arena.check_stmts.contains(&sid) {
                continue;
            }
            let Stmt::ExprStmt(eid) = arena.stmt(sid) else {
                continue;
            };
            let inner_eid = match arena.expr(*eid) {
                Expr::Call { callee, args }
                    if args.len() == 1
                        && matches!(
                            arena.expr(*callee),
                            Expr::Ident(sym) if arena.text.resolve(*sym) == "Assert"
                        ) =>
                {
                    args[0]
                }
                _ => *eid,
            };
            let Expr::Call { callee, args } = arena.expr(inner_eid) else {
                continue;
            };
            let Expr::Ident(callee_sym) = arena.expr(*callee) else {
                continue;
            };
            if arena.text.resolve(*callee_sym) != "equivalence" {
                continue;
            }
            if args.len() != 2 {
                push_equiv_failure(
                    obligations,
                    ver.name.clone(),
                    &ver.name,
                    format!(
                        "`check equivalence(ref_fn, opt_fn)` requires exactly 2 arguments, found {}",
                        args.len()
                    ),
                );
                continue;
            }
            match (arena.expr(args[0]), arena.expr(args[1])) {
                (Expr::Ident(a_sym), Expr::Ident(b_sym)) => {
                    let arg_str = format!(
                        "{}, {}",
                        arena.text.resolve(*a_sym),
                        arena.text.resolve(*b_sym)
                    );
                    verify_equivalence_claim(&ver.name, &arg_str, module, dir, solver, obligations);
                }
                _ => {
                    push_equiv_failure(
                        obligations,
                        ver.name.clone(),
                        &ver.name,
                        "`check equivalence(ref_fn, opt_fn)` arguments must be function identifiers"
                            .to_string(),
                    );
                }
            }
        }
    }
}

/// Verifies a `.dk` `claim` `verify equivalence(RefFn, OptFn);` clause (and shared `.bck` target).
pub(crate) fn verify_equivalence_claim(
    description: &str,
    args: &str,
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) {
    let parts: Vec<&str> = args
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() != 2 {
        push_equiv_failure(
            obligations,
            args.trim().to_string(),
            description,
            format!(
                "`verify equivalence(RefFn, OptFn)` requires exactly 2 function names, got `{}`",
                args.trim()
            ),
        );
        return;
    }
    let ref_name = parts[0];
    let opt_name = parts[1];
    let subject = format!("{ref_name}=={opt_name}");

    let Some(ref_fn) = module.functions.iter().find(|f| f.name == ref_name) else {
        push_equiv_failure(
            obligations,
            subject,
            description,
            format!("reference function `{ref_name}` not found in module"),
        );
        return;
    };
    let Some(opt_fn) = module.functions.iter().find(|f| f.name == opt_name) else {
        push_equiv_failure(
            obligations,
            subject,
            description,
            format!("optimized function `{opt_name}` not found in module"),
        );
        return;
    };

    if matches!(ref_fn.body, FnBody::Todo) || matches!(opt_fn.body, FnBody::Todo) {
        let smt2 = format!(
            "; Dekker Equivalence Claim: {}\n; verify equivalence({}, {})\n; unimplemented `todo;` body\n(set-logic QF_BV)\n",
            sanitize_smt_comment(description),
            sanitize_smt_comment(ref_name),
            sanitize_smt_comment(opt_name)
        );
        push_obligation(
            obligations,
            subject,
            "equivalence_claim".to_string(),
            description.to_string(),
            smt2,
            ProofStatus::Unimplemented,
            "dekker_smt_builtin".to_string(),
            None,
        );
        return;
    }

    // 1. Validate signature, capability purity, recursion freedom, and region effect compatibility.
    if let Err(reason) = validate_equiv_signatures_and_effects(ref_fn, opt_fn, module, dir) {
        push_equiv_failure(obligations, subject, description, reason);
        return;
    }

    // 2. Symbolically encode both functions over shared bit-precise QF_BV inputs.
    match build_equivalence_smt2(description, ref_fn, opt_fn, module, dir) {
        Ok(built) => {
            let solved = solve_smt2_query(&built.smt2, solver);
            match solved.answer {
                SmtAnswer::Unsat => {
                    push_obligation(
                        obligations,
                        subject,
                        "equivalence_claim".to_string(),
                        description.to_string(),
                        built.smt2,
                        ProofStatus::Proven,
                        solved.solver_name,
                        None,
                    );
                }
                SmtAnswer::Sat => {
                    let cex = format_equiv_counterexample(
                        ref_name,
                        opt_name,
                        &built,
                        solved.model.as_ref(),
                        solved.detail.as_deref(),
                    );
                    push_obligation(
                        obligations,
                        subject,
                        "equivalence_claim".to_string(),
                        description.to_string(),
                        built.smt2,
                        ProofStatus::Failed,
                        solved.solver_name,
                        Some(cex),
                    );
                }
                SmtAnswer::Unknown => {
                    let msg = solved.detail.unwrap_or_else(|| {
                        format!(
                            "SMT solver returned unknown for equivalence `{ref_name}` vs `{opt_name}`"
                        )
                    });
                    push_obligation(
                        obligations,
                        subject,
                        "equivalence_claim".to_string(),
                        description.to_string(),
                        built.smt2,
                        ProofStatus::Failed,
                        solved.solver_name,
                        Some(msg),
                    );
                }
            }
        }
        Err(EquivEncodeErr::Todo(msg)) => {
            let smt2 = format!(
                "; Dekker Equivalence Claim: {}\n; {}\n(set-logic QF_BV)\n",
                sanitize_smt_comment(description),
                sanitize_smt_comment(&msg)
            );
            push_obligation(
                obligations,
                subject,
                "equivalence_claim".to_string(),
                description.to_string(),
                smt2,
                ProofStatus::Unimplemented,
                "dekker_smt_builtin".to_string(),
                None,
            );
        }
        Err(EquivEncodeErr::Unsupported(msg)) => {
            let smt2 = format!(
                "; Dekker Equivalence Claim: {}\n; unsupported construct: {}\n(set-logic QF_BV)\n",
                sanitize_smt_comment(description),
                sanitize_smt_comment(&msg)
            );
            push_obligation(
                obligations,
                subject,
                "equivalence_claim".to_string(),
                description.to_string(),
                smt2,
                ProofStatus::Unimplemented,
                "dekker_smt_builtin".to_string(),
                Some(msg),
            );
        }
        Err(EquivEncodeErr::Failed(msg)) => {
            push_equiv_failure(obligations, subject, description, msg);
        }
    }
}

fn push_equiv_failure(
    obligations: &mut Vec<ProofObligation>,
    subject: String,
    description: &str,
    reason: String,
) {
    let smt2 = format!(
        "; Dekker Equivalence Claim: {}\n; failed precheck: {}\n(set-logic QF_BV)\n(declare-const equiv_ok Bool)\n(assert (= equiv_ok false))\n(assert (not equiv_ok))\n(check-sat)\n",
        sanitize_smt_comment(description),
        sanitize_smt_comment(&reason)
    );
    push_obligation(
        obligations,
        subject,
        "equivalence_claim".to_string(),
        description.to_string(),
        smt2,
        ProofStatus::Failed,
        "dekker_smt_builtin".to_string(),
        Some(reason),
    );
}

fn normalize_type_name_for_equiv(name: &str) -> &str {
    match name {
        "byte" => "u8",
        "void" => "unit",
        other => other,
    }
}

fn types_match_for_equiv(a: &TypeRef, b: &TypeRef, dir: &DirModule) -> bool {
    let ua = unwrap_alias_type_ref(a, &dir.type_aliases);
    let ub = unwrap_alias_type_ref(b, &dir.type_aliases);
    normalize_type_name_for_equiv(&ua.name) == normalize_type_name_for_equiv(&ub.name)
        && ua.unit == ub.unit
        && ua.optional == ub.optional
        && match (&ua.error_ty, &ub.error_ty) {
            (None, None) => true,
            (Some(ea), Some(eb)) => types_match_for_equiv(ea, eb, dir),
            _ => false,
        }
}

fn fn_has_ambient_caps(func: &FnDecl, module: &Module, dir: &DirModule) -> bool {
    if let Some(&idx) = dir.fn_index.get(&func.name) {
        if !dir.functions[idx].capabilities.is_empty() {
            return true;
        }
    }
    if let Some(meta) = module.arena.bck_fn_meta.get(&func.name) {
        if !meta.using_caps.is_empty() {
            return true;
        }
    }
    func.attrs.iter().any(|a| {
        matches!(
            a.name.as_str(),
            "Capability" | "Uses" | "Cap" | "RequiresCap"
        )
    })
}

fn fn_has_recursion(root: &str, module: &Module) -> bool {
    let mut visiting = BTreeSet::new();
    let mut visited = BTreeSet::new();
    check_fn_cycle(root, module, &mut visiting, &mut visited)
}

fn check_fn_cycle(
    fname: &str,
    module: &Module,
    visiting: &mut BTreeSet<String>,
    visited: &mut BTreeSet<String>,
) -> bool {
    if !visiting.insert(fname.to_string()) {
        return true;
    }
    if visited.contains(fname) {
        visiting.remove(fname);
        return false;
    }
    if let Some(f) = module.functions.iter().find(|f| f.name == fname) {
        if let FnBody::Block(stmts) = &f.body {
            let mut callees = BTreeSet::new();
            collect_direct_callees_stmts(stmts, &module.arena, &mut callees);
            for c in callees {
                if module.functions.iter().any(|mf| mf.name == c)
                    && check_fn_cycle(&c, module, visiting, visited)
                {
                    return true;
                }
            }
        }
    }
    visiting.remove(fname);
    visited.insert(fname.to_string());
    false
}

fn collect_direct_callees_stmts(stmts: &[StmtId], arena: &AstArena, out: &mut BTreeSet<String>) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => collect_direct_callees_expr(*init, arena, out),
            Stmt::Assign { target, value, .. } => {
                collect_direct_callees_expr(*target, arena, out);
                collect_direct_callees_expr(*value, arena, out);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                collect_direct_callees_expr(*e, arena, out)
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_direct_callees_expr(*cond, arena, out);
                collect_direct_callees_stmts(then_body, arena, out);
                collect_direct_callees_stmts(else_body, arena, out);
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                collect_direct_callees_expr(*init, arena, out);
                collect_direct_callees_stmts(body, arena, out);
                collect_direct_callees_stmts(else_body, arena, out);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_direct_callees_expr(*scrutinee, arena, out);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        collect_direct_callees_expr(pe, arena, out);
                    }
                    collect_direct_callees_stmts(&arm.body, arena, out);
                }
            }
            Stmt::While { cond, body } => {
                collect_direct_callees_expr(*cond, arena, out);
                collect_direct_callees_stmts(body, arena, out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    collect_direct_callees_stmts(&[*i], arena, out);
                }
                if let Some(c) = cond {
                    collect_direct_callees_expr(*c, arena, out);
                }
                if let Some(s) = step {
                    collect_direct_callees_stmts(&[*s], arena, out);
                }
                collect_direct_callees_stmts(body, arena, out);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                collect_direct_callees_expr(*start, arena, out);
                collect_direct_callees_expr(*end, arena, out);
                collect_direct_callees_stmts(body, arena, out);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::GhostBlock(body) => {
                collect_direct_callees_stmts(body, arena, out)
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                collect_direct_callees_expr(*region_expr, arena, out);
                collect_direct_callees_stmts(body, arena, out);
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn collect_direct_callees_expr(eid: ExprId, arena: &AstArena, out: &mut BTreeSet<String>) {
    match arena.expr(eid) {
        Expr::Call { callee, args } => {
            if let Expr::Ident(sym) = arena.expr(*callee) {
                out.insert(arena.text.resolve(*sym).to_string());
            } else {
                collect_direct_callees_expr(*callee, arena, out);
            }
            for &a in args {
                collect_direct_callees_expr(a, arena, out);
            }
        }
        Expr::Grouped(e)
        | Expr::Unary { rhs: e, .. }
        | Expr::Field { base: e, .. }
        | Expr::OptionalField { base: e, .. }
        | Expr::NumericConversion { receiver: e, .. }
        | Expr::Try(e)
        | Expr::Ref(e)
        | Expr::Move(e)
        | Expr::IsPattern { scrutinee: e, .. }
        | Expr::OkVal(Some(e))
        | Expr::ErrVal(e) => collect_direct_callees_expr(*e, arena, out),
        Expr::Binary { lhs, rhs, .. } => {
            collect_direct_callees_expr(*lhs, arena, out);
            collect_direct_callees_expr(*rhs, arena, out);
        }
        Expr::BitIndex { base, bit } => {
            collect_direct_callees_expr(*base, arena, out);
            collect_direct_callees_expr(*bit, arena, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_direct_callees_expr(*base, arena, out);
            collect_direct_callees_expr(*hi, arena, out);
            collect_direct_callees_expr(*lo, arena, out);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, fe) in fields {
                collect_direct_callees_expr(fe, arena, out);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_direct_callees_expr(*scrutinee, arena, out);
            for arm in arms {
                if let SwitchPattern::Expr(pe) = arm.pattern {
                    collect_direct_callees_expr(pe, arena, out);
                }
                collect_direct_callees_expr(arm.value, arena, out);
            }
        }
        Expr::Query { source, stages } => {
            collect_direct_callees_expr(*source, arena, out);
            for st in stages {
                if let Some(r) = st.rhs_region {
                    collect_direct_callees_expr(r, arena, out);
                }
                collect_direct_callees_expr(st.lambda_body, arena, out);
            }
        }
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(e) => collect_direct_callees_expr(*e, arena, out),
            LambdaBody::Block(stmts) => collect_direct_callees_stmts(stmts, arena, out),
        },
        Expr::InterpStr(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    collect_direct_callees_expr(*e, arena, out);
                }
            }
        }
        _ => {}
    }
}

fn validate_equiv_signatures_and_effects(
    ref_fn: &FnDecl,
    opt_fn: &FnDecl,
    module: &Module,
    dir: &DirModule,
) -> Result<(), String> {
    if ref_fn.params.len() != opt_fn.params.len() {
        return Err(format!(
            "parameter arity mismatch: `{}` has {} parameter(s), `{}` has {}",
            ref_fn.name,
            ref_fn.params.len(),
            opt_fn.name,
            opt_fn.params.len()
        ));
    }
    for (idx, (rp, op)) in ref_fn.params.iter().zip(&opt_fn.params).enumerate() {
        if !types_match_for_equiv(&rp.ty, &op.ty, dir) {
            return Err(format!(
                "parameter #{idx} type mismatch: `{}` has `{}`, `{}` has `{}`",
                ref_fn.name,
                rp.ty.format_dekker(),
                opt_fn.name,
                op.ty.format_dekker()
            ));
        }
        let norm_mode = |m: ParamMode| match m {
            ParamMode::Default | ParamMode::In => ParamMode::In,
            other => other,
        };
        if norm_mode(rp.mode) != norm_mode(op.mode) {
            return Err(format!(
                "parameter #{idx} mode mismatch between `{}` and `{}`",
                ref_fn.name, opt_fn.name
            ));
        }
    }
    if !types_match_for_equiv(&ref_fn.ret_ty, &opt_fn.ret_ty, dir) {
        return Err(format!(
            "return type mismatch: `{}` returns `{}`, `{}` returns `{}`",
            ref_fn.name,
            ref_fn.ret_ty.format_dekker(),
            opt_fn.name,
            opt_fn.ret_ty.format_dekker()
        ));
    }
    if fn_has_ambient_caps(ref_fn, module, dir) || fn_has_ambient_caps(opt_fn, module, dir) {
        return Err(format!(
            "equivalence verification requires zero ambient capabilities for `{}` and `{}`",
            ref_fn.name, opt_fn.name
        ));
    }
    if fn_has_recursion(&ref_fn.name, module) || fn_has_recursion(&opt_fn.name, module) {
        return Err(format!(
            "recursive functions are not permitted in `verify equivalence({}, {})`",
            ref_fn.name, opt_fn.name
        ));
    }

    // Region effect compatibility: S+ == 0, S- == 0, identical written columns.
    let mut ref_writes: BTreeSet<(String, String)> = BTreeSet::new();
    let mut opt_writes: BTreeSet<(String, String)> = BTreeSet::new();
    if let Some(&r_idx) = dir.fn_index.get(&ref_fn.name) {
        for eff in &dir.functions[r_idx].inferred_effects {
            if eff.access.is_structural() {
                return Err(format!(
                    "reference function `{}` performs structural mutation (`Spawn`/`Destroy`) on `{}`",
                    ref_fn.name, eff.region
                ));
            }
            if eff.access == ColumnAccess::Write {
                ref_writes.insert((eff.region.clone(), eff.column.clone()));
            }
        }
    }
    if let Some(&o_idx) = dir.fn_index.get(&opt_fn.name) {
        for eff in &dir.functions[o_idx].inferred_effects {
            if eff.access.is_structural() {
                return Err(format!(
                    "optimized function `{}` performs structural mutation (`Spawn`/`Destroy`) on `{}`",
                    opt_fn.name, eff.region
                ));
            }
            if eff.access == ColumnAccess::Write {
                opt_writes.insert((eff.region.clone(), eff.column.clone()));
            }
        }
    }
    if ref_writes != opt_writes {
        return Err(format!(
            "region write-effect mismatch: `{}` writes {:?}, `{}` writes {:?}",
            ref_fn.name, ref_writes, opt_fn.name, opt_writes
        ));
    }
    Ok(())
}

// ----------------------------------------------------------------------------
// Symbolic Bit-Precise `QF_BV` Execution Engine
// ----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum EquivTy {
    Int { signed: bool, bits: u32 },
    Bool,
    Unit,
    Region(String),
    Id(String),
}

impl EquivTy {
    fn from_type_ref(ty: &TypeRef, dir: &DirModule) -> Option<Self> {
        let base = unwrap_alias_type_ref(ty, &dir.type_aliases);
        if base.optional || base.error_ty.is_some() {
            return None;
        }
        if let Some((signed, bits)) = parse_int_type_name(&base.name) {
            return Some(Self::Int {
                signed,
                bits: u32::from(bits),
            });
        }
        match base.name.as_str() {
            "bool" => Some(Self::Bool),
            "void" | "unit" => Some(Self::Unit),
            "Id" | "ProvenId" => {
                let reg = base.unit.as_deref()?.trim().to_string();
                Some(Self::Id(reg))
            }
            other if dir.region_index.contains_key(other) => Some(Self::Region(other.to_string())),
            _ => None,
        }
    }

    fn smt_sort(&self) -> Option<String> {
        match self {
            Self::Int { bits, .. } => Some(format!("(_ BitVec {bits})")),
            Self::Bool => Some("Bool".to_string()),
            Self::Id(_) => Some("(_ BitVec 32)".to_string()),
            Self::Unit | Self::Region(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SymVal {
    Bv {
        smt: String,
        signed: bool,
        bits: u32,
        const_val: Option<i128>,
    },
    IntLit(i128),
    Bool {
        smt: String,
        const_val: Option<bool>,
    },
    Unit,
    Region(usize),
    Id {
        smt: String,
        region: String,
    },
}

impl SymVal {
    fn bv_const(val: i128, signed: bool, bits: u32) -> Self {
        let norm = trunc_int(val, signed, bits);
        Self::Bv {
            smt: bv_const(norm, bits),
            signed,
            bits,
            const_val: Some(norm),
        }
    }

    fn bool_const(b: bool) -> Self {
        Self::Bool {
            smt: if b { "true" } else { "false" }.to_string(),
            const_val: Some(b),
        }
    }

    fn equiv_ty(&self) -> Option<EquivTy> {
        match self {
            Self::Bv { signed, bits, .. } => Some(EquivTy::Int {
                signed: *signed,
                bits: *bits,
            }),
            Self::Bool { .. } => Some(EquivTy::Bool),
            Self::Unit => Some(EquivTy::Unit),
            Self::Id { region, .. } => Some(EquivTy::Id(region.clone())),
            Self::IntLit(_) | Self::Region(_) => None,
        }
    }

    fn smt_expr(&self) -> Option<&str> {
        match self {
            Self::Bv { smt, .. } | Self::Bool { smt, .. } | Self::Id { smt, .. } => {
                Some(smt.as_str())
            }
            Self::IntLit(_) | Self::Unit | Self::Region(_) => None,
        }
    }
}

enum EquivEncodeErr {
    Todo(String),
    Unsupported(String),
    Failed(String),
}

type ColValMap = BTreeMap<(usize, String), SymVal>;

struct EvalFnResult {
    ret_val: Option<SymVal>,
    final_cols: ColValMap,
    final_out_params: BTreeMap<usize, SymVal>,
    trapped: String,
    trapped_const: Option<bool>,
}

fn default_sym_val(ty: &EquivTy) -> Result<SymVal, EquivEncodeErr> {
    match ty {
        EquivTy::Int { signed, bits } => Ok(SymVal::bv_const(0, *signed, *bits)),
        EquivTy::Bool => Ok(SymVal::bool_const(false)),
        EquivTy::Unit => Ok(SymVal::Unit),
        EquivTy::Id(reg) => Ok(SymVal::Id {
            smt: bv_const(0, 32),
            region: reg.clone(),
        }),
        EquivTy::Region(_) => Err(EquivEncodeErr::Unsupported(
            "cannot synthesize default region value".to_string(),
        )),
    }
}

struct EquivBuilt {
    smt2: String,
    input_vars: Vec<(String, String, EquivTy)>, // (display_name, smt_name, ty)
    ret_ty: EquivTy,
    written_cols: Vec<(String, String, String, EquivTy)>, // (label, ref_smt, opt_smt, ty)
    out_params: Vec<(String, String, String, EquivTy)>,   // (label, ref_smt, opt_smt, ty)
}

#[derive(Clone)]
struct SymState {
    locals: BTreeMap<String, SymVal>,
    col_vals: BTreeMap<(usize, String), SymVal>,
    cursors: BTreeMap<String, usize>,
    returned: String,
    returned_const: Option<bool>,
    ret_val: Option<SymVal>,
    ret_cols: BTreeMap<(usize, String), SymVal>,
    ret_locals: BTreeMap<String, SymVal>,
    broken: String,
    broken_const: Option<bool>,
    continued: String,
    continued_const: Option<bool>,
    trapped: String,
    trapped_const: Option<bool>,
}

impl SymState {
    fn new() -> Self {
        Self {
            locals: BTreeMap::new(),
            col_vals: BTreeMap::new(),
            cursors: BTreeMap::new(),
            returned: "false".to_string(),
            returned_const: Some(false),
            ret_val: None,
            ret_cols: BTreeMap::new(),
            ret_locals: BTreeMap::new(),
            broken: "false".to_string(),
            broken_const: Some(false),
            continued: "false".to_string(),
            continued_const: Some(false),
            trapped: "false".to_string(),
            trapped_const: Some(false),
        }
    }

    fn is_definitely_inactive(&self) -> bool {
        self.returned_const == Some(true)
            || self.broken_const == Some(true)
            || self.continued_const == Some(true)
            || self.trapped_const == Some(true)
    }

    fn is_definitely_active(&self) -> bool {
        self.returned_const == Some(false)
            && self.broken_const == Some(false)
            && self.continued_const == Some(false)
            && self.trapped_const == Some(false)
    }
}

struct EquivEncoder<'a> {
    module: &'a Module,
    dir: &'a DirModule,
    decls: Vec<String>,
    asserts: Vec<String>,
    next_tmp: usize,
    param_regions: BTreeMap<usize, String>,
    /// Shared initial column constants: `(region_param_idx, col_name) -> SymVal`.
    init_cols: BTreeMap<(usize, String), SymVal>,
    /// Single-row handle soundness tracker per region param: `region_param_idx -> handle_smt`.
    region_handles: BTreeMap<usize, String>,
    /// Shared `TryGet` success predicate per region param.
    tryget_ok_vars: BTreeMap<usize, String>,
}

impl<'a> EquivEncoder<'a> {
    fn new(module: &'a Module, dir: &'a DirModule) -> Self {
        Self {
            module,
            dir,
            decls: Vec::new(),
            asserts: Vec::new(),
            next_tmp: 0,
            param_regions: BTreeMap::new(),
            init_cols: BTreeMap::new(),
            region_handles: BTreeMap::new(),
            tryget_ok_vars: BTreeMap::new(),
        }
    }

    fn declare(&mut self, name: &str, sort: &str) {
        self.decls.push(format!("(declare-const {name} {sort})"));
    }

    fn assert_eq(&mut self, name: &str, rhs: &str) {
        self.asserts.push(format!("(assert (= {name} {rhs}))"));
    }

    fn bind_bv(
        &mut self,
        expr: String,
        signed: bool,
        bits: u32,
        const_val: Option<i128>,
    ) -> SymVal {
        if let Some(c) = const_val {
            return SymVal::bv_const(c, signed, bits);
        }
        if !expr.starts_with('(') {
            return SymVal::Bv {
                smt: expr,
                signed,
                bits,
                const_val: None,
            };
        }
        let id = self.next_tmp;
        self.next_tmp += 1;
        let name = format!("t_{id}");
        self.declare(&name, &format!("(_ BitVec {bits})"));
        self.assert_eq(&name, &expr);
        SymVal::Bv {
            smt: name,
            signed,
            bits,
            const_val: None,
        }
    }

    fn bind_bool(&mut self, expr: String, const_val: Option<bool>) -> SymVal {
        if let Some(b) = const_val {
            return SymVal::bool_const(b);
        }
        if !expr.starts_with('(') {
            return SymVal::Bool {
                smt: expr,
                const_val: None,
            };
        }
        let id = self.next_tmp;
        self.next_tmp += 1;
        let name = format!("b_{id}");
        self.declare(&name, "Bool");
        self.assert_eq(&name, &expr);
        SymVal::Bool {
            smt: name,
            const_val: None,
        }
    }

    fn mk_not(&mut self, a: &str, a_const: Option<bool>) -> (String, Option<bool>) {
        if let Some(b) = a_const {
            return (if !b { "true" } else { "false" }.to_string(), Some(!b));
        }
        let v = self.bind_bool(format!("(not {a})"), None);
        match v {
            SymVal::Bool { smt, const_val } => (smt, const_val),
            _ => unreachable!(),
        }
    }

    fn mk_and(
        &mut self,
        a: &str,
        ac: Option<bool>,
        b: &str,
        bc: Option<bool>,
    ) -> (String, Option<bool>) {
        if ac == Some(false) || bc == Some(false) {
            return ("false".to_string(), Some(false));
        }
        if ac == Some(true) {
            return (b.to_string(), bc);
        }
        if bc == Some(true) {
            return (a.to_string(), ac);
        }
        if a == b {
            return (a.to_string(), ac);
        }
        let v = self.bind_bool(format!("(and {a} {b})"), None);
        match v {
            SymVal::Bool { smt, const_val } => (smt, const_val),
            _ => unreachable!(),
        }
    }

    fn mk_or(
        &mut self,
        a: &str,
        ac: Option<bool>,
        b: &str,
        bc: Option<bool>,
    ) -> (String, Option<bool>) {
        if ac == Some(true) || bc == Some(true) {
            return ("true".to_string(), Some(true));
        }
        if ac == Some(false) {
            return (b.to_string(), bc);
        }
        if bc == Some(false) {
            return (a.to_string(), ac);
        }
        if a == b {
            return (a.to_string(), ac);
        }
        let v = self.bind_bool(format!("(or {a} {b})"), None);
        match v {
            SymVal::Bool { smt, const_val } => (smt, const_val),
            _ => unreachable!(),
        }
    }

    fn mk_ite_bool(
        &mut self,
        cond: &str,
        cc: Option<bool>,
        t: &str,
        tc: Option<bool>,
        e: &str,
        ec: Option<bool>,
    ) -> (String, Option<bool>) {
        if cc == Some(true) {
            return (t.to_string(), tc);
        }
        if cc == Some(false) {
            return (e.to_string(), ec);
        }
        if t == e {
            return (t.to_string(), tc);
        }
        let v = self.bind_bool(format!("(ite {cond} {t} {e})"), None);
        match v {
            SymVal::Bool { smt, const_val } => (smt, const_val),
            _ => unreachable!(),
        }
    }

    fn mk_ite_val(
        &mut self,
        cond: &str,
        cc: Option<bool>,
        t: &SymVal,
        e: &SymVal,
    ) -> Result<SymVal, EquivEncodeErr> {
        if cc == Some(true) {
            return Ok(t.clone());
        }
        if cc == Some(false) {
            return Ok(e.clone());
        }
        if t == e {
            return Ok(t.clone());
        }
        match (t, e) {
            (
                SymVal::Bv {
                    smt: ts,
                    signed: s1,
                    bits: b1,
                    ..
                },
                SymVal::Bv {
                    smt: es,
                    signed: s2,
                    bits: b2,
                    ..
                },
            ) if s1 == s2 && b1 == b2 => {
                Ok(self.bind_bv(format!("(ite {cond} {ts} {es})"), *s1, *b1, None))
            }
            (SymVal::Bv { signed, bits, .. }, SymVal::IntLit(c)) => {
                let ec = self.coerce_to_int(SymVal::IntLit(*c), *signed, *bits)?;
                self.mk_ite_val(cond, cc, t, &ec)
            }
            (SymVal::IntLit(c), SymVal::Bv { signed, bits, .. }) => {
                let tc = self.coerce_to_int(SymVal::IntLit(*c), *signed, *bits)?;
                self.mk_ite_val(cond, cc, &tc, e)
            }
            (SymVal::Bool { smt: ts, .. }, SymVal::Bool { smt: es, .. }) => {
                Ok(self.bind_bool(format!("(ite {cond} {ts} {es})"), None))
            }
            (SymVal::Unit, SymVal::Unit) => Ok(SymVal::Unit),
            (SymVal::Region(r1), SymVal::Region(r2)) if r1 == r2 => Ok(SymVal::Region(*r1)),
            (
                SymVal::Id {
                    smt: s1,
                    region: r1,
                },
                SymVal::Id {
                    smt: s2,
                    region: r2,
                },
            ) if r1 == r2 => {
                let id = self.next_tmp;
                self.next_tmp += 1;
                let name = format!("t_{id}");
                self.declare(&name, "(_ BitVec 32)");
                self.assert_eq(&name, &format!("(ite {cond} {s1} {s2})"));
                Ok(SymVal::Id {
                    smt: name,
                    region: r1.clone(),
                })
            }
            _ => Err(EquivEncodeErr::Unsupported(
                "incompatible symbolic values across branch merge".to_string(),
            )),
        }
    }

    fn active_cond(&mut self, st: &SymState) -> (String, Option<bool>) {
        let (not_ret, nrc) = self.mk_not(&st.returned, st.returned_const);
        let (not_brk, nbc) = self.mk_not(&st.broken, st.broken_const);
        let (not_cnt, ncc) = self.mk_not(&st.continued, st.continued_const);
        let (a1, c1) = self.mk_and(&not_ret, nrc, &not_brk, nbc);
        self.mk_and(&a1, c1, &not_cnt, ncc)
    }

    fn record_trap(&mut self, state: &mut SymState, trap_cond: &str, trap_const: Option<bool>) {
        if trap_const == Some(false) || state.is_definitely_inactive() {
            return;
        }
        let (act, ac) = self.active_cond(state);
        let (fired, fc) = self.mk_and(&act, ac, trap_cond, trap_const);
        let (new_t, ntc) = self.mk_or(&state.trapped, state.trapped_const, &fired, fc);
        state.trapped = new_t;
        state.trapped_const = ntc;
    }

    fn coerce_to_int(
        &mut self,
        val: SymVal,
        signed: bool,
        bits: u32,
    ) -> Result<SymVal, EquivEncodeErr> {
        match val {
            SymVal::IntLit(c) => Ok(SymVal::bv_const(c, signed, bits)),
            SymVal::Bv {
                smt,
                signed: src_s,
                bits: src_b,
                const_val,
            } => {
                if src_b == bits {
                    Ok(SymVal::Bv {
                        smt,
                        signed,
                        bits,
                        const_val: const_val.map(|c| trunc_int(c, signed, bits)),
                    })
                } else if src_b < bits {
                    let diff = bits - src_b;
                    let ext = if src_s {
                        format!("((_ sign_extend {diff}) {smt})")
                    } else {
                        format!("((_ zero_extend {diff}) {smt})")
                    };
                    let cv = const_val.map(|c| trunc_int(c, signed, bits));
                    Ok(self.bind_bv(ext, signed, bits, cv))
                } else {
                    let ext = format!("((_ extract {} 0) {smt})", bits - 1);
                    let cv = const_val.map(|c| trunc_int(c, signed, bits));
                    Ok(self.bind_bv(ext, signed, bits, cv))
                }
            }
            _ => Err(EquivEncodeErr::Unsupported(
                "expected integer value in equivalence encoding".to_string(),
            )),
        }
    }

    fn coerce_to_ty(&mut self, val: SymVal, target: &EquivTy) -> Result<SymVal, EquivEncodeErr> {
        match target {
            EquivTy::Int { signed, bits } => self.coerce_to_int(val, *signed, *bits),
            EquivTy::Bool => match val {
                SymVal::Bool { .. } => Ok(val),
                _ => Err(EquivEncodeErr::Unsupported(
                    "expected bool value in equivalence encoding".to_string(),
                )),
            },
            EquivTy::Unit => Ok(SymVal::Unit),
            EquivTy::Id(_) => match val {
                SymVal::Id { .. } => Ok(val),
                _ => Err(EquivEncodeErr::Unsupported(
                    "expected region handle `Id` in equivalence encoding".to_string(),
                )),
            },
            EquivTy::Region(_) => match val {
                SymVal::Region(_) => Ok(val),
                _ => Err(EquivEncodeErr::Unsupported(
                    "expected region parameter in equivalence encoding".to_string(),
                )),
            },
        }
    }

    fn get_or_init_col(
        &mut self,
        reg_idx: usize,
        col_name: &str,
    ) -> Result<SymVal, EquivEncodeErr> {
        let key = (reg_idx, col_name.to_string());
        if let Some(v) = self.init_cols.get(&key) {
            return Ok(v.clone());
        }
        let reg_name = self.param_regions.get(&reg_idx).ok_or_else(|| {
            EquivEncodeErr::Unsupported(format!("unknown region parameter #{reg_idx}"))
        })?;
        let &r_idx =
            self.dir.region_index.get(reg_name).ok_or_else(|| {
                EquivEncodeErr::Unsupported(format!("unknown region `{reg_name}`"))
            })?;
        let col = self.dir.regions[r_idx]
            .columns
            .iter()
            .find(|c| c.name == col_name)
            .ok_or_else(|| {
                EquivEncodeErr::Unsupported(format!(
                    "unknown column `{col_name}` on region `{reg_name}`"
                ))
            })?;
        let cty = EquivTy::from_type_ref(&col.ty, self.dir).ok_or_else(|| {
            EquivEncodeErr::Unsupported(format!(
                "unsupported column type `{}` on `{reg_name}.{col_name}`",
                col.ty.format_dekker()
            ))
        })?;
        let smt_name = format!("reg_{reg_idx}_{}_0", sanitize_smt_ident(col_name));
        let val = match cty {
            EquivTy::Int { signed, bits } => {
                self.declare(&smt_name, &format!("(_ BitVec {bits})"));
                SymVal::Bv {
                    smt: smt_name,
                    signed,
                    bits,
                    const_val: None,
                }
            }
            EquivTy::Bool => {
                self.declare(&smt_name, "Bool");
                SymVal::Bool {
                    smt: smt_name,
                    const_val: None,
                }
            }
            EquivTy::Id(target_reg) => {
                self.declare(&smt_name, "(_ BitVec 32)");
                SymVal::Id {
                    smt: smt_name,
                    region: target_reg,
                }
            }
            _ => {
                return Err(EquivEncodeErr::Unsupported(format!(
                    "unsupported column `{reg_name}.{col_name}` in equivalence check"
                )));
            }
        };
        self.init_cols.insert(key, val.clone());
        Ok(val)
    }

    fn read_col(
        &mut self,
        state: &SymState,
        reg_idx: usize,
        col_name: &str,
    ) -> Result<SymVal, EquivEncodeErr> {
        let key = (reg_idx, col_name.to_string());
        if let Some(v) = state.col_vals.get(&key) {
            return Ok(v.clone());
        }
        self.get_or_init_col(reg_idx, col_name)
    }

    fn eval_requires_for_fn(
        &mut self,
        func: &FnDecl,
        param_vals: &[SymVal],
    ) -> Result<(String, Option<bool>), EquivEncodeErr> {
        let mut st = SymState::new();
        for (p, v) in func.params.iter().zip(param_vals.iter()) {
            st.locals.insert(p.name.clone(), v.clone());
        }
        let mut acc = ("true".to_string(), Some(true));

        // 1. Parameter refinement predicates (`u32 where self < 100`, `NonZeroU32`, etc.)
        for (p, v) in func.params.iter().zip(param_vals.iter()) {
            for pred_src in effective_refinement_predicates(&p.ty, &self.dir.type_aliases) {
                let mut diags = DiagnosticBag::new();
                let Some((tmp_arena, peid)) = parse_standalone_expr(&pred_src, &mut diags) else {
                    return Err(EquivEncodeErr::Unsupported(format!(
                        "could not parse refinement predicate `{pred_src}`"
                    )));
                };
                if diags.has_errors() {
                    return Err(EquivEncodeErr::Unsupported(format!(
                        "invalid refinement predicate `{pred_src}`"
                    )));
                }
                let mut ref_st = st.clone();
                ref_st.locals.insert("self".to_string(), v.clone());
                let pval =
                    self.eval_expr_in_arena(peid, &tmp_arena, &mut ref_st, &BTreeSet::new(), 0)?;
                let SymVal::Bool { smt, const_val } = pval else {
                    return Err(EquivEncodeErr::Unsupported(format!(
                        "non-boolean refinement predicate `{pred_src}`"
                    )));
                };
                acc = self.mk_and(&acc.0, acc.1, &smt, const_val);
            }
        }

        // 2. Explicit `requires(...)` clauses
        let call_stack = BTreeSet::from([func.name.clone()]);
        for c in &func.contracts {
            if c.kind != ContractKind::Requires {
                continue;
            }
            let Some(eid) = c.expr else {
                return Err(EquivEncodeErr::Unsupported(format!(
                    "unparsed requires clause `{}`",
                    c.expr_text
                )));
            };
            let pval = self.eval_expr_in_arena(eid, &self.module.arena, &mut st, &call_stack, 0)?;
            let SymVal::Bool { smt, const_val } = pval else {
                return Err(EquivEncodeErr::Unsupported(format!(
                    "non-boolean requires clause `{}`",
                    c.expr_text
                )));
            };
            acc = self.mk_and(&acc.0, acc.1, &smt, const_val);
        }
        Ok(acc)
    }

    fn eval_fn_body(
        &mut self,
        func: &FnDecl,
        param_vals: &[SymVal],
        ret_ty: &EquivTy,
        initial_cols: &ColValMap,
        call_stack: &BTreeSet<String>,
        depth: usize,
    ) -> Result<EvalFnResult, EquivEncodeErr> {
        if depth > MAX_EQUIV_CALL_DEPTH {
            return Err(EquivEncodeErr::Unsupported(
                "call nesting depth exceeded 16 in equivalence check".to_string(),
            ));
        }
        let FnBody::Block(stmts) = &func.body else {
            return Err(EquivEncodeErr::Todo(format!(
                "function `{}` has `todo;` body",
                func.name
            )));
        };
        let mut state = SymState::new();
        state.col_vals = initial_cols.clone();
        state.ret_cols = initial_cols.clone();
        for (p, v) in func.params.iter().zip(param_vals.iter()) {
            state.locals.insert(p.name.clone(), v.clone());
            if matches!(p.mode, ParamMode::Ref | ParamMode::Out) && v.smt_expr().is_some() {
                state.ret_locals.insert(p.name.clone(), v.clone());
            }
        }
        self.exec_stmts(stmts, &mut state, ret_ty, call_stack, depth)?;

        // Finalize written columns: `ite(returned, ret_cols[k], col_vals[k])`.
        let mut final_cols = BTreeMap::new();
        let all_keys: BTreeSet<(usize, String)> = state
            .col_vals
            .keys()
            .chain(state.ret_cols.keys())
            .cloned()
            .collect();
        for k in all_keys {
            let init_v = match initial_cols.get(&k) {
                Some(v) => v.clone(),
                None => self.get_or_init_col(k.0, &k.1)?,
            };
            let ret_v = state
                .ret_cols
                .get(&k)
                .cloned()
                .unwrap_or_else(|| init_v.clone());
            let fall_v = state.col_vals.get(&k).cloned().unwrap_or(init_v);
            let merged = self.mk_ite_val(&state.returned, state.returned_const, &ret_v, &fall_v)?;
            final_cols.insert(k, merged);
        }

        // Finalize mutated `ref`/`out` non-region parameters: `ite(returned, ret_locals[p], locals[p])`.
        let mut final_out_params = BTreeMap::new();
        for (idx, p) in func.params.iter().enumerate() {
            if matches!(p.mode, ParamMode::Ref | ParamMode::Out) {
                if let Some(ret_v) = state.ret_locals.get(&p.name).cloned() {
                    let fall_v = state
                        .locals
                        .get(&p.name)
                        .cloned()
                        .unwrap_or_else(|| ret_v.clone());
                    let merged =
                        self.mk_ite_val(&state.returned, state.returned_const, &ret_v, &fall_v)?;
                    final_out_params.insert(idx, merged);
                }
            }
        }

        if *ret_ty == EquivTy::Unit {
            return Ok(EvalFnResult {
                ret_val: None,
                final_cols,
                final_out_params,
                trapped: state.trapped,
                trapped_const: state.trapped_const,
            });
        }
        if state.ret_val.is_none() {
            if state.trapped_const == Some(true) {
                return Ok(EvalFnResult {
                    ret_val: Some(default_sym_val(ret_ty)?),
                    final_cols,
                    final_out_params,
                    trapped: state.trapped,
                    trapped_const: state.trapped_const,
                });
            }
            if state.returned_const != Some(true) {
                return Err(EquivEncodeErr::Unsupported(format!(
                    "non-void function `{}` may fall off end without returning a value",
                    func.name
                )));
            }
        }
        let out = state
            .ret_val
            .map(|v| self.coerce_to_ty(v, ret_ty))
            .transpose()?;
        Ok(EvalFnResult {
            ret_val: out,
            final_cols,
            final_out_params,
            trapped: state.trapped,
            trapped_const: state.trapped_const,
        })
    }

    fn exec_stmts(
        &mut self,
        stmts: &[StmtId],
        state: &mut SymState,
        ret_ty: &EquivTy,
        call_stack: &BTreeSet<String>,
        depth: usize,
    ) -> Result<(), EquivEncodeErr> {
        for &sid in stmts {
            if state.is_definitely_inactive() {
                break;
            }
            self.exec_stmt(sid, state, ret_ty, call_stack, depth)?;
        }
        Ok(())
    }

    fn exec_stmt(
        &mut self,
        sid: StmtId,
        state: &mut SymState,
        ret_ty: &EquivTy,
        call_stack: &BTreeSet<String>,
        depth: usize,
    ) -> Result<(), EquivEncodeErr> {
        let arena = &self.module.arena;
        let stmt = arena.stmt(sid).clone();
        match stmt {
            Stmt::VarDecl { ty, name, init, .. } => {
                let vname = arena.text.resolve(name).to_string();
                let mut val = self.eval_expr_in_arena(init, arena, state, call_stack, depth)?;
                let target_ty = ty
                    .as_ref()
                    .and_then(|t| EquivTy::from_type_ref(t, self.dir))
                    .or_else(|| {
                        self.dir
                            .expr_types
                            .get(&init)
                            .and_then(|t| EquivTy::from_type_ref(t, self.dir))
                    });
                if let Some(tty) = target_ty {
                    val = self.coerce_to_ty(val, &tty)?;
                }
                if state.is_definitely_active() {
                    state.locals.insert(vname, val);
                } else {
                    let (act, ac) = self.active_cond(state);
                    let merged = if let Some(prev) = state.locals.get(&vname).cloned() {
                        self.mk_ite_val(&act, ac, &val, &prev)?
                    } else {
                        val
                    };
                    state.locals.insert(vname, merged);
                }
            }
            Stmt::Assign { target, op, value } => {
                let rhs = self.eval_expr_in_arena(value, arena, state, call_stack, depth)?;
                let (act, ac) = self.active_cond(state);
                match arena.expr(unwrap_grouped(arena, target)).clone() {
                    Expr::Ident(sym) => {
                        let vname = arena.text.resolve(sym).to_string();
                        let cur = state.locals.get(&vname).cloned().ok_or_else(|| {
                            EquivEncodeErr::Unsupported(format!(
                                "assignment to unknown local `{vname}`"
                            ))
                        })?;
                        let next = self.apply_assign_op(cur.clone(), op, rhs, state)?;
                        let final_v = self.mk_ite_val(&act, ac, &next, &cur)?;
                        state.locals.insert(vname, final_v);
                    }
                    Expr::Field { base, field } => {
                        let Expr::Ident(base_sym) = arena.expr(unwrap_grouped(arena, base)) else {
                            return Err(EquivEncodeErr::Unsupported(
                                "complex field assignment target in equivalence check".to_string(),
                            ));
                        };
                        let cursor_name = arena.text.resolve(*base_sym);
                        let Some(&reg_idx) = state.cursors.get(cursor_name) else {
                            return Err(EquivEncodeErr::Unsupported(format!(
                                "field assignment on non-cursor `{cursor_name}`"
                            )));
                        };
                        let col_name = arena.text.resolve(field).to_string();
                        let cur = self.read_col(state, reg_idx, &col_name)?;
                        let next = self.apply_assign_op(cur.clone(), op, rhs, state)?;
                        let final_v = self.mk_ite_val(&act, ac, &next, &cur)?;
                        state.col_vals.insert((reg_idx, col_name), final_v);
                    }
                    _ => {
                        return Err(EquivEncodeErr::Unsupported(
                            "unsupported assignment target in equivalence check".to_string(),
                        ));
                    }
                }
            }
            Stmt::ExprStmt(eid) => {
                let _ = self.eval_expr_in_arena(eid, arena, state, call_stack, depth)?;
            }
            Stmt::Return(val_opt) => {
                let val = match val_opt {
                    Some(eid) => {
                        let raw = self.eval_expr_in_arena(eid, arena, state, call_stack, depth)?;
                        Some(self.coerce_to_ty(raw, ret_ty)?)
                    }
                    None => None,
                };
                let (act, ac) = self.active_cond(state);
                if let Some(v) = val {
                    state.ret_val = match state.ret_val.take() {
                        None => Some(v),
                        Some(prev) => Some(self.mk_ite_val(&act, ac, &v, &prev)?),
                    };
                }
                let col_keys: Vec<(usize, String)> = state
                    .col_vals
                    .keys()
                    .chain(state.ret_cols.keys())
                    .cloned()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                for k in col_keys {
                    let init_v = self.get_or_init_col(k.0, &k.1)?;
                    let cur_v = state
                        .col_vals
                        .get(&k)
                        .cloned()
                        .unwrap_or_else(|| init_v.clone());
                    let prev_ret = state.ret_cols.get(&k).cloned().unwrap_or(init_v);
                    let merged = self.mk_ite_val(&act, ac, &cur_v, &prev_ret)?;
                    state.ret_cols.insert(k, merged);
                }
                let out_local_keys: Vec<String> = state.ret_locals.keys().cloned().collect();
                for k in out_local_keys {
                    if let (Some(cur_v), Some(prev_ret)) = (
                        state.locals.get(&k).cloned(),
                        state.ret_locals.get(&k).cloned(),
                    ) {
                        let merged = self.mk_ite_val(&act, ac, &cur_v, &prev_ret)?;
                        state.ret_locals.insert(k, merged);
                    }
                }
                let (new_ret, nrc) = self.mk_or(&state.returned, state.returned_const, &act, ac);
                state.returned = new_ret;
                state.returned_const = nrc;
            }
            Stmt::Break => {
                let (act, ac) = self.active_cond(state);
                let (nb, nbc) = self.mk_or(&state.broken, state.broken_const, &act, ac);
                state.broken = nb;
                state.broken_const = nbc;
            }
            Stmt::Continue => {
                let (act, ac) = self.active_cond(state);
                let (nc, ncc) = self.mk_or(&state.continued, state.continued_const, &act, ac);
                state.continued = nc;
                state.continued_const = ncc;
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if self.module.arena.comptime_if_stmts.contains(&sid) {
                    let take_then = self
                        .dir
                        .comptime_branches
                        .get(&sid)
                        .copied()
                        .unwrap_or(true);
                    if take_then {
                        self.exec_stmts(&then_body, state, ret_ty, call_stack, depth)?;
                    } else {
                        self.exec_stmts(&else_body, state, ret_ty, call_stack, depth)?;
                    }
                    return Ok(());
                }
                let cval = self.eval_expr_in_arena(cond, arena, state, call_stack, depth)?;
                let SymVal::Bool {
                    smt: c_smt,
                    const_val: c_const,
                } = cval
                else {
                    return Err(EquivEncodeErr::Unsupported(
                        "non-boolean `if` condition in equivalence check".to_string(),
                    ));
                };
                if c_const == Some(true) {
                    let outer_keys: BTreeSet<String> = state.locals.keys().cloned().collect();
                    self.exec_stmts(&then_body, state, ret_ty, call_stack, depth)?;
                    state.locals.retain(|k, _| outer_keys.contains(k));
                    return Ok(());
                }
                if c_const == Some(false) {
                    let outer_keys: BTreeSet<String> = state.locals.keys().cloned().collect();
                    self.exec_stmts(&else_body, state, ret_ty, call_stack, depth)?;
                    state.locals.retain(|k, _| outer_keys.contains(k));
                    return Ok(());
                }
                let outer_keys: BTreeSet<String> = state.locals.keys().cloned().collect();
                let mut then_st = state.clone();
                let mut else_st = state.clone();
                self.exec_stmts(&then_body, &mut then_st, ret_ty, call_stack, depth)?;
                self.exec_stmts(&else_body, &mut else_st, ret_ty, call_stack, depth)?;
                *state = self.merge_states(&c_smt, c_const, &then_st, &else_st, &outer_keys)?;
            }
            Stmt::Switch { scrutinee, arms } => {
                let scr = self.eval_expr_in_arena(scrutinee, arena, state, call_stack, depth)?;
                self.exec_switch_arms(&scr, &arms, state, ret_ty, call_stack, depth)?;
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                let start_v = self.eval_expr_in_arena(start, arena, state, call_stack, depth)?;
                let end_v = self.eval_expr_in_arena(end, arena, state, call_stack, depth)?;
                let (s_int, e_int) = match (sym_const_int(&start_v), sym_const_int(&end_v)) {
                    (Some(s), Some(e)) => (s, e),
                    _ => {
                        return Err(EquivEncodeErr::Unsupported(
                            "`for` range loop requires constant bounds in equivalence check"
                                .to_string(),
                        ));
                    }
                };
                if e_int > s_int && (e_int - s_int) > MAX_EQUIV_UNROLL as i128 {
                    return Err(EquivEncodeErr::Unsupported(format!(
                        "`for` range loop count {} exceeds max unroll bound {}",
                        e_int - s_int,
                        MAX_EQUIV_UNROLL
                    )));
                }
                let loop_int_ty = match (&start_v, &end_v) {
                    (SymVal::Bv { signed, bits, .. }, _) | (_, SymVal::Bv { signed, bits, .. }) => {
                        (*signed, *bits)
                    }
                    _ => self
                        .dir
                        .expr_types
                        .get(&start)
                        .and_then(|t| parse_int_type_name(&t.name))
                        .map(|(s, b)| (s, u32::from(b)))
                        .unwrap_or((true, 64)),
                };
                let var_name = arena.text.resolve(var).to_string();
                let saved_var = state.locals.get(&var_name).cloned();
                let outer_keys: BTreeSet<String> = state.locals.keys().cloned().collect();
                let saved_broken = (state.broken.clone(), state.broken_const);
                let saved_cont = (state.continued.clone(), state.continued_const);
                state.broken = "false".to_string();
                state.broken_const = Some(false);
                state.continued = "false".to_string();
                state.continued_const = Some(false);

                for idx in s_int..e_int {
                    if state.returned_const == Some(true)
                        || state.broken_const == Some(true)
                        || state.trapped_const == Some(true)
                    {
                        break;
                    }
                    state.continued = "false".to_string();
                    state.continued_const = Some(false);
                    state.locals.insert(
                        var_name.clone(),
                        SymVal::bv_const(idx, loop_int_ty.0, loop_int_ty.1),
                    );
                    self.exec_stmts(&body, state, ret_ty, call_stack, depth)?;
                    state
                        .locals
                        .retain(|k, _| outer_keys.contains(k) || k == &var_name);
                }

                state.broken = saved_broken.0;
                state.broken_const = saved_broken.1;
                state.continued = saved_cont.0;
                state.continued_const = saved_cont.1;
                match saved_var {
                    Some(prev) => {
                        state.locals.insert(var_name, prev);
                    }
                    None => {
                        state.locals.remove(&var_name);
                    }
                }
            }
            Stmt::While { cond, body } => {
                self.exec_bounded_loop(
                    None,
                    Some(cond),
                    None,
                    &body,
                    state,
                    ret_ty,
                    call_stack,
                    depth,
                )?;
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                self.exec_bounded_loop(init, cond, step, &body, state, ret_ty, call_stack, depth)?;
            }
            Stmt::GhostBlock(_) => {
                // Zero-runtime-cost verification-only statements do not affect runtime output.
            }
            _ => {
                return Err(EquivEncodeErr::Unsupported(
                    "unsupported statement kind in `verify equivalence`".to_string(),
                ));
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_bounded_loop(
        &mut self,
        init: Option<StmtId>,
        cond: Option<ExprId>,
        step: Option<StmtId>,
        body: &[StmtId],
        state: &mut SymState,
        ret_ty: &EquivTy,
        call_stack: &BTreeSet<String>,
        depth: usize,
    ) -> Result<(), EquivEncodeErr> {
        let arena = &self.module.arena;
        let outer_keys: BTreeSet<String> = state.locals.keys().cloned().collect();
        if let Some(init_sid) = init {
            self.exec_stmt(init_sid, state, ret_ty, call_stack, depth)?;
        }
        let loop_keys: BTreeSet<String> = state.locals.keys().cloned().collect();
        let saved_broken = (state.broken.clone(), state.broken_const);
        let saved_cont = (state.continued.clone(), state.continued_const);
        state.broken = "false".to_string();
        state.broken_const = Some(false);
        state.continued = "false".to_string();
        state.continued_const = Some(false);

        let mut terminated = false;
        for _ in 0..=MAX_EQUIV_UNROLL {
            if state.returned_const == Some(true)
                || state.broken_const == Some(true)
                || state.trapped_const == Some(true)
            {
                terminated = true;
                break;
            }
            if let Some(cond_eid) = cond {
                let cval = self.eval_expr_in_arena(cond_eid, arena, state, call_stack, depth)?;
                let SymVal::Bool {
                    smt: c_smt,
                    const_val: c_const,
                } = cval
                else {
                    return Err(EquivEncodeErr::Unsupported(
                        "non-boolean loop condition in equivalence check".to_string(),
                    ));
                };
                if c_const == Some(false) {
                    terminated = true;
                    break;
                }
                if c_const.is_none() {
                    let (not_c, ncc) = self.mk_not(&c_smt, None);
                    let (nb, nbc) = self.mk_or(&state.broken, state.broken_const, &not_c, ncc);
                    state.broken = nb;
                    state.broken_const = nbc;
                }
            }
            state.continued = "false".to_string();
            state.continued_const = Some(false);
            self.exec_stmts(body, state, ret_ty, call_stack, depth)?;
            state.continued = "false".to_string();
            state.continued_const = Some(false);
            if let Some(step_sid) = step {
                self.exec_stmt(step_sid, state, ret_ty, call_stack, depth)?;
            }
            state.locals.retain(|k, _| loop_keys.contains(k));
        }

        if !terminated {
            return Err(EquivEncodeErr::Unsupported(format!(
                "loop did not statically terminate within {MAX_EQUIV_UNROLL} iterations in equivalence check"
            )));
        }

        state.broken = saved_broken.0;
        state.broken_const = saved_broken.1;
        state.continued = saved_cont.0;
        state.continued_const = saved_cont.1;
        state.locals.retain(|k, _| outer_keys.contains(k));
        Ok(())
    }

    fn exec_switch_arms(
        &mut self,
        scr: &SymVal,
        arms: &[dekker_front::ast::SwitchArm],
        state: &mut SymState,
        ret_ty: &EquivTy,
        call_stack: &BTreeSet<String>,
        depth: usize,
    ) -> Result<(), EquivEncodeErr> {
        if arms.is_empty() {
            return Ok(());
        }
        let arena = &self.module.arena;
        let outer_keys: BTreeSet<String> = state.locals.keys().cloned().collect();
        let mut default_idx = None;
        for (i, arm) in arms.iter().enumerate() {
            match arm.pattern {
                SwitchPattern::Default => default_idx = Some(i),
                SwitchPattern::Expr(_) => {}
                _ => {
                    return Err(EquivEncodeErr::Unsupported(
                        "sum-type pattern in `switch` not supported in equivalence check"
                            .to_string(),
                    ));
                }
            }
        }
        let mut cur_else = state.clone();
        if let Some(di) = default_idx {
            self.exec_stmts(&arms[di].body, &mut cur_else, ret_ty, call_stack, depth)?;
        }
        for (i, arm) in arms.iter().enumerate().rev() {
            if Some(i) == default_idx {
                continue;
            }
            let SwitchPattern::Expr(pe) = arm.pattern else {
                continue;
            };
            let pat_v = self.eval_expr_in_arena(pe, arena, state, call_stack, depth)?;
            let eq_v = self.eval_binary_vals(BinaryOp::Eq, scr.clone(), pat_v, state)?;
            let SymVal::Bool {
                smt: c_smt,
                const_val: c_const,
            } = eq_v
            else {
                return Err(EquivEncodeErr::Unsupported(
                    "invalid switch equality".to_string(),
                ));
            };
            let mut arm_st = state.clone();
            self.exec_stmts(&arm.body, &mut arm_st, ret_ty, call_stack, depth)?;
            cur_else = self.merge_states(&c_smt, c_const, &arm_st, &cur_else, &outer_keys)?;
        }
        *state = cur_else;
        Ok(())
    }

    fn merge_states(
        &mut self,
        cond: &str,
        cc: Option<bool>,
        then_st: &SymState,
        else_st: &SymState,
        outer_keys: &BTreeSet<String>,
    ) -> Result<SymState, EquivEncodeErr> {
        let mut out = SymState::new();
        for k in outer_keys {
            match (then_st.locals.get(k), else_st.locals.get(k)) {
                (Some(tv), Some(ev)) => {
                    out.locals
                        .insert(k.clone(), self.mk_ite_val(cond, cc, tv, ev)?);
                }
                (Some(v), None) | (None, Some(v)) => {
                    out.locals.insert(k.clone(), v.clone());
                }
                (None, None) => {}
            }
        }
        for (c, &r) in &then_st.cursors {
            out.cursors.insert(c.clone(), r);
        }
        for (c, &r) in &else_st.cursors {
            out.cursors.entry(c.clone()).or_insert(r);
        }
        let col_keys: BTreeSet<(usize, String)> = then_st
            .col_vals
            .keys()
            .chain(else_st.col_vals.keys())
            .cloned()
            .collect();
        for k in col_keys {
            let init_v = self.get_or_init_col(k.0, &k.1)?;
            let tv = then_st
                .col_vals
                .get(&k)
                .cloned()
                .unwrap_or_else(|| init_v.clone());
            let ev = else_st.col_vals.get(&k).cloned().unwrap_or(init_v);
            out.col_vals.insert(k, self.mk_ite_val(cond, cc, &tv, &ev)?);
        }
        let ret_col_keys: BTreeSet<(usize, String)> = then_st
            .ret_cols
            .keys()
            .chain(else_st.ret_cols.keys())
            .cloned()
            .collect();
        for k in ret_col_keys {
            let init_v = self.get_or_init_col(k.0, &k.1)?;
            let tv = then_st
                .ret_cols
                .get(&k)
                .cloned()
                .unwrap_or_else(|| init_v.clone());
            let ev = else_st.ret_cols.get(&k).cloned().unwrap_or(init_v);
            out.ret_cols.insert(k, self.mk_ite_val(cond, cc, &tv, &ev)?);
        }
        let ret_local_keys: BTreeSet<String> = then_st
            .ret_locals
            .keys()
            .chain(else_st.ret_locals.keys())
            .cloned()
            .collect();
        for k in ret_local_keys {
            match (then_st.ret_locals.get(&k), else_st.ret_locals.get(&k)) {
                (Some(tv), Some(ev)) => {
                    out.ret_locals.insert(k, self.mk_ite_val(cond, cc, tv, ev)?);
                }
                (Some(v), None) | (None, Some(v)) => {
                    out.ret_locals.insert(k, v.clone());
                }
                (None, None) => {}
            }
        }
        let (ret, rc) = self.mk_ite_bool(
            cond,
            cc,
            &then_st.returned,
            then_st.returned_const,
            &else_st.returned,
            else_st.returned_const,
        );
        out.returned = ret;
        out.returned_const = rc;
        out.ret_val = match (&then_st.ret_val, &else_st.ret_val) {
            (Some(tv), Some(ev)) => Some(self.mk_ite_val(cond, cc, tv, ev)?),
            (Some(tv), None) => Some(tv.clone()),
            (None, Some(ev)) => Some(ev.clone()),
            (None, None) => None,
        };
        let (brk, bc) = self.mk_ite_bool(
            cond,
            cc,
            &then_st.broken,
            then_st.broken_const,
            &else_st.broken,
            else_st.broken_const,
        );
        out.broken = brk;
        out.broken_const = bc;
        let (cnt, cnc) = self.mk_ite_bool(
            cond,
            cc,
            &then_st.continued,
            then_st.continued_const,
            &else_st.continued,
            else_st.continued_const,
        );
        out.continued = cnt;
        out.continued_const = cnc;
        let (trp, trc) = self.mk_ite_bool(
            cond,
            cc,
            &then_st.trapped,
            then_st.trapped_const,
            &else_st.trapped,
            else_st.trapped_const,
        );
        out.trapped = trp;
        out.trapped_const = trc;
        Ok(out)
    }

    fn apply_assign_op(
        &mut self,
        cur: SymVal,
        op: AssignOp,
        rhs: SymVal,
        state: &mut SymState,
    ) -> Result<SymVal, EquivEncodeErr> {
        match op {
            AssignOp::Assign => match cur.equiv_ty() {
                Some(ty) => self.coerce_to_ty(rhs, &ty),
                None => Ok(rhs),
            },
            AssignOp::AddAssign => self.eval_binary_vals(BinaryOp::Add, cur, rhs, state),
            AssignOp::SubAssign => self.eval_binary_vals(BinaryOp::Sub, cur, rhs, state),
            AssignOp::MulAssign => self.eval_binary_vals(BinaryOp::Mul, cur, rhs, state),
            AssignOp::DivAssign => self.eval_binary_vals(BinaryOp::Div, cur, rhs, state),
        }
    }

    fn eval_expr_in_arena(
        &mut self,
        eid: ExprId,
        arena: &AstArena,
        state: &mut SymState,
        call_stack: &BTreeSet<String>,
        depth: usize,
    ) -> Result<SymVal, EquivEncodeErr> {
        match arena.expr(eid).clone() {
            Expr::Grouped(inner) => self.eval_expr_in_arena(inner, arena, state, call_stack, depth),
            Expr::IntLit(raw) => {
                let v = parse_int_lit_i128(&raw).ok_or_else(|| {
                    EquivEncodeErr::Unsupported(format!("unparseable integer literal `{raw}`"))
                })?;
                Ok(SymVal::IntLit(v))
            }
            Expr::BoolLit(b) => Ok(SymVal::bool_const(b)),
            Expr::Ident(sym) => {
                let name = arena.text.resolve(sym);
                if let Some(v) = state.locals.get(name) {
                    return Ok(v.clone());
                }
                if let Some(cv) = self.dir.const_values.get(name) {
                    return Ok(match cv {
                        ConstValue::Int(v) => SymVal::IntLit(*v),
                        ConstValue::Bool(b) => SymVal::bool_const(*b),
                    });
                }
                Err(EquivEncodeErr::Unsupported(format!(
                    "unresolved identifier `{name}` in equivalence check"
                )))
            }
            Expr::Field { base, field } => {
                let Expr::Ident(base_sym) = arena.expr(unwrap_grouped(arena, base)) else {
                    return Err(EquivEncodeErr::Unsupported(
                        "complex field read in equivalence check".to_string(),
                    ));
                };
                let bname = arena.text.resolve(*base_sym);
                let col_name = arena.text.resolve(field);
                if let Some(&reg_idx) = state.cursors.get(bname) {
                    return self.read_col(state, reg_idx, col_name);
                }
                Err(EquivEncodeErr::Unsupported(format!(
                    "field access `{bname}.{col_name}` on non-cursor in equivalence check"
                )))
            }
            Expr::Unary { op, rhs } => {
                let rv = self.eval_expr_in_arena(rhs, arena, state, call_stack, depth)?;
                match op {
                    UnaryOp::Neg => match rv {
                        SymVal::IntLit(c) => c.checked_neg().map(SymVal::IntLit).ok_or_else(|| {
                            EquivEncodeErr::Unsupported("integer literal negation overflow".into())
                        }),
                        SymVal::Bv {
                            smt,
                            signed,
                            bits,
                            const_val,
                        } => {
                            if signed && bits > 0 && bits <= 64 {
                                let min_i = -(1i128 << (bits - 1));
                                if let Some(c) = const_val {
                                    if c == min_i {
                                        self.record_trap(state, "true", Some(true));
                                    }
                                } else {
                                    let trap = format!("(= {smt} {})", bv_const(min_i, bits));
                                    self.record_trap(state, &trap, None);
                                }
                            }
                            let cv = const_val.map(|c| trunc_int(c.wrapping_neg(), signed, bits));
                            Ok(self.bind_bv(format!("(bvneg {smt})"), signed, bits, cv))
                        }
                        _ => Err(EquivEncodeErr::Unsupported(
                            "unary `-` on non-integer".to_string(),
                        )),
                    },
                    UnaryOp::Not => match rv {
                        SymVal::Bool { smt, const_val } => {
                            let (ns, nc) = self.mk_not(&smt, const_val);
                            Ok(SymVal::Bool {
                                smt: ns,
                                const_val: nc,
                            })
                        }
                        SymVal::Bv {
                            smt,
                            signed,
                            bits,
                            const_val,
                        } => {
                            let cv = const_val.map(|c| trunc_int(!c, signed, bits));
                            Ok(self.bind_bv(format!("(bvnot {smt})"), signed, bits, cv))
                        }
                        _ => Err(EquivEncodeErr::Unsupported(
                            "unary `!` on unsupported type".to_string(),
                        )),
                    },
                }
            }
            Expr::Binary { op, lhs, rhs } => {
                if matches!(op, BinaryOp::And | BinaryOp::Or | BinaryOp::Implies) {
                    let lv = self.eval_expr_in_arena(lhs, arena, state, call_stack, depth)?;
                    let SymVal::Bool {
                        smt: ls,
                        const_val: lc,
                    } = lv
                    else {
                        return Err(EquivEncodeErr::Unsupported(
                            "boolean operator applied to non-bool".to_string(),
                        ));
                    };
                    return match (op, lc) {
                        (BinaryOp::And, Some(false)) => Ok(SymVal::bool_const(false)),
                        (BinaryOp::Or, Some(true)) | (BinaryOp::Implies, Some(false)) => {
                            Ok(SymVal::bool_const(true))
                        }
                        (BinaryOp::And, Some(true))
                        | (BinaryOp::Or, Some(false))
                        | (BinaryOp::Implies, Some(true)) => {
                            let rv =
                                self.eval_expr_in_arena(rhs, arena, state, call_stack, depth)?;
                            let SymVal::Bool { .. } = rv else {
                                return Err(EquivEncodeErr::Unsupported(
                                    "boolean operator applied to non-bool".to_string(),
                                ));
                            };
                            Ok(rv)
                        }
                        _ => {
                            let outer_keys: BTreeSet<String> =
                                state.locals.keys().cloned().collect();
                            let mut rhs_st = state.clone();
                            let rv = self.eval_expr_in_arena(
                                rhs,
                                arena,
                                &mut rhs_st,
                                call_stack,
                                depth,
                            )?;
                            let SymVal::Bool {
                                smt: rs,
                                const_val: rc,
                            } = rv
                            else {
                                return Err(EquivEncodeErr::Unsupported(
                                    "boolean operator applied to non-bool".to_string(),
                                ));
                            };
                            *state = match op {
                                BinaryOp::And | BinaryOp::Implies => {
                                    self.merge_states(&ls, lc, &rhs_st, state, &outer_keys)?
                                }
                                BinaryOp::Or => {
                                    self.merge_states(&ls, lc, state, &rhs_st, &outer_keys)?
                                }
                                _ => unreachable!(),
                            };
                            let (smt, cv) = match op {
                                BinaryOp::And => self.mk_and(&ls, lc, &rs, rc),
                                BinaryOp::Or => self.mk_or(&ls, lc, &rs, rc),
                                BinaryOp::Implies => {
                                    let (nl, nlc) = self.mk_not(&ls, lc);
                                    self.mk_or(&nl, nlc, &rs, rc)
                                }
                                _ => unreachable!(),
                            };
                            Ok(SymVal::Bool { smt, const_val: cv })
                        }
                    };
                }
                let lv = self.eval_expr_in_arena(lhs, arena, state, call_stack, depth)?;
                let rv = self.eval_expr_in_arena(rhs, arena, state, call_stack, depth)?;
                self.eval_binary_vals(op, lv, rv, state)
            }
            Expr::BitIndex { base, bit } => {
                let bv = self.eval_expr_in_arena(base, arena, state, call_stack, depth)?;
                let kv = self.eval_expr_in_arena(bit, arena, state, call_stack, depth)?;
                let SymVal::Bv {
                    smt: b_smt,
                    bits,
                    const_val: bc,
                    ..
                } = bv
                else {
                    return Err(EquivEncodeErr::Unsupported(
                        "bit index base must be integer".to_string(),
                    ));
                };
                match &kv {
                    SymVal::IntLit(k_i) => {
                        if *k_i < 0 || *k_i >= i128::from(bits) {
                            self.record_trap(state, "true", Some(true));
                            return Ok(SymVal::bool_const(false));
                        }
                    }
                    SymVal::Bv {
                        smt: orig_ks,
                        bits: kb,
                        const_val: orig_kc,
                        ..
                    } => {
                        if let Some(k_i) = *orig_kc {
                            if k_i < 0 || k_i >= i128::from(bits) {
                                self.record_trap(state, "true", Some(true));
                                return Ok(SymVal::bool_const(false));
                            }
                        } else {
                            let trap =
                                format!("(bvuge {orig_ks} {})", bv_const(i128::from(bits), *kb));
                            self.record_trap(state, &trap, None);
                        }
                    }
                    _ => {
                        return Err(EquivEncodeErr::Unsupported(
                            "bit index must be integer".to_string(),
                        ));
                    }
                }
                let kv = self.coerce_to_int(kv, false, bits)?;
                let SymVal::Bv {
                    smt: k_smt,
                    const_val: kc,
                    ..
                } = kv
                else {
                    unreachable!();
                };
                if let (Some(b_i), Some(k_i)) = (bc, kc) {
                    if k_i >= 0 && (k_i as u32) < bits {
                        let bit_set = (((b_i as u128) >> (k_i as u32)) & 1) == 1;
                        return Ok(SymVal::bool_const(bit_set));
                    }
                }
                let shifted = self.bind_bv(format!("(bvlshr {b_smt} {k_smt})"), false, bits, None);
                let masked = self.bind_bv(
                    format!(
                        "(bvand {} {})",
                        shifted.smt_expr().unwrap(),
                        bv_const(1, bits)
                    ),
                    false,
                    bits,
                    None,
                );
                Ok(self.bind_bool(
                    format!(
                        "(not (= {} {}))",
                        masked.smt_expr().unwrap(),
                        bv_const(0, bits)
                    ),
                    None,
                ))
            }
            Expr::BitSlice { base, hi, lo } => {
                let bv = self.eval_expr_in_arena(base, arena, state, call_stack, depth)?;
                let hv = self.eval_expr_in_arena(hi, arena, state, call_stack, depth)?;
                let lv = self.eval_expr_in_arena(lo, arena, state, call_stack, depth)?;
                let SymVal::Bv {
                    smt: b_smt,
                    bits,
                    const_val: bc,
                    ..
                } = bv
                else {
                    return Err(EquivEncodeErr::Unsupported(
                        "bit slice base must be integer".to_string(),
                    ));
                };
                if let (Some(h_i), Some(l_i)) = (sym_const_int(&hv), sym_const_int(&lv)) {
                    if l_i < 0 || h_i < l_i || h_i >= i128::from(bits) {
                        self.record_trap(state, "true", Some(true));
                        return Ok(SymVal::bv_const(0, false, bits));
                    }
                    let h_u = h_i as u32;
                    let l_u = l_i as u32;
                    let w = h_u - l_u + 1;
                    if let Some(b_i) = bc {
                        let mask = if w >= 128 {
                            u128::MAX
                        } else {
                            (1u128 << w) - 1
                        };
                        let extracted = (((b_i as u128) >> l_u) & mask) as i128;
                        return Ok(SymVal::bv_const(extracted, false, bits));
                    }
                    let ext = format!("((_ extract {h_u} {l_u}) {b_smt})");
                    if w == bits {
                        return Ok(self.bind_bv(ext, false, bits, None));
                    }
                    let diff = bits - w;
                    return Ok(self.bind_bv(
                        format!("((_ zero_extend {diff}) {ext})"),
                        false,
                        bits,
                        None,
                    ));
                }
                // Symbolic bit-slice bounds: check `hi >= bits || lo > hi` (unsigned comparison
                // also catches negative `hi`/`lo` because `bits <= 64 < 2^(w-1)`).
                if sym_const_int(&hv).is_some_and(|c| c < 0 || c >= i128::from(bits))
                    || sym_const_int(&lv).is_some_and(|c| c < 0 || c >= i128::from(bits))
                {
                    self.record_trap(state, "true", Some(true));
                    return Ok(SymVal::bv_const(0, false, bits));
                }
                let idx_bits = match (&hv, &lv) {
                    (SymVal::Bv { bits: hb, .. }, SymVal::Bv { bits: lb, .. }) => {
                        (*hb).max(*lb).max(bits)
                    }
                    (SymVal::Bv { bits: b, .. }, _) | (_, SymVal::Bv { bits: b, .. }) => {
                        (*b).max(bits)
                    }
                    _ => bits,
                };
                let hi_w = self.coerce_to_int(hv, false, idx_bits)?;
                let lo_w = self.coerce_to_int(lv, false, idx_bits)?;
                let (Some(hi_ws), Some(lo_ws)) = (hi_w.smt_expr(), lo_w.smt_expr()) else {
                    return Err(EquivEncodeErr::Unsupported(
                        "bit slice bounds must be integers".to_string(),
                    ));
                };
                let trap = format!(
                    "(or (bvuge {hi_ws} {}) (bvugt {lo_ws} {hi_ws}))",
                    bv_const(i128::from(bits), idx_bits)
                );
                self.record_trap(state, &trap, None);
                let hi_b = self.coerce_to_int(hi_w, false, bits)?;
                let lo_b = self.coerce_to_int(lo_w, false, bits)?;
                let hi_s = hi_b.smt_expr().unwrap();
                let lo_s = lo_b.smt_expr().unwrap();
                let width = self.bind_bv(
                    format!("(bvadd (bvsub {hi_s} {lo_s}) {})", bv_const(1, bits)),
                    false,
                    bits,
                    None,
                );
                let shift_mask = self.bind_bv(
                    format!(
                        "(bvsub {} {})",
                        bv_const(i128::from(bits), bits),
                        width.smt_expr().unwrap()
                    ),
                    false,
                    bits,
                    None,
                );
                let all_ones = bv_const(-1, bits);
                let mask = self.bind_bv(
                    format!("(bvlshr {all_ones} {})", shift_mask.smt_expr().unwrap()),
                    false,
                    bits,
                    None,
                );
                let shifted = self.bind_bv(format!("(bvlshr {b_smt} {lo_s})"), false, bits, None);
                Ok(self.bind_bv(
                    format!(
                        "(bvand {} {})",
                        shifted.smt_expr().unwrap(),
                        mask.smt_expr().unwrap()
                    ),
                    false,
                    bits,
                    None,
                ))
            }
            Expr::NumericConversion {
                receiver,
                method,
                target,
            } => {
                let src = self.eval_expr_in_arena(receiver, arena, state, call_stack, depth)?;
                let mname = arena.text.resolve(method);
                let tname = arena.text.resolve(target);
                let Some((dst_signed, dst_bits_u8)) = parse_int_type_name(tname) else {
                    return Err(EquivEncodeErr::Unsupported(format!(
                        "unsupported numeric conversion target `{tname}`"
                    )));
                };
                let dst_bits = u32::from(dst_bits_u8);
                match mname {
                    "ProvenTo" => {
                        self.record_proven_to_trap(&src, dst_signed, dst_bits, state)?;
                        self.coerce_to_int(src, dst_signed, dst_bits)
                    }
                    "WrapTo" | "TruncateTo" | "ZeroExtend" | "SignExtend" => {
                        self.coerce_to_int(src, dst_signed, dst_bits)
                    }
                    "ClampTo" => self.eval_clamp_to(src, dst_signed, dst_bits),
                    _ => Err(EquivEncodeErr::Unsupported(format!(
                        "unsupported conversion method `{mname}` in equivalence check"
                    ))),
                }
            }
            Expr::Switch { scrutinee, arms } => {
                let scr = self.eval_expr_in_arena(scrutinee, arena, state, call_stack, depth)?;
                let outer_keys: BTreeSet<String> = state.locals.keys().cloned().collect();
                let mut default_expr = None;
                for arm in &arms {
                    match arm.pattern {
                        SwitchPattern::Default => {
                            default_expr = Some(arm.value);
                        }
                        SwitchPattern::Expr(_) => {}
                        _ => {
                            return Err(EquivEncodeErr::Unsupported(
                                "sum-type pattern in `switch` expression".to_string(),
                            ));
                        }
                    }
                }
                let def_eid = default_expr.ok_or_else(|| {
                    EquivEncodeErr::Unsupported(
                        "`switch` expression without default arm in equivalence check".to_string(),
                    )
                })?;
                let mut cur_st = state.clone();
                let mut acc =
                    self.eval_expr_in_arena(def_eid, arena, &mut cur_st, call_stack, depth)?;
                for arm in arms.iter().rev() {
                    let SwitchPattern::Expr(pe) = arm.pattern else {
                        continue;
                    };
                    let pv = self.eval_expr_in_arena(pe, arena, state, call_stack, depth)?;
                    let eq_v = self.eval_binary_vals(BinaryOp::Eq, scr.clone(), pv, state)?;
                    let SymVal::Bool { smt, const_val } = eq_v else {
                        return Err(EquivEncodeErr::Unsupported(
                            "invalid switch expression comparison".to_string(),
                        ));
                    };
                    let mut arm_st = state.clone();
                    let av =
                        self.eval_expr_in_arena(arm.value, arena, &mut arm_st, call_stack, depth)?;
                    acc = self.mk_ite_val(&smt, const_val, &av, &acc)?;
                    cur_st = self.merge_states(&smt, const_val, &arm_st, &cur_st, &outer_keys)?;
                }
                *state = cur_st;
                Ok(acc)
            }
            Expr::Call { callee, args } => {
                self.eval_call(callee, &args, arena, state, call_stack, depth)
            }
            _ => Err(EquivEncodeErr::Unsupported(
                "unsupported expression in `verify equivalence`".to_string(),
            )),
        }
    }

    fn record_proven_to_trap(
        &mut self,
        src: &SymVal,
        dst_signed: bool,
        dst_bits: u32,
        state: &mut SymState,
    ) -> Result<(), EquivEncodeErr> {
        let (dst_lo, dst_hi) = if dst_signed {
            (-(1i128 << (dst_bits - 1)), (1i128 << (dst_bits - 1)) - 1)
        } else {
            (0i128, (1i128 << dst_bits) - 1)
        };
        if let Some(c) = sym_const_int(src) {
            if c < dst_lo || c > dst_hi {
                self.record_trap(state, "true", Some(true));
            }
            return Ok(());
        }
        let SymVal::Bv {
            smt,
            signed: src_signed,
            bits: src_bits,
            ..
        } = src
        else {
            return Err(EquivEncodeErr::Unsupported(
                "ProvenTo requires integer operand".to_string(),
            ));
        };
        let (src_lo, src_hi) = if *src_signed {
            (-(1i128 << (*src_bits - 1)), (1i128 << (*src_bits - 1)) - 1)
        } else {
            (0i128, (1i128 << *src_bits) - 1)
        };
        let mut checks = Vec::new();
        if src_lo < dst_lo {
            checks.push(format!("(bvslt {smt} {})", bv_const(dst_lo, *src_bits)));
        }
        if src_hi > dst_hi {
            let cmp = if *src_signed { "bvsgt" } else { "bvugt" };
            checks.push(format!("({cmp} {smt} {})", bv_const(dst_hi, *src_bits)));
        }
        if checks.len() == 1 {
            self.record_trap(state, &checks[0], None);
        } else if checks.len() == 2 {
            let trap = format!("(or {} {})", checks[0], checks[1]);
            self.record_trap(state, &trap, None);
        }
        Ok(())
    }

    fn eval_clamp_to(
        &mut self,
        src: SymVal,
        dst_signed: bool,
        dst_bits: u32,
    ) -> Result<SymVal, EquivEncodeErr> {
        let (dst_lo, dst_hi) = if dst_signed {
            (-(1i128 << (dst_bits - 1)), (1i128 << (dst_bits - 1)) - 1)
        } else {
            (0i128, (1i128 << dst_bits) - 1)
        };
        if let Some(c) = sym_const_int(&src) {
            return Ok(SymVal::bv_const(
                c.clamp(dst_lo, dst_hi),
                dst_signed,
                dst_bits,
            ));
        }
        let SymVal::Bv {
            smt,
            signed: src_signed,
            bits: src_bits,
            ..
        } = src
        else {
            return Err(EquivEncodeErr::Unsupported(
                "ClampTo requires integer operand".to_string(),
            ));
        };
        let wide = src_bits.max(dst_bits) + 1;
        let widened = if src_signed {
            format!("((_ sign_extend {}) {smt})", wide - src_bits)
        } else {
            format!("((_ zero_extend {}) {smt})", wide - src_bits)
        };
        let lo_w = bv_const(dst_lo, wide);
        let hi_w = bv_const(dst_hi, wide);
        let clamped_w = self.bind_bv(
            format!(
                "(ite (bvslt {widened} {lo_w}) {lo_w} (ite (bvsgt {widened} {hi_w}) {hi_w} {widened}))"
            ),
            true,
            wide,
            None,
        );
        self.coerce_to_int(clamped_w, dst_signed, dst_bits)
    }

    fn eval_call(
        &mut self,
        callee: ExprId,
        args: &[ExprId],
        arena: &AstArena,
        state: &mut SymState,
        call_stack: &BTreeSet<String>,
        depth: usize,
    ) -> Result<SymVal, EquivEncodeErr> {
        // 1. Region single-row cursor lookup: `r.TryGet(id, out var e)` / `r.TryGetAt(idx, out var e)`
        if let Expr::Field { base, field } = arena.expr(unwrap_grouped(arena, callee)) {
            let method = arena.text.resolve(*field);
            if matches!(method, "TryGet" | "TryGetAt") && args.len() == 2 {
                if let (Expr::Ident(r_sym), Expr::OutVar(out_sym)) = (
                    arena.expr(unwrap_grouped(arena, *base)),
                    arena.expr(args[1]),
                ) {
                    let rname = arena.text.resolve(*r_sym);
                    let Some(SymVal::Region(reg_idx)) = state.locals.get(rname) else {
                        return Err(EquivEncodeErr::Unsupported(format!(
                            "`{method}` receiver `{rname}` is not a region parameter"
                        )));
                    };
                    let reg_idx = *reg_idx;
                    let handle_v =
                        self.eval_expr_in_arena(args[0], arena, state, call_stack, depth)?;
                    let handle_smt = match &handle_v {
                        SymVal::Id { smt, .. } | SymVal::Bv { smt, .. } => smt.clone(),
                        SymVal::IntLit(c) => bv_const(*c, 32),
                        _ => {
                            return Err(EquivEncodeErr::Unsupported(format!(
                                "unsupported handle argument to `{method}`"
                            )));
                        }
                    };
                    if let Some(prev_handle) = self.region_handles.get(&reg_idx) {
                        if prev_handle != &handle_smt {
                            return Err(EquivEncodeErr::Unsupported(
                                "multiple distinct row handles on the same region in equivalence check"
                                    .to_string(),
                            ));
                        }
                    } else {
                        self.region_handles.insert(reg_idx, handle_smt);
                    }
                    let ok_var = if let Some(existing) = self.tryget_ok_vars.get(&reg_idx) {
                        existing.clone()
                    } else {
                        let name = format!("tryget_ok_{reg_idx}");
                        self.declare(&name, "Bool");
                        self.tryget_ok_vars.insert(reg_idx, name.clone());
                        name
                    };
                    let cursor_name = arena.text.resolve(*out_sym).to_string();
                    state.cursors.insert(cursor_name, reg_idx);
                    return Ok(SymVal::Bool {
                        smt: ok_var,
                        const_val: None,
                    });
                }
            }
            return Err(EquivEncodeErr::Unsupported(format!(
                "method call `.{method}(...)` not supported in equivalence check"
            )));
        }

        // 2. Direct function or `.bck` scalar cast call
        let Expr::Ident(callee_sym) = arena.expr(unwrap_grouped(arena, callee)) else {
            return Err(EquivEncodeErr::Unsupported(
                "indirect call not supported in equivalence check".to_string(),
            ));
        };
        let cname = arena.text.resolve(*callee_sym);

        // `.bck` scalar integer conversion calls (`u32(x)`, `i64(x)`, etc.)
        if args.len() == 1 {
            if let Some((signed, bits)) = parse_int_type_name(cname) {
                let arg_v = self.eval_expr_in_arena(args[0], arena, state, call_stack, depth)?;
                return self.coerce_to_int(arg_v, signed, u32::from(bits));
            }
        }

        // Pure in-module helper function call
        let Some(helper_fn) = self.module.functions.iter().find(|f| f.name == cname) else {
            return Err(EquivEncodeErr::Unsupported(format!(
                "call to unknown/external function `{cname}` in equivalence check"
            )));
        };
        if call_stack.contains(cname) {
            return Err(EquivEncodeErr::Failed(format!(
                "recursive call to `{cname}` is forbidden in equivalence check"
            )));
        }
        if fn_has_ambient_caps(helper_fn, self.module, self.dir) {
            return Err(EquivEncodeErr::Failed(format!(
                "helper `{cname}` requires ambient capabilities"
            )));
        }
        if let Some(&h_idx) = self.dir.fn_index.get(cname) {
            if self.dir.functions[h_idx]
                .inferred_effects
                .iter()
                .any(|e| e.access.is_structural() || e.access == ColumnAccess::Write)
            {
                return Err(EquivEncodeErr::Unsupported(format!(
                    "stateful helper `{cname}` not supported in equivalence check"
                )));
            }
        }
        if args.len() != helper_fn.params.len() {
            return Err(EquivEncodeErr::Failed(format!(
                "arity mismatch calling helper `{cname}`"
            )));
        }
        let h_ret_ty = EquivTy::from_type_ref(&helper_fn.ret_ty, self.dir).ok_or_else(|| {
            EquivEncodeErr::Unsupported(format!("unsupported return type on helper `{cname}`"))
        })?;
        let mut arg_vals = Vec::with_capacity(args.len());
        for (&aeid, p) in args.iter().zip(&helper_fn.params) {
            let pty = EquivTy::from_type_ref(&p.ty, self.dir).ok_or_else(|| {
                EquivEncodeErr::Unsupported(format!(
                    "unsupported parameter type on helper `{cname}`"
                ))
            })?;
            if matches!(p.mode, ParamMode::Ref | ParamMode::Out | ParamMode::Move)
                && !matches!(pty, EquivTy::Region(_))
            {
                return Err(EquivEncodeErr::Unsupported(format!(
                    "helper `{cname}` with `ref`/`out`/`move` parameter `{}` is not supported in equivalence check",
                    p.name
                )));
            }
            let raw = self.eval_expr_in_arena(aeid, arena, state, call_stack, depth)?;
            arg_vals.push(self.coerce_to_ty(raw, &pty)?);
        }
        let mut next_stack = call_stack.clone();
        next_stack.insert(cname.to_string());
        let helper_res = self.eval_fn_body(
            helper_fn,
            &arg_vals,
            &h_ret_ty,
            &state.col_vals,
            &next_stack,
            depth + 1,
        )?;
        self.record_trap(state, &helper_res.trapped, helper_res.trapped_const);
        if helper_res.final_cols != state.col_vals {
            let (act, ac) = self.active_cond(state);
            for (k, hv) in helper_res.final_cols {
                let cur_v = match state.col_vals.get(&k) {
                    Some(v) => v.clone(),
                    None => self.get_or_init_col(k.0, &k.1)?,
                };
                if hv != cur_v {
                    let merged = self.mk_ite_val(&act, ac, &hv, &cur_v)?;
                    state.col_vals.insert(k, merged);
                }
            }
        }
        Ok(helper_res.ret_val.unwrap_or(SymVal::Unit))
    }

    fn eval_binary_vals(
        &mut self,
        op: BinaryOp,
        lhs: SymVal,
        rhs: SymVal,
        state: &mut SymState,
    ) -> Result<SymVal, EquivEncodeErr> {
        // Boolean connectives
        if matches!(op, BinaryOp::And | BinaryOp::Or | BinaryOp::Implies) {
            let (
                SymVal::Bool {
                    smt: ls,
                    const_val: lc,
                },
                SymVal::Bool {
                    smt: rs,
                    const_val: rc,
                },
            ) = (lhs, rhs)
            else {
                return Err(EquivEncodeErr::Unsupported(
                    "boolean operator applied to non-bool".to_string(),
                ));
            };
            let (smt, cv) = match op {
                BinaryOp::And => self.mk_and(&ls, lc, &rs, rc),
                BinaryOp::Or => self.mk_or(&ls, lc, &rs, rc),
                BinaryOp::Implies => {
                    let (nl, nlc) = self.mk_not(&ls, lc);
                    self.mk_or(&nl, nlc, &rs, rc)
                }
                _ => unreachable!(),
            };
            return Ok(SymVal::Bool { smt, const_val: cv });
        }

        // Bool equality
        if let (
            SymVal::Bool {
                smt: ls,
                const_val: lc,
            },
            SymVal::Bool {
                smt: rs,
                const_val: rc,
            },
        ) = (&lhs, &rhs)
        {
            return match op {
                BinaryOp::Eq => {
                    let cv = lc.zip(*rc).map(|(a, b)| a == b);
                    Ok(self.bind_bool(format!("(= {ls} {rs})"), cv))
                }
                BinaryOp::Ne => {
                    let cv = lc.zip(*rc).map(|(a, b)| a != b);
                    Ok(self.bind_bool(format!("(not (= {ls} {rs}))"), cv))
                }
                _ => Err(EquivEncodeErr::Unsupported(
                    "unsupported operator on bool".to_string(),
                )),
            };
        }

        // Untyped integer literal pair constant folding
        if let (SymVal::IntLit(a), SymVal::IntLit(b)) = (&lhs, &rhs) {
            if matches!(op, BinaryOp::Div | BinaryOp::Rem) && *b == 0 {
                self.record_trap(state, "true", Some(true));
                return Ok(SymVal::IntLit(0));
            }
            if matches!(op, BinaryOp::Shl | BinaryOp::Shr) && (*b < 0 || *b >= 64) {
                self.record_trap(state, "true", Some(true));
                return Ok(SymVal::IntLit(0));
            }
            return eval_int_lit_pair(op, *a, *b);
        }

        // Capture shift-count out-of-range trap BEFORE any narrowing coercion of `rhs`.
        let shift_width_trap: Option<(String, Option<bool>)> =
            if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
                match (&lhs, &rhs) {
                    (SymVal::Bv { bits: b1, .. }, SymVal::IntLit(c)) => {
                        let oor = *c < 0 || *c >= i128::from(*b1);
                        Some((if oor { "true" } else { "false" }.to_string(), Some(oor)))
                    }
                    (
                        SymVal::Bv { bits: b1, .. },
                        SymVal::Bv {
                            smt: rs2,
                            bits: b2,
                            const_val: rc2,
                            ..
                        },
                    ) => {
                        if let Some(c) = *rc2 {
                            let oor = c < 0 || c >= i128::from(*b1);
                            Some((if oor { "true" } else { "false" }.to_string(), Some(oor)))
                        } else {
                            // Exact for both signed and unsigned `rhs` because `b1 <= 64 < 2^(b2-1)` for all b2 >= 8.
                            Some((
                                format!("(bvuge {rs2} {})", bv_const(i128::from(*b1), *b2)),
                                None,
                            ))
                        }
                    }
                    (
                        SymVal::IntLit(_),
                        SymVal::Bv {
                            smt: rs2,
                            bits: b2,
                            const_val: rc2,
                            ..
                        },
                    ) => {
                        if let Some(c) = *rc2 {
                            let oor = c < 0 || c >= i128::from(*b2);
                            Some((if oor { "true" } else { "false" }.to_string(), Some(oor)))
                        } else {
                            Some((
                                format!("(bvuge {rs2} {})", bv_const(i128::from(*b2), *b2)),
                                None,
                            ))
                        }
                    }
                    _ => None,
                }
            } else {
                None
            };

        // Determine common BV width and signedness (coerce IntLit to sibling BV).
        let (lhs_bv, rhs_bv) = match (lhs, rhs) {
            (
                SymVal::Bv {
                    smt: ls,
                    signed: s1,
                    bits: b1,
                    const_val: lc,
                },
                SymVal::IntLit(c),
            ) => ((ls, s1, b1, lc), {
                let norm = trunc_int(c, s1, b1);
                (bv_const(norm, b1), s1, b1, Some(norm))
            }),
            (
                SymVal::IntLit(c),
                SymVal::Bv {
                    smt: rs,
                    signed: s2,
                    bits: b2,
                    const_val: rc,
                },
            ) => (
                {
                    let norm = trunc_int(c, s2, b2);
                    (bv_const(norm, b2), s2, b2, Some(norm))
                },
                (rs, s2, b2, rc),
            ),
            (
                SymVal::Bv {
                    smt: ls,
                    signed: s1,
                    bits: b1,
                    const_val: lc,
                },
                SymVal::Bv {
                    smt: rs,
                    signed: s2,
                    bits: b2,
                    const_val: rc,
                },
            ) => {
                if matches!(op, BinaryOp::Shl | BinaryOp::Shr) && b1 != b2 {
                    let coerced = self.coerce_to_int(
                        SymVal::Bv {
                            smt: rs,
                            signed: s2,
                            bits: b2,
                            const_val: rc,
                        },
                        false,
                        b1,
                    )?;
                    let SymVal::Bv {
                        smt: crs,
                        const_val: crc,
                        ..
                    } = coerced
                    else {
                        unreachable!();
                    };
                    ((ls, s1, b1, lc), (crs, s1, b1, crc))
                } else if b1 == b2 {
                    ((ls, s1, b1, lc), (rs, s2, b2, rc))
                } else {
                    // Lossless widening for mixed unsigned widths (e.g. `.bck` `u8` + `u32`).
                    let target_bits = b1.max(b2);
                    let target_signed = s1 || s2;
                    let lv = self.coerce_to_int(
                        SymVal::Bv {
                            smt: ls,
                            signed: s1,
                            bits: b1,
                            const_val: lc,
                        },
                        target_signed,
                        target_bits,
                    )?;
                    let rv = self.coerce_to_int(
                        SymVal::Bv {
                            smt: rs,
                            signed: s2,
                            bits: b2,
                            const_val: rc,
                        },
                        target_signed,
                        target_bits,
                    )?;
                    let (
                        SymVal::Bv {
                            smt: ls2,
                            const_val: lc2,
                            ..
                        },
                        SymVal::Bv {
                            smt: rs2,
                            const_val: rc2,
                            ..
                        },
                    ) = (lv, rv)
                    else {
                        unreachable!();
                    };
                    (
                        (ls2, target_signed, target_bits, lc2),
                        (rs2, target_signed, target_bits, rc2),
                    )
                }
            }
            (
                SymVal::Id {
                    smt: s1,
                    region: r1,
                },
                SymVal::Id {
                    smt: s2,
                    region: r2,
                },
            ) if r1 == r2 && matches!(op, BinaryOp::Eq | BinaryOp::Ne) => {
                return Ok(self.bind_bool(
                    if op == BinaryOp::Eq {
                        format!("(= {s1} {s2})")
                    } else {
                        format!("(not (= {s1} {s2}))")
                    },
                    None,
                ));
            }
            _ => {
                return Err(EquivEncodeErr::Unsupported(
                    "incompatible operand types in binary expression".to_string(),
                ));
            }
        };

        let (ls, signed, bits, lc) = lhs_bv;
        let (rs, _, _, rc) = rhs_bv;

        // Comparisons -> Bool
        if matches!(
            op,
            BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge
        ) {
            let cv = lc.zip(rc).map(|(a, b)| match op {
                BinaryOp::Eq => a == b,
                BinaryOp::Ne => a != b,
                BinaryOp::Lt => a < b,
                BinaryOp::Le => a <= b,
                BinaryOp::Gt => a > b,
                BinaryOp::Ge => a >= b,
                _ => unreachable!(),
            });
            let expr = match (op, signed) {
                (BinaryOp::Eq, _) => format!("(= {ls} {rs})"),
                (BinaryOp::Ne, _) => format!("(not (= {ls} {rs}))"),
                (BinaryOp::Lt, true) => format!("(bvslt {ls} {rs})"),
                (BinaryOp::Lt, false) => format!("(bvult {ls} {rs})"),
                (BinaryOp::Le, true) => format!("(bvsle {ls} {rs})"),
                (BinaryOp::Le, false) => format!("(bvule {ls} {rs})"),
                (BinaryOp::Gt, true) => format!("(bvsgt {ls} {rs})"),
                (BinaryOp::Gt, false) => format!("(bvugt {ls} {rs})"),
                (BinaryOp::Ge, true) => format!("(bvsge {ls} {rs})"),
                (BinaryOp::Ge, false) => format!("(bvuge {ls} {rs})"),
                _ => unreachable!(),
            };
            return Ok(self.bind_bool(expr, cv));
        }

        // Arithmetic & bitwise -> BitVec (with exact checked runtime trap tracking)
        let cv = lc
            .zip(rc)
            .and_then(|(a, b)| eval_bv_const_op(op, a, b, signed, bits));
        match op {
            BinaryOp::Add => {
                let res = self.bind_bv(format!("(bvadd {ls} {rs})"), signed, bits, cv);
                let res_s = res.smt_expr().unwrap();
                if lc != Some(0) && rc != Some(0) {
                    if let (Some(a), Some(b)) = (lc, rc) {
                        let ovf = if signed {
                            let min_i = -(1i128 << (bits - 1));
                            let max_i = (1i128 << (bits - 1)) - 1;
                            a + b < min_i || a + b > max_i
                        } else {
                            let max_u = (1i128 << bits) - 1;
                            a + b > max_u
                        };
                        if ovf {
                            self.record_trap(state, "true", Some(true));
                        }
                    } else if signed {
                        let msb_l = format!("((_ extract {} {}) {ls})", bits - 1, bits - 1);
                        let msb_r = format!("((_ extract {} {}) {rs})", bits - 1, bits - 1);
                        let msb_s = format!("((_ extract {} {}) {res_s})", bits - 1, bits - 1);
                        let trap = format!("(and (= {msb_l} {msb_r}) (not (= {msb_l} {msb_s})))");
                        self.record_trap(state, &trap, None);
                    } else {
                        let trap = format!("(bvult {res_s} {ls})");
                        self.record_trap(state, &trap, None);
                    }
                }
                return Ok(res);
            }
            BinaryOp::Sub => {
                let res = self.bind_bv(format!("(bvsub {ls} {rs})"), signed, bits, cv);
                let res_s = res.smt_expr().unwrap();
                if rc != Some(0) {
                    if let (Some(a), Some(b)) = (lc, rc) {
                        let ovf = if signed {
                            let min_i = -(1i128 << (bits - 1));
                            let max_i = (1i128 << (bits - 1)) - 1;
                            a - b < min_i || a - b > max_i
                        } else {
                            a < b
                        };
                        if ovf {
                            self.record_trap(state, "true", Some(true));
                        }
                    } else if signed {
                        let msb_l = format!("((_ extract {} {}) {ls})", bits - 1, bits - 1);
                        let msb_r = format!("((_ extract {} {}) {rs})", bits - 1, bits - 1);
                        let msb_d = format!("((_ extract {} {}) {res_s})", bits - 1, bits - 1);
                        let trap =
                            format!("(and (not (= {msb_l} {msb_r})) (not (= {msb_l} {msb_d})))");
                        self.record_trap(state, &trap, None);
                    } else {
                        let trap = format!("(bvult {ls} {rs})");
                        self.record_trap(state, &trap, None);
                    }
                }
                return Ok(res);
            }
            BinaryOp::Mul => {
                let res = self.bind_bv(format!("(bvmul {ls} {rs})"), signed, bits, cv);
                if lc != Some(0) && rc != Some(0) && lc != Some(1) && rc != Some(1) {
                    if let (Some(a), Some(b)) = (lc, rc) {
                        let ovf = if signed {
                            let min_i = -(1i128 << (bits - 1));
                            let max_i = (1i128 << (bits - 1)) - 1;
                            a.checked_mul(b).is_none_or(|p| p < min_i || p > max_i)
                        } else {
                            let max_u = (1u128 << bits) - 1;
                            (a as u128).checked_mul(b as u128).is_none_or(|p| p > max_u)
                        };
                        if ovf {
                            self.record_trap(state, "true", Some(true));
                        }
                    } else if !signed {
                        if let Some(c) = rc.filter(|&c| c > 1) {
                            let lim = ((1u128 << bits) - 1) / (c as u128);
                            let trap = format!("(bvugt {ls} {})", bv_const(lim as i128, bits));
                            self.record_trap(state, &trap, None);
                        } else if let Some(c) = lc.filter(|&c| c > 1) {
                            let lim = ((1u128 << bits) - 1) / (c as u128);
                            let trap = format!("(bvugt {rs} {})", bv_const(lim as i128, bits));
                            self.record_trap(state, &trap, None);
                        } else {
                            let trap = format!(
                                "(not (= ((_ extract {} {}) (bvmul ((_ zero_extend {bits}) {ls}) ((_ zero_extend {bits}) {rs}))) {}))",
                                2 * bits - 1,
                                bits,
                                bv_const(0, bits)
                            );
                            self.record_trap(state, &trap, None);
                        }
                    } else {
                        let min_i = -(1i128 << (bits - 1));
                        let max_i = (1i128 << (bits - 1)) - 1;
                        if let Some((var_s, c)) =
                            rc.map(|c| (&ls, c)).or_else(|| lc.map(|c| (&rs, c)))
                        {
                            let trap = if c == -1 {
                                format!("(= {var_s} {})", bv_const(min_i, bits))
                            } else if c > 1 {
                                format!(
                                    "(or (bvslt {var_s} {}) (bvsgt {var_s} {}))",
                                    bv_const(min_i / c, bits),
                                    bv_const(max_i / c, bits)
                                )
                            } else {
                                format!(
                                    "(or (bvslt {var_s} {}) (bvsgt {var_s} {}))",
                                    bv_const(max_i / c, bits),
                                    bv_const(min_i / c, bits)
                                )
                            };
                            self.record_trap(state, &trap, None);
                        } else {
                            let res_s = res.smt_expr().unwrap();
                            let trap = format!(
                                "(not (= ((_ sign_extend {bits}) {res_s}) (bvmul ((_ sign_extend {bits}) {ls}) ((_ sign_extend {bits}) {rs}))))"
                            );
                            self.record_trap(state, &trap, None);
                        }
                    }
                }
                return Ok(res);
            }
            BinaryOp::Div | BinaryOp::Rem => {
                if rc == Some(0) {
                    self.record_trap(state, "true", Some(true));
                    return Ok(SymVal::bv_const(0, signed, bits));
                }
                if signed {
                    let min_i = -(1i128 << (bits - 1));
                    if rc == Some(-1) {
                        if let Some(a) = lc {
                            if a == min_i {
                                self.record_trap(state, "true", Some(true));
                                return Ok(SymVal::bv_const(0, signed, bits));
                            }
                        } else {
                            let trap = format!("(= {ls} {})", bv_const(min_i, bits));
                            self.record_trap(state, &trap, None);
                        }
                    } else if rc.is_none() {
                        let trap = if lc.is_some_and(|a| a != min_i) {
                            format!("(= {rs} {})", bv_const(0, bits))
                        } else {
                            format!(
                                "(or (= {rs} {}) (and (= {ls} {}) (= {rs} {})))",
                                bv_const(0, bits),
                                bv_const(min_i, bits),
                                bv_const(-1, bits)
                            )
                        };
                        self.record_trap(state, &trap, None);
                    }
                } else if rc.is_none() {
                    let trap = format!("(= {rs} {})", bv_const(0, bits));
                    self.record_trap(state, &trap, None);
                }
            }
            BinaryOp::Shl => {
                let (wt_smt, wt_c) =
                    shift_width_trap.unwrap_or_else(|| ("false".to_string(), Some(false)));
                if wt_c == Some(true) {
                    self.record_trap(state, "true", Some(true));
                    return Ok(SymVal::bv_const(0, signed, bits));
                }
                let res = self.bind_bv(format!("(bvshl {ls} {rs})"), signed, bits, cv);
                let (ovf_smt, ovf_c) = if rc == Some(0) {
                    ("false".to_string(), Some(false))
                } else if let (Some(a), Some(k)) = (lc, rc) {
                    let ku = k as u32;
                    let mask = if bits >= 128 {
                        u128::MAX
                    } else {
                        (1u128 << bits) - 1
                    };
                    let ovf = if signed {
                        let shifted = trunc_int((((a as u128) & mask) << ku) as i128, true, bits);
                        (shifted >> ku) != a
                    } else {
                        let ua = (a as u128) & mask;
                        (((ua << ku) & mask) >> ku) != ua
                    };
                    (if ovf { "true" } else { "false" }.to_string(), Some(ovf))
                } else {
                    let res_s = res.smt_expr().unwrap();
                    let back = if signed { "bvashr" } else { "bvlshr" };
                    (format!("(not (= ({back} {res_s} {rs}) {ls}))"), None)
                };
                let (comb_smt, comb_c) = self.mk_or(&wt_smt, wt_c, &ovf_smt, ovf_c);
                self.record_trap(state, &comb_smt, comb_c);
                return Ok(res);
            }
            BinaryOp::Shr => {
                if let Some((wt_smt, wt_c)) = shift_width_trap {
                    if wt_c == Some(true) {
                        self.record_trap(state, "true", Some(true));
                        return Ok(SymVal::bv_const(0, signed, bits));
                    }
                    self.record_trap(state, &wt_smt, wt_c);
                }
            }
            _ => {}
        }

        let expr = match op {
            BinaryOp::AddWrap => format!("(bvadd {ls} {rs})"),
            BinaryOp::SubWrap => format!("(bvsub {ls} {rs})"),
            BinaryOp::MulWrap => format!("(bvmul {ls} {rs})"),
            BinaryOp::AddSat => encode_bv_sat_add(&ls, &rs, bits, signed),
            BinaryOp::SubSat => encode_bv_sat_sub(&ls, &rs, bits, signed),
            BinaryOp::MulSat => encode_bv_sat_mul(&ls, &rs, bits, signed),
            BinaryOp::Div => {
                if let Some(c) = rc.filter(|&c| c > 0) {
                    if let Ok(cu) = u128::try_from(c) {
                        if cu.is_power_of_two() {
                            let k = cu.trailing_zeros();
                            if !signed && k < bits {
                                let expr = if k == 0 {
                                    ls.clone()
                                } else {
                                    format!("(bvlshr {ls} {})", bv_const(i128::from(k), bits))
                                };
                                return Ok(self.bind_bv(expr, signed, bits, cv));
                            }
                            if signed && k < bits - 1 {
                                let expr = if k == 0 {
                                    ls.clone()
                                } else {
                                    format!(
                                        "(bvashr (bvadd {ls} (bvlshr (bvashr {ls} {}) {})) {})",
                                        bv_const(i128::from(bits - 1), bits),
                                        bv_const(i128::from(bits - k), bits),
                                        bv_const(i128::from(k), bits)
                                    )
                                };
                                return Ok(self.bind_bv(expr, signed, bits, cv));
                            }
                        }
                    }
                }
                if signed {
                    format!("(bvsdiv {ls} {rs})")
                } else {
                    format!("(bvudiv {ls} {rs})")
                }
            }
            BinaryOp::Rem => {
                if let Some(c) = rc.filter(|&c| c > 0) {
                    if let Ok(cu) = u128::try_from(c) {
                        if cu.is_power_of_two() {
                            let k = cu.trailing_zeros();
                            if !signed && k < bits {
                                let mask = (1i128 << k) - 1;
                                let expr = format!("(bvand {ls} {})", bv_const(mask, bits));
                                return Ok(self.bind_bv(expr, signed, bits, cv));
                            }
                            if signed && k < bits - 1 {
                                let expr = if k == 0 {
                                    bv_const(0, bits)
                                } else {
                                    let q = self.bind_bv(
                                        format!(
                                            "(bvashr (bvadd {ls} (bvlshr (bvashr {ls} {}) {})) {})",
                                            bv_const(i128::from(bits - 1), bits),
                                            bv_const(i128::from(bits - k), bits),
                                            bv_const(i128::from(k), bits)
                                        ),
                                        true,
                                        bits,
                                        None,
                                    );
                                    format!(
                                        "(bvsub {ls} (bvshl {} {}))",
                                        q.smt_expr().unwrap(),
                                        bv_const(i128::from(k), bits)
                                    )
                                };
                                return Ok(self.bind_bv(expr, signed, bits, cv));
                            }
                        }
                    }
                }
                if signed {
                    format!("(bvsrem {ls} {rs})")
                } else {
                    format!("(bvurem {ls} {rs})")
                }
            }
            BinaryOp::BitAnd => format!("(bvand {ls} {rs})"),
            BinaryOp::BitOr => format!("(bvor {ls} {rs})"),
            BinaryOp::BitXor => format!("(bvxor {ls} {rs})"),
            BinaryOp::Shr => {
                if signed {
                    format!("(bvashr {ls} {rs})")
                } else {
                    format!("(bvlshr {ls} {rs})")
                }
            }
            _ => {
                return Err(EquivEncodeErr::Unsupported(
                    "unsupported binary operator in equivalence check".to_string(),
                ));
            }
        };
        Ok(self.bind_bv(expr, signed, bits, cv))
    }
}

fn sym_const_int(v: &SymVal) -> Option<i128> {
    match v {
        SymVal::IntLit(c) => Some(*c),
        SymVal::Bv { const_val, .. } => *const_val,
        _ => None,
    }
}

fn eval_int_lit_pair(op: BinaryOp, a: i128, b: i128) -> Result<SymVal, EquivEncodeErr> {
    match op {
        BinaryOp::Add | BinaryOp::AddWrap => Ok(SymVal::IntLit(a.wrapping_add(b))),
        BinaryOp::Sub | BinaryOp::SubWrap => Ok(SymVal::IntLit(a.wrapping_sub(b))),
        BinaryOp::Mul | BinaryOp::MulWrap => Ok(SymVal::IntLit(a.wrapping_mul(b))),
        BinaryOp::Div if b != 0 => Ok(SymVal::IntLit(a / b)),
        BinaryOp::Rem if b != 0 => Ok(SymVal::IntLit(a % b)),
        BinaryOp::BitAnd => Ok(SymVal::IntLit(a & b)),
        BinaryOp::BitOr => Ok(SymVal::IntLit(a | b)),
        BinaryOp::BitXor => Ok(SymVal::IntLit(a ^ b)),
        BinaryOp::Shl if (0..128).contains(&b) => Ok(SymVal::IntLit(a.wrapping_shl(b as u32))),
        BinaryOp::Shr if (0..128).contains(&b) => Ok(SymVal::IntLit(a.wrapping_shr(b as u32))),
        BinaryOp::Eq => Ok(SymVal::bool_const(a == b)),
        BinaryOp::Ne => Ok(SymVal::bool_const(a != b)),
        BinaryOp::Lt => Ok(SymVal::bool_const(a < b)),
        BinaryOp::Le => Ok(SymVal::bool_const(a <= b)),
        BinaryOp::Gt => Ok(SymVal::bool_const(a > b)),
        BinaryOp::Ge => Ok(SymVal::bool_const(a >= b)),
        _ => Err(EquivEncodeErr::Unsupported(
            "unsupported constant literal operation".to_string(),
        )),
    }
}

fn eval_bv_const_op(op: BinaryOp, a: i128, b: i128, signed: bool, bits: u32) -> Option<i128> {
    let (lo, hi) = if signed {
        (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
    } else {
        (0i128, (1i128 << bits) - 1)
    };
    let res = match op {
        BinaryOp::Add | BinaryOp::AddWrap => trunc_int(a.wrapping_add(b), signed, bits),
        BinaryOp::Sub | BinaryOp::SubWrap => trunc_int(a.wrapping_sub(b), signed, bits),
        BinaryOp::Mul | BinaryOp::MulWrap => trunc_int(a.wrapping_mul(b), signed, bits),
        BinaryOp::AddSat => a.saturating_add(b).clamp(lo, hi),
        BinaryOp::SubSat => a.saturating_sub(b).clamp(lo, hi),
        BinaryOp::MulSat => a.saturating_mul(b).clamp(lo, hi),
        BinaryOp::Div => {
            if b == 0 {
                return None;
            }
            trunc_int(a.checked_div(b)?, signed, bits)
        }
        BinaryOp::Rem => {
            if b == 0 {
                return None;
            }
            trunc_int(a.checked_rem(b)?, signed, bits)
        }
        BinaryOp::BitAnd => trunc_int(a & b, signed, bits),
        BinaryOp::BitOr => trunc_int(a | b, signed, bits),
        BinaryOp::BitXor => trunc_int(a ^ b, signed, bits),
        BinaryOp::Shl => {
            if b < 0 || (b as u32) >= bits {
                return None;
            }
            trunc_int(a << (b as u32), signed, bits)
        }
        BinaryOp::Shr => {
            if b < 0 || (b as u32) >= bits {
                return None;
            }
            if signed {
                trunc_int(a >> (b as u32), true, bits)
            } else {
                let ua = (a as u128) & ((1u128 << bits) - 1);
                trunc_int((ua >> (b as u32)) as i128, false, bits)
            }
        }
        _ => return None,
    };
    Some(res)
}

fn encode_bv_sat_add(l: &str, r: &str, bits: u32, signed: bool) -> String {
    if signed {
        let sum = format!("(bvadd ((_ sign_extend 1) {l}) ((_ sign_extend 1) {r}))");
        let min_i = -(1i128 << (bits - 1));
        let max_i = (1i128 << (bits - 1)) - 1;
        let min_ext = bv_const(min_i, bits + 1);
        let max_ext = bv_const(max_i, bits + 1);
        let min_v = bv_const(min_i, bits);
        let max_v = bv_const(max_i, bits);
        format!(
            "(ite (bvslt {sum} {min_ext}) {min_v} (ite (bvsgt {sum} {max_ext}) {max_v} (bvadd {l} {r})))"
        )
    } else {
        let max_v = bv_const((1i128 << bits) - 1, bits);
        format!("(ite (bvult (bvadd {l} {r}) {l}) {max_v} (bvadd {l} {r}))")
    }
}

fn encode_bv_sat_sub(l: &str, r: &str, bits: u32, signed: bool) -> String {
    if signed {
        let diff = format!("(bvsub ((_ sign_extend 1) {l}) ((_ sign_extend 1) {r}))");
        let min_i = -(1i128 << (bits - 1));
        let max_i = (1i128 << (bits - 1)) - 1;
        let min_ext = bv_const(min_i, bits + 1);
        let max_ext = bv_const(max_i, bits + 1);
        let min_v = bv_const(min_i, bits);
        let max_v = bv_const(max_i, bits);
        format!(
            "(ite (bvslt {diff} {min_ext}) {min_v} (ite (bvsgt {diff} {max_ext}) {max_v} (bvsub {l} {r})))"
        )
    } else {
        let zero = bv_const(0, bits);
        format!("(ite (bvult {l} {r}) {zero} (bvsub {l} {r}))")
    }
}

fn encode_bv_sat_mul(l: &str, r: &str, bits: u32, signed: bool) -> String {
    if signed {
        let prod = format!("(bvmul ((_ sign_extend {bits}) {l}) ((_ sign_extend {bits}) {r}))");
        let min_i = -(1i128 << (bits - 1));
        let max_i = (1i128 << (bits - 1)) - 1;
        let min_v = bv_const(min_i, bits);
        let max_v = bv_const(max_i, bits);
        let min_ext = format!("((_ sign_extend {bits}) {min_v})");
        let max_ext = format!("((_ sign_extend {bits}) {max_v})");
        format!(
            "(ite (bvslt {prod} {min_ext}) {min_v} (ite (bvsgt {prod} {max_ext}) {max_v} (bvmul {l} {r})))"
        )
    } else {
        let prod = format!("(bvmul ((_ zero_extend {bits}) {l}) ((_ zero_extend {bits}) {r}))");
        let max_v = bv_const((1i128 << bits) - 1, bits);
        let max_ext = format!("((_ zero_extend {bits}) {max_v})");
        format!("(ite (bvugt {prod} {max_ext}) {max_v} (bvmul {l} {r}))")
    }
}

fn build_equivalence_smt2(
    description: &str,
    ref_fn: &FnDecl,
    opt_fn: &FnDecl,
    module: &Module,
    dir: &DirModule,
) -> Result<EquivBuilt, EquivEncodeErr> {
    let ret_ty = EquivTy::from_type_ref(&ref_fn.ret_ty, dir).ok_or_else(|| {
        EquivEncodeErr::Unsupported(format!(
            "unsupported return type `{}` in equivalence check",
            ref_fn.ret_ty.format_dekker()
        ))
    })?;

    let mut enc = EquivEncoder::new(module, dir);
    let mut shared_params = Vec::with_capacity(ref_fn.params.len());
    let mut input_vars = Vec::new();

    for (idx, p) in ref_fn.params.iter().enumerate() {
        let pty = EquivTy::from_type_ref(&p.ty, dir).ok_or_else(|| {
            EquivEncodeErr::Unsupported(format!(
                "unsupported parameter type `{}` for `{}` in equivalence check",
                p.ty.format_dekker(),
                p.name
            ))
        })?;
        match &pty {
            EquivTy::Int { signed, bits } => {
                let smt_name = format!("in_{idx}_{}", sanitize_smt_ident(&p.name));
                enc.declare(&smt_name, &format!("(_ BitVec {bits})"));
                shared_params.push(SymVal::Bv {
                    smt: smt_name.clone(),
                    signed: *signed,
                    bits: *bits,
                    const_val: None,
                });
                input_vars.push((p.name.clone(), smt_name, pty));
            }
            EquivTy::Bool => {
                let smt_name = format!("in_{idx}_{}", sanitize_smt_ident(&p.name));
                enc.declare(&smt_name, "Bool");
                shared_params.push(SymVal::Bool {
                    smt: smt_name.clone(),
                    const_val: None,
                });
                input_vars.push((p.name.clone(), smt_name, pty));
            }
            EquivTy::Id(reg) => {
                let smt_name = format!("in_{idx}_{}", sanitize_smt_ident(&p.name));
                enc.declare(&smt_name, "(_ BitVec 32)");
                shared_params.push(SymVal::Id {
                    smt: smt_name.clone(),
                    region: reg.clone(),
                });
                input_vars.push((p.name.clone(), smt_name, pty));
            }
            EquivTy::Region(reg) => {
                enc.param_regions.insert(idx, reg.clone());
                shared_params.push(SymVal::Region(idx));
            }
            EquivTy::Unit => {
                shared_params.push(SymVal::Unit);
            }
        }
    }

    let (req_ref, req_ref_c) = enc.eval_requires_for_fn(ref_fn, &shared_params)?;
    let (req_opt, req_opt_c) = enc.eval_requires_for_fn(opt_fn, &shared_params)?;

    let ref_stack = BTreeSet::from([ref_fn.name.clone()]);
    let opt_stack = BTreeSet::from([opt_fn.name.clone()]);
    let empty_cols = BTreeMap::new();
    let ref_res = enc.eval_fn_body(ref_fn, &shared_params, &ret_ty, &empty_cols, &ref_stack, 0)?;
    let opt_res = enc.eval_fn_body(opt_fn, &shared_params, &ret_ty, &empty_cols, &opt_stack, 0)?;

    let mut diff_terms: Vec<String> = Vec::new();
    if req_opt_c != Some(true) {
        diff_terms.push(format!("(not {req_opt})"));
    }

    let any_may_trap = ref_res.trapped_const != Some(false) || opt_res.trapped_const != Some(false);
    enc.declare("ref_trapped", "Bool");
    enc.declare("opt_trapped", "Bool");
    enc.assert_eq("ref_trapped", &ref_res.trapped);
    enc.assert_eq("opt_trapped", &opt_res.trapped);
    if any_may_trap {
        diff_terms.push("(not (= ref_trapped opt_trapped))".to_string());
    }

    let guard_diff = |eq_neg: String| -> String {
        if any_may_trap {
            format!("(and (not ref_trapped) (not opt_trapped) {eq_neg})")
        } else {
            eq_neg
        }
    };

    if let Some(ret_sort) = ret_ty.smt_sort() {
        let ref_val = ref_res.ret_val.ok_or_else(|| {
            EquivEncodeErr::Unsupported(
                "missing symbolic return value for reference function".into(),
            )
        })?;
        let opt_val = opt_res.ret_val.ok_or_else(|| {
            EquivEncodeErr::Unsupported(
                "missing symbolic return value for optimized function".into(),
            )
        })?;
        let ref_s = ref_val
            .smt_expr()
            .ok_or_else(|| EquivEncodeErr::Unsupported("non-scalar return value".into()))?;
        let opt_s = opt_val
            .smt_expr()
            .ok_or_else(|| EquivEncodeErr::Unsupported("non-scalar return value".into()))?;
        enc.declare("ref_out", &ret_sort);
        enc.declare("opt_out", &ret_sort);
        enc.assert_eq("ref_out", ref_s);
        enc.assert_eq("opt_out", opt_s);
        diff_terms.push(guard_diff("(not (= ref_out opt_out))".to_string()));
    }

    let mut written_cols = Vec::new();
    let all_col_keys: BTreeSet<(usize, String)> = ref_res
        .final_cols
        .keys()
        .chain(opt_res.final_cols.keys())
        .cloned()
        .collect();
    for k in all_col_keys {
        let init_v = enc.get_or_init_col(k.0, &k.1)?;
        let rv = ref_res
            .final_cols
            .get(&k)
            .cloned()
            .unwrap_or_else(|| init_v.clone());
        let ov = opt_res.final_cols.get(&k).cloned().unwrap_or(init_v);
        let cty = rv
            .equiv_ty()
            .ok_or_else(|| EquivEncodeErr::Unsupported("non-scalar column value".into()))?;
        let csort = cty
            .smt_sort()
            .ok_or_else(|| EquivEncodeErr::Unsupported("unsorted column value".into()))?;
        let r_name = format!("ref_col_{}_{}", k.0, sanitize_smt_ident(&k.1));
        let o_name = format!("opt_col_{}_{}", k.0, sanitize_smt_ident(&k.1));
        enc.declare(&r_name, &csort);
        enc.declare(&o_name, &csort);
        enc.assert_eq(&r_name, rv.smt_expr().unwrap());
        enc.assert_eq(&o_name, ov.smt_expr().unwrap());
        diff_terms.push(guard_diff(format!("(not (= {r_name} {o_name}))")));
        let reg_label = enc
            .param_regions
            .get(&k.0)
            .cloned()
            .unwrap_or_else(|| format!("r{}", k.0));
        written_cols.push((format!("{reg_label}.{}", k.1), r_name, o_name, cty));
    }

    let mut out_params = Vec::new();
    for (idx, rp) in ref_fn.params.iter().enumerate() {
        if !matches!(rp.mode, ParamMode::Ref | ParamMode::Out) {
            continue;
        }
        let (Some(rv), Some(ov)) = (
            ref_res.final_out_params.get(&idx),
            opt_res.final_out_params.get(&idx),
        ) else {
            continue;
        };
        let pty = rv
            .equiv_ty()
            .ok_or_else(|| EquivEncodeErr::Unsupported("non-scalar ref/out parameter".into()))?;
        let Some(psort) = pty.smt_sort() else {
            continue;
        };
        let r_name = format!("ref_param_{idx}_{}", sanitize_smt_ident(&rp.name));
        let o_name = format!("opt_param_{idx}_{}", sanitize_smt_ident(&rp.name));
        enc.declare(&r_name, &psort);
        enc.declare(&o_name, &psort);
        enc.assert_eq(&r_name, rv.smt_expr().unwrap());
        enc.assert_eq(&o_name, ov.smt_expr().unwrap());
        diff_terms.push(guard_diff(format!("(not (= {r_name} {o_name}))")));
        out_params.push((rp.name.clone(), r_name, o_name, pty));
    }

    let divergence = if diff_terms.is_empty() {
        "false".to_string()
    } else if diff_terms.len() == 1 {
        diff_terms.remove(0)
    } else {
        format!("(or {})", diff_terms.join(" "))
    };

    // Include initial region columns in input witness list for clear counterexamples.
    for ((r_idx, col_name), init_val) in &enc.init_cols {
        if let (Some(smt_name), Some(ty)) = (init_val.smt_expr(), init_val.equiv_ty()) {
            let reg_label = enc
                .param_regions
                .get(r_idx)
                .cloned()
                .unwrap_or_else(|| format!("r{r_idx}"));
            input_vars.push((format!("{reg_label}.{col_name}"), smt_name.to_string(), ty));
        }
    }

    let mut smt2 = String::new();
    let _ = writeln!(
        smt2,
        "; Dekker Equivalence Claim: {}",
        sanitize_smt_comment(description)
    );
    let _ = writeln!(
        smt2,
        "; verify equivalence({}, {})",
        sanitize_smt_comment(&ref_fn.name),
        sanitize_smt_comment(&opt_fn.name)
    );
    smt2.push_str("(set-logic QF_BV)\n");
    for d in &enc.decls {
        let _ = writeln!(smt2, "{d}");
    }
    for a in &enc.asserts {
        let _ = writeln!(smt2, "{a}");
    }
    if req_ref_c != Some(true) {
        let _ = writeln!(smt2, "(assert {req_ref})");
    }
    let _ = writeln!(smt2, "(assert {divergence})");
    smt2.push_str("(check-sat)\n");

    Ok(EquivBuilt {
        smt2,
        input_vars,
        ret_ty,
        written_cols,
        out_params,
    })
}

fn format_model_val(raw: &str, ty: &EquivTy) -> String {
    match ty {
        EquivTy::Int { signed, bits } => parse_bv_model_value(raw, *signed, *bits)
            .map_or_else(|| raw.to_string(), |v| v.to_string()),
        EquivTy::Id(_) => {
            parse_bv_model_value(raw, false, 32).map_or_else(|| raw.to_string(), |v| v.to_string())
        }
        EquivTy::Bool | EquivTy::Unit | EquivTy::Region(_) => raw.to_string(),
    }
}

fn format_equiv_counterexample(
    ref_name: &str,
    opt_name: &str,
    built: &EquivBuilt,
    model: Option<&BTreeMap<String, String>>,
    detail: Option<&str>,
) -> String {
    let Some(m) = model else {
        if let Some(d) = detail {
            return format!("equivalence violated for `{ref_name}` vs `{opt_name}`: {d}");
        }
        return format!("equivalence violated for `{ref_name}` vs `{opt_name}`");
    };
    let mut inputs = Vec::new();
    for (disp, smt_name, ty) in &built.input_vars {
        if let Some(raw) = m.get(smt_name) {
            inputs.push(format!("{disp} = {}", format_model_val(raw, ty)));
        }
    }
    let mut parts = Vec::new();
    if !inputs.is_empty() {
        parts.push(format!("inputs ({})", inputs.join(", ")));
    }
    let r_trap = m.get("ref_trapped").map(String::as_str);
    let o_trap = m.get("opt_trapped").map(String::as_str);
    let trap_diverged = matches!(
        (r_trap, o_trap),
        (Some("true"), Some("false")) | (Some("false"), Some("true"))
    );
    if trap_diverged {
        parts.push(format!(
            "ref_trapped = {}, opt_trapped = {}",
            r_trap.unwrap_or("false"),
            o_trap.unwrap_or("false")
        ));
    } else {
        if let (Some(r_raw), Some(o_raw)) = (m.get("ref_out"), m.get("opt_out")) {
            parts.push(format!(
                "ref_out = {}, opt_out = {}",
                format_model_val(r_raw, &built.ret_ty),
                format_model_val(o_raw, &built.ret_ty)
            ));
        }
        for (label, r_smt, o_smt, cty) in &built.written_cols {
            if let (Some(r_raw), Some(o_raw)) = (m.get(r_smt), m.get(o_smt)) {
                let rv = format_model_val(r_raw, cty);
                let ov = format_model_val(o_raw, cty);
                if rv != ov {
                    parts.push(format!("{label}: ref = {rv}, opt = {ov}"));
                }
            }
        }
        for (label, r_smt, o_smt, pty) in &built.out_params {
            if let (Some(r_raw), Some(o_raw)) = (m.get(r_smt), m.get(o_smt)) {
                let rv = format_model_val(r_raw, pty);
                let ov = format_model_val(o_raw, pty);
                if rv != ov {
                    parts.push(format!("param {label}: ref = {rv}, opt = {ov}"));
                }
            }
        }
    }
    if parts.is_empty() {
        if let Some(d) = detail {
            format!("equivalence violated for `{ref_name}` vs `{opt_name}`: {d}")
        } else {
            format!("equivalence violated for `{ref_name}` vs `{opt_name}`")
        }
    } else {
        format!(
            "equivalence violated for `{ref_name}` vs `{opt_name}`: {}",
            parts.join("; ")
        )
    }
}
