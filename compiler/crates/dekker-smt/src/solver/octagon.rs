#![forbid(unsafe_code)]

//! Interval & Octagon (`±x ± y <= c`) Difference-Bound Matrix (DBM) theory pre-pass
//! with tight integer closure (`floor(c / 2)` unary strengthening).

use std::collections::{BTreeMap, BTreeSet};

use super::rat::{gcd_i128, LinConstraintKind, NamedLinConstraint, Rat};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OctagonCheck {
    /// Consistent under interval + octagon closure.
    /// When `witness` is `Some(...)`, every input constraint was purely unary/octagon
    /// and the witness satisfies all of them directly without needing Simplex.
    Consistent {
        intervals: BTreeMap<String, (Option<i128>, Option<i128>)>,
        witness: Option<BTreeMap<String, i128>>,
    },
    /// Unsatisfiable subset of `NamedLinConstraint.id`s.
    Unsat(Vec<usize>),
    /// Too many variables or arithmetic overflow; fall through to Simplex.
    Inconclusive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProvenancedBound {
    pub(crate) val: i128,
    pub(crate) reasons: BTreeSet<usize>,
}

pub(crate) type ProvenancedIntervalPair = (Option<ProvenancedBound>, Option<ProvenancedBound>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DetailedOctagonCheck {
    Consistent {
        intervals: BTreeMap<String, ProvenancedIntervalPair>,
        witness: Option<BTreeMap<String, i128>>,
    },
    Unsat(Vec<usize>),
    Inconclusive,
}

#[derive(Clone, Debug)]
struct NormConstraint {
    id: usize,
    /// Non-zero `(var_idx, coeff)` pairs in ascending `var_idx` order with `gcd(|coeff|) == 1`.
    terms: Vec<(usize, i128)>,
    /// Normalized right-hand side for `sum(coeff_i * x_i) <= rhs` or `== rhs`.
    rhs: i128,
    kind: LinConstraintKind,
}

#[derive(Clone, Debug)]
struct DbmEntry {
    weight: i128,
    prov: BTreeSet<usize>,
}

const MAX_OCTAGON_VARS: usize = 64;

pub fn propagate_octagon(vars: &[String], constraints: &[NamedLinConstraint]) -> OctagonCheck {
    match propagate_octagon_detailed(vars, constraints) {
        DetailedOctagonCheck::Consistent { intervals, witness } => {
            let plain_intervals = intervals
                .into_iter()
                .map(|(k, (lo, hi))| (k, (lo.map(|b| b.val), hi.map(|b| b.val))))
                .collect();
            OctagonCheck::Consistent {
                intervals: plain_intervals,
                witness,
            }
        }
        DetailedOctagonCheck::Unsat(core) => OctagonCheck::Unsat(core),
        DetailedOctagonCheck::Inconclusive => OctagonCheck::Inconclusive,
    }
}

pub(crate) fn propagate_octagon_detailed(
    vars: &[String],
    constraints: &[NamedLinConstraint],
) -> DetailedOctagonCheck {
    let mut all_vars: Vec<String> = Vec::with_capacity(vars.len());
    let mut var_to_idx: BTreeMap<String, usize> = BTreeMap::new();

    for v in vars {
        if !var_to_idx.contains_key(v) {
            let idx = all_vars.len();
            var_to_idx.insert(v.clone(), idx);
            all_vars.push(v.clone());
        }
    }
    for c in constraints {
        for (v, coeff) in &c.coeffs {
            if !coeff.is_zero() && !var_to_idx.contains_key(v) {
                let idx = all_vars.len();
                var_to_idx.insert(v.clone(), idx);
                all_vars.push(v.clone());
            }
        }
    }

    let mut norm_constraints = Vec::with_capacity(constraints.len());
    for c in constraints {
        match normalize_constraint(c, &var_to_idx) {
            NormOutcome::Trivial => {}
            NormOutcome::Unsat(id) => return DetailedOctagonCheck::Unsat(vec![id]),
            NormOutcome::Overflow => return DetailedOctagonCheck::Inconclusive,
            NormOutcome::Normalized(nc) => norm_constraints.push(nc),
        }
    }

    if all_vars.len() > MAX_OCTAGON_VARS {
        return propagate_unary_only(&all_vars, &norm_constraints, constraints);
    }

    propagate_dbm(&all_vars, &norm_constraints, constraints)
}

enum NormOutcome {
    Trivial,
    Unsat(usize),
    Overflow,
    Normalized(NormConstraint),
}

fn checked_lcm_pos(a: i128, b: i128) -> Option<i128> {
    if a <= 0 || b <= 0 {
        return None;
    }
    let g = gcd_i128(a, b)?;
    (a / g).checked_mul(b)
}

fn normalize_constraint(
    c: &NamedLinConstraint,
    var_to_idx: &BTreeMap<String, usize>,
) -> NormOutcome {
    let Some(constant) = Rat::new(c.constant.n, c.constant.d) else {
        return NormOutcome::Overflow;
    };

    let mut rat_terms: Vec<(usize, Rat)> = Vec::new();
    for (name, raw_coeff) in &c.coeffs {
        let Some(coeff) = Rat::new(raw_coeff.n, raw_coeff.d) else {
            return NormOutcome::Overflow;
        };
        if !coeff.is_zero() {
            let Some(&idx) = var_to_idx.get(name) else {
                return NormOutcome::Overflow;
            };
            rat_terms.push((idx, coeff));
        }
    }

    if rat_terms.is_empty() {
        let unsat = match c.kind {
            LinConstraintKind::EqZero => !constant.is_zero(),
            LinConstraintKind::LeZero => constant.is_positive(),
        };
        return if unsat {
            NormOutcome::Unsat(c.id)
        } else {
            NormOutcome::Trivial
        };
    }

    rat_terms.sort_by_key(|&(idx, _)| idx);

    let mut lcm = constant.d;
    for &(_, r) in &rat_terms {
        let Some(next_lcm) = checked_lcm_pos(lcm, r.d) else {
            return NormOutcome::Overflow;
        };
        lcm = next_lcm;
    }

    let Some(big_a) = constant.n.checked_mul(lcm / constant.d) else {
        return NormOutcome::Overflow;
    };
    let Some(mut rhs) = big_a.checked_neg() else {
        return NormOutcome::Overflow;
    };

    let mut terms: Vec<(usize, i128)> = Vec::with_capacity(rat_terms.len());
    let mut g: i128 = 0;
    for &(idx, r) in &rat_terms {
        let Some(a_i) = r.n.checked_mul(lcm / r.d) else {
            return NormOutcome::Overflow;
        };
        let Some(abs_a) = a_i.checked_abs() else {
            return NormOutcome::Overflow;
        };
        if g == 0 {
            g = abs_a;
        } else if g > 1 {
            let Some(next_g) = gcd_i128(g, abs_a) else {
                return NormOutcome::Overflow;
            };
            g = next_g;
        }
        terms.push((idx, a_i));
    }

    if g <= 0 {
        return NormOutcome::Overflow;
    }

    if g > 1 {
        match c.kind {
            LinConstraintKind::EqZero => {
                if rhs % g != 0 {
                    return NormOutcome::Unsat(c.id);
                }
                rhs /= g;
            }
            LinConstraintKind::LeZero => {
                let Some(tight_rhs) = rhs.checked_div_euclid(g) else {
                    return NormOutcome::Overflow;
                };
                rhs = tight_rhs;
            }
        }
        for (_, coeff) in &mut terms {
            *coeff /= g;
        }
    }

    NormOutcome::Normalized(NormConstraint {
        id: c.id,
        terms,
        rhs,
        kind: c.kind,
    })
}

fn tighten_lower_bound(slot: &mut Option<ProvenancedBound>, val: i128, id: usize) {
    let should_replace = match slot {
        None => true,
        Some(cur) => val > cur.val || (val == cur.val && cur.reasons.len() > 1),
    };
    if should_replace {
        let mut reasons = BTreeSet::new();
        reasons.insert(id);
        *slot = Some(ProvenancedBound { val, reasons });
    }
}

fn tighten_upper_bound(slot: &mut Option<ProvenancedBound>, val: i128, id: usize) {
    let should_replace = match slot {
        None => true,
        Some(cur) => val < cur.val || (val == cur.val && cur.reasons.len() > 1),
    };
    if should_replace {
        let mut reasons = BTreeSet::new();
        reasons.insert(id);
        *slot = Some(ProvenancedBound { val, reasons });
    }
}

fn apply_unary_ineq(
    lo: &mut [Option<ProvenancedBound>],
    hi: &mut [Option<ProvenancedBound>],
    var_idx: usize,
    sign: i128,
    rhs: i128,
    id: usize,
) -> Option<()> {
    if sign == 1 {
        tighten_upper_bound(&mut hi[var_idx], rhs, id);
        Some(())
    } else if sign == -1 {
        let lb = rhs.checked_neg()?;
        tighten_lower_bound(&mut lo[var_idx], lb, id);
        Some(())
    } else {
        None
    }
}

fn clamp_toward_zero(lo: Option<i128>, hi: Option<i128>) -> Option<i128> {
    match (lo, hi) {
        (Some(l), Some(u)) => {
            if l > u {
                None
            } else {
                Some(0_i128.clamp(l, u))
            }
        }
        (Some(l), None) => Some(0_i128.max(l)),
        (None, Some(u)) => Some(0_i128.min(u)),
        (None, None) => Some(0),
    }
}

fn verify_int_constraints(
    constraints: &[NamedLinConstraint],
    assignment: &BTreeMap<String, i128>,
) -> Option<bool> {
    for c in constraints {
        let mut acc = Rat::new(c.constant.n, c.constant.d)?;
        for (name, raw_coeff) in &c.coeffs {
            let coeff = Rat::new(raw_coeff.n, raw_coeff.d)?;
            if coeff.is_zero() {
                continue;
            }
            let &val = assignment.get(name)?;
            let term = coeff.checked_mul(Rat::int(val))?;
            acc = acc.checked_add(term)?;
        }
        let ok = match c.kind {
            LinConstraintKind::EqZero => acc.is_zero(),
            LinConstraintKind::LeZero => !acc.is_positive(),
        };
        if !ok {
            return Some(false);
        }
    }
    Some(true)
}

fn propagate_unary_only(
    all_vars: &[String],
    norm_constraints: &[NormConstraint],
    orig_constraints: &[NamedLinConstraint],
) -> DetailedOctagonCheck {
    let n = all_vars.len();
    let mut lo: Vec<Option<ProvenancedBound>> = vec![None; n];
    let mut hi: Vec<Option<ProvenancedBound>> = vec![None; n];
    let mut all_unary = true;

    for nc in norm_constraints {
        if nc.terms.len() == 1 {
            let (var_idx, sign) = nc.terms[0];
            if apply_unary_ineq(&mut lo, &mut hi, var_idx, sign, nc.rhs, nc.id).is_none() {
                return DetailedOctagonCheck::Inconclusive;
            }
            if nc.kind == LinConstraintKind::EqZero {
                let Some(neg_sign) = sign.checked_neg() else {
                    return DetailedOctagonCheck::Inconclusive;
                };
                let Some(neg_rhs) = nc.rhs.checked_neg() else {
                    return DetailedOctagonCheck::Inconclusive;
                };
                if apply_unary_ineq(&mut lo, &mut hi, var_idx, neg_sign, neg_rhs, nc.id).is_none() {
                    return DetailedOctagonCheck::Inconclusive;
                }
            }
        } else {
            all_unary = false;
        }
    }

    let mut best_conflict: Option<BTreeSet<usize>> = None;
    for (l_opt, u_opt) in lo.iter().zip(hi.iter()) {
        if let (Some(l), Some(u)) = (l_opt, u_opt) {
            if l.val > u.val {
                let mut core = l.reasons.clone();
                core.extend(u.reasons.iter().copied());
                let take = match &best_conflict {
                    None => true,
                    Some(cur) => (core.len(), &core) < (cur.len(), cur),
                };
                if take {
                    best_conflict = Some(core);
                }
            }
        }
    }
    if let Some(core) = best_conflict {
        return DetailedOctagonCheck::Unsat(core.into_iter().collect());
    }

    let witness = if all_unary {
        let mut assignment = BTreeMap::new();
        for (idx, name) in all_vars.iter().enumerate() {
            let Some(val) = clamp_toward_zero(
                lo[idx].as_ref().map(|b| b.val),
                hi[idx].as_ref().map(|b| b.val),
            ) else {
                return DetailedOctagonCheck::Inconclusive;
            };
            assignment.insert(name.clone(), val);
        }
        match verify_int_constraints(orig_constraints, &assignment) {
            Some(true) => Some(assignment),
            Some(false) | None => return DetailedOctagonCheck::Inconclusive,
        }
    } else {
        None
    };

    let mut intervals = BTreeMap::new();
    for (idx, name) in all_vars.iter().enumerate() {
        intervals.insert(name.clone(), (lo[idx].clone(), hi[idx].clone()));
    }

    DetailedOctagonCheck::Consistent { intervals, witness }
}

fn add_dbm_edge(
    dbm: &mut [Option<DbmEntry>],
    num_nodes: usize,
    u: usize,
    v: usize,
    weight: i128,
    id: usize,
) {
    let cell = &mut dbm[u * num_nodes + v];
    let replace = match cell {
        None => true,
        Some(cur) => weight < cur.weight || (weight == cur.weight && 1 < cur.prov.len()),
    };
    if replace {
        let mut prov = BTreeSet::new();
        prov.insert(id);
        *cell = Some(DbmEntry { weight, prov });
    }
}

fn add_dbm_unary_ineq(
    dbm: &mut [Option<DbmEntry>],
    num_nodes: usize,
    i: usize,
    sign: i128,
    rhs: i128,
    id: usize,
) -> Option<()> {
    let w2 = rhs.checked_mul(2)?;
    let pos = if sign > 0 { 2 * i } else { 2 * i + 1 };
    let neg = pos ^ 1;
    add_dbm_edge(dbm, num_nodes, neg, pos, w2, id);
    Some(())
}

fn add_dbm_binary_ineq(
    dbm: &mut [Option<DbmEntry>],
    num_nodes: usize,
    terms: ((usize, i128), (usize, i128)),
    rhs: i128,
    id: usize,
) {
    let ((i, s_i), (j, s_j)) = terms;
    let pos_i = if s_i > 0 { 2 * i } else { 2 * i + 1 };
    let neg_i = pos_i ^ 1;
    let pos_j = if s_j > 0 { 2 * j } else { 2 * j + 1 };
    let neg_j = pos_j ^ 1;
    add_dbm_edge(dbm, num_nodes, neg_j, pos_i, rhs, id);
    add_dbm_edge(dbm, num_nodes, neg_i, pos_j, rhs, id);
}

fn best_negative_diagonal(dbm: &[Option<DbmEntry>], num_nodes: usize) -> Option<Vec<usize>> {
    let mut best: Option<&BTreeSet<usize>> = None;
    for u in 0..num_nodes {
        if let Some(entry) = &dbm[u * num_nodes + u] {
            if entry.weight < 0 {
                let take = match best {
                    None => true,
                    Some(cur) => (entry.prov.len(), &entry.prov) < (cur.len(), cur),
                };
                if take {
                    best = Some(&entry.prov);
                }
            }
        }
    }
    best.map(|p| p.iter().copied().collect())
}
