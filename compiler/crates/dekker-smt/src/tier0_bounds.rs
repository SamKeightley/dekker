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
