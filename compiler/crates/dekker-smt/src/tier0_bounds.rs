#![forbid(unsafe_code)]

//! Tier-0 Fast Polynomial Local `QF_LIA` / Octagon & Dominator-Coalesced
//! Wire/Slice Bounds Verifier (`P3.2` + `Binchkn U2`).

use std::collections::{BTreeMap, BTreeSet};

use crate::solver::octagon::{propagate_octagon, OctagonCheck};
use crate::solver::rat::{LinConstraintKind, NamedLinConstraint, Rat};
use crate::ssa_cfg::{
    lower_fn_to_ssa_cfg, BlockId, SafetyCheckKind, SignedArithOp, SsaBinOp, SsaCheckSite, SsaExpr,
    SsaFnCfg, SsaInst, SsaSort, SsaTerminator, SsaUnOp, SsaVar, UnsignedArithOp,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tier0Reason {
    /// Discharged by dominator-tree interval / octagon closure.
    OctagonInterval,
    /// Discharged by dominator-coalesced max-offset wire/slice bound (`offset + width <= max_checked <= len`).
    DominatorCoalescedBound { max_needed: u32 },
    /// Discharged by algebraic division-guarded multiplication lemma (`b != 0 && a <= MAX / b => a * b <= MAX`).
    AlgebraicDivGuardedMul,
    /// Discharged by bounded stride / monotone loop-counter invariant.
    BoundedLoopCounter,
}

#[derive(Debug, Clone, Default)]
pub struct Tier0Report {
    /// Keyed by `(BlockId, instruction_index_in_block)` -> discharge reason.
    pub discharged: BTreeMap<(BlockId, usize), Tier0Reason>,
    /// Coalesced wire/slice groups: `(BlockId, inst_idx)` sites subsumed by a dominating check.
    pub coalesced_subsumed_count: usize,
}

#[derive(Clone, Default)]
struct DomBlockState {
    verified_min: BTreeMap<String, u64>,
    facts: Vec<SsaExpr>,
    const_ints: BTreeMap<String, i128>,
    has_loop_fact: bool,
}

pub fn analyze_tier0_bounds(cfg: &SsaFnCfg) -> Tier0Report {
    let mut report = Tier0Report::default();
    if cfg.blocks.is_empty() {
        return report;
    }
    let preds = build_preds_map(cfg);
    let mut dom_children: Vec<Vec<BlockId>> = vec![Vec::new(); cfg.blocks.len()];
    for block in &cfg.blocks {
        if block.id == cfg.entry {
            continue;
        }
        if let Some(idom) = block.idom {
            if idom != block.id && idom.0 < dom_children.len() {
                dom_children[idom.0].push(block.id);
            }
        }
    }

    let mut exit_states: BTreeMap<BlockId, DomBlockState> = BTreeMap::new();
    let mut stack = vec![cfg.entry];
    let mut visited = BTreeSet::new();

    while let Some(bid) = stack.pop() {
        if !visited.insert(bid) {
            continue;
        }
        let Some(block) = cfg.blocks.get(bid.0) else {
            continue;
        };
        let mut state = block
            .idom
            .and_then(|p| exit_states.get(&p).cloned())
            .unwrap_or_default();

        // Seed branch edge facts ONLY when `idom` is the sole non-back-edge predecessor
        // of `bid` and its branch targets are distinct (matching branch polarity).
        if let Some(parent_id) = block.idom {
            if let Some(block_preds) = preds.get(&bid) {
                if block_preds.len() == 1 && block_preds[0] == parent_id {
                    if let Some(parent_block) = cfg.blocks.get(parent_id.0) {
                        if let SsaTerminator::Branch {
                            cond,
                            then_bb,
                            else_bb,
                        } = &parent_block.term
                        {
                            if then_bb != else_bb {
                                if *then_bb == bid {
                                    record_fact(cond, &mut state);
                                } else if *else_bb == bid {
                                    let neg = negate_expr(cond);
                                    record_fact(&neg, &mut state);
                                }
                            }
                        }
                    }
                }
            }
        }

        for (idx, inst) in block.insts.iter().enumerate() {
            match inst {
                SsaInst::Assume { pred, reason } => {
                    if reason.starts_with("loop_") || reason == "for_range" {
                        state.has_loop_fact = true;
                    }
                    record_fact(pred, &mut state);
                }
                SsaInst::Assign { dst, val } => {
                    if let SsaExpr::IntConst(c) = val {
                        state.const_ints.insert(dst.smt_name(), *c);
                    } else if let SsaExpr::Var(src) = val {
                        if let Some(&c) = state.const_ints.get(&src.smt_name()) {
                            state.const_ints.insert(dst.smt_name(), c);
                        }
                    }
                    if dst.sort.is_int() && linearize(val).is_some() {
                        state.facts.push(SsaExpr::Binary {
                            op: SsaBinOp::Eq,
                            lhs: Box::new(SsaExpr::Var(dst.clone())),
                            rhs: Box::new(val.clone()),
                            sort: SsaSort::Bool,
                        });
                    }
                }
                SsaInst::Check(site) => {
                    if let (Some(needed), Some(carrier)) =
                        (needed_len(site, &state.const_ints), len_carrier(site))
                    {
                        if let Some(&have) = state.verified_min.get(&carrier) {
                            if needed <= have {
                                report.discharged.insert(
                                    (block.id, idx),
                                    Tier0Reason::DominatorCoalescedBound {
                                        max_needed: u32::try_from(have).unwrap_or(u32::MAX),
                                    },
                                );
                                report.coalesced_subsumed_count += 1;
                            }
                        }
                    }
                    if let SafetyCheckKind::UnsignedOverflow {
                        op: UnsignedArithOp::Mul,
                        bits,
                    } = site.kind
                    {
                        if mul_div_guarded(site, bits, &state.facts, &state.const_ints) {
                            report
                                .discharged
                                .insert((block.id, idx), Tier0Reason::AlgebraicDivGuardedMul);
                            continue;
                        }
                    }
                    if let SafetyCheckKind::UnsignedOverflow {
                        op: UnsignedArithOp::Add,
                        bits,
                    } = site.kind
                    {
                        if add_max_guarded(site, bits, &state.facts, &state.const_ints) {
                            report
                                .discharged
                                .insert((block.id, idx), Tier0Reason::OctagonInterval);
                            continue;
                        }
                    }
                    if !report.discharged.contains_key(&(block.id, idx))
                        && octagon_discharges(cfg, site, &state.facts)
                    {
                        let reason = if state.has_loop_fact {
                            Tier0Reason::BoundedLoopCounter
                        } else {
                            Tier0Reason::OctagonInterval
                        };
                        report.discharged.insert((block.id, idx), reason);
                    }
                }
            }
        }

        exit_states.insert(bid, state);
        if let Some(children) = dom_children.get(bid.0) {
            for &child in children.iter().rev() {
                stack.push(child);
            }
        }
    }

    report
}

fn build_preds_map(cfg: &SsaFnCfg) -> BTreeMap<BlockId, Vec<BlockId>> {
    let mut preds: BTreeMap<BlockId, Vec<BlockId>> = BTreeMap::new();
    for block in &cfg.blocks {
        match &block.term {
            SsaTerminator::Goto(d) => {
                preds.entry(*d).or_default().push(block.id);
            }
            SsaTerminator::Branch {
                then_bb, else_bb, ..
            } => {
                preds.entry(*then_bb).or_default().push(block.id);
                if else_bb != then_bb {
                    preds.entry(*else_bb).or_default().push(block.id);
                }
            }
            _ => {}
        }
    }
    preds
}

fn negate_expr(expr: &SsaExpr) -> SsaExpr {
    if let SsaExpr::Unary {
        op: SsaUnOp::Not,
        rhs,
        ..
    } = expr
    {
        return (**rhs).clone();
    }
    SsaExpr::Unary {
        op: SsaUnOp::Not,
        rhs: Box::new(expr.clone()),
        sort: SsaSort::Bool,
    }
}

fn record_fact(pred: &SsaExpr, state: &mut DomBlockState) {
    for flat in flatten_conjuncts(pred) {
        seed_min_len(&flat, &state.const_ints, &mut state.verified_min);
        state.facts.push(flat);
    }
}

fn flatten_conjuncts(pred: &SsaExpr) -> Vec<SsaExpr> {
    match pred {
        SsaExpr::Binary {
            op: SsaBinOp::And,
            lhs,
            rhs,
            ..
        } => {
            let mut out = flatten_conjuncts(lhs);
            out.extend(flatten_conjuncts(rhs));
            out
        }
        SsaExpr::Unary {
            op: SsaUnOp::Not,
            rhs,
            ..
        } => match rhs.as_ref() {
            SsaExpr::Unary {
                op: SsaUnOp::Not,
                rhs: inner,
                ..
            } => flatten_conjuncts(inner),
            SsaExpr::Binary {
                op: SsaBinOp::Or,
                lhs,
                rhs: or_rhs,
                ..
            } => {
                let mut out = flatten_conjuncts(&negate_expr(lhs));
                out.extend(flatten_conjuncts(&negate_expr(or_rhs)));
                out
            }
            _ => vec![pred.clone()],
        },
        other => vec![other.clone()],
    }
}

fn eval_const_int(expr: &SsaExpr, const_ints: &BTreeMap<String, i128>) -> Option<i128> {
    match expr {
        SsaExpr::IntConst(v) => Some(*v),
        SsaExpr::Var(v) => const_ints.get(&v.smt_name()).copied(),
        SsaExpr::Unary {
            op: SsaUnOp::Neg,
            rhs,
            ..
        } => eval_const_int(rhs, const_ints)?.checked_neg(),
        SsaExpr::Binary {
            op: SsaBinOp::Add,
            lhs,
            rhs,
            ..
        } => eval_const_int(lhs, const_ints)?.checked_add(eval_const_int(rhs, const_ints)?),
        SsaExpr::Binary {
            op: SsaBinOp::Sub,
            lhs,
            rhs,
            ..
        } => eval_const_int(lhs, const_ints)?.checked_sub(eval_const_int(rhs, const_ints)?),
        _ => None,
    }
}

fn carrier_name_of_len_expr(expr: &SsaExpr) -> Option<String> {
    match expr {
        SsaExpr::SpanLen(v) => Some(format!("len_{}", v.smt_name())),
        SsaExpr::ArenaUsed(v) => Some(format!("used_{}", v.smt_name())),
        _ => None,
    }
}

fn seed_min_len(
    pred: &SsaExpr,
    const_ints: &BTreeMap<String, i128>,
    verified: &mut BTreeMap<String, u64>,
) {
    match pred {
        SsaExpr::Unary {
            op: SsaUnOp::Not,
            rhs,
            ..
        } => match rhs.as_ref() {
            SsaExpr::Unary {
                op: SsaUnOp::Not,
                rhs: inner,
                ..
            } => seed_min_len(inner, const_ints, verified),
            SsaExpr::Binary { op, lhs, rhs, .. } => {
                let flipped = match op {
                    SsaBinOp::Lt => Some(SsaBinOp::Ge),
                    SsaBinOp::Le => Some(SsaBinOp::Gt),
                    SsaBinOp::Gt => Some(SsaBinOp::Le),
                    SsaBinOp::Ge => Some(SsaBinOp::Lt),
                    _ => None,
                };
                if let Some(fop) = flipped {
                    seed_min_len(
                        &SsaExpr::Binary {
                            op: fop,
                            lhs: lhs.clone(),
                            rhs: rhs.clone(),
                            sort: SsaSort::Bool,
                        },
                        const_ints,
                        verified,
                    );
                }
            }
            _ => {}
        },
        SsaExpr::Binary { op, lhs, rhs, .. } => match op {
            SsaBinOp::Ge | SsaBinOp::Gt | SsaBinOp::Eq => {
                if let (Some(carrier), Some(k)) = (
                    carrier_name_of_len_expr(lhs),
                    eval_const_int(rhs, const_ints),
                ) {
                    let raw = if *op == SsaBinOp::Gt {
                        k.checked_add(1)
                    } else {
                        Some(k)
                    };
                    if let Some(need) = raw.and_then(|n| u64::try_from(n).ok()) {
                        verified
                            .entry(carrier)
                            .and_modify(|x| *x = (*x).max(need))
                            .or_insert(need);
                    }
                } else if *op == SsaBinOp::Eq {
                    if let (Some(k), Some(carrier)) = (
                        eval_const_int(lhs, const_ints),
                        carrier_name_of_len_expr(rhs),
                    ) {
                        if let Ok(need) = u64::try_from(k) {
                            verified
                                .entry(carrier)
                                .and_modify(|x| *x = (*x).max(need))
                                .or_insert(need);
                        }
                    }
                }
            }
            SsaBinOp::Lt | SsaBinOp::Le => {
                if let (Some(k), Some(carrier)) = (
                    eval_const_int(lhs, const_ints),
                    carrier_name_of_len_expr(rhs),
                ) {
                    let raw = if *op == SsaBinOp::Lt {
                        k.checked_add(1)
                    } else {
                        Some(k)
                    };
                    if let Some(need) = raw.and_then(|n| u64::try_from(n).ok()) {
                        verified
                            .entry(carrier)
                            .and_modify(|x| *x = (*x).max(need))
                            .or_insert(need);
                    }
                }
            }
            _ => {}
        },
        _ => {}
    }
}

fn needed_len(site: &SsaCheckSite, const_ints: &BTreeMap<String, i128>) -> Option<u64> {
    match &site.kind {
        SafetyCheckKind::SliceBounds { is_subslice: false } => {
            let idx = eval_const_int(&site.lhs, const_ints)?;
            if idx < 0 {
                return None;
            }
            u64::try_from(idx.checked_add(1)?).ok()
        }
        SafetyCheckKind::SliceBounds { is_subslice: true } => {
            let start = eval_const_int(&site.lhs, const_ints)?;
            let len = eval_const_int(site.rhs.as_ref()?, const_ints)?;
            if start < 0 || len < 0 {
                return None;
            }
            u64::try_from(start.checked_add(len)?).ok()
        }
        SafetyCheckKind::WireBounds { needed_bytes } => {
            let off = eval_const_int(&site.lhs, const_ints)?;
            if off < 0 {
                return None;
            }
            u64::try_from(off.checked_add(i128::from(*needed_bytes))?).ok()
        }
        _ => None,
    }
}

fn len_carrier(site: &SsaCheckSite) -> Option<String> {
    match &site.kind {
        SafetyCheckKind::SliceBounds { is_subslice: true } => {
            site.extra.as_ref().and_then(carrier_name_of_len_expr)
        }
        SafetyCheckKind::SliceBounds { is_subslice: false }
        | SafetyCheckKind::WireBounds { .. } => {
            site.rhs.as_ref().and_then(carrier_name_of_len_expr)
        }
        _ => None,
    }
}

fn unsigned_max_u128(bits: u32) -> u128 {
    if bits == 0 {
        0
    } else if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    }
}

fn mul_div_guarded(
    site: &SsaCheckSite,
    bits: u32,
    facts: &[SsaExpr],
    const_ints: &BTreeMap<String, i128>,
) -> bool {
    let mut all = facts.to_vec();
    for g in &site.inline_guard {
        all.extend(flatten_conjuncts(g));
    }
    let lhs = &site.lhs;
    let Some(rhs) = site.rhs.as_ref() else {
        return false;
    };
    let max_val = unsigned_max_u128(bits);
    (all.iter().any(|f| proves_nonzero(f, rhs))
        && all
            .iter()
            .any(|f| proves_div_bound(f, lhs, rhs, max_val, const_ints)))
        || (all.iter().any(|f| proves_nonzero(f, lhs))
            && all
                .iter()
                .any(|f| proves_div_bound(f, rhs, lhs, max_val, const_ints)))
}

fn proves_nonzero(fact: &SsaExpr, val: &SsaExpr) -> bool {
    match fact {
        SsaExpr::Binary {
            op: SsaBinOp::Ne,
            lhs,
            rhs,
            ..
        } => {
            (lhs.as_ref() == val && matches!(rhs.as_ref(), SsaExpr::IntConst(0)))
                || (rhs.as_ref() == val && matches!(lhs.as_ref(), SsaExpr::IntConst(0)))
        }
        SsaExpr::Binary {
            op: SsaBinOp::Gt,
            lhs,
            rhs,
            ..
        } => lhs.as_ref() == val && matches!(rhs.as_ref(), SsaExpr::IntConst(0)),
        SsaExpr::Binary {
            op: SsaBinOp::Ge,
            lhs,
            rhs,
            ..
        } => lhs.as_ref() == val && matches!(rhs.as_ref(), SsaExpr::IntConst(k) if *k >= 1),
        SsaExpr::Unary {
            op: SsaUnOp::Not,
            rhs,
            ..
        } => match rhs.as_ref() {
            SsaExpr::Binary {
                op: SsaBinOp::Eq,
                lhs,
                rhs: z,
                ..
            } => {
                (lhs.as_ref() == val && matches!(z.as_ref(), SsaExpr::IntConst(0)))
                    || (z.as_ref() == val && matches!(lhs.as_ref(), SsaExpr::IntConst(0)))
            }
            SsaExpr::Binary {
                op: SsaBinOp::Le,
                lhs,
                rhs: z,
                ..
            } => lhs.as_ref() == val && matches!(z.as_ref(), SsaExpr::IntConst(0)),
            _ => false,
        },
        _ => false,
    }
}

fn proves_div_bound(
    fact: &SsaExpr,
    a: &SsaExpr,
    b: &SsaExpr,
    max_val: u128,
    const_ints: &BTreeMap<String, i128>,
) -> bool {
    match fact {
        SsaExpr::Binary {
            op: SsaBinOp::Le,
            lhs,
            rhs,
            ..
        } => lhs.as_ref() == a && is_max_div(rhs, b, max_val, const_ints),
        SsaExpr::Binary {
            op: SsaBinOp::Lt,
            lhs,
            rhs,
            ..
        } => lhs.as_ref() == a && is_max_div(rhs, b, max_val, const_ints),
        SsaExpr::Unary {
            op: SsaUnOp::Not,
            rhs,
            ..
        } => matches!(
            rhs.as_ref(),
            SsaExpr::Binary {
                op: SsaBinOp::Gt | SsaBinOp::Ge,
                lhs,
                rhs: d,
                ..
            } if lhs.as_ref() == a && is_max_div(d, b, max_val, const_ints)
        ),
        _ => false,
    }
}

fn is_max_div(
    expr: &SsaExpr,
    b: &SsaExpr,
    max_val: u128,
    const_ints: &BTreeMap<String, i128>,
) -> bool {
    match expr {
        SsaExpr::Binary {
            op: SsaBinOp::Div,
            lhs,
            rhs,
            ..
        } if rhs.as_ref() == b => {
            eval_const_int(lhs, const_ints).is_some_and(|num| num >= 0 && (num as u128) <= max_val)
        }
        _ => false,
    }
}

fn add_max_guarded(
    site: &SsaCheckSite,
    bits: u32,
    facts: &[SsaExpr],
    const_ints: &BTreeMap<String, i128>,
) -> bool {
    let Some(rhs) = site.rhs.as_ref() else {
        return false;
    };
    let max_val = unsigned_max_u128(bits);
    let mut all = facts.to_vec();
    for g in &site.inline_guard {
        all.extend(flatten_conjuncts(g));
    }
    all.iter().any(|fact| {
        proves_add_bound(fact, &site.lhs, rhs, max_val, const_ints)
            || proves_add_bound(fact, rhs, &site.lhs, max_val, const_ints)
    })
}

fn proves_add_bound(
    fact: &SsaExpr,
    a: &SsaExpr,
    b: &SsaExpr,
    max_val: u128,
    const_ints: &BTreeMap<String, i128>,
) -> bool {
    match fact {
        SsaExpr::Binary {
            op: SsaBinOp::Le | SsaBinOp::Lt,
            lhs,
            rhs,
            ..
        } => lhs.as_ref() == a && is_max_minus(rhs, b, max_val, const_ints),
        SsaExpr::Unary {
            op: SsaUnOp::Not,
            rhs,
            ..
        } => matches!(
            rhs.as_ref(),
            SsaExpr::Binary {
                op: SsaBinOp::Gt | SsaBinOp::Ge,
                lhs,
                rhs: d,
                ..
            } if lhs.as_ref() == a && is_max_minus(d, b, max_val, const_ints)
        ),
        _ => false,
    }
}

fn is_max_minus(
    expr: &SsaExpr,
    b: &SsaExpr,
    max_val: u128,
    const_ints: &BTreeMap<String, i128>,
) -> bool {
    match expr {
        SsaExpr::Binary {
            op: SsaBinOp::Sub,
            lhs,
            rhs,
            ..
        } if rhs.as_ref() == b => eval_const_int(lhs, const_ints)
            .is_some_and(|minuend| minuend >= 0 && (minuend as u128) <= max_val),
        _ => false,
    }
}

fn build_base_linear_constraints(
    cfg: &SsaFnCfg,
    site: &SsaCheckSite,
    facts: &[SsaExpr],
) -> (Vec<NamedLinConstraint>, usize) {
    let mut constraints = Vec::new();
    let mut id = 1usize;
    let mut mentioned_vars: BTreeMap<String, SsaSort> = BTreeMap::new();
    let mut nonneg_metrics: BTreeSet<String> = BTreeSet::new();

    for (_, pv) in &cfg.param_vars {
        mentioned_vars.insert(pv.smt_name(), pv.sort.clone());
    }
    for f in facts.iter().chain(site.inline_guard.iter()) {
        collect_expr_sorts(f, &mut mentioned_vars, &mut nonneg_metrics);
    }
    collect_expr_sorts(&site.lhs, &mut mentioned_vars, &mut nonneg_metrics);
    if let Some(rhs) = &site.rhs {
        collect_expr_sorts(rhs, &mut mentioned_vars, &mut nonneg_metrics);
    }
    if let Some(extra) = &site.extra {
        collect_expr_sorts(extra, &mut mentioned_vars, &mut nonneg_metrics);
    }

    for (name, sort) in &mentioned_vars {
        if let Some((lo, hi)) = sort.int_bounds() {
            // lo - var <= 0
            constraints.push(NamedLinConstraint {
                id,
                constant: Rat::int(lo),
                coeffs: BTreeMap::from([(name.clone(), Rat::int(-1))]),
                kind: LinConstraintKind::LeZero,
            });
            id += 1;
            // var - hi <= 0
            constraints.push(NamedLinConstraint {
                id,
                constant: Rat::int(-hi),
                coeffs: BTreeMap::from([(name.clone(), Rat::int(1))]),
                kind: LinConstraintKind::LeZero,
            });
            id += 1;
        }
    }
    for metric in &nonneg_metrics {
        constraints.push(NamedLinConstraint {
            id,
            constant: Rat::int(0),
            coeffs: BTreeMap::from([(metric.clone(), Rat::int(-1))]),
            kind: LinConstraintKind::LeZero,
        });
        id += 1;
    }

    for fact in facts.iter().chain(site.inline_guard.iter()) {
        for flat in flatten_conjuncts(fact) {
            if let Some(c) = linearize_pred(&flat, id) {
                constraints.push(c);
                id += 1;
            }
        }
    }
    (constraints, id)
}

fn collect_expr_sorts(
    expr: &SsaExpr,
    vars: &mut BTreeMap<String, SsaSort>,
    metrics: &mut BTreeSet<String>,
) {
    match expr {
        SsaExpr::Var(SsaVar {
            base,
            version,
            sort,
        }) => {
            let v = SsaVar {
                base: base.clone(),
                version: *version,
                sort: sort.clone(),
            };
            vars.insert(v.smt_name(), sort.clone());
        }
        SsaExpr::SpanLen(v) => {
            metrics.insert(format!("len_{}", v.smt_name()));
        }
        SsaExpr::ArenaUsed(v) => {
            metrics.insert(format!("used_{}", v.smt_name()));
        }
        SsaExpr::ArenaCap(v) => {
            metrics.insert(format!("cap_{}", v.smt_name()));
        }
        SsaExpr::Unary { rhs, .. } => collect_expr_sorts(rhs, vars, metrics),
        SsaExpr::Binary { lhs, rhs, .. } => {
            collect_expr_sorts(lhs, vars, metrics);
            collect_expr_sorts(rhs, vars, metrics);
        }
        SsaExpr::Ite {
            cond,
            then_val,
            else_val,
            ..
        } => {
            collect_expr_sorts(cond, vars, metrics);
            collect_expr_sorts(then_val, vars, metrics);
            collect_expr_sorts(else_val, vars, metrics);
        }
        SsaExpr::Conversion { src, .. } => collect_expr_sorts(src, vars, metrics),
        _ => {}
    }
}

fn octagon_discharges(cfg: &SsaFnCfg, site: &SsaCheckSite, facts: &[SsaExpr]) -> bool {
    let (base_constraints, next_id) = build_base_linear_constraints(cfg, site, facts);
    let Some(neg_branches) = negated_check_branches(site, next_id) else {
        return false;
    };
    if neg_branches.is_empty() {
        return false;
    }
    for goal in neg_branches {
        let mut constraints = base_constraints.clone();
        constraints.push(goal);
        let vars: Vec<String> = constraints
            .iter()
            .flat_map(|c| c.coeffs.keys().cloned())
            .collect();
        if !matches!(
            propagate_octagon(&vars, &constraints),
            OctagonCheck::Unsat(_)
        ) {
            return false;
        }
    }
    true
}

fn linearize_pred(pred: &SsaExpr, id: usize) -> Option<NamedLinConstraint> {
    match pred {
        SsaExpr::Unary {
            op: SsaUnOp::Not,
            rhs,
            ..
        } => match rhs.as_ref() {
            SsaExpr::Unary {
                op: SsaUnOp::Not,
                rhs: inner,
                ..
            } => linearize_pred(inner, id),
            SsaExpr::Binary {
                op: SsaBinOp::Lt,
                lhs,
                rhs,
                ..
            } => linearize_pred(
                &SsaExpr::Binary {
                    op: SsaBinOp::Ge,
                    lhs: lhs.clone(),
                    rhs: rhs.clone(),
                    sort: SsaSort::Bool,
                },
                id,
            ),
            SsaExpr::Binary {
                op: SsaBinOp::Le,
                lhs,
                rhs,
                ..
            } => linearize_pred(
                &SsaExpr::Binary {
                    op: SsaBinOp::Gt,
                    lhs: lhs.clone(),
                    rhs: rhs.clone(),
                    sort: SsaSort::Bool,
                },
                id,
            ),
            SsaExpr::Binary {
                op: SsaBinOp::Gt,
                lhs,
                rhs,
                ..
            } => linearize_pred(
                &SsaExpr::Binary {
                    op: SsaBinOp::Le,
                    lhs: lhs.clone(),
                    rhs: rhs.clone(),
                    sort: SsaSort::Bool,
                },
                id,
            ),
            SsaExpr::Binary {
                op: SsaBinOp::Ge,
                lhs,
                rhs,
                ..
            } => linearize_pred(
                &SsaExpr::Binary {
                    op: SsaBinOp::Lt,
                    lhs: lhs.clone(),
                    rhs: rhs.clone(),
                    sort: SsaSort::Bool,
                },
                id,
            ),
            _ => None,
        },
        SsaExpr::Binary { op, lhs, rhs, .. } => {
            let l = linearize(lhs)?;
            let r = linearize(rhs)?;
            let diff = l.checked_sub_lin(&r)?;
            match op {
                SsaBinOp::Le => Some(named_le(id, diff)),
                SsaBinOp::Lt => Some(named_le(id, diff.checked_add_const(1)?)),
                SsaBinOp::Ge => Some(named_le(id, diff.checked_scale(-1)?)),
                SsaBinOp::Gt => Some(named_le(id, diff.checked_scale(-1)?.checked_add_const(1)?)),
                SsaBinOp::Eq => Some(NamedLinConstraint {
                    id,
                    constant: Rat::int(diff.constant),
                    coeffs: diff.coeffs,
                    kind: LinConstraintKind::EqZero,
                }),
                _ => None,
            }
        }
        _ => None,
    }
}

fn negated_check_branches(site: &SsaCheckSite, id: usize) -> Option<Vec<NamedLinConstraint>> {
    match &site.kind {
        SafetyCheckKind::UnsignedUnderflow { .. } => {
            let l = linearize(&site.lhs)?;
            let r = linearize(site.rhs.as_ref()?)?;
            // violation: lhs < rhs <=> lhs - rhs + 1 <= 0
            Some(vec![named_le(
                id,
                l.checked_sub_lin(&r)?.checked_add_const(1)?,
            )])
        }
        SafetyCheckKind::UnsignedOverflow {
            op: UnsignedArithOp::Add,
            bits,
        } if *bits > 0 && *bits < 127 => {
            let l = linearize(&site.lhs)?;
            let r = linearize(site.rhs.as_ref()?)?;
            let max = (1i128 << *bits) - 1;
            // violation: lhs + rhs > max <=> max + 1 - lhs - rhs <= 0
            let sum = l.checked_add_lin(&r)?;
            Some(vec![named_le(
                id,
                sum.checked_scale(-1)?
                    .checked_add_const(max.checked_add(1)?)?,
            )])
        }
        SafetyCheckKind::SignedOverflow { op, bits } if *bits > 0 && *bits < 127 => {
            let min = -(1i128 << (*bits - 1));
            let max = (1i128 << (*bits - 1)) - 1;
            match op {
                SignedArithOp::Neg => {
                    let l = linearize(&site.lhs)?;
                    let diff = l.checked_add_const(-min)?;
                    Some(vec![NamedLinConstraint {
                        id,
                        constant: Rat::int(diff.constant),
                        coeffs: diff.coeffs,
                        kind: LinConstraintKind::EqZero,
                    }])
                }
                SignedArithOp::Add => {
                    let l = linearize(&site.lhs)?;
                    let r = linearize(site.rhs.as_ref()?)?;
                    let sum = l.checked_add_lin(&r)?;
                    // sum < min <=> sum - min + 1 <= 0; sum > max <=> max + 1 - sum <= 0
                    let low = named_le(id, sum.checked_add_const(1i128.checked_sub(min)?)?);
                    let high = named_le(id + 1, sum.checked_scale(-1)?.checked_add_const(max + 1)?);
                    Some(vec![low, high])
                }
                SignedArithOp::Sub => {
                    let l = linearize(&site.lhs)?;
                    let r = linearize(site.rhs.as_ref()?)?;
                    let diff = l.checked_sub_lin(&r)?;
                    let low = named_le(id, diff.checked_add_const(1i128.checked_sub(min)?)?);
                    let high =
                        named_le(id + 1, diff.checked_scale(-1)?.checked_add_const(max + 1)?);
                    Some(vec![low, high])
                }
                _ => None,
            }
        }
        SafetyCheckKind::DivByZero { .. } => {
            let r = linearize(site.rhs.as_ref()?)?;
            Some(vec![NamedLinConstraint {
                id,
                constant: Rat::int(r.constant),
                coeffs: r.coeffs,
                kind: LinConstraintKind::EqZero,
            }])
        }
        SafetyCheckKind::SliceBounds { is_subslice: false } => {
            let idx = linearize(&site.lhs)?;
            let len = linearize(site.rhs.as_ref()?)?;
            // violation: idx < 0 (idx + 1 <= 0) OR idx >= len (len - idx <= 0)
            let neg_idx = named_le(id, idx.checked_add_const(1)?);
            let oob_idx = named_le(id + 1, len.checked_sub_lin(&idx)?);
            Some(vec![neg_idx, oob_idx])
        }
        SafetyCheckKind::SliceBounds { is_subslice: true } => {
            let start = linearize(&site.lhs)?;
            let slice_len = linearize(site.rhs.as_ref()?)?;
            let cap = linearize(site.extra.as_ref()?)?;
            // violation: start < 0 OR slice_len < 0 OR start + slice_len > cap
            let neg_start = named_le(id, start.checked_add_const(1)?);
            let neg_len = named_le(id + 1, slice_len.checked_add_const(1)?);
            let sum = start.checked_add_lin(&slice_len)?;
            let oob = named_le(id + 2, cap.checked_sub_lin(&sum)?.checked_add_const(1)?);
            Some(vec![neg_start, neg_len, oob])
        }
        SafetyCheckKind::WireBounds { needed_bytes } => {
            let off = linearize(&site.lhs)?;
            let len = linearize(site.rhs.as_ref()?)?;
            // violation: off < 0 OR off + needed_bytes > len
            let neg_off = named_le(id, off.checked_add_const(1)?);
            let end = off.checked_add_const(i128::from(*needed_bytes))?;
            let oob = named_le(id + 1, len.checked_sub_lin(&end)?.checked_add_const(1)?);
            Some(vec![neg_off, oob])
        }
        _ => None,
    }
}

fn safety_condition_constraints(
    site: &SsaCheckSite,
    start_id: usize,
) -> Option<Vec<NamedLinConstraint>> {
    match &site.kind {
        SafetyCheckKind::WireBounds { needed_bytes } => {
            let off = linearize(&site.lhs)?;
            let len = linearize(site.rhs.as_ref()?)?;
            // off >= 0 <=> -off <= 0; off + needed_bytes <= len <=> off - len + needed_bytes <= 0
            let c1 = named_le(start_id, off.checked_scale(-1)?);
            let c2 = named_le(
                start_id + 1,
                off.checked_sub_lin(&len)?
                    .checked_add_const(i128::from(*needed_bytes))?,
            );
            Some(vec![c1, c2])
        }
        SafetyCheckKind::SliceBounds { is_subslice: false } => {
            let idx = linearize(&site.lhs)?;
            let len = linearize(site.rhs.as_ref()?)?;
            // idx >= 0 <=> -idx <= 0; idx + 1 <= len <=> idx - len + 1 <= 0
            let c1 = named_le(start_id, idx.checked_scale(-1)?);
            let c2 = named_le(
                start_id + 1,
                idx.checked_sub_lin(&len)?.checked_add_const(1)?,
            );
            Some(vec![c1, c2])
        }
        SafetyCheckKind::SliceBounds { is_subslice: true } => {
            let start = linearize(&site.lhs)?;
            let slice_len = linearize(site.rhs.as_ref()?)?;
            let cap = linearize(site.extra.as_ref()?)?;
            // start >= 0, slice_len >= 0, start + slice_len <= cap
            let c1 = named_le(start_id, start.checked_scale(-1)?);
            let c2 = named_le(start_id + 1, slice_len.checked_scale(-1)?);
            let c3 = named_le(
                start_id + 2,
                start.checked_add_lin(&slice_len)?.checked_sub_lin(&cap)?,
            );
            Some(vec![c1, c2, c3])
        }
        _ => None,
    }
}

#[derive(Clone)]
struct Lin {
    constant: i128,
    coeffs: BTreeMap<String, Rat>,
}

impl Lin {
    fn checked_add_lin(&self, other: &Self) -> Option<Self> {
        let mut coeffs = self.coeffs.clone();
        for (k, v) in &other.coeffs {
            let cur = coeffs.get(k).copied().unwrap_or_else(|| Rat::int(0));
            let next = cur.checked_add(*v)?;
            if next.is_zero() {
                coeffs.remove(k);
            } else {
                coeffs.insert(k.clone(), next);
            }
        }
        Some(Self {
            constant: self.constant.checked_add(other.constant)?,
            coeffs,
        })
    }

    fn checked_sub_lin(&self, other: &Self) -> Option<Self> {
        let mut out = self.clone();
        out.constant = out.constant.checked_sub(other.constant)?;
        for (k, v) in &other.coeffs {
            let cur = out.coeffs.get(k).copied().unwrap_or_else(|| Rat::int(0));
            let next = cur.checked_sub(*v)?;
            if next.is_zero() {
                out.coeffs.remove(k);
            } else {
                out.coeffs.insert(k.clone(), next);
            }
        }
        Some(out)
    }

    fn checked_add_const(&self, c: i128) -> Option<Self> {
        Some(Self {
            constant: self.constant.checked_add(c)?,
            coeffs: self.coeffs.clone(),
        })
    }

    fn checked_scale(&self, s: i128) -> Option<Self> {
        let mut coeffs = BTreeMap::new();
        for (k, v) in &self.coeffs {
            let scaled = v.checked_mul(Rat::int(s))?;
            if !scaled.is_zero() {
                coeffs.insert(k.clone(), scaled);
            }
        }
        Some(Self {
            constant: self.constant.checked_mul(s)?,
            coeffs,
        })
    }
}

fn linearize(expr: &SsaExpr) -> Option<Lin> {
    match expr {
        SsaExpr::IntConst(v) => Some(Lin {
            constant: *v,
            coeffs: BTreeMap::new(),
        }),
        SsaExpr::Var(v) => Some(Lin {
            constant: 0,
            coeffs: BTreeMap::from([(v.smt_name(), Rat::int(1))]),
        }),
        SsaExpr::SpanLen(v) => Some(Lin {
            constant: 0,
            coeffs: BTreeMap::from([(format!("len_{}", v.smt_name()), Rat::int(1))]),
        }),
        SsaExpr::ArenaUsed(v) => Some(Lin {
            constant: 0,
            coeffs: BTreeMap::from([(format!("used_{}", v.smt_name()), Rat::int(1))]),
        }),
        SsaExpr::ArenaCap(v) => Some(Lin {
            constant: 0,
            coeffs: BTreeMap::from([(format!("cap_{}", v.smt_name()), Rat::int(1))]),
        }),
        SsaExpr::Unary {
            op: SsaUnOp::Neg,
            rhs,
            ..
        } => linearize(rhs)?.checked_scale(-1),
        SsaExpr::Binary {
            op: SsaBinOp::Add,
            lhs,
            rhs,
            ..
        } => linearize(lhs)?.checked_add_lin(&linearize(rhs)?),
        SsaExpr::Binary {
            op: SsaBinOp::Sub,
            lhs,
            rhs,
            ..
        } => linearize(lhs)?.checked_sub_lin(&linearize(rhs)?),
        SsaExpr::Binary {
            op: SsaBinOp::Mul,
            lhs,
            rhs,
            ..
        } => {
            if let SsaExpr::IntConst(k) = lhs.as_ref() {
                linearize(rhs)?.checked_scale(*k)
            } else if let SsaExpr::IntConst(k) = rhs.as_ref() {
                linearize(lhs)?.checked_scale(*k)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn named_le(id: usize, lin: Lin) -> NamedLinConstraint {
    NamedLinConstraint {
        id,
        constant: Rat::int(lin.constant),
        coeffs: lin.coeffs,
        kind: LinConstraintKind::LeZero,
    }
}

/// Runs Tier-0 polynomial local `QF_LIA` / dominator-coalesced `must` and wire-bounds
/// verification during `dekker0 check` (`P3.2` / `Binchkn U2`).
pub fn check_module_tier0_wire_bounds(
    module: &dekker_front::ast::Module,
    dir: &dekker_dir::DirModule,
    diags: &mut dekker_front::diag::DiagnosticBag,
) {
    for func in &module.functions {
        check_fn_tier0_wire_bounds(func, &func.name, None, module, dir, diags);
    }
    for imp in &module.implements {
        for method in &imp.methods {
            let subject = format!("{}.{}", imp.target_ty, method.name);
            check_fn_tier0_wire_bounds(
                method,
                &subject,
                Some(imp.target_ty.as_str()),
                module,
                dir,
                diags,
            );
        }
    }
}

fn check_fn_tier0_wire_bounds(
    func: &dekker_front::ast::FnDecl,
    subject: &str,
    self_ty: Option<&str>,
    module: &dekker_front::ast::Module,
    dir: &dekker_dir::DirModule,
    diags: &mut dekker_front::diag::DiagnosticBag,
) {
    let Some(cfg) = lower_fn_to_ssa_cfg(func, subject, self_ty, module, dir) else {
        return;
    };
    let tier0 = analyze_tier0_bounds(&cfg);
    if cfg.blocks.is_empty() {
        return;
    }

    let preds = build_preds_map(&cfg);
    let mut dom_children: Vec<Vec<BlockId>> = vec![Vec::new(); cfg.blocks.len()];
    for block in &cfg.blocks {
        if block.id == cfg.entry {
            continue;
        }
        if let Some(idom) = block.idom {
            if idom != block.id && idom.0 < dom_children.len() {
                dom_children[idom.0].push(block.id);
            }
        }
    }

    let mut exit_states: BTreeMap<BlockId, DomBlockState> = BTreeMap::new();
    let mut stack = vec![cfg.entry];
    let mut visited = BTreeSet::new();

    while let Some(bid) = stack.pop() {
        if !visited.insert(bid) {
            continue;
        }
        let Some(block) = cfg.blocks.get(bid.0) else {
            continue;
        };
        let mut state = block
            .idom
            .and_then(|p| exit_states.get(&p).cloned())
            .unwrap_or_default();

        if let Some(parent_id) = block.idom {
            if let Some(block_preds) = preds.get(&bid) {
                if block_preds.len() == 1 && block_preds[0] == parent_id {
                    if let Some(parent_block) = cfg.blocks.get(parent_id.0) {
                        if let SsaTerminator::Branch {
                            cond,
                            then_bb,
                            else_bb,
                        } = &parent_block.term
                        {
                            if then_bb != else_bb {
                                if *then_bb == bid {
                                    record_fact(cond, &mut state);
                                } else if *else_bb == bid {
                                    let neg = negate_expr(cond);
                                    record_fact(&neg, &mut state);
                                }
                            }
                        }
                    }
                }
            }
        }

        for (idx, inst) in block.insts.iter().enumerate() {
            match inst {
                SsaInst::Assume { pred, reason } => {
                    if reason.starts_with("loop_") || reason == "for_range" {
                        state.has_loop_fact = true;
                    }
                    record_fact(pred, &mut state);
                }
                SsaInst::Assign { dst, val } => {
                    if let SsaExpr::IntConst(c) = val {
                        state.const_ints.insert(dst.smt_name(), *c);
                    } else if let SsaExpr::Var(src) = val {
                        if let Some(&c) = state.const_ints.get(&src.smt_name()) {
                            state.const_ints.insert(dst.smt_name(), c);
                        }
                    }
                    if dst.sort.is_int() && linearize(val).is_some() {
                        state.facts.push(SsaExpr::Binary {
                            op: SsaBinOp::Eq,
                            lhs: Box::new(SsaExpr::Var(dst.clone())),
                            rhs: Box::new(val.clone()),
                            sort: SsaSort::Bool,
                        });
                    }
                }
                SsaInst::Check(site) => {
                    if tier0.discharged.contains_key(&(block.id, idx)) {
                        continue;
                    }
                    if !matches!(
                        site.kind,
                        SafetyCheckKind::WireBounds { .. } | SafetyCheckKind::SliceBounds { .. }
                    ) {
                        continue;
                    }
                    if let Some(msg) = check_statically_refuted_bounds(&cfg, site, &state.facts) {
                        let span = site
                            .expr_id
                            .map(|eid| module.arena.expr_span(eid))
                            .or_else(|| site.stmt_id.map(|sid| module.arena.stmt_span(sid)))
                            .unwrap_or(func.span);
                        diags.error_with_repair(
                            "DK-E341",
                            "bounds",
                            msg,
                            span,
                            "guard wire and slice accesses with a dominating `must` or `if` length bound",
                            "ensure `offset >= 0` and `offset + width <= buf.len` before reading or slicing",
                        );
                    }
                }
            }
        }

        exit_states.insert(bid, state);
        if let Some(children) = dom_children.get(bid.0) {
            for &child in children.iter().rev() {
                stack.push(child);
            }
        }
    }
}

fn check_statically_refuted_bounds(
    cfg: &SsaFnCfg,
    site: &SsaCheckSite,
    facts: &[SsaExpr],
) -> Option<String> {
    let (base_constraints, next_id) = build_base_linear_constraints(cfg, site, facts);
    let safety = safety_condition_constraints(site, next_id)?;
    let base_vars: Vec<String> = base_constraints
        .iter()
        .flat_map(|c| c.coeffs.keys().cloned())
        .collect();
    let base_intervals = match propagate_octagon(&base_vars, &base_constraints) {
        OctagonCheck::Unsat(_) => {
            // Path itself is dead/contradictory; do not flag dead code as OOB.
            return None;
        }
        OctagonCheck::Consistent { intervals, .. } => Some(intervals),
        OctagonCheck::Inconclusive => None,
    };

    let mut combined = base_constraints;
    combined.extend(safety);
    let all_vars: Vec<String> = combined
        .iter()
        .flat_map(|c| c.coeffs.keys().cloned())
        .collect();
    if !matches!(
        propagate_octagon(&all_vars, &combined),
        OctagonCheck::Unsat(_)
    ) {
        return None;
    }

    let carrier_bound_note = len_carrier(site)
        .and_then(|carrier| {
            let (lo, hi) = *base_intervals.as_ref()?.get(&carrier)?;
            match (lo, hi) {
                (Some(l), Some(h)) if l == h => Some(format!("dominating length == {h}")),
                (_, Some(h)) => Some(format!("dominating length <= {h}")),
                _ => None,
            }
        })
        .unwrap_or_else(|| "dominating bounds".to_string());

    Some(match &site.kind {
        SafetyCheckKind::WireBounds { needed_bytes } => format!(
            "wire access `{}` requires {needed_bytes} byte(s) beyond guaranteed bounds ({carrier_bound_note})",
            site.source_expr
        ),
        SafetyCheckKind::SliceBounds { is_subslice: false } => format!(
            "slice index `{}` is statically out of bounds ({carrier_bound_note})",
            site.source_expr
        ),
        SafetyCheckKind::SliceBounds { is_subslice: true } => format!(
            "slice range `{}` is statically out of bounds ({carrier_bound_note})",
            site.source_expr
        ),
        _ => format!(
            "bounds check `{}` is statically violated ({carrier_bound_note})",
            site.source_expr
        ),
    })
}
