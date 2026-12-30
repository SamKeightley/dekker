#![forbid(unsafe_code)]

//! Dutertre–de Moura dual simplex for `QF_LIA`.
//!
//! The rational core follows Figure 2 and Figure 3 of "A Fast Linear-Arithmetic
//! Solver for DPLL(T)": a fixed slack tableau, Bland's rule, `update`,
//! `pivotAndUpdate`, and explanation cores. Integer feasibility uses
//! branch-and-bound on that rational solver. Branch bounds are asserted on the
//! live tableau instead of rebuilding it, and Gomory cuts are added before a
//! split. Bounded enumeration is only a fallback when simplex returns `Unknown`
//! because fuel or `i128` precision ran out and every variable still has a
//! small finite interval.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use super::octagon::{propagate_octagon, OctagonCheck};
use super::rat::{gcd_i128, LiaSolveResult, LinConstraintKind, NamedLinConstraint, Rat};

const BRANCH_ID_BASE: usize = 1_000_000_000;
const CUT_ID_BASE: usize = 2_000_000_000;
const MAX_BNB_NODES: usize = 4_096;
const MAX_ENUM_SPACE: usize = 200_000;
const MAX_GOMORY_CUTS: usize = 8;

pub fn solve_lia_conjunction(
    vars: &[String],
    constraints: &[NamedLinConstraint],
    fuel: usize,
) -> LiaSolveResult {
    solve_lia_conjunction_with_deadline(vars, constraints, fuel, None)
}

pub fn solve_lia_conjunction_with_deadline(
    vars: &[String],
    constraints: &[NamedLinConstraint],
    fuel: usize,
    deadline: Option<Instant>,
) -> LiaSolveResult {
    if fuel == 0 || deadline.is_some_and(|dl| Instant::now() >= dl) {
        return LiaSolveResult::Unknown;
    }
    if let Some(core) = gcd_equality_unsat(constraints) {
        return LiaSolveResult::Unsat(core);
    }
    match propagate_octagon(vars, constraints) {
        OctagonCheck::Unsat(core) => return LiaSolveResult::Unsat(core),
        OctagonCheck::Consistent {
            witness: Some(witness),
            ..
        } => {
            if verify_int_assignment(constraints, &witness) {
                return LiaSolveResult::Sat(fill_missing_vars(vars, witness));
            }
        }
        OctagonCheck::Consistent { .. } | OctagonCheck::Inconclusive => {}
    }

    let mut rem_fuel = fuel;
    match solve_integer(vars, constraints, &mut rem_fuel, deadline) {
        LiaSolveResult::Unknown => {
            if deadline.is_some_and(|dl| Instant::now() >= dl) {
                LiaSolveResult::Unknown
            } else {
                enumerate_if_bounded(vars, constraints, deadline)
            }
        }
        other => other,
    }
}

fn enumerate_if_bounded(
    vars: &[String],
    constraints: &[NamedLinConstraint],
    deadline: Option<Instant>,
) -> LiaSolveResult {
    match propagate_octagon(vars, constraints) {
        OctagonCheck::Unsat(core) => LiaSolveResult::Unsat(core),
        OctagonCheck::Consistent { intervals, .. } => {
            if let Some(model) = enumerate_bounded(vars, constraints, &intervals, deadline) {
                LiaSolveResult::Sat(model)
            } else {
                LiaSolveResult::Unknown
            }
        }
        OctagonCheck::Inconclusive => LiaSolveResult::Unknown,
    }
}

fn derive_bounds(
    vars: &[String],
    constraints: &[NamedLinConstraint],
    intervals: &BTreeMap<String, (Option<i128>, Option<i128>)>,
) -> Option<BTreeMap<String, (i128, i128)>> {
    let mut bounds: BTreeMap<String, (Option<i128>, Option<i128>)> = vars
        .iter()
        .map(|v| (v.clone(), intervals.get(v).copied().unwrap_or((None, None))))
        .collect();
    for c in constraints {
        for name in c.coeffs.keys() {
            bounds.entry(name.clone()).or_insert((None, None));
        }
    }
    for _ in 0..8 {
        for c in constraints {
            if c.kind != LinConstraintKind::LeZero {
                continue;
            }
            let Some(constant) = Rat::new(c.constant.n, c.constant.d) else {
                continue;
            };
            if constant.d != 1 {
                continue;
            }
            for (name, raw) in &c.coeffs {
                let Some(coeff) = Rat::new(raw.n, raw.d) else {
                    continue;
                };
                if coeff.d != 1 || coeff.n == 0 {
                    continue;
                }
                let mut rest = constant.n;
                let mut known = true;
                for (other, oc) in &c.coeffs {
                    if other == name {
                        continue;
                    }
                    let Some(oco) = Rat::new(oc.n, oc.d) else {
                        known = false;
                        break;
                    };
                    if oco.d != 1 {
                        known = false;
                        break;
                    }
                    let (lo, hi) = bounds.get(other).copied().unwrap_or((None, None));
                    let contrib = if oco.n > 0 { lo } else { hi };
                    let Some(v) = contrib else {
                        known = false;
                        break;
                    };
                    let Some(term) = oco.n.checked_mul(v) else {
                        known = false;
                        break;
                    };
                    let Some(next) = rest.checked_add(term) else {
                        known = false;
                        break;
                    };
                    rest = next;
                }
                if !known {
                    continue;
                }
                let Some(rhs) = rest.checked_neg() else {
                    continue;
                };
                let entry = bounds.entry(name.clone()).or_insert((None, None));
                if coeff.n > 0 {
                    let hi = rhs.div_euclid(coeff.n);
                    entry.1 = Some(entry.1.map(|cur| cur.min(hi)).unwrap_or(hi));
                } else {
                    let lo = rhs.div_euclid(coeff.n);
                    let lo = if rhs % coeff.n == 0 || (rhs < 0) == (coeff.n < 0) {
                        lo
                    } else {
                        lo + 1
                    };
                    entry.0 = Some(entry.0.map(|cur| cur.max(lo)).unwrap_or(lo));
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    for (name, (lo, hi)) in bounds {
        out.insert(name, (lo?, hi?));
    }
    Some(out)
}

fn enumerate_bounded(
    vars: &[String],
    constraints: &[NamedLinConstraint],
    intervals: &BTreeMap<String, (Option<i128>, Option<i128>)>,
    deadline: Option<Instant>,
) -> Option<BTreeMap<String, i128>> {
    let bounds = derive_bounds(vars, constraints, intervals)?;
    let mut names: Vec<String> = bounds.keys().cloned().collect();
    names.sort();
    let mut space = 1usize;
    for name in &names {
        let (lo, hi) = bounds[name];
        if hi < lo {
            return None;
        }
        let width = hi.checked_sub(lo)?.checked_add(1)?;
        let width = usize::try_from(width).ok()?;
        space = space.checked_mul(width)?;
        if space > MAX_ENUM_SPACE {
            return None;
        }
    }
    let mut idx = vec![0usize; names.len()];
    for step in 0..space {
        if (step & 255) == 0 && deadline.is_some_and(|dl| Instant::now() >= dl) {
            return None;
        }
        let mut model = BTreeMap::new();
        for (i, name) in names.iter().enumerate() {
            let (lo, _) = bounds[name];
            model.insert(name.clone(), lo + idx[i] as i128);
        }
        if verify_int_assignment(constraints, &model) {
            return Some(fill_missing_vars(vars, model));
        }
        for i in 0..names.len() {
            let (lo, hi) = bounds[&names[i]];
            let width = (hi - lo + 1) as usize;
            idx[i] += 1;
            if idx[i] < width {
                break;
            }
            idx[i] = 0;
        }
    }
    None
}

fn fill_missing_vars(vars: &[String], mut model: BTreeMap<String, i128>) -> BTreeMap<String, i128> {
    for name in vars {
        model.entry(name.clone()).or_insert(0);
    }
    model
}

fn gcd_equality_unsat(constraints: &[NamedLinConstraint]) -> Option<Vec<usize>> {
    for c in constraints {
        if c.kind != LinConstraintKind::EqZero {
            continue;
        }
        let Some(constant) = Rat::new(c.constant.n, c.constant.d) else {
            continue;
        };
        let mut lcm = constant.d;
        let mut coeffs = Vec::new();
        for coeff in c.coeffs.values() {
            let r = Rat::new(coeff.n, coeff.d)?;
            if r.is_zero() {
                continue;
            }
            let g = gcd_i128(lcm, r.d)?;
            lcm = (lcm / g).checked_mul(r.d)?;
            coeffs.push(r);
        }
        if coeffs.is_empty() {
            if !constant.is_zero() {
                return Some(vec![c.id]);
            }
            continue;
        }
        let mut ints = Vec::new();
        let Some(a0) = constant.n.checked_mul(lcm / constant.d) else {
            continue;
        };
        ints.push(a0);
        for r in coeffs {
            ints.push(r.n.checked_mul(lcm / r.d)?);
        }
        let mut g = 0i128;
        for v in ints.iter().skip(1) {
            let abs = v.checked_abs()?;
            g = if g == 0 { abs } else { gcd_i128(g, abs)? };
        }
        if g > 0 && a0 % g != 0 {
            return Some(vec![c.id]);
        }
    }
    None
}

fn verify_int_assignment(
    constraints: &[NamedLinConstraint],
    model: &BTreeMap<String, i128>,
) -> bool {
    for c in constraints {
        let Some(mut acc) = Rat::new(c.constant.n, c.constant.d) else {
            return false;
        };
        for (name, raw) in &c.coeffs {
            let Some(coeff) = Rat::new(raw.n, raw.d) else {
                return false;
            };
            if coeff.is_zero() {
                continue;
            }
            let Some(&val) = model.get(name) else {
                return false;
            };
            let Some(term) = coeff.checked_mul(Rat::int(val)) else {
                return false;
            };
            let Some(next) = acc.checked_add(term) else {
                return false;
            };
            acc = next;
        }
        let ok = match c.kind {
            LinConstraintKind::EqZero => acc.is_zero(),
            LinConstraintKind::LeZero => !acc.is_positive(),
        };
        if !ok {
            return false;
        }
    }
    true
}

#[derive(Clone, Debug)]
struct Bound {
    value: Rat,
    id: Option<usize>,
}

#[derive(Clone)]
struct Tableau {
    names: Vec<String>,
    is_int_var: Vec<bool>,
    basic: Vec<bool>,
    rows: Vec<BTreeMap<usize, Rat>>,
    beta: Vec<Rat>,
    lower: Vec<Option<Bound>>,
    upper: Vec<Option<Bound>>,
    cut_provenance: BTreeMap<usize, BTreeSet<usize>>,
    next_cut_seq: usize,
}

#[derive(Debug)]
enum CheckResult {
    Sat,
    Unsat(Vec<usize>),
    Unknown,
}

#[derive(Debug)]
enum RawLiaResult {
    Sat(BTreeMap<String, i128>),
    Unsat(BTreeSet<usize>),
    Unknown,
}

fn solve_integer(
    vars: &[String],
    constraints: &[NamedLinConstraint],
    rem_fuel: &mut usize,
    deadline: Option<Instant>,
) -> LiaSolveResult {
    let mut tab = match build_tableau(vars, constraints) {
        Ok(tab) => tab,
        Err(result) => return result,
    };
    match check(&mut tab, rem_fuel, deadline) {
        CheckResult::Unsat(core) => {
            let expanded = expand_cut_provenance(&core, &tab.cut_provenance);
            LiaSolveResult::Unsat(filter_aux_ids_set(expanded))
        }
        CheckResult::Unknown => LiaSolveResult::Unknown,
        CheckResult::Sat => {
            match integer_search(vars, constraints, &mut tab, rem_fuel, 0, 0, deadline) {
                RawLiaResult::Sat(model) => LiaSolveResult::Sat(model),
                RawLiaResult::Unsat(core) => LiaSolveResult::Unsat(filter_aux_ids_set(core)),
                RawLiaResult::Unknown => LiaSolveResult::Unknown,
            }
        }
    }
}
