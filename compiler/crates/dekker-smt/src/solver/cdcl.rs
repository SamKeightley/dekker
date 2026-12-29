#![forbid(unsafe_code)]

//! A small, deterministic CDCL solver for Boolean formulas.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Formula {
    True,
    False,
    Var(usize),
    Not(Box<Self>),
    And(Vec<Self>),
    Or(Vec<Self>),
    Implies(Box<Self>, Box<Self>),
    Eq(Box<Self>, Box<Self>),
    Xor(Box<Self>, Box<Self>),
    Ite(Box<Self>, Box<Self>, Box<Self>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Result {
    Sat(Vec<bool>),
    Unsat,
    Unknown,
}

use std::time::Instant;

const MAX_CLAUSES: usize = 1_000_000;
const MAX_CNF_VARS: usize = 250_000;

#[derive(Clone, Copy)]
enum Lit {
    Const(bool),
    Var(i32),
}

impl Lit {
    fn negate(self) -> Self {
        match self {
            Self::Const(value) => Self::Const(!value),
            Self::Var(lit) => Self::Var(-lit),
        }
    }
}

struct Encoder {
    variable_count: usize,
    next_var: i32,
    clauses: Vec<Vec<i32>>,
    failed: bool,
}

impl Encoder {
    fn new(variable_count: usize) -> Option<Self> {
        let next_var = i32::try_from(variable_count.checked_add(1)?).ok()?;
        Some(Self {
            variable_count,
            next_var,
            clauses: Vec::new(),
            failed: false,
        })
    }

    fn fresh(&mut self) -> Option<i32> {
        let variable = self.next_var;
        self.next_var = self.next_var.checked_add(1)?;
        Some(variable)
    }

    fn clause(&mut self, clause: Vec<i32>) -> Option<()> {
        if self.clauses.len() >= MAX_CLAUSES {
            self.failed = true;
            return None;
        }
        self.clauses.push(clause);
        Some(())
    }

    fn encode(&mut self, formula: &Formula) -> Option<Lit> {
        match formula {
            Formula::True => Some(Lit::Const(true)),
            Formula::False => Some(Lit::Const(false)),
            Formula::Var(index) => {
                if *index >= self.variable_count {
                    return None;
                }
                Some(Lit::Var(i32::try_from(*index + 1).ok()?))
            }
            Formula::Not(value) => Some(self.encode(value)?.negate()),
            Formula::And(values) => {
                let mut out = Lit::Const(true);
                for value in values {
                    let rhs = self.encode(value)?;
                    out = self.and(out, rhs)?;
                }
                Some(out)
            }
            Formula::Or(values) => {
                let mut out = Lit::Const(false);
                for value in values {
                    let rhs = self.encode(value)?;
                    out = self.or(out, rhs)?;
                }
                Some(out)
            }
            Formula::Implies(left, right) => {
                let left = self.encode(left)?.negate();
                let right = self.encode(right)?;
                self.or(left, right)
            }
            Formula::Eq(left, right) => {
                let left = self.encode(left)?;
                let right = self.encode(right)?;
                self.xor(left, right).map(Lit::negate)
            }
            Formula::Xor(left, right) => {
                let left = self.encode(left)?;
                let right = self.encode(right)?;
                self.xor(left, right)
            }
            Formula::Ite(condition, then_value, else_value) => {
                let condition = self.encode(condition)?;
                let then_value = self.encode(then_value)?;
                let else_value = self.encode(else_value)?;
                let then_branch = self.and(condition, then_value)?;
                let else_branch = self.and(condition.negate(), else_value)?;
                self.or(then_branch, else_branch)
            }
        }
    }

    fn and(&mut self, left: Lit, right: Lit) -> Option<Lit> {
        match (left, right) {
            (Lit::Const(false), _) | (_, Lit::Const(false)) => Some(Lit::Const(false)),
            (Lit::Const(true), other) | (other, Lit::Const(true)) => Some(other),
            (Lit::Var(a), Lit::Var(b)) if a == b => Some(Lit::Var(a)),
            (Lit::Var(a), Lit::Var(b)) if a == -b => Some(Lit::Const(false)),
            (Lit::Var(a), Lit::Var(b)) => {
                let out = self.fresh()?;
                self.clause(vec![-out, a])?;
                self.clause(vec![-out, b])?;
                self.clause(vec![out, -a, -b])?;
                Some(Lit::Var(out))
            }
        }
    }

    fn or(&mut self, left: Lit, right: Lit) -> Option<Lit> {
        match (left, right) {
            (Lit::Const(true), _) | (_, Lit::Const(true)) => Some(Lit::Const(true)),
            (Lit::Const(false), other) | (other, Lit::Const(false)) => Some(other),
            (Lit::Var(a), Lit::Var(b)) if a == b => Some(Lit::Var(a)),
            (Lit::Var(a), Lit::Var(b)) if a == -b => Some(Lit::Const(true)),
            (Lit::Var(a), Lit::Var(b)) => {
                let out = self.fresh()?;
                self.clause(vec![out, -a])?;
                self.clause(vec![out, -b])?;
                self.clause(vec![-out, a, b])?;
                Some(Lit::Var(out))
            }
        }
    }

    fn xor(&mut self, left: Lit, right: Lit) -> Option<Lit> {
        match (left, right) {
            (Lit::Const(false), other) | (other, Lit::Const(false)) => Some(other),
            (Lit::Const(true), other) | (other, Lit::Const(true)) => Some(other.negate()),
            (Lit::Var(a), Lit::Var(b)) if a == b => Some(Lit::Const(false)),
            (Lit::Var(a), Lit::Var(b)) if a == -b => Some(Lit::Const(true)),
            (Lit::Var(a), Lit::Var(b)) => {
                let out = self.fresh()?;
                self.clause(vec![-out, a, b])?;
                self.clause(vec![-out, -a, -b])?;
                self.clause(vec![out, -a, b])?;
                self.clause(vec![out, a, -b])?;
                Some(Lit::Var(out))
            }
        }
    }
}

/// Solve a formula whose variables are numbered from zero through
/// `variable_count - 1`. Fuel counts decisions and conflicts.
pub fn solve(formula: &Formula, variable_count: usize, fuel: usize) -> Result {
    solve_with_deadline(formula, variable_count, fuel, None)
}

/// Solve a formula subject to both a decision/conflict fuel budget and an optional wall-clock deadline.
pub fn solve_with_deadline(
    formula: &Formula,
    variable_count: usize,
    fuel: usize,
    deadline: Option<Instant>,
) -> Result {
    if deadline.is_some_and(|dl| Instant::now() >= dl) {
        return Result::Unknown;
    }
    let Some(mut encoder) = Encoder::new(variable_count) else {
        return Result::Unknown;
    };
    let Some(root) = encoder.encode(formula) else {
        return Result::Unknown;
    };
    match root {
        Lit::Const(true) => {}
        Lit::Const(false) => encoder.clauses.push(Vec::new()),
        Lit::Var(lit) => {
            if encoder.clause(vec![lit]).is_none() {
                return Result::Unknown;
            }
        }
    }
    if encoder.failed {
        return Result::Unknown;
    }

    let nvars = (encoder.next_var - 1) as usize;
    let mut solver = Cdcl::new(nvars, encoder.clauses);
    match solver.solve_with_deadline(fuel, deadline) {
        Result::Sat(values) => {
            Result::Sat(values.into_iter().skip(1).take(variable_count).collect())
        }
        other => other,
    }
}

struct Cdcl {
    nvars: usize,
    clauses: Vec<Vec<i32>>,
    watches: Vec<Vec<usize>>,
    watch_pos: Vec<[usize; 2]>,
    values: Vec<i8>,
    levels: Vec<usize>,
    reasons: Vec<Option<usize>>,
    trail: Vec<i32>,
    trail_limits: Vec<usize>,
    queue_head: usize,
    fuel_used: usize,
    activity: Vec<u64>,
    saved_phase: Vec<bool>,
    conflicts_since_restart: usize,
    luby_index: usize,
    restarts: usize,
}

impl Cdcl {
    fn new(nvars: usize, clauses: Vec<Vec<i32>>) -> Self {
        let mut solver = Self {
            nvars,
            clauses: Vec::new(),
            watches: vec![Vec::new(); nvars.saturating_mul(2)],
            watch_pos: Vec::new(),
            values: vec![0; nvars + 1],
            levels: vec![0; nvars + 1],
            reasons: vec![None; nvars + 1],
            trail: Vec::new(),
            trail_limits: Vec::new(),
            queue_head: 0,
            fuel_used: 0,
            activity: vec![0; nvars + 1],
            saved_phase: vec![false; nvars + 1],
            conflicts_since_restart: 0,
            luby_index: 1,
            restarts: 0,
        };
        for mut clause in clauses {
            clause.sort_unstable();
            clause.dedup();
            if clause
                .iter()
                .any(|lit| clause.binary_search(&-*lit).is_ok())
            {
                continue;
            }
            let index = solver.clauses.len();
            match clause.len() {
                0 => {
                    solver.clauses.push(clause);
                    solver.watch_pos.push([0, 0]);
                }
                1 => {
                    solver.watches[watch_index(clause[0])].push(index);
                    solver.clauses.push(clause);
                    solver.watch_pos.push([0, 0]);
                }
                _ => {
                    solver.watches[watch_index(clause[0])].push(index);
                    solver.watches[watch_index(clause[1])].push(index);
                    solver.clauses.push(clause);
                    solver.watch_pos.push([0, 1]);
                }
            }
        }
        solver
    }

    fn literal_value(&self, lit: i32) -> i8 {
        let value = self.values[lit.unsigned_abs() as usize];
        if lit > 0 {
            value
        } else {
            -value
        }
    }

    fn enqueue(&mut self, lit: i32, reason: Option<usize>) -> bool {
        match self.literal_value(lit) {
            1 => true,
            -1 => false,
            _ => {
                let variable = lit.unsigned_abs() as usize;
                self.values[variable] = if lit > 0 { 1 } else { -1 };
                self.levels[variable] = self.trail_limits.len();
                self.reasons[variable] = reason;
                self.trail.push(lit);
                true
            }
        }
    }

    fn propagate(
        &mut self,
        deadline: Option<Instant>,
        ticks: &mut usize,
        timed_out: &mut bool,
    ) -> Option<usize> {
        while self.queue_head < self.trail.len() {
            *ticks = ticks.wrapping_add(1);
            if (*ticks & 255) == 0 && deadline.is_some_and(|dl| Instant::now() >= dl) {
                *timed_out = true;
                return None;
            }
            let assigned = self.trail[self.queue_head];
            self.queue_head += 1;
            let false_lit = -assigned;
            let watch_id = watch_index(false_lit);
            let mut watching = std::mem::take(&mut self.watches[watch_id]);
            let mut offset = 0;
            while offset < watching.len() {
                *ticks = ticks.wrapping_add(1);
                if (*ticks & 255) == 0 && deadline.is_some_and(|dl| Instant::now() >= dl) {
                    self.watches[watch_id] = watching;
                    *timed_out = true;
                    return None;
                }
                let clause_id = watching[offset];
                let positions = self.watch_pos[clause_id];
                let false_position = if self.clauses[clause_id][positions[0]] == false_lit {
                    0
                } else {
                    1
                };
                let other_position = 1 - false_position;
                let other_lit = self.clauses[clause_id][positions[other_position]];

                if self.literal_value(other_lit) == 1 {
                    offset += 1;
                    continue;
                }

                let replacement = (0..self.clauses[clause_id].len()).find(|&position| {
                    position != positions[0]
                        && position != positions[1]
                        && self.literal_value(self.clauses[clause_id][position]) != -1
                });
                if let Some(position) = replacement {
                    self.watch_pos[clause_id][false_position] = position;
                    let new_lit = self.clauses[clause_id][position];
                    self.watches[watch_index(new_lit)].push(clause_id);
                    watching.swap_remove(offset);
                    continue;
                }

                if !self.enqueue(other_lit, Some(clause_id)) {
                    self.watches[watch_id] = watching;
                    return Some(clause_id);
                }
                offset += 1;
            }
            self.watches[watch_id] = watching;
        }
        None
    }

    fn analyze(&self, conflict: usize) -> Option<(Vec<i32>, usize)> {
        let mut seen = vec![false; self.nvars + 1];
        let mut learned = vec![0];
        let mut current_level_count = 0usize;
        let mut clause_id = conflict;
        let mut trail_index = self.trail.len();
        let mut resolved = None;
        loop {
            for &lit in &self.clauses[clause_id] {
                if Some(lit) == resolved {
                    continue;
                }
                let variable = lit.unsigned_abs() as usize;
                if variable == 0 || seen[variable] || self.levels[variable] == 0 {
                    continue;
                }
                seen[variable] = true;
                if self.levels[variable] == self.trail_limits.len() {
                    current_level_count += 1;
                } else {
                    learned.push(lit);
                }
            }
            let pivot = loop {
                if trail_index == 0 {
                    return None;
                }
                trail_index -= 1;
                let lit = self.trail[trail_index];
                if seen[lit.unsigned_abs() as usize] {
                    break lit;
                }
            };
            let variable = pivot.unsigned_abs() as usize;
            seen[variable] = false;
            current_level_count -= 1;
            if current_level_count == 0 {
                learned[0] = -pivot;
                break;
            }
            clause_id = self.reasons[variable]?;
            resolved = Some(pivot);
        }

        let mut backtrack_level = 0;
        if learned.len() > 2 {
            let (index, level) = learned
                .iter()
                .enumerate()
                .skip(1)
                .map(|(index, lit)| (index, self.levels[lit.unsigned_abs() as usize]))
                .max_by_key(|(_, level)| *level)?;
            learned.swap(1, index);
            backtrack_level = level;
        } else if learned.len() == 2 {
            backtrack_level = self.levels[learned[1].unsigned_abs() as usize];
        }
        Some((learned, backtrack_level))
    }

    fn backtrack(&mut self, level: usize) {
        if self.trail_limits.len() <= level {
            return;
        }
        let keep = self.trail_limits[level];
        for lit in self.trail.drain(keep..) {
            let variable = lit.unsigned_abs() as usize;
            self.saved_phase[variable] = lit > 0;
            self.values[variable] = 0;
            self.levels[variable] = 0;
            self.reasons[variable] = None;
        }
        self.trail_limits.truncate(level);
        self.queue_head = self.trail.len();
    }

    fn reset_trail(&mut self) {
        for lit in self.trail.drain(..) {
            let variable = lit.unsigned_abs() as usize;
            self.saved_phase[variable] = lit > 0;
            self.values[variable] = 0;
            self.levels[variable] = 0;
            self.reasons[variable] = None;
        }
        self.trail_limits.clear();
        self.queue_head = 0;
    }

    fn add_learned(&mut self, clause: Vec<i32>) -> usize {
        let index = self.clauses.len();
        self.clauses.push(clause);
        self.watch_pos
            .push([0, usize::from(self.clauses[index].len() > 1)]);
        for &lit in &self.clauses[index][..self.clauses[index].len().min(2)] {
            self.watches[watch_index(lit)].push(index);
        }
        index
    }

    fn solve_with_deadline(&mut self, fuel: usize, deadline: Option<Instant>) -> Result {
        if deadline.is_some_and(|dl| Instant::now() >= dl) {
            return Result::Unknown;
        }
        let mut ticks = 0usize;
        let mut timed_out = false;
        for clause_id in 0..self.clauses.len() {
            if self.clauses[clause_id].is_empty() {
                return Result::Unsat;
            }
            if self.clauses[clause_id].len() == 1
                && !self.enqueue(self.clauses[clause_id][0], Some(clause_id))
            {
                return self.consume_conflict(fuel);
            }
        }
        if let Some(conflict) = self.propagate(deadline, &mut ticks, &mut timed_out) {
            let _ = conflict;
            return self.consume_conflict(fuel);
        }
        if timed_out {
            return Result::Unknown;
        }

        loop {
            ticks = ticks.wrapping_add(1);
            if (ticks & 255) == 0 && deadline.is_some_and(|dl| Instant::now() >= dl) {
                return Result::Unknown;
            }
            let conflict = self.propagate(deadline, &mut ticks, &mut timed_out);
            if timed_out {
                return Result::Unknown;
            }
            if let Some(conflict) = conflict {
                if !self.consume_fuel(fuel) {
                    return Result::Unknown;
                }
                if self.trail_limits.is_empty() {
                    return Result::Unsat;
                }
                let Some((learned, backtrack_level)) = self.analyze(conflict) else {
                    return Result::Unknown;
                };
                self.bump_conflict(&learned);
                self.conflicts_since_restart += 1;
                self.backtrack(backtrack_level);
                let asserting = learned[0];
                let clause_id = self.add_learned(learned);
                if !self.enqueue(asserting, Some(clause_id)) {
                    return Result::Unknown;
                }
            } else if let Some(variable) = self.pick_vsids() {
                if !self.consume_fuel(fuel) {
                    return Result::Unknown;
                }
                self.maybe_restart();
                self.trail_limits.push(self.trail.len());
                let phase = self.saved_phase[variable];
                let lit = if phase {
                    variable as i32
                } else {
                    -(variable as i32)
                };
                if !self.enqueue(lit, None) {
                    return Result::Unknown;
                }
            } else {
                return Result::Sat(self.values.iter().map(|&value| value > 0).collect());
            }
        }
    }

    fn consume_conflict(&mut self, fuel: usize) -> Result {
        if self.consume_fuel(fuel) {
            Result::Unsat
        } else {
            Result::Unknown
        }
    }

    fn consume_fuel(&mut self, fuel: usize) -> bool {
        if self.fuel_used >= fuel {
            return false;
        }
        self.fuel_used += 1;
        true
    }

    fn pick_vsids(&self) -> Option<usize> {
        let mut best: Option<(u64, usize)> = None;
        for variable in 1..=self.nvars {
            if self.values[variable] != 0 {
                continue;
            }
            let score = self.activity[variable];
            let take = match best {
                None => true,
                Some((best_score, best_var)) => {
                    score > best_score || (score == best_score && variable < best_var)
                }
            };
            if take {
                best = Some((score, variable));
            }
        }
        best.map(|(_, variable)| variable)
    }

    fn bump_conflict(&mut self, learned: &[i32]) {
        for &lit in learned {
            let variable = lit.unsigned_abs() as usize;
            if variable == 0 || variable > self.nvars {
                continue;
            }
            self.activity[variable] = self.activity[variable].saturating_add(1);
        }
        if self.conflicts_since_restart > 0 && self.conflicts_since_restart.is_multiple_of(32) {
            for score in &mut self.activity {
                *score /= 2;
            }
        }
    }

    fn maybe_restart(&mut self) {
        let limit = 64usize.saturating_mul(luby(self.luby_index));
        if self.conflicts_since_restart < limit || self.trail_limits.is_empty() {
            return;
        }
        self.backtrack(0);
        self.conflicts_since_restart = 0;
        self.luby_index = self.luby_index.saturating_add(1);
        self.restarts = self.restarts.saturating_add(1);
    }
}

fn luby(mut index: usize) -> usize {
    if index == 0 {
        return 1;
    }
    let mut size = 1usize;
    let mut seq = 1usize;
    while size < index + 1 {
        seq += 1;
        size = 2 * size + 1;
    }
    while size - 1 != index {
        size = (size - 1) / 2;
        index %= size;
        seq -= 1;
    }
    1usize << (seq - 1)
}

/// Incremental CNF solver sharing the same deterministic CDCL core.
pub struct CnfSolver {
    inner: Cdcl,
}

impl CnfSolver {
    pub fn new(num_vars: usize) -> Self {
        Self {
            inner: Cdcl::new(num_vars, Vec::new()),
        }
    }

    pub fn fresh_var(&mut self) -> Option<i32> {
        let new_nvars = self.inner.nvars.checked_add(1)?;
        if new_nvars > MAX_CNF_VARS {
            return None;
        }
        let var = i32::try_from(new_nvars).ok()?;
        self.grow(new_nvars);
        Some(var)
    }

    pub fn add_clause(&mut self, lits: Vec<i32>) -> bool {
        if self.inner.clauses.len() >= MAX_CLAUSES {
            return false;
        }
        if lits.contains(&0) {
            return false;
        }
        let mut clause = lits;
        clause.sort_unstable();
        clause.dedup();
        if clause
            .iter()
            .any(|lit| clause.binary_search(&-*lit).is_ok())
        {
            return true;
        }
        let max_var = clause
            .iter()
            .map(|lit| lit.unsigned_abs() as usize)
            .max()
            .unwrap_or(0);
        if max_var > MAX_CNF_VARS {
            return false;
        }
        if max_var > self.inner.nvars {
            self.grow(max_var);
        }
        let index = self.inner.clauses.len();
        match clause.len() {
            0 => {
                self.inner.clauses.push(clause);
                self.inner.watch_pos.push([0, 0]);
            }
            1 => {
                self.inner.watches[watch_index(clause[0])].push(index);
                self.inner.clauses.push(clause);
                self.inner.watch_pos.push([0, 0]);
            }
            _ => {
                self.inner.watches[watch_index(clause[0])].push(index);
                self.inner.watches[watch_index(clause[1])].push(index);
                self.inner.clauses.push(clause);
                self.inner.watch_pos.push([0, 1]);
            }
        }
        true
    }

    pub fn solve(&mut self, remaining_fuel: &mut usize) -> Result {
        self.solve_with_deadline(remaining_fuel, None)
    }

    pub fn solve_with_deadline(
        &mut self,
        remaining_fuel: &mut usize,
        deadline: Option<Instant>,
    ) -> Result {
        // Completely clear the assignment trail (including level-0 unit propagations)
        // so any clauses added incrementally since the previous solve preserve the
        // 2-watched-literal invariant when unit clauses re-propagate at level 0.
        self.inner.reset_trail();
        self.inner.fuel_used = 0;
        let fuel = *remaining_fuel;
        let before = self.inner.fuel_used;
        let result = self.inner.solve_with_deadline(fuel, deadline);
        let used = self.inner.fuel_used.saturating_sub(before);
        *remaining_fuel = remaining_fuel.saturating_sub(used);
        match result {
            Result::Sat(values) => Result::Sat(values.into_iter().skip(1).collect()),
            other => other,
        }
    }

    fn grow(&mut self, nvars: usize) {
        self.inner.nvars = nvars;
        self.inner
            .watches
            .resize(nvars.saturating_mul(2), Vec::new());
        self.inner.values.resize(nvars + 1, 0);
        self.inner.levels.resize(nvars + 1, 0);
        self.inner.reasons.resize(nvars + 1, None);
        self.inner.activity.resize(nvars + 1, 0);
        self.inner.saved_phase.resize(nvars + 1, false);
    }
}

#[allow(dead_code)]
pub(crate) fn solve_cnf(num_vars: usize, clauses: &[Vec<i32>], max_fuel: usize) -> Result {
    solve_cnf_with_deadline(num_vars, clauses, max_fuel, None)
}

pub(crate) fn solve_cnf_with_deadline(
    num_vars: usize,
    clauses: &[Vec<i32>],
    max_fuel: usize,
    deadline: Option<Instant>,
) -> Result {
    let mut solver = CnfSolver::new(num_vars);
    for clause in clauses {
        if !solver.add_clause(clause.clone()) {
            return Result::Unknown;
        }
    }
    let mut fuel = max_fuel;
    solver.solve_with_deadline(&mut fuel, deadline)
}

fn watch_index(lit: i32) -> usize {
    let variable = lit.unsigned_abs() as usize - 1;
    variable * 2 + usize::from(lit < 0)
}
