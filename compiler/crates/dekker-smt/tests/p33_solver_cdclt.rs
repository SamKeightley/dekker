use dekker_smt::solver::cdcl::{CnfSolver, Result as CdclResult};
use dekker_smt::solver::octagon::{propagate_octagon, OctagonCheck};
use dekker_smt::solver::rat::{LiaSolveResult, LinConstraintKind, NamedLinConstraint, Rat};
use dekker_smt::solver::simplex::{solve_lia_conjunction, solve_lia_conjunction_with_deadline};
use dekker_smt::solver::{solve, solve_with_deadline, solve_with_limits, Limits, Result};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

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

fn parse_smt_int_str(s: &str) -> i128 {
    let trimmed = s.trim();
    if let Some(inner) = trimmed.strip_prefix("(-").and_then(|r| r.strip_suffix(')')) {
        let digits = inner.trim();
        if digits == "170141183460469231731687303715884105728" {
            return i128::MIN;
        }
        -digits.parse::<i128>().expect("valid negative smt int")
    } else {
        trimmed.parse::<i128>().expect("valid smt int")
    }
}

#[test]
fn octagon_tight_integer_closure_rejects_parity_conflict() {
    let vars = vec!["x".into(), "y".into()];
    let constraints = vec![
        le(10, -5, &[("x", 1), ("y", -1)]),
        le(20, -4, &[("x", 1), ("y", 1)]),
        le(40, 5, &[("x", -1)]),
    ];
    assert_eq!(
        propagate_octagon(&vars, &constraints),
        OctagonCheck::Unsat(vec![10, 20, 40])
    );
}

#[test]
fn simplex_finds_model_and_rejects_gcd_equality() {
    let vars = vec!["x".into(), "y".into(), "z".into()];
    let sat = vec![
        eq(1, -7, &[("x", 3), ("y", 4), ("z", -2)]),
        le(2, 0, &[("x", -1)]),
        le(3, 0, &[("y", -1)]),
        le(4, 0, &[("z", -1)]),
        le(5, -5, &[("x", 1), ("y", 1), ("z", 1)]),
    ];
    match solve_lia_conjunction(&vars, &sat, 1_000) {
        LiaSolveResult::Sat(model) => {
            assert!(model.contains_key("x"));
        }
        other => panic!("expected sat, got {other:?}"),
    }
    let unsat = vec![eq(9, -4, &[("x", 6), ("y", -9), ("z", 15)])];
    assert_eq!(
        solve_lia_conjunction(&vars, &unsat, 100),
        LiaSolveResult::Unsat(vec![9])
    );
    let wide = vec![
        eq(1, -10, &[("x", 1), ("y", 1), ("z", 1)]),
        le(2, 0, &[("x", -1)]),
        le(3, 0, &[("y", -1)]),
        le(4, 0, &[("z", -1)]),
        le(5, -1000, &[("x", 1)]),
        le(6, -1000, &[("y", 1)]),
        le(7, -1000, &[("z", 1)]),
    ];
    match solve_lia_conjunction(&vars, &wide, 2_000) {
        LiaSolveResult::Sat(_) => {}
        other => panic!("wide three-variable row should be sat without enumeration, got {other:?}"),
    }
}

#[test]
fn simplex_bnb_explores_right_branch_on_sat_diophantine_system() {
    // Regression for Defect 1: `{ 5x + 3z == 2, -x + 2y == 1, x >= 0 }` has valid
    // integer solutions (e.g., x=1, y=1, z=-1). Previously `filter_aux_ids` stripped
    // `branch_id` inside recursive `integer_search`, causing `!core.contains(&branch_id)`
    // to prune the right branch and falsely report `Unsat`.
    let vars = vec!["x".into(), "y".into(), "z".into()];
    let constraints = vec![
        eq(1, -2, &[("x", 5), ("z", 3)]),
        eq(2, -1, &[("x", -1), ("y", 2)]),
        le(3, 0, &[("x", -1)]),
    ];
    match solve_lia_conjunction(&vars, &constraints, 2_000) {
        LiaSolveResult::Sat(model) => {
            let x = model["x"];
            let y = model["y"];
            let z = model["z"];
            assert_eq!(5 * x + 3 * z, 2);
            assert_eq!(-x + 2 * y, 1);
            assert!(x >= 0);
        }
        other => panic!("expected Sat integer model, got {other:?}"),
    }

    let script = "(set-logic QF_LIA)
        (declare-const x Int)
        (declare-const y Int)
        (declare-const z Int)
        (assert (= (+ (* 5 x) (* 3 z)) 2))
        (assert (= (+ (- x) (* 2 y)) 1))
        (assert (>= x 0))
        (check-sat)";
    let Result::Sat(model) = solve(script) else {
        panic!("expected Sat from QF_LIA solver on satisfiable Diophantine system");
    };
    let x = parse_smt_int_str(&model.values["x"]);
    let y = parse_smt_int_str(&model.values["y"]);
    let z = parse_smt_int_str(&model.values["z"]);
    assert_eq!(5 * x + 3 * z, 2);
    assert_eq!(-x + 2 * y, 1);
    assert!(x >= 0);
}

#[test]
fn simplex_unions_both_branch_unsat_cores_and_preserves_cut_provenance() {
    // Regression for Defects 1 & 2:
    // Non-octagon 3-variable sandwich `1 <= 3x + 3y + 3z <= 2` (with free z so Gomory
    // cut skips or branches, or with lower bounds so Gomory cut fires) alongside
    // irrelevant constraints (id 90, 91). Any valid unsat core MUST include BOTH
    // the lower bound (id 11) and upper bound (id 12) and exclude 90, 91.
    let vars = vec!["x".into(), "y".into(), "z".into(), "u".into(), "v".into()];

    // Case A1: Coprime 2-variable non-octagon system where `{41, 42}` alone is Sat
    // (a=1, b=0 => 9a >= 3) and `{43, 44}` alone is Sat (a=0, b=0 => 9a <= 6), so
    // left branch (`a <= 0`) fails ONLY from `{41, 42}` and right branch (`a >= 1`)
    // fails ONLY from `{43, 44}`. Dropping `core_left` would return `[43, 44]`, which
    // is satisfiable! Sound branch-core unioning must include constraints from BOTH sides.
    let split_union = vec![
        le(41, 1, &[("a", -3), ("b", -2)]), // 3a + 2b >= 1
        le(42, 1, &[("a", -3), ("b", 4)]),  // 3a - 4b >= 1  (=> 9a >= 3)
        le(43, -2, &[("a", 3), ("b", -2)]), // 3a - 2b <= 2
        le(44, -2, &[("a", 3), ("b", 4)]),  // 3a + 4b <= 2  (=> 9a <= 6)
        le(90, 0, &[("u", -1)]),
        le(91, -10, &[("v", 1)]),
    ];
    let abuv = vec!["a".into(), "b".into(), "u".into(), "v".into()];
    match solve_lia_conjunction(&abuv, &split_union, 1_000) {
        LiaSolveResult::Unsat(core) => {
            assert!(
                core.contains(&41) && core.contains(&42) && core.contains(&43) && core.contains(&44),
                "both-branch unsat core must union left {{41, 42}} and right {{43, 44}}, got {core:?}"
            );
            assert!(!core.contains(&90) && !core.contains(&91));
        }
        other => panic!("expected Unsat([41, 42, 43, 44]), got {other:?}"),
    }

    // Case A2: Unbounded parallel hyperplanes `1 <= 3x + 3y + 3z <= 2` tightened by GCD.
    let bnb_constraints = vec![
        le(11, 1, &[("x", -3), ("y", -3), ("z", -3)]), // 3x + 3y + 3z >= 1
        le(12, -2, &[("x", 3), ("y", 3), ("z", 3)]),   // 3x + 3y + 3z <= 2
        le(90, 0, &[("u", -1)]),                       // u >= 0 (unrelated)
        le(91, -10, &[("v", 1)]),                      // v <= 10 (unrelated)
    ];
    let coprime_bnb = vec![
        eq(21, -1, &[("x", 2), ("y", 3), ("z", 6)]), // 2x + 3y + 6z == 1
        eq(22, 0, &[("x", 2), ("y", -3), ("z", -6)]), // 2x - 3y - 6z == 0 => 4x == 1
        le(90, 0, &[("u", -1)]),
        le(91, -10, &[("v", 1)]),
    ];
    match solve_lia_conjunction(&vars, &coprime_bnb, 1_000) {
        LiaSolveResult::Unsat(core) => {
            assert!(
                core.contains(&21) && core.contains(&22),
                "unsat core must retain both branch constraints 21 and 22, got {core:?}"
            );
            assert!(
                !core.contains(&90) && !core.contains(&91),
                "unsat core should remain minimal without unrelated bounds, got {core:?}"
            );
        }
        other => panic!("expected Unsat, got {other:?}"),
    }
    match solve_lia_conjunction(&vars, &bnb_constraints, 1_000) {
        LiaSolveResult::Unsat(core) => {
            assert!(
                core.contains(&11) && core.contains(&12),
                "unsat core must retain both sandwich bounds 11 and 12, got {core:?}"
            );
        }
        other => panic!("expected Unsat, got {other:?}"),
    }

    // Case B: Bounded non-negative variables so Gomory cuts fire across rounds;
    // verify `cut_provenance` expands cut IDs back to original constraint IDs
    // AND never cuts off valid integer solutions on multi-round fractional systems.
    let cut_unsat = vec![
        le(31, 0, &[("x", -1)]),
        le(32, 0, &[("y", -1)]),
        le(33, 0, &[("z", -1)]),
        le(34, 1, &[("x", -2), ("y", -2), ("z", -2)]), // 2x + 2y + 2z >= 1
        le(35, -1, &[("x", 2), ("y", 2), ("z", 2)]),   // 2x + 2y + 2z <= 1
        le(92, 0, &[("u", -1)]),
    ];
    match solve_lia_conjunction(&vars, &cut_unsat, 1_000) {
        LiaSolveResult::Unsat(core) => {
            assert!(
                !core.is_empty(),
                "Gomory-cut unsat core must not be empty after stripping cut IDs"
            );
            assert!(
                core.contains(&34) && core.contains(&35),
                "Gomory-cut unsat core must trace provenance to 34 and 35, got {core:?}"
            );
            assert!(!core.contains(&92));
        }
        other => panic!("expected Unsat, got {other:?}"),
    }

    // Case C: Multi-round Gomory cut system with upper bounds and fractional cut slacks
    // that HAS a valid integer solution (verifying Round 1 skips non-integer `__cut_0`
    // slacks and upper-bound Gomory RHS uses `- g * hi`).
    let multi_round_sat = vec![
        le(1, -9, &[("x", 2), ("y", 1)]),              // 2x + y <= 9
        le(2, -8, &[("x", 1), ("z", 3)]),              // x + 3z <= 8
        le(3, 11, &[("x", -3), ("y", -2), ("z", -2)]), // 3x + 2y + 2z >= 11
        le(4, -4, &[("x", 1)]),                        // x <= 4
        le(5, -5, &[("y", 1)]),                        // y <= 5
        le(6, -3, &[("z", 1)]),                        // z <= 3
        le(7, 0, &[("x", -1)]),                        // x >= 0
        le(8, 0, &[("y", -1)]),                        // y >= 0
        le(9, 0, &[("z", -1)]),                        // z >= 0
    ];
    let xyz = vec!["x".into(), "y".into(), "z".into()];
    match solve_lia_conjunction(&xyz, &multi_round_sat, 4_000) {
        LiaSolveResult::Sat(m) => {
            let (x, y, z) = (m["x"], m["y"], m["z"]);
            assert!(2 * x + y <= 9);
            assert!(x + 3 * z <= 8);
            assert!(3 * x + 2 * y + 2 * z >= 11);
            assert!((0..=4).contains(&x) && (0..=5).contains(&y) && (0..=3).contains(&z));
        }
        other => panic!("multi-round Gomory system is Sat (e.g. x=2,y=3,z=0), got {other:?}"),
    }
}

#[test]
fn cdclt_learns_minimal_theory_conflict_clauses_avoiding_exponential_blowup() {
    // 24 independent disjunctive LIA clauses (`2^24 = 16,777,216` combinations)
    // plus a 3-variable Simplex integer conflict (`2a + 3b + 6c == 1` and `2a - 3b - 6c == 0`).
    // Without minimal theory conflict clause learning + sound branch-core unioning +
    // incremental CnfSolver level-0 watch integrity, this blows past `max_decisions = 400`.
    let mut script = String::from("(set-logic QF_LIA)\n");
    for i in 0..24 {
        script.push_str(&format!("(declare-const x{i} Int)\n"));
        script.push_str(&format!("(assert (or (<= x{i} 0) (>= x{i} 10)))\n"));
    }
    script.push_str(
        "(declare-const a Int)
         (declare-const b Int)
         (declare-const c Int)
         (assert (= (+ (* 2 a) (* 3 b) (* 6 c)) 1))
         (assert (= (- (* 2 a) (+ (* 3 b) (* 6 c))) 0))
         (check-sat)",
    );
    let res = solve_with_limits(
        &script,
        Limits {
            max_decisions: 400,
            ..Limits::default()
        },
    );
    assert_eq!(res, Result::Unsat);
}

#[test]
fn incremental_cnf_solver_propagates_clauses_added_after_level0_units() {
    // Regression for Defect 3: After solving with unit clauses `[1]` and `[2]`,
    // adding `[-2, -1, 3]` must propagate `3 = true` rather than leaving watches
    // stuck on already-falsified level-0 literals `-2` and `-1`.
    let mut solver = CnfSolver::new(2);
    let v3 = solver.fresh_var().expect("fresh var 3");
    assert_eq!(v3, 3);

    assert!(solver.add_clause(vec![1]));
    assert!(solver.add_clause(vec![2]));

    let mut fuel = 100;
    match solver.solve(&mut fuel) {
        CdclResult::Sat(vals) => {
            assert!(vals[0] && vals[1]);
        }
        other => panic!("expected Sat, got {other:?}"),
    }

    // Add `(-2 \/ -1 \/ 3)` incrementally; since 1 and 2 are unit-true, 3 MUST be true!
    assert!(solver.add_clause(vec![-2, -1, 3]));
    let mut fuel = 100;
    match solver.solve(&mut fuel) {
        CdclResult::Sat(vals) => {
            assert!(
                vals[0] && vals[1] && vals[2],
                "incremental clause [-2, -1, 3] must force var 3 = true, got {vals:?}"
            );
        }
        other => panic!("expected Sat with v3=true, got {other:?}"),
    }

    // Now add `[-3]`; conjunction must become Unsat!
    assert!(solver.add_clause(vec![-3]));
    let mut fuel = 100;
    assert_eq!(solver.solve(&mut fuel), CdclResult::Unsat);
}

