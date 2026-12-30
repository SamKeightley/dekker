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

#[test]
fn parallel_let_scoping_scoped_int_ite_and_bool_var_ite() {
    // 1. Parallel `let ((x 1) (y x))` in QF_LIA: `y` must bind outer `x` (10), not sibling `1`.
    let parallel_lia = "(set-logic QF_LIA)
        (declare-const x Int)
        (declare-const out Int)
        (assert (= x 10))
        (assert (= out (let ((x 1) (y x)) (+ x y))))
        (check-sat)";
    let Result::Sat(m) = solve(parallel_lia) else {
        panic!("expected Sat for parallel let in QF_LIA");
    };
    assert_eq!(m.values["x"], "10");
    assert_eq!(m.values["out"], "11");

    // 2. Parallel `let` in QF_BV and QF_BOOL + nested shadowing without binder capture.
    let parallel_bv = "(set-logic QF_BV)
        (declare-const x (_ BitVec 8))
        (declare-const out (_ BitVec 8))
        (assert (= x #x0a))
        (assert (= out (let ((x #x01) (y x)) (let ((x #x02) (z x)) (bvadd y z)))))
        (check-sat)";
    let Result::Sat(mbv) = solve(parallel_bv) else {
        panic!("expected Sat for parallel/nested let in QF_BV");
    };
    // y = outer x = 10 (#x0a), inner z = first let's x = 1 (#x01) => y + z = 11 (#b00001011).
    assert_eq!(mbv.values["out"], "#b00001011");

    let parallel_bool = "(set-logic QF_BOOL)
        (declare-const p Bool)
        (declare-const out Bool)
        (assert p)
        (assert (= out (let ((p false) (q p)) q)))
        (check-sat)";
    let Result::Sat(mbool) = solve(parallel_bool) else {
        panic!("expected Sat for parallel let in QF_BOOL");
    };
    assert_eq!(mbool.values["out"], "true");

    // 3. `let`-scoped Int `ite`: `(let ((x (- a))) (ite (> x 0) x 0))` references `let`-bound `x`.
    let scoped_ite = "(set-logic QF_LIA)
        (declare-const a Int)
        (declare-const res Int)
        (assert (= a (- 7)))
        (assert (= res (let ((x (- a))) (ite (> x 0) x 0))))
        (check-sat)";
    let Result::Sat(mite) = solve(scoped_ite) else {
        panic!("expected Sat for let-scoped Int ite");
    };
    assert_eq!(mite.values["res"], "7");

    // Also test Int `ite` nested inside `not` and `let`:
    let negated_scoped_ite = "(set-logic QF_LIA)
        (declare-const a Int)
        (assert (= a (- 5)))
        (assert (not (= (let ((x a)) (ite (> x 0) x 0)) 0)))
        (check-sat)";
    assert_eq!(solve(negated_scoped_ite), Result::Unsat);

    // 4. Bool-variable `(ite c p q)` in QF_LIA must stay Boolean `ite`!
    let bool_ite_unsat = "(set-logic QF_LIA)
        (declare-const c Bool)
        (declare-const p Bool)
        (declare-const q Bool)
        (declare-const n Int)
        (assert (= n 3))
        (assert (ite c p q))
        (assert c)
        (assert (not p))
        (check-sat)";
    assert_eq!(solve(bool_ite_unsat), Result::Unsat);

    let bool_ite_sat = "(set-logic QF_LIA)
        (declare-const c Bool)
        (declare-const p Bool)
        (declare-const q Bool)
        (declare-const n Int)
        (assert (= n 3))
        (assert (= (ite c p q) true))
        (assert (not c))
        (assert (not p))
        (check-sat)";
    let Result::Sat(mbi) = solve(bool_ite_sat) else {
        panic!("expected Sat for Bool-variable ite in QF_LIA");
    };
    assert_eq!(mbi.values["q"], "true");

    // 5. Overflow in `expand_lia_equalities` must fail closed to `Unknown`, never unsoundly weaken.
    let overflow_eq = "(set-logic QF_LIA)
        (declare-const x Int)
        (assert (= (- x (- 170141183460469231731687303715884105728)) 0))
        (check-sat)";
    assert_eq!(solve(overflow_eq), Result::Unknown);
}

#[test]
fn solve_handles_128bit_bvsdiv_min_neg1_and_256bit_qfbv_overflow_queries() {
    // 1. 128-bit `bvsdiv` and `bvsrem` on `i128::MIN / -1` (both constant-folded and variable-blasted)
    //    must NEVER panic in Rust (`i128::MIN / -1`), returning `i128::MIN` and `0` per SMT-LIB2.
    let min_128 = "#x80000000000000000000000000000000";
    let neg1_128 = "#xffffffffffffffffffffffffffffffff";
    let zero_128 = "#x00000000000000000000000000000000";

    let const_div = format!(
        "(set-logic QF_BV)
         (assert (= (bvsdiv {min_128} {neg1_128}) {min_128}))
         (assert (= (bvsrem {min_128} {neg1_128}) {zero_128}))
         (assert (= (bvsmod {min_128} {neg1_128}) {zero_128}))
         (check-sat)"
    );
    assert_eq!(solve(&const_div), Result::Sat(Default::default()));

    let var_div = format!(
        "(set-logic QF_BV)
         (declare-const a (_ BitVec 128))
         (declare-const b (_ BitVec 128))
         (declare-const q (_ BitVec 128))
         (declare-const r (_ BitVec 128))
         (assert (= a {min_128}))
         (assert (= b {neg1_128}))
         (assert (= q (bvsdiv a b)))
         (assert (= r (bvsrem a b)))
         (check-sat)"
    );
    let Result::Sat(mdiv) = solve(&var_div) else {
        panic!("expected Sat for variable 128-bit bvsdiv(i128::MIN, -1)");
    };
    let expected_min = format!("#b1{}", "0".repeat(127));
    let expected_zero = format!("#b{}", "0".repeat(128));
    assert_eq!(mdiv.values["q"], expected_min);
    assert_eq!(mdiv.values["r"], expected_zero);

    // 2. 129-bit signed addition overflow VC (`sign_extend 1` on 128-bit operands).
    let max_i128 = "#x7fffffffffffffffffffffffffffffff";
    let vc_129_unsat = format!(
        "(set-logic QF_BV)
         (declare-const lhs (_ BitVec 128))
         (declare-const rhs (_ BitVec 128))
         (assert (bvsge lhs {zero_128}))
         (assert (bvsle lhs (_ bv100 128)))
         (assert (bvsge rhs {zero_128}))
         (assert (bvsle rhs (_ bv200 128)))
         (assert (bvsgt (bvadd ((_ sign_extend 1) lhs) ((_ sign_extend 1) rhs)) ((_ sign_extend 1) {max_i128})))
         (check-sat)"
    );
    assert_eq!(solve(&vc_129_unsat), Result::Unsat);

    let vc_129_sat = format!(
        "(set-logic QF_BV)
         (declare-const lhs (_ BitVec 128))
         (declare-const rhs (_ BitVec 128))
         (assert (= lhs {max_i128}))
         (assert (= rhs (_ bv1 128)))
         (assert (bvsgt (bvadd ((_ sign_extend 1) lhs) ((_ sign_extend 1) rhs)) ((_ sign_extend 1) {max_i128})))
         (check-sat)"
    );
    assert!(matches!(solve(&vc_129_sat), Result::Sat(_)));

    // 3. 256-bit unsigned multiplication overflow VC (`zero_extend 128` + `bvmul`).
    let max_u128 = "#xffffffffffffffffffffffffffffffff";
    let vc_256_unsat = format!(
        "(set-logic QF_BV)
         (declare-const lhs (_ BitVec 128))
         (declare-const rhs (_ BitVec 128))
         (assert (bvule lhs #x0000000000000000ffffffffffffffff))
         (assert (bvule rhs #x0000000000000000ffffffffffffffff))
         (assert (bvugt (bvmul ((_ zero_extend 128) lhs) ((_ zero_extend 128) rhs)) ((_ zero_extend 128) {max_u128})))
         (check-sat)"
    );
    assert_eq!(solve(&vc_256_unsat), Result::Unsat);

    let vc_256_sat = format!(
        "(set-logic QF_BV)
         (declare-const lhs (_ BitVec 128))
         (declare-const rhs (_ BitVec 128))
         (assert (= lhs {max_u128}))
         (assert (= rhs (_ bv2 128)))
         (assert (bvugt (bvmul ((_ zero_extend 128) lhs) ((_ zero_extend 128) rhs)) ((_ zero_extend 128) {max_u128})))
         (check-sat)"
    );
    assert!(matches!(solve(&vc_256_sat), Result::Sat(_)));

    // 4. Standard QF_BV operators: `bvsmod`, `bvnand`, `bvnor`, `bvxnor`, `bvcomp`, `repeat`, `rotate_left`, `rotate_right`.
    let extra_ops = "(set-logic QF_BV)
        (declare-const x (_ BitVec 4))
        (assert (= x #b1101)) ; -3 in 4-bit two's complement
        (assert (= (bvsmod x #b0101) #b0010)) ; (-3) smod 5 == +2
        (assert (= (bvnand #b1100 #b1010) #b0111))
        (assert (= (bvnor #b1100 #b1010) #b0001))
        (assert (= (bvxnor #b1100 #b1010) #b1001))
        (assert (= (bvcomp x #b1101) #b1))
        (assert (= (bvcomp x #b0000) #b0))
        (assert (= ((_ repeat 2) #b1010) #b10101010))
        (assert (= ((_ rotate_left 1) #b1100) #b1001))
        (assert (= ((_ rotate_right 1) #b1100) #b0110))
        (check-sat)";
    let Result::Sat(mops) = solve(extra_ops) else {
        panic!("expected Sat for standard QF_BV operators");
    };
    assert_eq!(mops.values["x"], "#b1101");
}

#[test]
fn quoted_semicolon_symbols_and_expired_deadlines_behave_cleanly() {
    let quoted_script = "; top-level comment with ; extra semicolons
        (set-logic QF_LIA)
        (set-info :note \"string;literal;with;semicolons\")
        (declare-const |a;b| Int)
        (declare-const |c;d| Bool)
        (assert (and |c;d| (= (+ |a;b| 1) 43))) ; trailing comment
        (check-sat)";
    let Result::Sat(m) = solve(quoted_script) else {
        panic!("expected Sat for quoted symbol |a;b| containing `;`");
    };
    assert_eq!(m.values["a;b"], "42");
    assert_eq!(m.values["c;d"], "true");

    let expired = Instant::now()
        .checked_sub(Duration::from_millis(1))
        .unwrap_or_else(Instant::now);

    for script in [
        "(set-logic QF_BOOL) (declare-const p Bool) (assert p) (check-sat)",
        "(set-logic QF_BV) (declare-const x (_ BitVec 8)) (assert (= x #x2a)) (check-sat)",
        "(set-logic QF_LIA) (declare-const x Int) (assert (= x 7)) (check-sat)",
        "(set-logic QF_UF) (declare-sort U 0) (declare-const a U) (assert (= a a)) (check-sat)",
    ] {
        assert_eq!(
            solve_with_deadline(script, Limits::default(), Some(expired)),
            Result::Unknown,
            "expired deadline must return Unknown for: {script}"
        );
    }

    let mut cnf = CnfSolver::new(2);
    cnf.add_clause(vec![1, 2]);
    let mut fuel = 100;
    assert_eq!(
        cnf.solve_with_deadline(&mut fuel, Some(expired)),
        CdclResult::Unknown
    );

    let vars = vec!["x".into()];
    let cs = vec![le(1, -5, &[("x", 1)])];
    assert_eq!(
        solve_lia_conjunction_with_deadline(&vars, &cs, 100, Some(expired)),
        LiaSolveResult::Unknown
    );
}

#[test]
fn solve_handles_signed_bv_div_shift_and_lia_ite() {
    assert_eq!(
        solve("(set-logic QF_BV) (assert (= (bvsdiv #b1000 #b1111) #b1000)) (check-sat)"),
        Result::Sat(Default::default())
    );
    assert_eq!(
        solve("(set-logic QF_BV) (assert (= (bvudiv #b1010 #b0000) #b1111)) (check-sat)"),
        Result::Sat(Default::default())
    );
    assert_eq!(
        solve("(set-logic QF_BV) (assert (= (bvshl #b0011 #b0001) #b0110)) (check-sat)"),
        Result::Sat(Default::default())
    );
    assert_eq!(
        solve("(set-logic QF_BV) (assert (bvslt #b1111 #b0001)) (check-sat)"),
        Result::Sat(Default::default())
    );
    let lia = "(set-logic QF_LIA) (declare-const p Bool) (declare-const x Int) \
        (assert (= x (ite p 4 1))) (assert p) (assert (= x 4)) (check-sat)";
    let Result::Sat(m) = solve(lia) else {
        panic!("ite query should be Sat with concrete model");
    };
    assert_eq!(m.values["x"], "4");
    assert_eq!(m.values["p"], "true");

    assert_eq!(
        solve("(set-logic QF_LIA) (declare-const x Int) (assert (or (= x 1) (= x 2))) (assert (= x 3)) (check-sat)"),
        Result::Unsat
    );
    assert_eq!(
        solve("(set-logic QF_LIA) (declare-const x Int) (assert (not (= x 0))) (assert (= x 0)) (check-sat)"),
        Result::Unsat
    );
    match solve("(set-logic QF_LIA) (declare-const x Int) (assert (not (= x 0))) (check-sat)") {
        Result::Sat(_) => {}
        other => panic!("negated equality should be sat, got {other:?}"),
    }
}

#[test]
fn fail_closed_malformed_and_adversarial_smt_corpus_never_panics() {
    // Must fail closed (`Result::Unknown`) with zero panics on malformed, ill-sorted,
    // over-width, or adversarial inputs.
    let must_be_unknown = [
        "(set-logic QF_LIA) (declare-const |unterminated Int) (check-sat)",
        "(set-logic QF_LIA) (declare-const |back\\slash| Int) (check-sat)",
        "(set-logic QF_BV) (declare-const x (_ BitVec 0)) (check-sat)",
        "(set-logic QF_BV) (declare-const x (_ BitVec 257)) (check-sat)",
        "(set-logic QF_BV) (declare-const x (_ BitVec 128)) (assert (= ((_ repeat 3) x) x)) (check-sat)",
        "(set-logic QF_BV) (assert (= ((_ repeat 0) #b1) #b1)) (check-sat)",
        "(set-logic QF_LIA) (assert (let ((x 1)) (and x true))) (check-sat)",
        "(set-logic QF_LIA) (assert (let ((x 1) (x 2)) (= x 1))) (check-sat)",
    ];
    for bad in must_be_unknown {
        assert_eq!(solve(bad), Result::Unknown, "must fail closed on: {bad}");
    }

    // Cross-sort lexical shadowing: Bool `let` binding shadowing a BitVec global must work cleanly.
    let cross_shadow = "(set-logic QF_BV)
        (declare-const x (_ BitVec 8))
        (assert (= x #x2a))
        (assert (let ((x true)) x))
        (check-sat)";
    let Result::Sat(m) = solve(cross_shadow) else {
        panic!("expected Sat for cross-sort lexical let shadowing");
    };
    assert_eq!(m.values["x"], "#b00101010");
}

#[test]
fn qfbv_fast_path_proves_64bit_three_term_conservation_and_preserves_sat_soundness() {
    // 1. 64-bit 3-term unsigned modular sum `(a + (r - t)) + t <= MAX` under
    //    `r >= t`, `a <= MAX - (r - t)`, `a <= MAX - r`: must prove UNSAT rapidly
    //    via the QF_BV -> QF_LIA linear abstraction without bit-blasting blowup.
    let unsat_3term = "(set-logic QF_BV)
        (declare-const a (_ BitVec 64))
        (declare-const r (_ BitVec 64))
        (declare-const t (_ BitVec 64))
        (declare-const ref (_ BitVec 64))
        (declare-const a1 (_ BitVec 64))
        (assert (not (bvult r t)))
        (assert (= ref (bvsub r t)))
        (assert (not (bvugt a (bvsub (_ bv18446744073709551615 64) ref))))
        (assert (not (bvugt a (bvsub (_ bv18446744073709551615 64) r))))
        (assert (= a1 (bvadd a ref)))
        (assert (bvult (bvadd a1 t) a1))
        (check-sat)";
    assert_eq!(solve(unsat_3term), Result::Unsat);

    // 2. Without `a <= MAX - r`, `(a + (r - t)) + t` CAN overflow `u64` (e.g.
    //    `a = MAX - (r - t)`, `t = 1`). Fast-path MUST NOT falsely return Unsat.
    let sat_3term = "(set-logic QF_BV)
        (declare-const a (_ BitVec 64))
        (declare-const r (_ BitVec 64))
        (declare-const t (_ BitVec 64))
        (declare-const ref (_ BitVec 64))
        (declare-const a1 (_ BitVec 64))
        (assert (not (bvult r t)))
        (assert (= ref (bvsub r t)))
        (assert (not (bvugt a (bvsub (_ bv18446744073709551615 64) ref))))
        (assert (= a1 (bvadd a ref)))
        (assert (bvult (bvadd a1 t) a1))
        (check-sat)";
    assert!(matches!(solve(sat_3term), Result::Sat(_)));

    // 3. Carry-bit CSE with wide non-linear subterms: guard `x <= MAX - (p * q)`
    //    proves `x + (p * q)` does not overflow in milliseconds via congruence abstraction.
    let unsat_nonlin_guard = "(set-logic QF_BV)
        (declare-const x (_ BitVec 64))
        (declare-const p (_ BitVec 64))
        (declare-const q (_ BitVec 64))
        (declare-const prod (_ BitVec 64))
        (assert (= prod (bvmul p q)))
        (assert (not (bvugt x (bvsub (_ bv18446744073709551615 64) prod))))
        (assert (bvult (bvadd x prod) x))
        (check-sat)";
    assert_eq!(solve(unsat_nonlin_guard), Result::Unsat);

    // 4. Signed 32-bit QF_BV -> QF_LIA soundness: both Unsat and Sat cases.
    let signed_unsat = "(set-logic QF_BV)
        (declare-const x (_ BitVec 32))
        (declare-const y (_ BitVec 32))
        (assert (bvsge x (_ bv0 32)))
        (assert (bvsle x (_ bv1000 32)))
        (assert (bvsge y (_ bv0 32)))
        (assert (bvsle y (_ bv2000 32)))
        (assert (bvslt (bvadd x y) (_ bv0 32)))
        (check-sat)";
    assert_eq!(solve(signed_unsat), Result::Unsat);

    let signed_sat = "(set-logic QF_BV)
        (declare-const x (_ BitVec 32))
        (declare-const y (_ BitVec 32))
        (assert (= x #x7fffffff))
        (assert (= y (_ bv1 32)))
        (assert (bvslt (bvadd x y) (_ bv0 32)))
        (check-sat)";
    assert!(matches!(solve(signed_sat), Result::Sat(_)));

    // 5. DPLL(T) relevancy filtering over dead implications: both SAT model validation
    //    and UNSAT core extraction remain exact.
    let mut dead_imp =
        String::from("(set-logic QF_LIA)\n(declare-const live Bool)\n(declare-const x Int)\n");
    for i in 0..32 {
        dead_imp.push_str(&format!(
            "(declare-const g{i} Bool)\n(declare-const d{i} Int)\n\
             (assert (not g{i}))\n\
             (assert (=> g{i} (and (= d{i} 1) (= d{i} 2))))\n"
        ));
    }
    dead_imp.push_str("(assert live)\n(assert (= x 7))\n(check-sat)");
    let Result::Sat(m_rel) = solve(&dead_imp) else {
        panic!("relevancy-filtered QF_LIA with dead contradictions must be Sat");
    };
    assert_eq!(m_rel.values["x"], "7");
}
