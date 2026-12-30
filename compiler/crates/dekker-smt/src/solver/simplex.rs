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

fn expand_cut_provenance(
    core: &[usize],
    cut_provenance: &BTreeMap<usize, BTreeSet<usize>>,
) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    let mut stack: Vec<usize> = core.to_vec();
    let mut visited_cuts = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if let Some(deps) = cut_provenance.get(&id) {
            if visited_cuts.insert(id) {
                stack.extend(deps.iter().copied());
            }
        } else {
            out.insert(id);
        }
    }
    out
}

fn filter_aux_ids_set(core: BTreeSet<usize>) -> Vec<usize> {
    core.into_iter().filter(|id| *id < BRANCH_ID_BASE).collect()
}

fn build_tableau(
    vars: &[String],
    constraints: &[NamedLinConstraint],
) -> Result<Tableau, LiaSolveResult> {
    let mut names: Vec<String> = vars.to_vec();
    for c in constraints {
        for name in c.coeffs.keys() {
            if !names.iter().any(|n| n == name) {
                names.push(name.clone());
            }
        }
    }
    names.sort();
    names.dedup();

    let n = names.len();
    let mut tab = Tableau {
        names,
        is_int_var: vec![true; n],
        basic: vec![false; n],
        rows: vec![BTreeMap::new(); n],
        beta: vec![Rat::zero(); n],
        lower: vec![None; n],
        upper: vec![None; n],
        cut_provenance: BTreeMap::new(),
        next_cut_seq: 0,
    };

    for c in constraints {
        let Some((constant, row)) = normalize_tableau_row(c, &tab.names)? else {
            return Err(LiaSolveResult::Unknown);
        };
        let nonzero = row.len();
        let unary = if nonzero == 1 {
            row.iter().next().map(|(&idx, &coeff)| (idx, coeff))
        } else {
            None
        };
        if nonzero == 0 {
            let unsat = match c.kind {
                LinConstraintKind::EqZero => !constant.is_zero(),
                LinConstraintKind::LeZero => constant.is_positive(),
            };
            if unsat {
                return Err(LiaSolveResult::Unsat(vec![c.id]));
            }
            continue;
        }
        if nonzero == 1 {
            let (idx, coeff) = unary.expect("unary constraint");
            let Some(rhs) = constant.checked_neg().and_then(|v| v.checked_div(coeff)) else {
                return Err(LiaSolveResult::Unknown);
            };
            match c.kind {
                LinConstraintKind::EqZero => {
                    if let Some(core) = assert_lower(&mut tab, idx, rhs, c.id) {
                        return Err(LiaSolveResult::Unsat(core));
                    }
                    if let Some(core) = assert_upper(&mut tab, idx, rhs, c.id) {
                        return Err(LiaSolveResult::Unsat(core));
                    }
                }
                LinConstraintKind::LeZero => {
                    if coeff.is_positive() {
                        if let Some(core) = assert_upper(&mut tab, idx, rhs, c.id) {
                            return Err(LiaSolveResult::Unsat(core));
                        }
                    } else if let Some(core) = assert_lower(&mut tab, idx, rhs, c.id) {
                        return Err(LiaSolveResult::Unsat(core));
                    }
                }
            }
            continue;
        }

        let slack = tab.names.len();
        let slack_is_int = row.values().all(|coeff| coeff.is_integer());
        tab.names.push(format!("__slack_{}", c.id));
        tab.is_int_var.push(slack_is_int);
        tab.basic.push(true);
        tab.rows.push(row);
        tab.beta.push(Rat::zero());
        tab.lower.push(None);
        tab.upper.push(None);
        let Some(bound) = constant.checked_neg() else {
            return Err(LiaSolveResult::Unknown);
        };
        match c.kind {
            LinConstraintKind::LeZero => {
                tab.upper[slack] = Some(Bound {
                    value: bound,
                    id: Some(c.id),
                });
            }
            LinConstraintKind::EqZero => {
                tab.lower[slack] = Some(Bound {
                    value: bound,
                    id: Some(c.id),
                });
                tab.upper[slack] = Some(Bound {
                    value: bound,
                    id: Some(c.id),
                });
            }
        }
    }

    for i in 0..tab.names.len() {
        if tab.basic[i] {
            continue;
        }
        tab.beta[i] = clamp_beta(tab.lower[i].as_ref(), tab.upper[i].as_ref());
    }
    if recompute_basic(&mut tab).is_none() {
        return Err(LiaSolveResult::Unknown);
    }
    Ok(tab)
}

type NormalizedRow = (Rat, BTreeMap<usize, Rat>);

fn normalize_tableau_row(
    c: &NamedLinConstraint,
    names: &[String],
) -> Result<Option<NormalizedRow>, LiaSolveResult> {
    let Some(constant) = Rat::new(c.constant.n, c.constant.d) else {
        return Ok(None);
    };
    let mut row = BTreeMap::new();
    for (name, raw) in &c.coeffs {
        let Some(coeff) = Rat::new(raw.n, raw.d) else {
            return Ok(None);
        };
        if coeff.is_zero() {
            continue;
        }
        let Some(idx) = names.iter().position(|n| n == name) else {
            return Ok(None);
        };
        row.insert(idx, coeff);
    }
    if row.is_empty() {
        return Ok(Some((constant, row)));
    }
    // Attempt exact integer GCD tightening (`sum a_j x_j <= floor(rhs / gcd)`).
    if let Some(tightened) = try_gcd_tighten_row(c.id, c.kind, constant, &row)? {
        return Ok(Some(tightened));
    }
    Ok(Some((constant, row)))
}

fn try_gcd_tighten_row(
    id: usize,
    kind: LinConstraintKind,
    constant: Rat,
    row: &BTreeMap<usize, Rat>,
) -> Result<Option<NormalizedRow>, LiaSolveResult> {
    let mut lcm = constant.d;
    for r in row.values() {
        let Some(g) = gcd_i128(lcm, r.d) else {
            return Ok(None);
        };
        let Some(next_lcm) = (lcm / g).checked_mul(r.d) else {
            return Ok(None);
        };
        lcm = next_lcm;
    }
    let Some(a0) = constant.n.checked_mul(lcm / constant.d) else {
        return Ok(None);
    };
    let Some(mut rhs) = a0.checked_neg() else {
        return Ok(None);
    };
    let mut int_coeffs = BTreeMap::new();
    let mut g = 0i128;
    for (&idx, r) in row {
        let Some(ai) = r.n.checked_mul(lcm / r.d) else {
            return Ok(None);
        };
        let Some(abs_ai) = ai.checked_abs() else {
            return Ok(None);
        };
        g = if g == 0 {
            abs_ai
        } else {
            match gcd_i128(g, abs_ai) {
                Some(v) => v,
                None => return Ok(None),
            }
        };
        int_coeffs.insert(idx, ai);
    }
    if g <= 1 {
        return Ok(None);
    }
    match kind {
        LinConstraintKind::EqZero => {
            if rhs % g != 0 {
                return Err(LiaSolveResult::Unsat(vec![id]));
            }
            rhs /= g;
        }
        LinConstraintKind::LeZero => {
            let Some(tight) = rhs.checked_div_euclid(g) else {
                return Ok(None);
            };
            rhs = tight;
        }
    }
    let Some(new_const) = rhs.checked_neg().map(Rat::int) else {
        return Ok(None);
    };
    let mut new_row = BTreeMap::new();
    for (idx, ai) in int_coeffs {
        new_row.insert(idx, Rat::int(ai / g));
    }
    Ok(Some((new_const, new_row)))
}

fn assert_lower(tab: &mut Tableau, idx: usize, value: Rat, id: usize) -> Option<Vec<usize>> {
    if let Some(upper) = &tab.upper[idx] {
        if matches!(value.cmp_rat(upper.value), Some(Ordering::Greater)) {
            let mut core = vec![id];
            if let Some(uid) = upper.id {
                core.push(uid);
            }
            core.sort_unstable();
            core.dedup();
            return Some(core);
        }
    }
    let replace = match &tab.lower[idx] {
        None => true,
        Some(cur) => matches!(value.cmp_rat(cur.value), Some(Ordering::Greater)),
    };
    if replace {
        tab.lower[idx] = Some(Bound {
            value,
            id: Some(id),
        });
    }
    None
}

fn assert_upper(tab: &mut Tableau, idx: usize, value: Rat, id: usize) -> Option<Vec<usize>> {
    if let Some(lower) = &tab.lower[idx] {
        if matches!(value.cmp_rat(lower.value), Some(Ordering::Less)) {
            let mut core = vec![id];
            if let Some(lid) = lower.id {
                core.push(lid);
            }
            core.sort_unstable();
            core.dedup();
            return Some(core);
        }
    }
    let replace = match &tab.upper[idx] {
        None => true,
        Some(cur) => matches!(value.cmp_rat(cur.value), Some(Ordering::Less)),
    };
    if replace {
        tab.upper[idx] = Some(Bound {
            value,
            id: Some(id),
        });
    }
    None
}

fn clamp_beta(lo: Option<&Bound>, hi: Option<&Bound>) -> Rat {
    let zero = Rat::zero();
    match (lo, hi) {
        (Some(l), Some(u)) => {
            if matches!(zero.cmp_rat(l.value), Some(Ordering::Less)) {
                l.value
            } else if matches!(zero.cmp_rat(u.value), Some(Ordering::Greater)) {
                u.value
            } else {
                zero
            }
        }
        (Some(l), None) => {
            if matches!(zero.cmp_rat(l.value), Some(Ordering::Less)) {
                l.value
            } else {
                zero
            }
        }
        (None, Some(u)) => {
            if matches!(zero.cmp_rat(u.value), Some(Ordering::Greater)) {
                u.value
            } else {
                zero
            }
        }
        (None, None) => zero,
    }
}

fn recompute_basic(tab: &mut Tableau) -> Option<()> {
    for i in 0..tab.names.len() {
        if !tab.basic[i] {
            continue;
        }
        let mut acc = Rat::zero();
        for (&j, coeff) in &tab.rows[i] {
            acc = acc.checked_add(coeff.checked_mul(tab.beta[j])?)?;
        }
        tab.beta[i] = acc;
    }
    Some(())
}

fn bound_violated(tab: &Tableau, i: usize) -> bool {
    if let Some(lo) = &tab.lower[i] {
        if matches!(tab.beta[i].cmp_rat(lo.value), Some(Ordering::Less)) {
            return true;
        }
    }
    if let Some(hi) = &tab.upper[i] {
        if matches!(tab.beta[i].cmp_rat(hi.value), Some(Ordering::Greater)) {
            return true;
        }
    }
    false
}

fn below_lower(tab: &Tableau, i: usize) -> bool {
    tab.lower[i]
        .as_ref()
        .is_some_and(|lo| matches!(tab.beta[i].cmp_rat(lo.value), Some(Ordering::Less)))
}

fn above_upper(tab: &Tableau, i: usize) -> bool {
    tab.upper[i]
        .as_ref()
        .is_some_and(|hi| matches!(tab.beta[i].cmp_rat(hi.value), Some(Ordering::Greater)))
}

fn can_increase(tab: &Tableau, j: usize) -> bool {
    match &tab.upper[j] {
        Some(u) => matches!(tab.beta[j].cmp_rat(u.value), Some(Ordering::Less)),
        None => true,
    }
}

fn can_decrease(tab: &Tableau, j: usize) -> bool {
    match &tab.lower[j] {
        Some(l) => matches!(tab.beta[j].cmp_rat(l.value), Some(Ordering::Greater)),
        None => true,
    }
}

fn check(tab: &mut Tableau, rem_fuel: &mut usize, deadline: Option<Instant>) -> CheckResult {
    let mut nodes = 0usize;
    loop {
        nodes += 1;
        if nodes > MAX_BNB_NODES {
            return CheckResult::Unknown;
        }
        if (nodes & 63) == 0 && deadline.is_some_and(|dl| Instant::now() >= dl) {
            return CheckResult::Unknown;
        }
        let Some(i) = (0..tab.names.len()).find(|&i| tab.basic[i] && bound_violated(tab, i)) else {
            return CheckResult::Sat;
        };
        if *rem_fuel == 0 {
            return CheckResult::Unknown;
        }
        *rem_fuel -= 1;
        if below_lower(tab, i) {
            let Some(j) = select_entering(tab, i, true) else {
                return CheckResult::Unsat(conflict_core(tab, i, true));
            };
            let target = tab.lower[i].as_ref().expect("lower violation").value;
            if pivot_and_update(tab, i, j, target).is_none() {
                return CheckResult::Unknown;
            }
        } else if above_upper(tab, i) {
            let Some(j) = select_entering(tab, i, false) else {
                return CheckResult::Unsat(conflict_core(tab, i, false));
            };
            let target = tab.upper[i].as_ref().expect("upper violation").value;
            if pivot_and_update(tab, i, j, target).is_none() {
                return CheckResult::Unknown;
            }
        }
    }
}

fn select_entering(tab: &Tableau, i: usize, below: bool) -> Option<usize> {
    for (&j, coeff) in &tab.rows[i] {
        if tab.basic[j] {
            continue;
        }
        let can = if below {
            (coeff.is_positive() && can_increase(tab, j))
                || (coeff.is_negative() && can_decrease(tab, j))
        } else {
            (coeff.is_negative() && can_increase(tab, j))
                || (coeff.is_positive() && can_decrease(tab, j))
        };
        if can {
            return Some(j);
        }
    }
    None
}

fn conflict_core(tab: &Tableau, i: usize, below: bool) -> Vec<usize> {
    let mut core = Vec::new();
    if below {
        if let Some(id) = tab.lower[i].as_ref().and_then(|b| b.id) {
            core.push(id);
        }
    } else if let Some(id) = tab.upper[i].as_ref().and_then(|b| b.id) {
        core.push(id);
    }
    for (&j, coeff) in &tab.rows[i] {
        if below {
            if coeff.is_positive() {
                if let Some(id) = tab.upper[j].as_ref().and_then(|b| b.id) {
                    core.push(id);
                }
            } else if let Some(id) = tab.lower[j].as_ref().and_then(|b| b.id) {
                core.push(id);
            }
        } else if coeff.is_negative() {
            if let Some(id) = tab.upper[j].as_ref().and_then(|b| b.id) {
                core.push(id);
            }
        } else if let Some(id) = tab.lower[j].as_ref().and_then(|b| b.id) {
            core.push(id);
        }
    }
    core.sort_unstable();
    core.dedup();
    core
}

fn pivot_and_update(tab: &mut Tableau, i: usize, j: usize, target: Rat) -> Option<()> {
    let aij = *tab.rows[i].get(&j)?;
    let theta = target.checked_sub(tab.beta[i])?.checked_div(aij)?;
    tab.beta[i] = target;
    tab.beta[j] = tab.beta[j].checked_add(theta)?;
    for r in 0..tab.names.len() {
        if r == i || !tab.basic[r] {
            continue;
        }
        let Some(arj) = tab.rows[r].get(&j).copied() else {
            continue;
        };
        tab.beta[r] = tab.beta[r].checked_add(arj.checked_mul(theta)?)?;
    }

    let mut new_row = BTreeMap::new();
    let inv = Rat::one().checked_div(aij)?;
    new_row.insert(i, inv);
    for (&k, coeff) in &tab.rows[i] {
        if k == j {
            continue;
        }
        let scaled = coeff.checked_neg()?.checked_div(aij)?;
        if !scaled.is_zero() {
            new_row.insert(k, scaled);
        }
    }
    tab.rows[i] = BTreeMap::new();
    tab.basic[i] = false;
    tab.basic[j] = true;
    tab.rows[j] = new_row.clone();

    for r in 0..tab.names.len() {
        if r == j || !tab.basic[r] {
            continue;
        }
        let Some(arj) = tab.rows[r].remove(&j) else {
            continue;
        };
        for (&k, coeff) in &new_row {
            let delta = arj.checked_mul(*coeff)?;
            let entry = tab.rows[r].entry(k).or_insert(Rat::zero());
            *entry = entry.checked_add(delta)?;
            if entry.is_zero() {
                tab.rows[r].remove(&k);
            }
        }
    }
    recompute_basic(tab)
}

fn integer_search(
    vars: &[String],
    constraints: &[NamedLinConstraint],
    tab: &mut Tableau,
    rem_fuel: &mut usize,
    depth: usize,
    cuts_added: usize,
    deadline: Option<Instant>,
) -> RawLiaResult {
    if deadline.is_some_and(|dl| Instant::now() >= dl) {
        return RawLiaResult::Unknown;
    }
    if let Some(model) = integer_model(vars, constraints, tab) {
        return RawLiaResult::Sat(model);
    }
    if *rem_fuel == 0 || depth > 48 {
        return RawLiaResult::Unknown;
    }
    *rem_fuel -= 1;

    if cuts_added < MAX_GOMORY_CUTS {
        match add_gomory_cut(tab, vars) {
            CutResult::Added => match check(tab, rem_fuel, deadline) {
                CheckResult::Unsat(core) => {
                    return RawLiaResult::Unsat(expand_cut_provenance(&core, &tab.cut_provenance));
                }
                CheckResult::Unknown => return RawLiaResult::Unknown,
                CheckResult::Sat => {
                    return integer_search(
                        vars,
                        constraints,
                        tab,
                        rem_fuel,
                        depth,
                        cuts_added + 1,
                        deadline,
                    );
                }
            },
            CutResult::None | CutResult::Skipped => {}
        }
    }

    let Some((idx, value)) = first_fractional(vars, tab) else {
        return RawLiaResult::Unknown;
    };
    let Some(fl) = value.floor() else {
        return RawLiaResult::Unknown;
    };
    let Some(cl) = value.ceil() else {
        return RawLiaResult::Unknown;
    };
    let branch_id_lo = BRANCH_ID_BASE + depth * 2;
    let branch_id_hi = branch_id_lo + 1;
    let snapshot = tab.clone();

    let core_left =
        match assert_live_upper(tab, idx, Rat::int(fl), branch_id_lo, rem_fuel, deadline) {
            CheckResult::Sat => {
                match integer_search(vars, constraints, tab, rem_fuel, depth + 1, 0, deadline) {
                    RawLiaResult::Sat(model) => return RawLiaResult::Sat(model),
                    RawLiaResult::Unknown => return RawLiaResult::Unknown,
                    RawLiaResult::Unsat(core) => core,
                }
            }
            CheckResult::Unsat(core) => expand_cut_provenance(&core, &tab.cut_provenance),
            CheckResult::Unknown => return RawLiaResult::Unknown,
        };
    if !core_left.contains(&branch_id_lo) {
        return RawLiaResult::Unsat(core_left);
    }

    *tab = snapshot;
    let core_right =
        match assert_live_lower(tab, idx, Rat::int(cl), branch_id_hi, rem_fuel, deadline) {
            CheckResult::Sat => {
                match integer_search(vars, constraints, tab, rem_fuel, depth + 1, 0, deadline) {
                    RawLiaResult::Sat(model) => return RawLiaResult::Sat(model),
                    RawLiaResult::Unknown => return RawLiaResult::Unknown,
                    RawLiaResult::Unsat(core) => core,
                }
            }
            CheckResult::Unsat(core) => expand_cut_provenance(&core, &tab.cut_provenance),
            CheckResult::Unknown => return RawLiaResult::Unknown,
        };
    if !core_right.contains(&branch_id_hi) {
        return RawLiaResult::Unsat(core_right);
    }

    let mut combined = core_left;
    combined.remove(&branch_id_lo);
    for id in core_right {
        if id != branch_id_hi {
            combined.insert(id);
        }
    }
    RawLiaResult::Unsat(combined)
}

fn integer_model(
    vars: &[String],
    constraints: &[NamedLinConstraint],
    tab: &Tableau,
) -> Option<BTreeMap<String, i128>> {
    let mut model = BTreeMap::new();
    for name in vars {
        let Some(idx) = tab.names.iter().position(|n| n == name) else {
            model.insert(name.clone(), 0);
            continue;
        };
        let value = tab.beta[idx];
        if !value.is_integer() {
            return None;
        }
        model.insert(name.clone(), value.n);
    }
    if verify_int_assignment(constraints, &model) {
        Some(model)
    } else {
        None
    }
}

fn first_fractional(vars: &[String], tab: &Tableau) -> Option<(usize, Rat)> {
    for name in vars {
        let Some(idx) = tab.names.iter().position(|n| n == name) else {
            continue;
        };
        if !tab.beta[idx].is_integer() {
            return Some((idx, tab.beta[idx]));
        }
    }
    None
}

fn assert_live_lower(
    tab: &mut Tableau,
    idx: usize,
    value: Rat,
    id: usize,
    rem_fuel: &mut usize,
    deadline: Option<Instant>,
) -> CheckResult {
    if let Some(core) = assert_lower(tab, idx, value, id) {
        return CheckResult::Unsat(core);
    }
    if !tab.basic[idx] && below_lower(tab, idx) && update(tab, idx, value).is_none() {
        return CheckResult::Unknown;
    }
    check(tab, rem_fuel, deadline)
}

fn assert_live_upper(
    tab: &mut Tableau,
    idx: usize,
    value: Rat,
    id: usize,
    rem_fuel: &mut usize,
    deadline: Option<Instant>,
) -> CheckResult {
    if let Some(core) = assert_upper(tab, idx, value, id) {
        return CheckResult::Unsat(core);
    }
    if !tab.basic[idx] && above_upper(tab, idx) && update(tab, idx, value).is_none() {
        return CheckResult::Unknown;
    }
    check(tab, rem_fuel, deadline)
}

fn update(tab: &mut Tableau, j: usize, value: Rat) -> Option<()> {
    let delta = value.checked_sub(tab.beta[j])?;
    tab.beta[j] = value;
    for i in 0..tab.names.len() {
        if !tab.basic[i] {
            continue;
        }
        let Some(coeff) = tab.rows[i].get(&j).copied() else {
            continue;
        };
        tab.beta[i] = tab.beta[i].checked_add(coeff.checked_mul(delta)?)?;
    }
    Some(())
}

#[derive(Debug)]
enum CutResult {
    Added,
    None,
    Skipped,
}

fn add_gomory_cut(tab: &mut Tableau, vars: &[String]) -> CutResult {
    let mut saw_fractional = false;
    for row in 0..tab.names.len() {
        if !tab.basic[row] || !tab.is_int_var[row] || tab.beta[row].is_integer() {
            continue;
        }
        if !vars.iter().any(|v| v == &tab.names[row]) {
            continue;
        }
        saw_fractional = true;
        if try_add_gomory_cut_for_row(tab, row) {
            return CutResult::Added;
        }
    }
    if saw_fractional {
        CutResult::Skipped
    } else {
        CutResult::None
    }
}

fn try_add_gomory_cut_for_row(tab: &mut Tableau, row: usize) -> bool {
    let Some(f0) = fractional_part(tab.beta[row]) else {
        return false;
    };
    if f0.is_zero() {
        return false;
    }

    // Exact tableau equation: x_row = sum_j a_j * x_j.
    // Every non-basic variable j with non-zero coefficient must be integer-valued.
    // For integer a_j with integer beta[j], a_j * (x_j - beta[j]) is already an
    // integer without requiring any bound on x_j.
    // For fractional a_j, x_j must sit at an integer active bound (t_j = x_j - lo >= 0
    // or t_j = hi - x_j >= 0), giving x_row = beta[row] + integers - sum_j bar_a_j * t_j
    // where bar_a_j = -a_j (at lower) or +a_j (at upper).
    // Then sum_j frac(bar_a_j) * t_j - f0 is an integer > -1, hence >= 0:
    //   sum_j frac(bar_a_j) * t_j >= f0.
    let mut terms: Vec<(usize, Rat, bool, Rat)> = Vec::new();
    let mut raw_bound_ids: Vec<usize> = Vec::new();

    for (&j, coeff) in &tab.rows[row] {
        if coeff.is_zero() || tab.basic[j] {
            continue;
        }
        if !tab.is_int_var[j] {
            return false;
        }
        if coeff.is_integer() {
            if !tab.beta[j].is_integer() {
                return false;
            }
            continue;
        }
        let lower_match = tab.lower[j]
            .as_ref()
            .filter(|lo| tab.beta[j].cmp_rat(lo.value) == Some(Ordering::Equal));
        let upper_match = tab.upper[j]
            .as_ref()
            .filter(|hi| tab.beta[j].cmp_rat(hi.value) == Some(Ordering::Equal));

        let (use_lower, bound_val, bound_id, bar_a) = if let Some(lo) = lower_match {
            if !lo.value.is_integer() {
                return false;
            }
            let Some(bid) = lo.id else {
                return false;
            };
            let Some(neg_c) = coeff.checked_neg() else {
                return false;
            };
            (true, lo.value, bid, neg_c)
        } else if let Some(hi) = upper_match {
            if !hi.value.is_integer() {
                return false;
            }
            let Some(bid) = hi.id else {
                return false;
            };
            (false, hi.value, bid, *coeff)
        } else {
            return false;
        };

        let Some(g) = fractional_part(bar_a) else {
            return false;
        };
        raw_bound_ids.push(bound_id);
        if !g.is_zero() {
            terms.push((j, g, use_lower, bound_val));
        }
    }
    if terms.is_empty() {
        return false;
    }

    let mut row_coeffs = BTreeMap::new();
    let mut rhs = f0;
    for (j, g, use_lower, bound_val) in terms {
        let Some(term) = g.checked_mul(bound_val) else {
            return false;
        };
        if use_lower {
            // g * (x_j - lo) >= ...  =>  +g * x_j >= ... + g * lo
            let Some(next) = rhs.checked_add(term) else {
                return false;
            };
            rhs = next;
            row_coeffs.insert(j, g);
        } else {
            // g * (hi - x_j) >= ...  =>  -g * x_j >= ... - g * hi
            let Some(next) = rhs.checked_sub(term) else {
                return false;
            };
            rhs = next;
            let Some(neg_g) = g.checked_neg() else {
                return false;
            };
            row_coeffs.insert(j, neg_g);
        }
    }

    let prov = expand_cut_provenance(&raw_bound_ids, &tab.cut_provenance);
    let cut_seq = tab.next_cut_seq;
    let cut_id = CUT_ID_BASE + cut_seq;

    let mut next = tab.clone();
    next.next_cut_seq = cut_seq + 1;
    next.cut_provenance.insert(cut_id, prov);
    next.names.push(format!("__cut_{cut_seq}"));
    next.is_int_var.push(false);
    next.basic.push(true);
    next.rows.push(row_coeffs);
    next.beta.push(Rat::zero());
    next.lower.push(Some(Bound {
        value: rhs,
        id: Some(cut_id),
    }));
    next.upper.push(None);
    if recompute_basic(&mut next).is_none() {
        return false;
    }
    *tab = next;
    true
}

fn fractional_part(value: Rat) -> Option<Rat> {
    let fl = value.floor()?;
    value.checked_sub(Rat::int(fl))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solver::rat::{LinConstraintKind, NamedLinConstraint, Rat};

    fn le(id: usize, constant: i128, terms: &[(&str, i128)]) -> NamedLinConstraint {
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

    fn eq(id: usize, constant: i128, terms: &[(&str, i128)]) -> NamedLinConstraint {
        let mut c = le(id, constant, terms);
        c.kind = LinConstraintKind::EqZero;
        c
    }

    #[test]
    fn finds_integer_model_for_small_system() {
        let vars = vec!["x".into(), "y".into(), "z".into()];
        let constraints = vec![
            eq(1, -7, &[("x", 3), ("y", 4), ("z", -2)]),
            le(2, 0, &[("x", -1)]),
            le(3, 0, &[("y", -1)]),
            le(4, 0, &[("z", -1)]),
            le(5, -5, &[("x", 1), ("y", 1), ("z", 1)]),
        ];
        match solve_lia_conjunction(&vars, &constraints, 1_000) {
            LiaSolveResult::Sat(model) => {
                assert!(verify_int_assignment(&constraints, &model));
            }
            other => panic!("expected sat, got {other:?}"),
        }
    }

    #[test]
    fn solves_scaled_two_variable_equality() {
        let vars = vec!["x".into(), "y".into()];
        let constraints = vec![
            eq(1, -12, &[("x", 2), ("y", 3)]),
            le(2, 0, &[("x", -1)]),
            le(3, 0, &[("y", -1)]),
        ];
        match solve_lia_conjunction(&vars, &constraints, 1_000) {
            LiaSolveResult::Sat(model) => {
                assert!(verify_int_assignment(&constraints, &model));
            }
            other => panic!("expected sat, got {other:?}"),
        }
    }

    #[test]
    fn rejects_gcd_equality() {
        let vars = vec!["x".into(), "y".into(), "z".into()];
        let constraints = vec![eq(9, -4, &[("x", 6), ("y", -9), ("z", 15)])];
        assert_eq!(
            solve_lia_conjunction(&vars, &constraints, 100),
            LiaSolveResult::Unsat(vec![9])
        );
    }

    #[test]
    fn dual_simplex_solves_three_variable_row() {
        let vars = vec!["x".into(), "y".into(), "z".into()];
        let constraints = vec![
            eq(1, -10, &[("x", 1), ("y", 1), ("z", 1)]),
            le(2, 0, &[("x", -1)]),
            le(3, 0, &[("y", -1)]),
            le(4, 0, &[("z", -1)]),
            le(5, -1000, &[("x", 1)]),
            le(6, -1000, &[("y", 1)]),
            le(7, -1000, &[("z", 1)]),
        ];
        match solve_lia_conjunction(&vars, &constraints, 2_000) {
            LiaSolveResult::Sat(model) => {
                assert!(verify_int_assignment(&constraints, &model));
            }
            other => panic!("expected sat, got {other:?}"),
        }
    }

    #[test]
    fn dual_simplex_detects_bound_conflict() {
        let vars = vec!["x".into()];
        let constraints = vec![le(1, 2, &[("x", -1)]), le(2, -1, &[("x", 1)])];
        match solve_lia_conjunction(&vars, &constraints, 100) {
            LiaSolveResult::Unsat(core) => {
                assert!(core.contains(&1) && core.contains(&2));
            }
            other => panic!("expected unsat, got {other:?}"),
        }
    }

    #[test]
    fn dual_simplex_branches_on_fractional_relaxation() {
        let vars = vec!["x".into()];
        let constraints = vec![le(1, -1, &[("x", 2)]), le(2, 1, &[("x", -2)])];
        assert!(matches!(
            solve_lia_conjunction(&vars, &constraints, 200),
            LiaSolveResult::Unsat(_)
        ));
    }

    #[test]
    fn gomory_cut_rejects_fractional_even_sum() {
        let vars = vec!["x".into(), "y".into()];
        let constraints = vec![
            le(1, 0, &[("x", -1)]),
            le(2, 0, &[("y", -1)]),
            le(3, 1, &[("x", 2), ("y", 2)]),
            le(4, -1, &[("x", -2), ("y", -2)]),
        ];
        assert!(matches!(
            solve_lia_conjunction(&vars, &constraints, 400),
            LiaSolveResult::Unsat(_)
        ));
    }

    #[test]
    fn incremental_branch_finds_integer_point() {
        let vars = vec!["x".into(), "y".into()];
        let constraints = vec![
            le(1, 0, &[("x", -1)]),
            le(2, 0, &[("y", -1)]),
            le(3, 1, &[("x", -2), ("y", -2)]),
            le(4, -3, &[("x", 2), ("y", 2)]),
        ];
        match solve_lia_conjunction(&vars, &constraints, 400) {
            LiaSolveResult::Sat(model) => {
                assert!(verify_int_assignment(&constraints, &model));
            }
            other => panic!("expected sat integer point, got {other:?}"),
        }
    }

    #[test]
    fn dual_simplex_solves_unbounded_nonnegative_sum() {
        let vars = vec!["x".into(), "y".into()];
        let constraints = vec![
            le(1, 0, &[("x", -1)]),
            le(2, 0, &[("y", -1)]),
            le(3, -4, &[("x", 1), ("y", 1)]),
        ];
        match solve_lia_conjunction(&vars, &constraints, 500) {
            LiaSolveResult::Sat(model) => {
                assert!(verify_int_assignment(&constraints, &model));
            }
            other => panic!("expected sat, got {other:?}"),
        }
    }
}
