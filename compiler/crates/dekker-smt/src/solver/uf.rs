//! A bounded ground QF_UF solver using congruence closure and Boolean splitting.

use super::{sexpr, Model, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Term {
    name: String,
    args: Vec<Term>,
    sort: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Atom {
    Equal(Term, Term),
    Boolean(Term),
}

#[derive(Debug, Clone)]
enum Formula {
    True,
    False,
    Atom(usize),
    Not(Box<Self>),
    And(Vec<Self>),
    Or(Vec<Self>),
    Implies(Box<Self>, Box<Self>),
    Xor(Box<Self>, Box<Self>),
}

#[derive(Debug, Clone)]
struct Function {
    arguments: Vec<String>,
    result: String,
}

struct Problem {
    functions: BTreeMap<String, Function>,
    constants: BTreeMap<String, String>,
    assertions: Vec<Formula>,
    atoms: Vec<Atom>,
    atom_ids: BTreeMap<Atom, usize>,
}

/// Decide a QF_UF script. Fuel bounds both Boolean case splits and closure work.
pub fn solve(script: &str, fuel: usize) -> Result {
    solve_with_deadline(script, fuel, None)
}

/// Decide a QF_UF script subject to fuel and an optional wall-clock deadline.
pub fn solve_with_deadline(script: &str, fuel: usize, deadline: Option<Instant>) -> Result {
    if deadline.is_some_and(|dl| Instant::now() >= dl) {
        return Result::Unknown;
    }
    let Ok(commands) = sexpr::parse(script) else {
        return Result::Unknown;
    };
    solve_commands_with_deadline(&commands, fuel, deadline)
}

pub(crate) fn has_qf_uf_logic(commands: &[sexpr::Sexp]) -> bool {
    commands.iter().any(|command| {
        command.list().is_some_and(|items| {
            items.first().and_then(sexpr::Sexp::atom) == Some("set-logic")
                && items.get(1).and_then(sexpr::Sexp::atom) == Some("QF_UF")
        })
    })
}

#[allow(dead_code)]
pub(crate) fn solve_commands(commands: &[sexpr::Sexp], fuel: usize) -> Result {
    solve_commands_with_deadline(commands, fuel, None)
}

pub(crate) fn solve_commands_with_deadline(
    commands: &[sexpr::Sexp],
    fuel: usize,
    deadline: Option<Instant>,
) -> Result {
    if deadline.is_some_and(|dl| Instant::now() >= dl) {
        return Result::Unknown;
    }
    let mut problem = Problem {
        functions: BTreeMap::new(),
        constants: BTreeMap::new(),
        assertions: Vec::new(),
        atoms: Vec::new(),
        atom_ids: BTreeMap::new(),
    };
    let mut sorts = BTreeSet::from(["Bool".to_string()]);
    let mut logic = false;
    let mut check_sat = false;

    for command in commands {
        let Some(items) = command.list() else {
            return Result::Unknown;
        };
        let Some(head) = items.first().and_then(sexpr::Sexp::atom) else {
            return Result::Unknown;
        };
        match head {
            "set-logic" if items.len() == 2 => {
                if items[1].atom() != Some("QF_UF") {
                    return Result::Unknown;
                }
                logic = true;
            }
            "set-info" | "set-option" | "exit" => {}
            "declare-sort" if items.len() == 3 => {
                let Some(name) = items[1].atom() else {
                    return Result::Unknown;
                };
                if items[2].atom() != Some("0") || !sorts.insert(name.to_string()) {
                    return Result::Unknown;
                }
            }
            "declare-const" if items.len() == 3 => {
                let Some(name) = items[1].atom() else {
                    return Result::Unknown;
                };
                let Some(sort) = items[2].atom().filter(|sort| sorts.contains(*sort)) else {
                    return Result::Unknown;
                };
                if reserved_name(name)
                    || problem.functions.contains_key(name)
                    || problem
                        .constants
                        .insert(name.to_string(), sort.to_string())
                        .is_some()
                {
                    return Result::Unknown;
                }
            }
            "declare-fun" if items.len() == 4 => {
                let Some(name) = items[1].atom() else {
                    return Result::Unknown;
                };
                let Some(arguments) = items[2].list() else {
                    return Result::Unknown;
                };
                let Some(result) = items[3].atom().filter(|sort| sorts.contains(*sort)) else {
                    return Result::Unknown;
                };
                let Some(arguments) = arguments
                    .iter()
                    .map(|sort| {
                        sort.atom()
                            .filter(|sort| sorts.contains(*sort))
                            .map(str::to_string)
                    })
                    .collect::<Option<Vec<_>>>()
                else {
                    return Result::Unknown;
                };
                if reserved_name(name)
                    || problem.constants.contains_key(name)
                    || problem.functions.contains_key(name)
                {
                    return Result::Unknown;
                }
                if arguments.is_empty() {
                    problem
                        .constants
                        .insert(name.to_string(), result.to_string());
                } else {
                    problem.functions.insert(
                        name.to_string(),
                        Function {
                            arguments,
                            result: result.to_string(),
                        },
                    );
                }
            }
            "assert" if items.len() == 2 => {
                let mut parser = FormulaParser {
                    problem: &mut problem,
                };
                let Some(formula) = parser.formula(&items[1]) else {
                    return Result::Unknown;
                };
                problem.assertions.push(formula);
            }
            "check-sat" if items.len() == 1 => check_sat = true,
            _ => return Result::Unknown,
        }
    }

    if !logic || !check_sat {
        return Result::Unknown;
    }
    let formula = Formula::And(problem.assertions.clone());
    let mut assignments = vec![None; problem.atoms.len()];
    let mut remaining_fuel = fuel;
    match search(
        &problem,
        &formula,
        &mut assignments,
        0,
        &mut remaining_fuel,
        deadline,
    ) {
        Search::Sat(model) => Result::Sat(model),
        Search::Unsat => Result::Unsat,
        Search::Unknown => Result::Unknown,
    }
}

struct FormulaParser<'a> {
    problem: &'a mut Problem,
}

impl FormulaParser<'_> {
    fn formula(&mut self, expression: &sexpr::Sexp) -> Option<Formula> {
        if let Some(atom) = expression.atom() {
            return match atom {
                "true" => Some(Formula::True),
                "false" => Some(Formula::False),
                _ => {
                    let term = self.term(expression)?;
                    (term.sort == "Bool").then(|| self.atom(Atom::Boolean(term)))
                }
            };
        }
        let items = expression.list()?;
        let operator = items.first()?.atom()?;
        match operator {
            "not" if items.len() == 2 => Some(Formula::Not(Box::new(self.formula(&items[1])?))),
            "and" => items[1..]
                .iter()
                .map(|part| self.formula(part))
                .collect::<Option<Vec<_>>>()
                .map(Formula::And),
            "or" => items[1..]
                .iter()
                .map(|part| self.formula(part))
                .collect::<Option<Vec<_>>>()
                .map(Formula::Or),
            "=>" if items.len() >= 3 => {
                let mut parts = items[1..]
                    .iter()
                    .map(|part| self.formula(part))
                    .collect::<Option<Vec<_>>>()?;
                let mut output = parts.pop()?;
                while let Some(part) = parts.pop() {
                    output = Formula::Implies(Box::new(part), Box::new(output));
                }
                Some(output)
            }
            "xor" if items.len() >= 3 => {
                let mut parts = items[1..]
                    .iter()
                    .map(|part| self.formula(part))
                    .collect::<Option<Vec<_>>>()?;
                let mut output = parts.remove(0);
                for part in parts {
                    output = Formula::Xor(Box::new(output), Box::new(part));
                }
                Some(output)
            }
            "ite" if items.len() == 4 => Some(Formula::Or(vec![
                Formula::And(vec![self.formula(&items[1])?, self.formula(&items[2])?]),
                Formula::And(vec![
                    Formula::Not(Box::new(self.formula(&items[1])?)),
                    self.formula(&items[3])?,
                ]),
            ])),
            "=" if items.len() >= 3 => {
                let first = self.term(&items[1])?;
                let mut equalities = Vec::new();
                for expression in &items[2..] {
                    let next = self.term(expression)?;
                    if first.sort != next.sort {
                        return None;
                    }
                    equalities.push(self.atom(Atom::Equal(first.clone(), next)));
                }
                Some(Formula::And(equalities))
            }
            "distinct" if items.len() >= 3 => {
                let terms = items[1..]
                    .iter()
                    .map(|item| self.term(item))
                    .collect::<Option<Vec<_>>>()?;
                let mut inequalities = Vec::new();
                for left in 0..terms.len() {
                    for right in (left + 1)..terms.len() {
                        if terms[left].sort != terms[right].sort {
                            return None;
                        }
                        inequalities.push(Formula::Not(Box::new(
                            self.atom(Atom::Equal(terms[left].clone(), terms[right].clone())),
                        )));
                    }
                }
                Some(Formula::And(inequalities))
            }
            _ => {
                let term = self.term(expression)?;
                (term.sort == "Bool").then(|| self.atom(Atom::Boolean(term)))
            }
        }
    }

    fn term(&mut self, expression: &sexpr::Sexp) -> Option<Term> {
        if let Some(name) = expression.atom() {
            if matches!(name, "true" | "false") {
                return Some(Term {
                    name: name.to_string(),
                    args: Vec::new(),
                    sort: "Bool".to_string(),
                });
            }
            let sort = self.problem.constants.get(name)?;
            let term = Term {
                name: name.to_string(),
                args: Vec::new(),
                sort: sort.clone(),
            };
            if term.sort == "Bool" {
                self.atom(Atom::Boolean(term.clone()));
            }
            return Some(term);
        }
        let items = expression.list()?;
        let name = items.first()?.atom()?;
        let function = self.problem.functions.get(name)?.clone();
        if items.len() != function.arguments.len() + 1 {
            return None;
        }
        let args = items[1..]
            .iter()
            .zip(&function.arguments)
            .map(|(item, expected)| {
                let term = self.term(item)?;
                (term.sort == *expected).then_some(term)
            })
            .collect::<Option<Vec<_>>>()?;
        let term = Term {
            name: name.to_string(),
            args,
            sort: function.result.clone(),
        };
        if term.sort == "Bool" {
            self.atom(Atom::Boolean(term.clone()));
        }
        Some(term)
    }

    fn atom(&mut self, atom: Atom) -> Formula {
        let (left, right) = match &atom {
            Atom::Equal(left, right) => (left, Some(right)),
            Atom::Boolean(term) => (term, None),
        };
        let atom = if let Some(right) = right {
            if left <= right {
                Atom::Equal(left.clone(), right.clone())
            } else {
                Atom::Equal(right.clone(), left.clone())
            }
        } else {
            atom
        };
        let id = *self
            .problem
            .atom_ids
            .entry(atom.clone())
            .or_insert_with(|| {
                let id = self.problem.atoms.len();
                self.problem.atoms.push(atom);
                id
            });
        Formula::Atom(id)
    }
}

fn reserved_name(name: &str) -> bool {
    matches!(
        name,
        "true" | "false" | "not" | "and" | "or" | "xor" | "=>" | "=" | "distinct" | "ite"
    )
}

enum Search {
    Sat(Model),
    Unsat,
    Unknown,
}

fn search(
    problem: &Problem,
    formula: &Formula,
    assignments: &mut [Option<bool>],
    next: usize,
    fuel: &mut usize,
    deadline: Option<Instant>,
) -> Search {
    if deadline.is_some_and(|dl| Instant::now() >= dl) {
        return Search::Unknown;
    }
    if next == assignments.len() {
        if !evaluate(formula, assignments) {
            return Search::Unsat;
        }
        return match theory_model(problem, assignments, fuel, deadline) {
            Some(Some(model)) => Search::Sat(model),
            Some(None) => Search::Unsat,
            None => Search::Unknown,
        };
    }

    for value in [false, true] {
        if *fuel == 0 || deadline.is_some_and(|dl| Instant::now() >= dl) {
            return Search::Unknown;
        }
        *fuel -= 1;
        assignments[next] = Some(value);
        match search(problem, formula, assignments, next + 1, fuel, deadline) {
            Search::Sat(model) => return Search::Sat(model),
            Search::Unknown => return Search::Unknown,
            Search::Unsat => {}
        }
    }
    assignments[next] = None;
    Search::Unsat
}

fn evaluate(formula: &Formula, assignments: &[Option<bool>]) -> bool {
    match formula {
        Formula::True => true,
        Formula::False => false,
        Formula::Atom(id) => assignments[*id].unwrap_or(false),
        Formula::Not(value) => !evaluate(value, assignments),
        Formula::And(parts) => parts.iter().all(|part| evaluate(part, assignments)),
        Formula::Or(parts) => parts.iter().any(|part| evaluate(part, assignments)),
        Formula::Implies(left, right) => {
            !evaluate(left, assignments) || evaluate(right, assignments)
        }
        Formula::Xor(left, right) => evaluate(left, assignments) != evaluate(right, assignments),
    }
}

fn theory_model(
    problem: &Problem,
    assignments: &[Option<bool>],
    fuel: &mut usize,
    deadline: Option<Instant>,
) -> Option<Option<Model>> {
    let mut terms = BTreeSet::new();
    for constant in problem.constants.keys() {
        terms.insert(Term {
            name: constant.clone(),
            args: Vec::new(),
            sort: problem.constants[constant].clone(),
        });
    }
    for atom in &problem.atoms {
        match atom {
            Atom::Equal(left, right) => {
                collect_terms(left, &mut terms);
                collect_terms(right, &mut terms);
            }
            Atom::Boolean(term) => collect_terms(term, &mut terms),
        }
    }
    let true_term = boolean_term(true);
    let false_term = boolean_term(false);
    terms.insert(true_term.clone());
    terms.insert(false_term.clone());
    let indices = terms
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, term)| (term, index))
        .collect::<BTreeMap<_, _>>();
    let mut parent = (0..indices.len()).collect::<Vec<_>>();
    let mut disequalities = Vec::new();

    for (atom, value) in problem.atoms.iter().zip(assignments) {
        let value = (*value)?;
        match atom {
            Atom::Equal(left, right) if value => {
                union(&mut parent, indices[left], indices[right]);
            }
            Atom::Equal(left, right) => disequalities.push((indices[left], indices[right])),
            Atom::Boolean(term) => {
                let boolean_value = if value { &true_term } else { &false_term };
                union(&mut parent, indices[term], indices[boolean_value]);
            }
        }
    }

    loop {
        let mut signatures = BTreeMap::new();
        let mut merged = false;
        for term in &terms {
            if term.args.is_empty() {
                continue;
            }
            if *fuel == 0 || ((*fuel & 255) == 0 && deadline.is_some_and(|dl| Instant::now() >= dl))
            {
                return None;
            }
            *fuel -= 1;
            let signature = (
                term.name.clone(),
                term.args
                    .iter()
                    .map(|arg| find(&mut parent, indices[arg]))
                    .collect::<Vec<_>>(),
            );
            if let Some(previous) = signatures.insert(signature, indices[term]) {
                if find(&mut parent, previous) != find(&mut parent, indices[term]) {
                    union(&mut parent, previous, indices[term]);
                    merged = true;
                }
            }
        }
        if !merged {
            break;
        }
    }

    if disequalities
        .into_iter()
        .any(|(left, right)| find(&mut parent, left) == find(&mut parent, right))
    {
        return Some(None);
    }

    let true_root = find(&mut parent, indices[&true_term]);
    let false_root = find(&mut parent, indices[&false_term]);
    if true_root == false_root {
        return Some(None);
    }
    let mut values_by_class = BTreeMap::<(String, usize), String>::new();
    let mut next_value = BTreeMap::<String, usize>::new();
    let mut values = BTreeMap::new();
    for (name, sort) in &problem.constants {
        let term = Term {
            name: name.clone(),
            args: Vec::new(),
            sort: sort.clone(),
        };
        let root = find(&mut parent, indices[&term]);
        let value = if sort == "Bool" {
            if root == true_root {
                "true".to_string()
            } else {
                "false".to_string()
            }
        } else if let Some(value) = values_by_class.get(&(sort.clone(), root)) {
            value.clone()
        } else {
            let index = next_value.entry(sort.clone()).or_default();
            let value = format!("@{}!{}", sort, *index);
            *index += 1;
            values_by_class.insert((sort.clone(), root), value.clone());
            value
        };
        values.insert(name.clone(), value);
    }
    Some(Some(Model { values }))
}

fn collect_terms(term: &Term, terms: &mut BTreeSet<Term>) {
    terms.insert(term.clone());
    for arg in &term.args {
        collect_terms(arg, terms);
    }
}

fn boolean_term(value: bool) -> Term {
    Term {
        name: value.to_string(),
        args: Vec::new(),
        sort: "Bool".to_string(),
    }
}

fn find(parent: &mut [usize], value: usize) -> usize {
    if parent[value] != value {
        parent[value] = find(parent, parent[value]);
    }
    parent[value]
}

fn union(parent: &mut [usize], left: usize, right: usize) {
    let left = find(parent, left);
    let right = find(parent, right);
    if left != right {
        let (root, child) = if left < right {
            (left, right)
        } else {
            (right, left)
        };
        parent[child] = root;
    }
}

#[cfg(test)]
mod tests {
    use super::{solve, Result};

    #[test]
    fn transitivity_and_congruence_conflicts_are_unsatisfiable() {
        for script in [
            "(set-logic QF_UF) (declare-sort U 0) (declare-const a U) \
             (declare-const b U) (declare-const c U) (assert (= a b)) \
             (assert (= b c)) (assert (distinct a c)) (check-sat)",
            "(set-logic QF_UF) (declare-sort U 0) (declare-const a U) \
             (declare-const b U) (declare-fun f (U) U) (assert (= a b)) \
             (assert (distinct (f a) (f b))) (check-sat)",
            "(set-logic QF_UF) (declare-sort U 0) (declare-const a U) \
             (declare-const b U) (declare-fun f (U) U) \
             (assert (= (f (f a)) a)) (assert (= (f a) b)) \
             (assert (distinct (f b) a)) (check-sat)",
        ] {
            assert_eq!(solve(script, 10_000), Result::Unsat, "{script}");
        }
    }

    #[test]
    fn satisfiable_uf_formulas_return_representative_values() {
        let script = "(set-logic QF_UF) (declare-sort U 0) \
            (declare-const a U) (declare-const b U) \
            (declare-fun f (U) U) (assert (distinct a b)) \
            (assert (= (f a) (f a))) (check-sat)";
        let Result::Sat(model) = solve(script, 10_000) else {
            panic!("expected a QF_UF model");
        };
        assert_ne!(model.values["a"], model.values["b"]);
        assert!(model.values["a"].starts_with("@U!"));
    }

    #[test]
    fn boolean_sort_models_respect_disequalities() {
        let script = "(set-logic QF_UF) (declare-const p Bool) \
            (declare-const q Bool) (assert (distinct p q)) (check-sat)";
        let Result::Sat(model) = solve(script, 10_000) else {
            panic!("expected a Boolean model");
        };
        assert_ne!(model.values["p"], model.values["q"]);
    }

    #[test]
    fn exhaustion_is_unknown_and_unsupported_syntax_fails_closed() {
        let script = "(set-logic QF_UF) (declare-const p Bool) \
            (declare-const q Bool) (assert (or p q)) (check-sat)";
        assert_eq!(solve(script, 0), Result::Unknown);
        assert_eq!(
            solve("(set-logic QF_UF) (declare-const x Int) (check-sat)", 100),
            Result::Unknown
        );
    }
}
