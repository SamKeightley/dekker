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

fn propagate_dbm(
    all_vars: &[String],
    norm_constraints: &[NormConstraint],
    orig_constraints: &[NamedLinConstraint],
) -> DetailedOctagonCheck {
    let n = all_vars.len();
    if n == 0 {
        let empty = BTreeMap::new();
        return match verify_int_constraints(orig_constraints, &empty) {
            Some(true) => DetailedOctagonCheck::Consistent {
                intervals: BTreeMap::new(),
                witness: Some(empty),
            },
            Some(false) | None => DetailedOctagonCheck::Inconclusive,
        };
    }

    let num_nodes = 2 * n;
    let mut dbm: Vec<Option<DbmEntry>> = vec![None; num_nodes * num_nodes];
    for u in 0..num_nodes {
        dbm[u * num_nodes + u] = Some(DbmEntry {
            weight: 0,
            prov: BTreeSet::new(),
        });
    }

    let mut all_octagon = true;
    for nc in norm_constraints {
        match *nc.terms.as_slice() {
            [(i, s_i)] => {
                if add_dbm_unary_ineq(&mut dbm, num_nodes, i, s_i, nc.rhs, nc.id).is_none() {
                    return DetailedOctagonCheck::Inconclusive;
                }
                if nc.kind == LinConstraintKind::EqZero {
                    let (Some(neg_s), Some(neg_rhs)) = (s_i.checked_neg(), nc.rhs.checked_neg())
                    else {
                        return DetailedOctagonCheck::Inconclusive;
                    };
                    if add_dbm_unary_ineq(&mut dbm, num_nodes, i, neg_s, neg_rhs, nc.id).is_none() {
                        return DetailedOctagonCheck::Inconclusive;
                    }
                }
            }
            [(i, a_i), (j, a_j)] if a_i.abs() == 1 && a_j.abs() == 1 => {
                add_dbm_binary_ineq(&mut dbm, num_nodes, ((i, a_i), (j, a_j)), nc.rhs, nc.id);
                if nc.kind == LinConstraintKind::EqZero {
                    let Some(neg_rhs) = nc.rhs.checked_neg() else {
                        return DetailedOctagonCheck::Inconclusive;
                    };
                    add_dbm_binary_ineq(
                        &mut dbm,
                        num_nodes,
                        ((i, -a_i), (j, -a_j)),
                        neg_rhs,
                        nc.id,
                    );
                }
            }
            _ => {
                all_octagon = false;
            }
        }
    }

    if let Some(core) = best_negative_diagonal(&dbm, num_nodes) {
        return DetailedOctagonCheck::Unsat(core);
    }

    // 1. Floyd-Warshall shortest-path closure.
    for k in 0..num_nodes {
        for u in 0..num_nodes {
            let Some((w_uk, prov_uk)) = dbm[u * num_nodes + k]
                .as_ref()
                .map(|e| (e.weight, e.prov.clone()))
            else {
                continue;
            };
            for v in 0..num_nodes {
                let Some((w_kv, kv_len)) = dbm[k * num_nodes + v]
                    .as_ref()
                    .map(|e| (e.weight, e.prov.len()))
                else {
                    continue;
                };
                let Some(cand_w) = w_uk.checked_add(w_kv) else {
                    return DetailedOctagonCheck::Inconclusive;
                };
                let may_improve = match &dbm[u * num_nodes + v] {
                    None => true,
                    Some(cur) => {
                        cand_w < cur.weight
                            || (cand_w == cur.weight && prov_uk.len().max(kv_len) < cur.prov.len())
                    }
                };
                if may_improve {
                    let mut cand_prov = prov_uk.clone();
                    if let Some(e_kv) = &dbm[k * num_nodes + v] {
                        cand_prov.extend(e_kv.prov.iter().copied());
                    }
                    let replace = match &dbm[u * num_nodes + v] {
                        None => true,
                        Some(cur) => {
                            cand_w < cur.weight
                                || (cand_w == cur.weight && cand_prov.len() < cur.prov.len())
                        }
                    };
                    if replace {
                        dbm[u * num_nodes + v] = Some(DbmEntry {
                            weight: cand_w,
                            prov: cand_prov,
                        });
                    }
                }
            }
        }
        if let Some(core) = best_negative_diagonal(&dbm, num_nodes) {
            return DetailedOctagonCheck::Unsat(core);
        }
    }

    // 2. Unary even integer rounding: `2 * v(u) <= w` => `2 * v(u) <= 2 * floor(w / 2)`.
    for u in 0..num_nodes {
        let u_bar = u ^ 1;
        if let Some(entry) = &mut dbm[u * num_nodes + u_bar] {
            let Some(half) = entry.weight.checked_div_euclid(2) else {
                return DetailedOctagonCheck::Inconclusive;
            };
            let Some(even_w) = half.checked_mul(2) else {
                return DetailedOctagonCheck::Inconclusive;
            };
            entry.weight = even_w;
        }
    }

    // 3. Bagnara-Hill-Zaffanella tight integer strengthening:
    //    `d[u][v] <= d[u][u_bar] / 2 + d[v_bar][v] / 2`.
    let half_unary: Vec<Option<(i128, BTreeSet<usize>)>> = (0..num_nodes)
        .map(|u| {
            dbm[u * num_nodes + (u ^ 1)]
                .as_ref()
                .map(|e| (e.weight / 2, e.prov.clone()))
        })
        .collect();

    for (u, hu_opt) in half_unary.iter().enumerate() {
        let Some((hu, prov_u)) = hu_opt else {
            continue;
        };
        for v in 0..num_nodes {
            let Some((hv_bar, prov_v)) = &half_unary[v ^ 1] else {
                continue;
            };
            let Some(cand_w) = hu.checked_add(*hv_bar) else {
                return DetailedOctagonCheck::Inconclusive;
            };
            let may_improve = match &dbm[u * num_nodes + v] {
                None => true,
                Some(cur) => {
                    cand_w < cur.weight
                        || (cand_w == cur.weight && prov_u.len().max(prov_v.len()) < cur.prov.len())
                }
            };
            if may_improve {
                let mut cand_prov = prov_u.clone();
                cand_prov.extend(prov_v.iter().copied());
                let replace = match &dbm[u * num_nodes + v] {
                    None => true,
                    Some(cur) => {
                        cand_w < cur.weight
                            || (cand_w == cur.weight && cand_prov.len() < cur.prov.len())
                    }
                };
                if replace {
                    dbm[u * num_nodes + v] = Some(DbmEntry {
                        weight: cand_w,
                        prov: cand_prov,
                    });
                }
            }
        }
    }

    if let Some(core) = best_negative_diagonal(&dbm, num_nodes) {
        return DetailedOctagonCheck::Unsat(core);
    }

    // 4. Extract tightened intervals `[lo_i, hi_i]`.
    let mut intervals = BTreeMap::new();
    for (i, name) in all_vars.iter().enumerate() {
        let lo_bound = match &dbm[(2 * i) * num_nodes + (2 * i + 1)] {
            Some(entry) => {
                let Some(lo_val) = (entry.weight / 2).checked_neg() else {
                    return DetailedOctagonCheck::Inconclusive;
                };
                Some(ProvenancedBound {
                    val: lo_val,
                    reasons: entry.prov.clone(),
                })
            }
            None => None,
        };
        let hi_bound = dbm[(2 * i + 1) * num_nodes + (2 * i)]
            .as_ref()
            .map(|entry| ProvenancedBound {
                val: entry.weight / 2,
                reasons: entry.prov.clone(),
            });

        if let (Some(l), Some(h)) = (&lo_bound, &hi_bound) {
            if l.val > h.val {
                let mut core = l.reasons.clone();
                core.extend(h.reasons.iter().copied());
                return DetailedOctagonCheck::Unsat(core.into_iter().collect());
            }
        }
        intervals.insert(name.clone(), (lo_bound, hi_bound));
    }

    // 5. Incremental witness construction when every constraint was unary/octagon.
    let witness = if all_octagon {
        let weights: Vec<Option<i128>> = dbm
            .iter()
            .map(|cell| cell.as_ref().map(|e| e.weight))
            .collect();
        let Some(assignment) = construct_octagon_witness(all_vars, weights) else {
            return DetailedOctagonCheck::Inconclusive;
        };
        match verify_int_constraints(orig_constraints, &assignment) {
            Some(true) => Some(assignment),
            Some(false) | None => return DetailedOctagonCheck::Inconclusive,
        }
    } else {
        None
    };

    DetailedOctagonCheck::Consistent { intervals, witness }
}

fn tighten_weight_cell(cell: &mut Option<i128>, val: i128) {
    match cell {
        None => *cell = Some(val),
        Some(cur) if val < *cur => *cur = val,
        Some(_) => {}
    }
}

fn construct_octagon_witness(
    all_vars: &[String],
    mut weights: Vec<Option<i128>>,
) -> Option<BTreeMap<String, i128>> {
    let n = all_vars.len();
    let num_nodes = 2 * n;
    let mut assignment = BTreeMap::new();

    for (i, name) in all_vars.iter().enumerate() {
        let lo_i = match weights[(2 * i) * num_nodes + (2 * i + 1)] {
            Some(d) => Some(d.checked_div_euclid(2)?.checked_neg()?),
            None => None,
        };
        let hi_i = match weights[(2 * i + 1) * num_nodes + (2 * i)] {
            Some(d) => Some(d.checked_div_euclid(2)?),
            None => None,
        };
        let val_i = clamp_toward_zero(lo_i, hi_i)?;
        assignment.insert(name.clone(), val_i);

        if i + 1 < n {
            let pos_w = val_i.checked_mul(2)?;
            let neg_w = val_i.checked_neg()?.checked_mul(2)?;
            tighten_weight_cell(&mut weights[(2 * i + 1) * num_nodes + (2 * i)], pos_w);
            tighten_weight_cell(&mut weights[(2 * i) * num_nodes + (2 * i + 1)], neg_w);

            for k in [2 * i, 2 * i + 1, 2 * i] {
                for u in 0..num_nodes {
                    let Some(w_uk) = weights[u * num_nodes + k] else {
                        continue;
                    };
                    for v in 0..num_nodes {
                        let Some(w_kv) = weights[k * num_nodes + v] else {
                            continue;
                        };
                        let cand = w_uk.checked_add(w_kv)?;
                        tighten_weight_cell(&mut weights[u * num_nodes + v], cand);
                    }
                }
            }

            for u in 0..num_nodes {
                let u_bar = u ^ 1;
                if let Some(w) = weights[u * num_nodes + u_bar] {
                    let even_w = w.checked_div_euclid(2)?.checked_mul(2)?;
                    weights[u * num_nodes + u_bar] = Some(even_w);
                }
            }

            let half_u: Vec<Option<i128>> = (0..num_nodes)
                .map(|u| weights[u * num_nodes + (u ^ 1)].map(|w| w / 2))
                .collect();
            for (u, hu_opt) in half_u.iter().enumerate() {
                let Some(hu) = *hu_opt else {
                    continue;
                };
                for v in 0..num_nodes {
                    let Some(hv_bar) = half_u[v ^ 1] else {
                        continue;
                    };
                    let cand = hu.checked_add(hv_bar)?;
                    tighten_weight_cell(&mut weights[u * num_nodes + v], cand);
                }
            }
        }
    }

    Some(assignment)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lin_le(id: usize, constant: i128, terms: &[(&str, i128)]) -> NamedLinConstraint {
        let mut coeffs = BTreeMap::new();
        for &(v, c) in terms {
            coeffs.insert(v.to_string(), Rat::int(c));
        }
        NamedLinConstraint {
            id,
            constant: Rat::int(constant),
            coeffs,
            kind: LinConstraintKind::LeZero,
        }
    }

    #[test]
    fn tight_integer_closure_catches_parity_conflict_with_minimal_core() {
        let vars = vec!["x".to_string(), "y".to_string(), "z".to_string()];
        let constraints = vec![
            lin_le(10, -5, &[("x", 1), ("y", -1)]), // x - y <= 5
            lin_le(20, -4, &[("x", 1), ("y", 1)]),  // x + y <= 4  => 2x <= 9 => x <= 4
            lin_le(30, -100, &[("z", 1)]),          // z <= 100 (irrelevant!)
            lin_le(40, 5, &[("x", -1)]),            // x >= 5
        ];
        assert_eq!(
            propagate_octagon(&vars, &constraints),
            OctagonCheck::Unsat(vec![10, 20, 40])
        );
    }

    #[test]
    fn unary_fallback_above_64_variables_detects_direct_interval_conflict() {
        let vars: Vec<String> = (0..70).map(|i| format!("x{i}")).collect();
        let constraints = vec![
            lin_le(1, -5, &[("x68", 2)]), // 2*x68 <= 5 => x68 <= 2
            lin_le(2, 3, &[("x68", -1)]), // x68 >= 3
        ];
        assert_eq!(
            propagate_octagon(&vars, &constraints),
            OctagonCheck::Unsat(vec![1, 2])
        );
    }
}
