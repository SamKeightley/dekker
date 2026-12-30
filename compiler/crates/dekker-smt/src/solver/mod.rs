//! Public, bounded entry point for the builtin SMT-LIB2 solver.
//!
//! The verifier's existing BV, LIA, and Boolean engines remain the source of
//! decision results. This API deliberately reports `Unknown` if it cannot
//! provide a concrete model for a satisfiable script.

pub(crate) mod bv_lia;
pub mod cdcl;
pub mod octagon;
pub mod rat;
pub mod sexpr;
pub mod simplex;
pub mod uf;

use std::collections::BTreeMap;
use std::time::Instant;

/// Deterministic limits applied before invoking the builtin solver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Maximum number of S-expression nodes accepted from the script.
    pub max_nodes: usize,
    /// Maximum number of input bytes accepted from the script.
    pub max_input_bytes: usize,
    /// Maximum number of CDCL decisions and conflicts.
    pub max_decisions: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_nodes: 100_000,
            max_input_bytes: 8 * 1024 * 1024,
            max_decisions: 100_000,
        }
    }
}

/// A concrete assignment returned for a satisfiable script.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Model {
    /// SMT-LIB values indexed by declared constant name.
    pub values: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Result {
    Sat(Model),
    Unsat,
    Unknown,
}

/// Decide an SMT-LIB2 script using the builtin solver.
///
/// Parsing failures, unsupported theories, resource-limit exhaustion, and
/// satisfiable formulas for which this API cannot construct a concrete model
/// are reported as `Unknown`.
pub fn solve(script: &str) -> Result {
    solve_with_limits(script, Limits::default())
}

/// Decide a script subject to a deterministic S-expression node limit.
pub fn solve_with_limits(script: &str, limits: Limits) -> Result {
    solve_with_deadline(script, limits, None)
}

/// Decide a script subject to deterministic limits and an optional wall-clock deadline.
pub fn solve_with_deadline(script: &str, limits: Limits, deadline: Option<Instant>) -> Result {
    if deadline.is_some_and(|dl| Instant::now() >= dl) {
        return Result::Unknown;
    }
    if script.len() > limits.max_input_bytes {
        return Result::Unknown;
    }
    let Ok(commands) = sexpr::parse_with_limit(script, limits.max_nodes) else {
        return Result::Unknown;
    };
    if limits.max_nodes == 0 || limits.max_decisions == 0 {
        return Result::Unknown;
    }
    let parsed = bv_lia::parse_smt_script(script);
    if uf::has_qf_uf_logic(&commands)
        && parsed
            .as_ref()
            .is_none_or(|parsed| !is_pure_boolean(parsed))
    {
        return uf::solve_commands_with_deadline(&commands, limits.max_decisions, deadline);
    }

    let Some(parsed) = parsed else {
        return Result::Unknown;
    };
    if is_pure_boolean(&parsed) {
        return solve_boolean_with_deadline(&parsed, limits.max_decisions, deadline);
    }
    match bv_lia::solve_parsed_with_model_deadline(&parsed, limits.max_decisions, deadline) {
        (bv_lia::SmtAnswer::Unsat, _) => Result::Unsat,
        (bv_lia::SmtAnswer::Sat, _) if parsed.decls.is_empty() => Result::Sat(Model::default()),
        (bv_lia::SmtAnswer::Sat, Some(values)) => Result::Sat(Model { values }),
        (bv_lia::SmtAnswer::Sat, None) | (bv_lia::SmtAnswer::Unknown, _) => Result::Unknown,
    }
}

fn is_pure_boolean(script: &bv_lia::ParsedScript) -> bool {
    matches!(
        script.logic.as_deref().unwrap_or(""),
        "" | "QF_BOOL" | "QF_UF" | "QF_UF_BOOL"
    ) && script
        .decls
        .values()
        .chain(script.defs.values().map(|def| &def.sort))
        .all(|sort| *sort == bv_lia::Sort::Bool)
}

fn solve_boolean_with_deadline(
    script: &bv_lia::ParsedScript,
    fuel: usize,
    deadline: Option<Instant>,
) -> Result {
    if deadline.is_some_and(|dl| Instant::now() >= dl) {
        return Result::Unknown;
    }
    let variables: BTreeMap<_, _> = script
        .decls
        .keys()
        .enumerate()
        .map(|(index, name)| (name.clone(), index))
        .collect();
    let mut env = bv_lia::BoolEnv::new(&script.decls, &script.defs);
    let mut assertions = Vec::with_capacity(script.asserts.len());
    for assertion in &script.asserts {
        let Some(formula) = env.elab(assertion) else {
            return Result::Unknown;
        };
        let Some(formula) = convert_bool_formula(&formula, &variables) else {
            return Result::Unknown;
        };
        assertions.push(formula);
    }
    match cdcl::solve_with_deadline(
        &cdcl::Formula::And(assertions),
        variables.len(),
        fuel,
        deadline,
    ) {
        cdcl::Result::Sat(values) => {
            let mut model = Model::default();
            for (name, index) in variables {
                model.values.insert(
                    name,
                    if values[index] { "true" } else { "false" }.to_string(),
                );
            }
            Result::Sat(model)
        }
        cdcl::Result::Unsat => Result::Unsat,
        cdcl::Result::Unknown => Result::Unknown,
    }
}

fn convert_bool_formula(
    formula: &bv_lia::BoolForm,
    variables: &BTreeMap<String, usize>,
) -> Option<cdcl::Formula> {
    use cdcl::Formula;
    Some(match formula {
        bv_lia::BoolForm::True => Formula::True,
        bv_lia::BoolForm::False => Formula::False,
        bv_lia::BoolForm::Var(name) => Formula::Var(*variables.get(name)?),
        bv_lia::BoolForm::Not(value) => {
            Formula::Not(Box::new(convert_bool_formula(value, variables)?))
        }
        bv_lia::BoolForm::And(values) => Formula::And(
            values
                .iter()
                .map(|value| convert_bool_formula(value, variables))
                .collect::<Option<_>>()?,
        ),
        bv_lia::BoolForm::Or(values) => Formula::Or(
            values
                .iter()
                .map(|value| convert_bool_formula(value, variables))
                .collect::<Option<_>>()?,
        ),
        bv_lia::BoolForm::Imp(left, right) => Formula::Implies(
            Box::new(convert_bool_formula(left, variables)?),
            Box::new(convert_bool_formula(right, variables)?),
        ),
        bv_lia::BoolForm::Eq(left, right) => Formula::Eq(
            Box::new(convert_bool_formula(left, variables)?),
            Box::new(convert_bool_formula(right, variables)?),
        ),
        bv_lia::BoolForm::Ite(condition, then_value, else_value) => Formula::Ite(
            Box::new(convert_bool_formula(condition, variables)?),
            Box::new(convert_bool_formula(then_value, variables)?),
            Box::new(convert_bool_formula(else_value, variables)?),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::{solve, solve_with_limits, Limits, Result};
    use std::collections::BTreeMap;

    #[test]
    fn decides_closed_formulas_and_fails_closed_for_missing_models() {
        assert_eq!(
            solve("(set-logic QF_BOOL) (assert true) (check-sat)"),
            Result::Sat(Default::default())
        );
        assert_eq!(
            solve("(set-logic QF_BOOL) (assert false) (check-sat)"),
            Result::Unsat
        );
        assert_eq!(
            solve("(set-logic QF_BOOL) (declare-const p Bool) (assert p) (check-sat)"),
            Result::Sat(super::Model {
                values: [("p".to_string(), "true".to_string())].into()
            })
        );
    }

    fn assert_model_satisfies_boolean_assertions(script: &str) {
        let parsed = super::bv_lia::parse_smt_script(script).unwrap();
        let Result::Sat(model) = solve(script) else {
            panic!("expected a satisfiable model");
        };
        let values = model
            .values
            .iter()
            .map(|(name, value)| (name.clone(), value == "true"))
            .collect::<BTreeMap<_, _>>();
        let mut env = super::bv_lia::BoolEnv::new(&parsed.decls, &parsed.defs);
        for assertion in &parsed.asserts {
            let formula = env.elab(assertion).unwrap();
            assert!(eval_bool_formula(&formula, &values));
        }
    }

    fn eval_bool_formula(
        formula: &super::bv_lia::BoolForm,
        values: &BTreeMap<String, bool>,
    ) -> bool {
        match formula {
            super::bv_lia::BoolForm::True => true,
            super::bv_lia::BoolForm::False => false,
            super::bv_lia::BoolForm::Var(name) => values[name],
            super::bv_lia::BoolForm::Not(value) => !eval_bool_formula(value, values),
            super::bv_lia::BoolForm::And(parts) => {
                parts.iter().all(|part| eval_bool_formula(part, values))
            }
            super::bv_lia::BoolForm::Or(parts) => {
                parts.iter().any(|part| eval_bool_formula(part, values))
            }
            super::bv_lia::BoolForm::Imp(left, right) => {
                !eval_bool_formula(left, values) || eval_bool_formula(right, values)
            }
            super::bv_lia::BoolForm::Eq(left, right) => {
                eval_bool_formula(left, values) == eval_bool_formula(right, values)
            }
            super::bv_lia::BoolForm::Ite(condition, then_value, else_value) => {
                if eval_bool_formula(condition, values) {
                    eval_bool_formula(then_value, values)
                } else {
                    eval_bool_formula(else_value, values)
                }
            }
        }
    }

    #[test]
    fn extracts_models_for_boolean_connectives_definitions_and_lets() {
        let script = "(set-logic QF_BOOL)
            (declare-const p Bool)
            (declare-const q Bool)
            (declare-const r Bool)
            (define-fun both () Bool (and p q))
            (assert (let ((local (xor p q))) (=> (or local r) (ite both (= p q) (not r)))))
            (assert (or p q))
            (check-sat)";
        assert_model_satisfies_boolean_assertions(script);
    }

    #[test]
    fn proves_pigeonhole_unsatisfiable_and_tautologies_satisfiable() {
        let mut pigeonhole = String::from("(set-logic QF_BOOL)");
        for pigeon in 0..3 {
            for hole in 0..2 {
                pigeonhole.push_str(&format!("(declare-const p{pigeon}h{hole} Bool)"));
            }
            pigeonhole.push_str(&format!("(assert (or p{pigeon}h0 p{pigeon}h1))"));
        }
        for hole in 0..2 {
            for left in 0..3 {
                for right in (left + 1)..3 {
                    pigeonhole.push_str(&format!(
                        "(assert (not (and p{left}h{hole} p{right}h{hole})))"
                    ));
                }
            }
        }
        pigeonhole.push_str("(check-sat)");
        assert_eq!(solve(&pigeonhole), Result::Unsat);

        assert_model_satisfies_boolean_assertions(
            "(set-logic QF_BOOL) (declare-const p Bool) \
             (assert (or p (not p))) (check-sat)",
        );
    }

    #[test]
    fn extracts_verified_bv_and_lia_models() {
        assert_eq!(
            solve(
                "(set-logic QF_BV) (declare-const x (_ BitVec 4)) \
                 (assert (= x #b1010)) (check-sat)"
            ),
            Result::Sat(super::Model {
                values: [("x".to_string(), "#b1010".to_string())].into()
            })
        );

        assert_eq!(
            solve(
                "(set-logic QF_BV) (declare-const x (_ BitVec 17)) \
                 (assert (= x #b10000000000000001)) (check-sat)"
            ),
            Result::Sat(super::Model {
                values: [("x".to_string(), "#b10000000000000001".to_string())].into()
            })
        );

        let lia = "(set-logic QF_LIA) (declare-const x Int) (declare-const y Int) \
            (declare-const p Bool) (assert (= x 7)) (assert (> y x)) \
            (assert p) (check-sat)";
        let Result::Sat(model) = solve(lia) else {
            panic!("expected a concrete LIA model");
        };
        assert_eq!(model.values["x"], "7");
        assert_eq!(model.values["p"], "true");
        assert!(model.values["y"].parse::<i128>().unwrap() > 7);
    }

    #[test]
    fn decides_uninterpreted_functions_and_returns_a_model() {
        let script = "(set-logic QF_UF) (declare-sort U 0) \
            (declare-const a U) (declare-const b U) \
            (declare-fun f (U) U) (assert (= a b)) \
            (assert (= (f a) (f b))) (check-sat)";
        let Result::Sat(model) = solve(script) else {
            panic!("expected a QF_UF model");
        };
        assert_eq!(model.values["a"], model.values["b"]);
        assert!(model.values["a"].starts_with("@U!"));
    }

    #[test]
    fn fuel_limit_returns_unknown() {
        assert_eq!(
            solve_with_limits(
                "(set-logic QF_BOOL) (assert true) (check-sat)",
                Limits {
                    max_nodes: 1,
                    ..Limits::default()
                }
            ),
            Result::Unknown
        );
        assert_eq!(
            solve_with_limits(
                "(set-logic QF_BOOL) (declare-const p Bool) (declare-const q Bool) \
                 (assert (or p q)) (check-sat)",
                Limits {
                    max_decisions: 0,
                    ..Limits::default()
                }
            ),
            Result::Unknown
        );
        for script in [
            "(set-logic QF_UF) (declare-const p Bool) \
             (assert p) (check-sat)",
            "(set-logic QF_BV) (declare-const x (_ BitVec 2)) \
             (assert (= x #b01)) (check-sat)",
            "(set-logic QF_LIA) (declare-const x Int) \
             (assert (= x 1)) (check-sat)",
        ] {
            assert_eq!(
                solve_with_limits(
                    script,
                    Limits {
                        max_decisions: 0,
                        ..Limits::default()
                    }
                ),
                Result::Unknown,
                "{script}"
            );
        }
        assert_eq!(
            solve_with_limits(
                "(set-logic QF_BV) (declare-const x (_ BitVec 4)) \
                 (assert (= x #b1111)) (check-sat)",
                Limits {
                    max_decisions: 1,
                    ..Limits::default()
                }
            ),
            Result::Unknown
        );
        assert_eq!(
            solve_with_limits(
                "(set-logic QF_LIA) (declare-const x Int) \
                 (assert (or (= x 100) (= x 0))) (check-sat)",
                Limits {
                    max_decisions: 1,
                    ..Limits::default()
                }
            ),
            Result::Unknown
        );
    }

    #[test]
    fn input_byte_limit_returns_unknown() {
        assert_eq!(
            solve_with_limits(
                "(set-logic QF_BOOL) (assert true) (check-sat)",
                Limits {
                    max_input_bytes: 1,
                    ..Limits::default()
                }
            ),
            Result::Unknown
        );
    }

    #[test]
    fn sat_without_extractable_model_returns_unknown_not_unsat() {
        // Kills M10: `solve_smt_script_with_limit` returns Sat (1 branch on
        // simplified `LiaForm::True`), while `smt_model_with_limit` requires 2
        // branches (`lia_witness` + `lia_bnb_witness`) and returns None.
        let lia_script = "(set-logic QF_LIA) (declare-const x Int) (assert true) (check-sat)";
        assert_eq!(
            super::bv_lia::solve_smt_script_with_limit(lia_script, 1),
            super::bv_lia::SmtAnswer::Sat
        );
        assert!(super::bv_lia::smt_model_with_limit(lia_script, 1).is_none());
        let lia_result = solve_with_limits(
            lia_script,
            Limits {
                max_decisions: 1,
                ..Limits::default()
            },
        );
        assert_ne!(lia_result, Result::Unsat);
        assert_eq!(lia_result, Result::Unknown);

        // Also cover the inferred-logic BV path where decision succeeds but
        // bounded model enumeration hits max_decisions.
        let bv_script = "(declare-const x (_ BitVec 4)) (assert (= x #b1111)) (check-sat)";
        assert_eq!(
            super::bv_lia::solve_smt_script_with_limit(bv_script, 1),
            super::bv_lia::SmtAnswer::Sat
        );
        assert!(super::bv_lia::smt_model_with_limit(bv_script, 1).is_none());
        let bv_result = solve_with_limits(
            bv_script,
            Limits {
                max_decisions: 1,
                ..Limits::default()
            },
        );
        assert_ne!(bv_result, Result::Unsat);
        assert_eq!(bv_result, Result::Unknown);
    }

    #[test]
    fn boolean_cdcl_fuel_exhaustion_returns_unknown_not_unsat() {
        // Kills M12: pure QF_BOOL PHP(4,3) reaches `cdcl::solve` with fuel = 1
        // (bypassing the early `max_decisions == 0` guard) and exhausts fuel,
        // exercising `cdcl::Result::Unknown => Result::Unknown`.
        let mut php43 = String::from("(set-logic QF_BOOL)");
        for pigeon in 0..4 {
            for hole in 0..3 {
                php43.push_str(&format!("(declare-const p{pigeon}h{hole} Bool)"));
            }
            php43.push_str(&format!(
                "(assert (or p{pigeon}h0 p{pigeon}h1 p{pigeon}h2))"
            ));
        }
        for hole in 0..3 {
            for left in 0..4 {
                for right in (left + 1)..4 {
                    php43.push_str(&format!(
                        "(assert (not (and p{left}h{hole} p{right}h{hole})))"
                    ));
                }
            }
        }
        php43.push_str("(check-sat)");

        assert_eq!(solve(&php43), Result::Unsat);
        let limited = solve_with_limits(
            &php43,
            Limits {
                max_decisions: 1,
                ..Limits::default()
            },
        );
        assert_ne!(limited, Result::Unsat);
        assert_eq!(limited, Result::Unknown);
    }

    #[test]
    fn interpret_smt2_deadline_and_quoted_semicolons_behave_soundly() {
        let expired = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_millis(1))
            .unwrap_or_else(std::time::Instant::now);
        assert_eq!(
            super::bv_lia::interpret_smt2_with_model_deadline(
                "(set-logic QF_LIA) (declare-const x Int) (assert (= x 1)) (check-sat)",
                Some(expired)
            ),
            (super::bv_lia::SmtAnswer::Unknown, None)
        );

        let quoted = "(set-logic QF_LIA) ; comment with ; semicolons\n\
            (set-info :source \"string;with;semicolons\")\n\
            (declare-const |a;b| Int)\n\
            (assert (= |a;b| 19))\n\
            (check-sat)";
        let (ans, model) = super::bv_lia::interpret_smt2_with_model_deadline(quoted, None);
        assert_eq!(ans, super::bv_lia::SmtAnswer::Sat);
        assert_eq!(model.unwrap().get("a;b").map(String::as_str), Some("19"));
    }
}
