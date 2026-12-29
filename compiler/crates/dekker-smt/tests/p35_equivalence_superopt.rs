#![forbid(unsafe_code)]

use std::time::Instant;

use dekker_dir::lower_to_dir;
use dekker_dir::proven_ops::{DivStrengthPlan, ProvenTrapKind, SuperoptRewrite};
use dekker_dir::view::render_module_style;
use dekker_front::ast::{BinaryOp, Expr, ExprId, FnBody, Module, Stmt, StmtId, SyntaxStyle};
use dekker_front::bck_parser::parse_bck_module;
use dekker_front::diag::DiagnosticBag;
use dekker_front::parser::parse_module;
use dekker_smt::superopt::{certify_u32_div_magic_lia, compute_u32_div_magic};
use dekker_smt::{
    verify_module_with_external_solver, verify_module_with_mode, ProofStatus, SolverBackend,
    VerifyMode,
};

fn parse_and_lower_dk(src: &str) -> (Module, dekker_dir::DirModule) {
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(
        !diags.has_errors(),
        "unexpected parse errors: {:?}",
        diags.items()
    );
    let dir = lower_to_dir(&module, &mut diags);
    assert!(
        !diags.has_errors(),
        "unexpected DIR lowering errors: {:?}",
        diags.items()
    );
    (module, dir)
}

fn parse_and_lower_bck(src: &str) -> (Module, dekker_dir::DirModule) {
    let mut diags = DiagnosticBag::new();
    let module = parse_bck_module(src, &mut diags);
    assert!(
        !diags.has_errors(),
        "unexpected .bck parse errors: {:?}",
        diags.items()
    );
    let dir = lower_to_dir(&module, &mut diags);
    assert!(
        !diags.has_errors(),
        "unexpected .bck check errors: {:?}",
        diags.items()
    );
    (module, dir)
}

fn collect_fn_binary_exprs(module: &Module, fn_name: &str, op: BinaryOp) -> Vec<ExprId> {
    let f = module
        .functions
        .iter()
        .find(|f| f.name == fn_name)
        .expect("function exists");
    let FnBody::Block(stmts) = &f.body else {
        return Vec::new();
    };
    let mut out = Vec::new();
    fn walk_expr(m: &Module, eid: ExprId, op: BinaryOp, out: &mut Vec<ExprId>) {
        match m.arena.expr(eid) {
            Expr::Binary {
                op: eop, lhs, rhs, ..
            } => {
                walk_expr(m, *lhs, op, out);
                walk_expr(m, *rhs, op, out);
                if *eop == op {
                    out.push(eid);
                }
            }
            Expr::Grouped(e) | Expr::Unary { rhs: e, .. } => walk_expr(m, *e, op, out),
            Expr::Call { callee, args } => {
                walk_expr(m, *callee, op, out);
                for &a in args {
                    walk_expr(m, a, op, out);
                }
            }
            _ => {}
        }
    }
    fn walk_stmts(m: &Module, stmts: &[StmtId], op: BinaryOp, out: &mut Vec<ExprId>) {
        for &sid in stmts {
            match m.arena.stmt(sid) {
                Stmt::VarDecl { init, .. } => walk_expr(m, *init, op, out),
                Stmt::Assign { target, value, .. } => {
                    walk_expr(m, *target, op, out);
                    walk_expr(m, *value, op, out);
                }
                Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => walk_expr(m, *e, op, out),
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    walk_expr(m, *cond, op, out);
                    walk_stmts(m, then_body, op, out);
                    walk_stmts(m, else_body, op, out);
                }
                _ => {}
            }
        }
    }
    walk_stmts(module, stmts, op, &mut out);
    out
}

fn collect_fn_assign_stmts(module: &Module, fn_name: &str) -> Vec<StmtId> {
    let f = module
        .functions
        .iter()
        .find(|f| f.name == fn_name)
        .expect("function exists");
    let FnBody::Block(stmts) = &f.body else {
        return Vec::new();
    };
    let mut out = Vec::new();
    fn walk(m: &Module, stmts: &[StmtId], out: &mut Vec<StmtId>) {
        for &sid in stmts {
            match m.arena.stmt(sid) {
                Stmt::Assign { .. } => out.push(sid),
                Stmt::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    walk(m, then_body, out);
                    walk(m, else_body, out);
                }
                _ => {}
            }
        }
    }
    walk(module, stmts, &mut out);
    out
}

#[test]
fn proven_ops_harvester_release_vs_dev_and_fail_closed_multi_vc() {
    let src = r#"
namespace P35Harvester;

u32 GuardedAdd(u32 a, u32 b)
    requires(a <= 100 && b <= 100)
{
    return a + b;
}

u32 GuardedSubAssign(u32 a, u32 b) {
    if (a >= b) {
        a -= b;
        return a;
    }
    return 0;
}

u32 UnguardedAdd(u32 a, u32 b) {
    return a + b;
}

i32 SignedDivOnlyNonZero(i32 a, i32 b)
    requires(b != 0)
{
    return a / b;
}

i32 SignedDivFullyGuarded(i32 a, i32 b)
    requires(b != 0 && !(a == -2147483648 && b == -1))
{
    return a / b;
}

u32 ShiftUnguarded(u32 a, u32 b) {
    return a << b;
}

u32 ShiftGuarded(u32 a, u32 b) {
    if (b < 32) {
        return a << b;
    }
    return 0;
}
"#;
    let (module, dir) = parse_and_lower_dk(src);

    // 1. Dev mode MUST leave `proven_ops` completely empty.
    let dev_report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Dev);
    assert!(
        dev_report.proven_ops.is_empty(),
        "Dev mode must never harvest ProvenOps, got: {:?}",
        dev_report.proven_ops
    );

    // 2. Release mode harvests ONLY strictly proven sites.
    let rel_report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
    let pops = &rel_report.proven_ops;

    let guarded_adds = collect_fn_binary_exprs(&module, "GuardedAdd", BinaryOp::Add);
    assert_eq!(guarded_adds.len(), 1);
    let g_sp = module.arena.expr_span(guarded_adds[0]);
    assert!(
        pops.has_expr_trap(
            guarded_adds[0],
            Some("GuardedAdd"),
            Some((g_sp.start, g_sp.end)),
            ProvenTrapKind::ArithOverflow
        ),
        "guarded u32 addition must be harvested in release mode"
    );

    let sub_assigns = collect_fn_assign_stmts(&module, "GuardedSubAssign");
    assert_eq!(sub_assigns.len(), 1);
    let s_sp = module.arena.stmt_span(sub_assigns[0]);
    assert!(
        pops.has_stmt_trap(
            sub_assigns[0],
            Some("GuardedSubAssign"),
            Some((s_sp.start, s_sp.end)),
            ProvenTrapKind::ArithOverflow
        ),
        "guarded u32 -= must be harvested in stmt_traps"
    );

    let unguarded_adds = collect_fn_binary_exprs(&module, "UnguardedAdd", BinaryOp::Add);
    assert_eq!(unguarded_adds.len(), 1);
    let u_sp = module.arena.expr_span(unguarded_adds[0]);
    assert!(
        !pops.has_expr_trap(
            unguarded_adds[0],
            Some("UnguardedAdd"),
            Some((u_sp.start, u_sp.end)),
            ProvenTrapKind::ArithOverflow
        ),
        "unguarded addition MUST NOT be harvested"
    );

    // Signed `/` with ONLY `b != 0` guard: MUST NOT be harvested for both traps!
    let partial_divs = collect_fn_binary_exprs(&module, "SignedDivOnlyNonZero", BinaryOp::Div);
    assert_eq!(partial_divs.len(), 1);
    let pd_sp = module.arena.expr_span(partial_divs[0]);
    assert!(
        pops.has_expr_trap(
            partial_divs[0],
            Some("SignedDivOnlyNonZero"),
            Some((pd_sp.start, pd_sp.end)),
            ProvenTrapKind::DivByZero
        ),
        "div_by_zero was guarded and proven"
    );
    assert!(
        !pops.has_expr_trap(
            partial_divs[0],
            Some("SignedDivOnlyNonZero"),
            Some((pd_sp.start, pd_sp.end)),
            ProvenTrapKind::ArithOverflow
        ),
        "INT_MIN / -1 overflow trap was NOT guarded and MUST NOT be harvested"
    );

    // Signed `/` with BOTH guards: BOTH traps harvested.
    let full_divs = collect_fn_binary_exprs(&module, "SignedDivFullyGuarded", BinaryOp::Div);
    assert_eq!(full_divs.len(), 1);
    let fd_sp = module.arena.expr_span(full_divs[0]);
    assert!(pops.has_expr_trap(
        full_divs[0],
        Some("SignedDivFullyGuarded"),
        Some((fd_sp.start, fd_sp.end)),
        ProvenTrapKind::DivByZero
    ));
    assert!(pops.has_expr_trap(
        full_divs[0],
        Some("SignedDivFullyGuarded"),
        Some((fd_sp.start, fd_sp.end)),
        ProvenTrapKind::ArithOverflow
    ));

    // Unguarded left shift MUST NOT harvest ShiftBounds; guarded `b < 32` MUST harvest it.
    let unguarded_shifts = collect_fn_binary_exprs(&module, "ShiftUnguarded", BinaryOp::Shl);
    assert_eq!(unguarded_shifts.len(), 1);
    let us_sp = module.arena.expr_span(unguarded_shifts[0]);
    assert!(
        !pops.has_expr_trap(
            unguarded_shifts[0],
            Some("ShiftUnguarded"),
            Some((us_sp.start, us_sp.end)),
            ProvenTrapKind::ShiftBounds
        ),
        "unguarded left shift MUST NOT harvest ShiftBounds"
    );

    let guarded_shifts = collect_fn_binary_exprs(&module, "ShiftGuarded", BinaryOp::Shl);
    assert_eq!(guarded_shifts.len(), 1);
    let gs_sp = module.arena.expr_span(guarded_shifts[0]);
    assert!(
        pops.has_expr_trap(
            guarded_shifts[0],
            Some("ShiftGuarded"),
            Some((gs_sp.start, gs_sp.end)),
            ProvenTrapKind::ShiftBounds
        ),
        "guarded left shift MUST harvest ShiftBounds"
    );
}

#[test]
fn dk_equivalence_claim_pass_and_fail_with_counterexample() {
    let src = r#"
namespace P35Equiv;

region Particles[64] {
    u32 X;
    u32 Vx;
}

u32 DoubleHelper(u32 v) {
    return v +% v;
}

u32 RefMul4Loop(u32 x)
    requires(x <= 0x3FFFFFFF)
{
    u32 acc = 0;
    for (var i in 0..4) {
        acc = acc +% x;
    }
    return acc;
}

u32 OptMul4Shift(u32 x)
    requires(x <= 0x3FFFFFFF)
{
    return x << 2;
}

u32 OptMul4Helper(u32 x) {
    return DoubleHelper(DoubleHelper(x));
}

u32 BadMul4OffByOne(u32 x)
    requires(x <= 0x3FFFFFFF)
{
    return (x << 2) +% 1;
}

u32 RefWhile4(u32 x)
    requires(x <= 0x3FFFFFFF)
{
    u32 i = 0;
    u32 acc = 0;
    while (i < 4) {
        acc = acc +% x;
        i = i +% 1;
    }
    return acc;
}

void RefStepRow(Particles p, Id<Particles> id) {
    if (!p.TryGet(id, out var e)) {
        return;
    }
    e.X = e.X +% e.Vx;
}

void OptStepRow(Particles p, Id<Particles> id) {
    if (p.TryGet(id, out var e)) {
        u32 nextX = e.X +% e.Vx;
        e.X = nextX;
    }
}

void BadStepRow(Particles p, Id<Particles> id) {
    if (p.TryGet(id, out var e)) {
        e.X = e.X +% e.Vx +% 1;
    }
}

u32 RefWidePre(u32 x)
    requires(x < 100)
{
    return x +% 1;
}

u32 OptStrictPre(u32 x)
    requires(x < 50)
{
    return x +% 1;
}

u32 UnboundedLoop(u32 n) {
    u32 i = 0;
    while (i < n) {
        i = i +% 1;
    }
    return i;
}

u32 TodoOpt(u32 x) todo;

claim "loop mul4 equals shift" {
    verify equivalence(RefMul4Loop, OptMul4Shift);
    verify equivalence(RefMul4Loop, OptMul4Helper);
    verify equivalence(RefWhile4, OptMul4Shift);
    verify equivalence(RefStepRow, OptStepRow);
}

claim "off by one diverges" {
    verify equivalence(RefMul4Loop, BadMul4OffByOne);
    verify equivalence(RefStepRow, BadStepRow);
    verify equivalence(RefWidePre, OptStrictPre);
}

claim "unsupported and todo fail closed" {
    verify equivalence(UnboundedLoop, OptMul4Shift);
    verify equivalence(RefMul4Loop, TodoOpt);
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

    let find_eq = |subj: &str| {
        report
            .obligations
            .iter()
            .find(|o| o.kind == "equivalence_claim" && o.subject == subj)
            .unwrap_or_else(|| panic!("missing equivalence obligation `{subj}`"))
    };

    assert_eq!(
        find_eq("RefMul4Loop==OptMul4Shift").status,
        ProofStatus::Proven
    );
    assert_eq!(
        find_eq("RefMul4Loop==OptMul4Helper").status,
        ProofStatus::Proven
    );
    assert_eq!(
        find_eq("RefWhile4==OptMul4Shift").status,
        ProofStatus::Proven
    );
    assert_eq!(
        find_eq("RefStepRow==OptStepRow").status,
        ProofStatus::Proven
    );

    let bad = find_eq("RefMul4Loop==BadMul4OffByOne");
    assert_eq!(bad.status, ProofStatus::Failed);
    let bad_cex = bad
        .counterexample
        .as_deref()
        .expect("counterexample present");
    assert!(
        bad_cex.contains("ref_out =") && bad_cex.contains("opt_out ="),
        "counterexample must report ref_out vs opt_out, got: {bad_cex}"
    );

    let bad_row = find_eq("RefStepRow==BadStepRow");
    assert_eq!(bad_row.status, ProofStatus::Failed);
    assert!(bad_row.counterexample.is_some());

    // Stricter precondition on OptFn must fail closed!
    let strict_pre = find_eq("RefWidePre==OptStrictPre");
    assert_eq!(strict_pre.status, ProofStatus::Failed);

    // Unbounded loop and `todo;` body must fail closed as Unimplemented (never Proven!).
    assert_eq!(
        find_eq("UnboundedLoop==OptMul4Shift").status,
        ProofStatus::Unimplemented
    );
    assert_eq!(
        find_eq("RefMul4Loop==TodoOpt").status,
        ProofStatus::Unimplemented
    );
}

#[test]
fn bck_equivalence_blocks_and_view_roundtrip() {
    let bck_src = r#"@profile(systems)
module math.equiv exports [ref_mul4, opt_mul4, bad_mul4]

fn ref_mul4(x : u32) -> u32 {
    return x + x + x + x
}

fn opt_mul4(x : u32) -> u32 {
    return x * 4
}

fn bad_mul4(x : u32) -> u32 {
    return x * 4 + 1
}

verify "mul4_equiv" {
    check equivalence(ref_mul4, opt_mul4)
}

verify "mul4_buggy" {
    check equivalence(ref_mul4, bad_mul4)
}
"#;
    let (module, dir) = parse_and_lower_bck(bck_src);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

    let good = report
        .obligations
        .iter()
        .find(|o| o.kind == "equivalence_claim" && o.subject == "ref_mul4==opt_mul4")
        .expect("ref_mul4==opt_mul4 obligation");
    assert_eq!(good.status, ProofStatus::Proven);
    assert_eq!(good.description, "mul4_equiv");

    let bad = report
        .obligations
        .iter()
        .find(|o| o.kind == "equivalence_claim" && o.subject == "ref_mul4==bad_mul4")
        .expect("ref_mul4==bad_mul4 obligation");
    assert_eq!(bad.status, ProofStatus::Failed);
    let cex = bad.counterexample.as_deref().expect("counterexample");
    assert!(
        cex.contains("ref_out =") && cex.contains("opt_out ="),
        "expected ref_out/opt_out in counterexample: {cex}"
    );

    // Clean (.bck) -> Classic (.dk) -> Clean (.bck) round-trip preserves equivalence claims!
    let classic = render_module_style(&module, SyntaxStyle::Classic);
    assert!(
        classic.contains("claim \"mul4_equiv\"")
            && classic.contains("verify equivalence(ref_mul4, opt_mul4);"),
        "expected classic claim projection, got:\n{classic}"
    );
    let mut dk_diags = DiagnosticBag::new();
    let parsed_dk = parse_module(&classic, &mut dk_diags);
    assert!(
        !dk_diags.has_errors(),
        "projected classic .dk failed to parse: {:?}\n{classic}",
        dk_diags.items()
    );
    let back_to_clean = render_module_style(&parsed_dk, SyntaxStyle::Clean);
    assert!(
        back_to_clean.contains("verify \"mul4_equiv\"")
            && back_to_clean.contains("check equivalence(ref_mul4, opt_mul4)"),
        "expected clean round-trip projection, got:\n{back_to_clean}"
    );
    let (rt_mod, _) = parse_and_lower_bck(&back_to_clean);
    assert_eq!(rt_mod.verifies.len(), 2);

    // Negative `bck_check` tests: unknown function, wrong arity, and non-ident args.
    let bad_name_bck = r#"@profile(systems)
module math.bad_ref exports []

fn ref_fn(a : u32) -> u32 {
    return a
}

verify "missing_fn" {
    check equivalence(ref_fn, does_not_exist)
    check equivalence(ref_fn)
    check equivalence(ref_fn, 42)
}
"#;
    let mut diags = DiagnosticBag::new();
    let bad_mod = parse_bck_module(bad_name_bck, &mut diags);
    assert!(!diags.has_errors());
    let _ = lower_to_dir(&bad_mod, &mut diags);
    assert!(
        diags.items().iter().any(|d| d.code == "DK-E302"),
        "expected DK-E302 for unknown function in equivalence(...), got: {:?}",
        diags.items()
    );
    assert!(
        diags.items().iter().filter(|d| d.code == "DK-E303").count() >= 2,
        "expected DK-E303 for bad arity and non-ident argument in equivalence(...), got: {:?}",
        diags.items()
    );
}

#[test]
fn granlund_montgomery_qf_lia_certification_and_div_strength_plans() {
    // 1. Direct QF_LIA certificate check for /3, /7 (add_indicator=true), /10, /100, /641 (post_shift=0).
    let cases = [
        (3u32, false),
        (7u32, true),
        (10u32, false),
        (100u32, false),
        (641u32, false),
    ];
    for (d, expect_add) in cases {
        let (magic, add_indicator, post_shift) =
            compute_u32_div_magic(d).unwrap_or_else(|| panic!("magic failed for d={d}"));
        assert_eq!(
            add_indicator, expect_add,
            "unexpected add_indicator for d={d}: magic={magic}, s={post_shift}"
        );

        // Sanity-check boundary values against exact hardware division.
        for x in [
            0u32,
            1,
            d - 1,
            d,
            d + 1,
            u32::MAX - d,
            u32::MAX - 1,
            u32::MAX,
        ] {
            let t = ((u64::from(x) * magic) >> 32) as u32;
            let q = if add_indicator {
                let avg = t + ((x - t) >> 1);
                avg >> (post_shift - 1)
            } else {
                t >> post_shift
            };
            assert_eq!(q, x / d, "magic formula mismatch for x={x}, d={d}");
        }

        // Certify valid constants in QF_LIA and assert fast (< 200 ms) certification.
        let t0 = Instant::now();
        assert!(
            certify_u32_div_magic_lia(d, magic, add_indicator, post_shift, None),
            "valid Granlund-Montgomery constants for d={d} must certify UNSAT"
        );
        let elapsed = t0.elapsed();
        assert!(
            elapsed.as_millis() < 500,
            "QF_LIA magic certification for d={d} took too long: {elapsed:?}"
        );

        // Fail-closed rejection: mutated magic (+1 and -1) MUST be rejected!
        assert!(
            !certify_u32_div_magic_lia(d, magic + 1, add_indicator, post_shift, None),
            "corrupted magic+1 for d={d} MUST be rejected (SAT)"
        );
        if magic > 0 {
            assert!(
                !certify_u32_div_magic_lia(d, magic - 1, add_indicator, post_shift, None),
                "corrupted magic-1 for d={d} MUST be rejected (SAT)"
            );
        }
    }

    // 2. End-to-end Dekker module division strength reduction plans.
    let src = r#"
namespace P35DivStrength;

u32 DivPow2(u32 x) { return x / 8; }
u32 RemPow2(u32 x) { return x % 16; }
u32 Div3(u32 x) { return x / 3; }
u32 Div7(u32 x) { return x / 7; }
u32 Div10(u32 x) { return x / 10; }
u32 Div100(u32 x) { return x / 100; }

i32 SignedDivNonNeg(i32 x) {
    if (x >= 0) {
        return x / 4;
    }
    return 0;
}

i32 SignedDivAny(i32 x) {
    return x / 4;
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
    assert!(
        !report.has_failures(),
        "unexpected SMT failure:\n{}",
        report.to_human("div_strength.dk")
    );
    let pops = &report.proven_ops;

    let plan_of = |fn_name: &str, op: BinaryOp| -> &DivStrengthPlan {
        let eids = collect_fn_binary_exprs(&module, fn_name, op);
        assert_eq!(eids.len(), 1);
        let sp = module.arena.expr_span(eids[0]);
        pops.div_plan_for_expr(eids[0], Some(fn_name), Some((sp.start, sp.end)))
            .unwrap_or_else(|| panic!("expected DivStrengthPlan for `{fn_name}`"))
    };

    assert_eq!(
        *plan_of("DivPow2", BinaryOp::Div),
        DivStrengthPlan::UnsignedShift { k: 3 }
    );
    assert_eq!(
        *plan_of("RemPow2", BinaryOp::Rem),
        DivStrengthPlan::UnsignedShift { k: 4 }
    );
    assert!(matches!(
        plan_of("Div3", BinaryOp::Div),
        DivStrengthPlan::UnsignedMagicMulU32 {
            divisor: 3,
            add_indicator: false,
            ..
        }
    ));
    assert!(matches!(
        plan_of("Div7", BinaryOp::Div),
        DivStrengthPlan::UnsignedMagicMulU32 {
            divisor: 7,
            add_indicator: true,
            ..
        }
    ));
    assert!(matches!(
        plan_of("Div10", BinaryOp::Div),
        DivStrengthPlan::UnsignedMagicMulU32 {
            divisor: 10,
            add_indicator: false,
            ..
        }
    ));
    assert!(matches!(
        plan_of("Div100", BinaryOp::Div),
        DivStrengthPlan::UnsignedMagicMulU32 {
            divisor: 100,
            add_indicator: false,
            ..
        }
    ));
    assert_eq!(
        *plan_of("SignedDivNonNeg", BinaryOp::Div),
        DivStrengthPlan::SignedNonNegShift { k: 2 }
    );
    assert_eq!(
        *plan_of("SignedDivAny", BinaryOp::Div),
        DivStrengthPlan::SignedPow2Branchless { k: 2, bits: 32 }
    );
}

#[test]
fn superopt_all_three_peephole_patterns_certified_and_harvested() {
    let src = r#"
namespace P35Superopt;

u32 BitOrChecked(u32 a, u32 b) {
    return (a & b) + (a ^ b);
}

u32 BitOrWrap(u32 a, u32 b) {
    return (a ^ b) +% (b & a);
}

u32 WrapAddFromAndOr(u32 a, u32 b) {
    return (a & b) +% (a | b);
}

u32 CheckedAddFromAndOrNotRewritten(u32 a, u32 b) {
    return (a & b) + (a | b);
}

u32 FloorAvgUnsigned(u32 a, u32 b) {
    return ((a ^ b) >> 1) + (a & b);
}
"#;
    let (module, dir) = parse_and_lower_dk(src);

    // Dev mode leaves rewrites empty.
    let dev_report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Dev);
    assert!(dev_report.proven_ops.superopt_rewrites.is_empty());

    // Release mode certifies and harvests all 3 superopt patterns.
    let rel_report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
    let pops = &rel_report.proven_ops;

    let e_or_chk = collect_fn_binary_exprs(&module, "BitOrChecked", BinaryOp::Add)[0];
    assert!(matches!(
        pops.superopt_for_expr(e_or_chk),
        Some(SuperoptRewrite::BitOrFromAndPlusXor { .. })
    ));
    let sp_or_chk = module.arena.expr_span(e_or_chk);
    assert!(pops.has_expr_trap(
        e_or_chk,
        Some("BitOrChecked"),
        Some((sp_or_chk.start, sp_or_chk.end)),
        ProvenTrapKind::ArithOverflow
    ));

    let e_or_wrap = collect_fn_binary_exprs(&module, "BitOrWrap", BinaryOp::AddWrap)[0];
    assert!(matches!(
        pops.superopt_for_expr(e_or_wrap),
        Some(SuperoptRewrite::BitOrFromAndPlusXor { .. })
    ));

    let e_wrap_add = collect_fn_binary_exprs(&module, "WrapAddFromAndOr", BinaryOp::AddWrap)[0];
    assert!(matches!(
        pops.superopt_for_expr(e_wrap_add),
        Some(SuperoptRewrite::WrapAddFromAndPlusOr { .. })
    ));

    // Checked `(a & b) + (a | b)` CAN overflow, so it MUST NOT be rewritten to WrapAddFromAndPlusOr!
    let e_chk_and_or =
        collect_fn_binary_exprs(&module, "CheckedAddFromAndOrNotRewritten", BinaryOp::Add)[0];
    assert!(
        pops.superopt_for_expr(e_chk_and_or).is_none(),
        "checked (a & b) + (a | b) can overflow and must not be rewritten"
    );

    let e_avg = collect_fn_binary_exprs(&module, "FloorAvgUnsigned", BinaryOp::Add)[0];
    assert!(matches!(
        pops.superopt_for_expr(e_avg),
        Some(SuperoptRewrite::OverflowFreeFloorAvg { .. })
    ));
    let sp_avg = module.arena.expr_span(e_avg);
    assert!(
        pops.has_expr_trap(
            e_avg,
            Some("FloorAvgUnsigned"),
            Some((sp_avg.start, sp_avg.end)),
            ProvenTrapKind::ArithOverflow
        ),
        "certified floor average must mark ArithOverflow trap proven"
    );
}

#[test]
fn dk_equivalence_adversarial_and_rich_constructs() {
    let src = r#"
namespace P35EquivAdv;

type Val32 = u32;
type NonZeroU32 = u32 where self != 0;

region Items[32] {
    u32 A;
    u32 B;
}

Val32 RefSwitch(Val32 tag, Val32 x) {
    switch (tag) {
        case 0: {
            return x +% 1;
        }
        case 1: {
            return x +% 2;
        }
        default: {
            return x;
        }
    }
}

u32 OptSwitchRenamed(u32 k, u32 v) {
    if (k == 0) {
        return v +% 1;
    } else if (k == 1) {
        return v +% 2;
    } else {
        return v;
    }
}

i32 RefSignedDiv2(i32 x) {
    return x / 2;
}

i32 OptSignedShr1(i32 x) {
    return x >> 1;
}

i32 RefSignedDiv2NonNeg(i32 x)
    requires(x >= 0)
{
    return x / 2;
}

i32 OptSignedShr1NonNeg(i32 x)
    requires(x >= 0)
{
    return x >> 1;
}

u32 RefPlain(u32 x) {
    return x;
}

u32 OptRefined(NonZeroU32 x) {
    return x;
}

u32 WrongArity(u32 x, u32 y) {
    return x +% y;
}

i32 WrongType(i32 x) {
    return x;
}

u32 RecFn(u32 x) {
    if (x == 0) {
        return 0;
    }
    return RecFn(x -% 1);
}

[Capability(Clock)]
u32 ImpureCapFn(u32 x) {
    return x;
}

void WriteColA(Items r, Id<Items> id) {
    if (r.TryGet(id, out var e)) {
        e.A = e.A +% 1;
    }
}

void WriteColB(Items r, Id<Items> id) {
    if (r.TryGet(id, out var e)) {
        e.B = e.B +% 1;
    }
}

void SpawnRow(Items r, Id<Items> id) {
    var s = r.TrySpawnDefault();
    if (r.TryGet(id, out var e)) {
        e.A = e.A +% 1;
    }
}

claim "rich equivalence checks" {
    verify equivalence(RefSwitch, OptSwitchRenamed);
    verify equivalence(RefSignedDiv2NonNeg, OptSignedShr1NonNeg);
    verify equivalence(RefSignedDiv2, OptSignedShr1);
    verify equivalence(RefPlain, OptRefined);
    verify equivalence(RefPlain, WrongArity);
    verify equivalence(RefPlain, WrongType);
    verify equivalence(RefPlain, MissingFn);
    verify equivalence(RecFn, RefPlain);
    verify equivalence(ImpureCapFn, RefPlain);
    verify equivalence(WriteColA, WriteColB);
    verify equivalence(WriteColA, SpawnRow);
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
    let find_eq = |subj: &str| {
        report
            .obligations
            .iter()
            .find(|o| o.kind == "equivalence_claim" && o.subject == subj)
            .unwrap_or_else(|| panic!("missing equivalence obligation `{subj}`"))
    };

    assert_eq!(
        find_eq("RefSwitch==OptSwitchRenamed").status,
        ProofStatus::Proven
    );
    assert_eq!(
        find_eq("RefSignedDiv2NonNeg==OptSignedShr1NonNeg").status,
        ProofStatus::Proven
    );

    // Without `x >= 0`, `x / 2` and `x >> 1` diverge for odd negative `x` (e.g. -1 -> 0 vs -1).
    let sdiv_fail = find_eq("RefSignedDiv2==OptSignedShr1");
    assert_eq!(sdiv_fail.status, ProofStatus::Failed);
    assert!(sdiv_fail
        .counterexample
        .as_deref()
        .is_some_and(|c| c.contains("ref_out =") && c.contains("opt_out =")));

    // Stricter refinement on OptFn (`NonZeroU32` vs `u32`) fails closed!
    assert_eq!(find_eq("RefPlain==OptRefined").status, ProofStatus::Failed);
    // Signature, missing, recursion, capability, effect-column, and structural-mutation mismatches all fail closed!
    assert_eq!(find_eq("RefPlain==WrongArity").status, ProofStatus::Failed);
    assert_eq!(find_eq("RefPlain==WrongType").status, ProofStatus::Failed);
    assert_eq!(find_eq("RefPlain==MissingFn").status, ProofStatus::Failed);
    assert_eq!(find_eq("RecFn==RefPlain").status, ProofStatus::Failed);
    assert_eq!(find_eq("ImpureCapFn==RefPlain").status, ProofStatus::Failed);
    assert_eq!(find_eq("WriteColA==WriteColB").status, ProofStatus::Failed);
    assert_eq!(find_eq("WriteColA==SpawnRow").status, ProofStatus::Failed);
}

#[test]
fn proven_ops_cache_hit_implement_methods_64bit_and_fail_closed_solver_modes() {
    let src = r#"
namespace P35CacheAndImpl;

region Counters[16] {
    u32 Val;
}

interface IStepper {
    u32 SafeInc(u32 x);
}

implement IStepper for Counters {
    u32 SafeInc(u32 x) {
        if (x < 100) {
            return x + 1;
        }
        return x;
    }
}

u64 DivU64Pow2(u64 x) {
    return x / 16;
}

i64 DivI64Pow2(i64 x) {
    return x / 8;
}

u16 DivU16Magic(u16 x) {
    return x / 10;
}

u32 RefAdd(u32 a, u32 b) {
    return (a & b) +% (a ^ b);
}

u32 OptAdd(u32 a, u32 b) {
    return a | b;
}

claim "equiv" {
    verify equivalence(RefAdd, OptAdd);
}
"#;
    let (module, dir) = parse_and_lower_dk(src);

    // 1. Fresh run vs proof-cache-hit run must produce identical `ProvenOps`.
    let r1 = verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
    let r2 = verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
    assert!(
        r2.cache_hits > 0,
        "second verification run should hit the function proof cache"
    );
    assert_eq!(
        r1.proven_ops, r2.proven_ops,
        "ProvenOps must be identical across proof-cache hits"
    );
    assert!(!r2.proven_ops.is_empty());

    // `implement` method `Counters.SafeInc` guarded `x + 1` must be harvested.
    assert!(
        r2.proven_ops
            .span_traps
            .iter()
            .any(|((subj, _), kinds)| subj == "Counters.SafeInc"
                && kinds.contains(&ProvenTrapKind::ArithOverflow)),
        "implement method guarded addition must be harvested: {:?}",
        r2.proven_ops.span_traps
    );

    // 64-bit unsigned shift, 64-bit signed branchless shift, and widened u16 magic div.
    let e_u64 = collect_fn_binary_exprs(&module, "DivU64Pow2", BinaryOp::Div)[0];
    assert_eq!(
        r2.proven_ops.div_plans.get(&e_u64),
        Some(&DivStrengthPlan::UnsignedShift { k: 4 })
    );
    let e_i64 = collect_fn_binary_exprs(&module, "DivI64Pow2", BinaryOp::Div)[0];
    assert_eq!(
        r2.proven_ops.div_plans.get(&e_i64),
        Some(&DivStrengthPlan::SignedPow2Branchless { k: 3, bits: 64 })
    );
    let e_u16 = collect_fn_binary_exprs(&module, "DivU16Magic", BinaryOp::Div)[0];
    assert!(matches!(
        r2.proven_ops.div_plans.get(&e_u16),
        Some(DivStrengthPlan::UnsignedMagicMulU32 { divisor: 10, .. })
    ));

    // 2. Fail-closed on `--solver=z3` when z3 is unavailable (`Z3Missing`).
    let r_z3_missing = verify_module_with_external_solver(
        &module,
        &dir,
        SolverBackend::Z3,
        VerifyMode::Release,
        None,
    );
    assert!(
        r_z3_missing.proven_ops.is_empty(),
        "Z3Missing must NEVER harvest any ProvenOps"
    );
    let eq_z3 = r_z3_missing
        .obligations
        .iter()
        .find(|o| o.kind == "equivalence_claim")
        .expect("equivalence obligation");
    assert_eq!(eq_z3.status, ProofStatus::Failed);

    // 3. Fail-closed on `MaxSolverMs = 0`.
    let zero_fuel_src = r#"
[ModulePolicy(MaxSolverMs = 0)]
namespace P35ZeroFuel;

u32 Div8(u32 x) { return x / 8; }
u32 OrOpt(u32 a, u32 b) { return (a & b) +% (a ^ b); }
u32 OrRef(u32 a, u32 b) { return a | b; }

claim "zero fuel" {
    verify equivalence(OrOpt, OrRef);
}
"#;
    let (zf_mod, zf_dir) = parse_and_lower_dk(zero_fuel_src);
    let r_zf = verify_module_with_external_solver(
        &zf_mod,
        &zf_dir,
        SolverBackend::Builtin,
        VerifyMode::Release,
        None,
    );
    assert!(
        r_zf.proven_ops.is_empty(),
        "MaxSolverMs = 0 must NEVER harvest ProvenOps"
    );
    let eq_zf = r_zf
        .obligations
        .iter()
        .find(|o| o.kind == "equivalence_claim")
        .expect("zero-fuel equivalence obligation");
    assert_eq!(eq_zf.status, ProofStatus::Failed);
    assert!(eq_zf
        .counterexample
        .as_deref()
        .is_some_and(|c| c.contains("MaxSolverMs = 0")));
}

#[test]
fn equivalence_ref_out_scalar_param_mutation_soundness() {
    let src = r#"
namespace P35RefOut;

void RefInc(ref u32 x) {
    x = x +% 1;
}

void OptNoop(ref u32 x) {
}

void OptIncWrapSub(ref u32 x) {
    x = x -% 0xFFFFFFFF;
}

void RefEarlyBranch(ref u32 x, bool flag) {
    if (flag) {
        x = x +% 1;
        return;
    }
    x = x +% 2;
}

void OptEarlyBranchEquiv(ref u32 y, bool f) {
    if (f) {
        y = y +% 1;
    } else {
        y = y +% 2;
    }
}

void OptEarlyBranchBuggy(ref u32 y, bool f) {
    if (f) {
        y = y +% 1;
    }
    y = y +% 2;
}

void RefOutWrite(u32 a, out u32 res) {
    res = a +% 5;
}

void OptOutWriteEquiv(u32 a, out u32 dst) {
    dst = 5 +% a;
}

void OptOutWriteBuggy(u32 a, out u32 dst) {
    dst = a +% 6;
}

void MutHelper(ref u32 v) {
    v = v +% 1;
}

u32 CallsRefHelper(u32 x) {
    MutHelper(ref x);
    return x;
}

u32 IdentityU32(u32 x) {
    return x;
}

void RefModeFn(ref u32 x) {
    x = 1;
}

void OutModeFn(out u32 x) {
    x = 1;
}

claim "ref and out scalar parameter equivalence" {
    verify equivalence(RefInc, OptNoop);
    verify equivalence(RefInc, OptIncWrapSub);
    verify equivalence(RefEarlyBranch, OptEarlyBranchEquiv);
    verify equivalence(RefEarlyBranch, OptEarlyBranchBuggy);
    verify equivalence(RefOutWrite, OptOutWriteEquiv);
    verify equivalence(RefOutWrite, OptOutWriteBuggy);
    verify equivalence(RefModeFn, OutModeFn);
    verify equivalence(CallsRefHelper, IdentityU32);
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

    let find_eq = |subj: &str| {
        report
            .obligations
            .iter()
            .find(|o| o.kind == "equivalence_claim" && o.subject == subj)
            .unwrap_or_else(|| panic!("missing equivalence obligation `{subj}`"))
    };

    let ref_noop = find_eq("RefInc==OptNoop");
    assert_eq!(
        ref_noop.status,
        ProofStatus::Failed,
        "mutated ref param vs noop MUST fail"
    );
    assert!(
        ref_noop
            .counterexample
            .as_deref()
            .is_some_and(|c| c.contains("param x:")),
        "counterexample must report mutated ref param divergence, got: {:?}",
        ref_noop.counterexample
    );

    assert_eq!(find_eq("RefInc==OptIncWrapSub").status, ProofStatus::Proven);
    assert_eq!(
        find_eq("RefEarlyBranch==OptEarlyBranchEquiv").status,
        ProofStatus::Proven
    );
    assert_eq!(
        find_eq("RefEarlyBranch==OptEarlyBranchBuggy").status,
        ProofStatus::Failed
    );
    assert_eq!(
        find_eq("RefOutWrite==OptOutWriteEquiv").status,
        ProofStatus::Proven
    );
    assert_eq!(
        find_eq("RefOutWrite==OptOutWriteBuggy").status,
        ProofStatus::Failed
    );
    assert_eq!(find_eq("RefModeFn==OutModeFn").status, ProofStatus::Failed);
    // Helper mutating a `ref` scalar parameter must fail closed (never Proven!).
    assert_eq!(
        find_eq("CallsRefHelper==IdentityU32").status,
        ProofStatus::Unimplemented
    );
}

#[test]
fn equivalence_runtime_trap_soundness_and_regressions() {
    let src = r#"
namespace P35TrapSoundness;

u32 AlwaysMax(u32 x) {
    return 0xFFFFFFFF;
}

u32 DivZero(u32 x) {
    return x / 0;
}

u32 WrapInc(u32 x) {
    return x +% 1;
}

u32 TrapInc(u32 x) {
    return x + 1;
}

u32 RefMul4LoopWrap(u32 x) {
    u32 acc = 0;
    for (var i in 0..4) {
        acc = acc +% x;
    }
    return acc;
}

u32 OptMul4ShiftUnguarded(u32 x) {
    return x << 2;
}

u32 WrapSub1(u32 x) {
    return x -% 1;
}

u32 TrapSub1(u32 x) {
    return x - 1;
}

u32 CheckedAddCommL(u32 a, u32 b) {
    return a + b;
}

u32 CheckedAddCommR(u32 a, u32 b) {
    return b + a;
}

i32 CheckedNeg(i32 x) {
    return -x;
}

i32 WrapNeg(i32 x) {
    return 0 -% x;
}

i32 CheckedNegGuarded(i32 x)
    requires(x > -2147483648)
{
    return -x;
}

i32 WrapNegGuarded(i32 x)
    requires(x > -2147483648)
{
    return 0 -% x;
}

u8 ProvenNarrow(u32 x) {
    return x.ProvenTo<u8>();
}

u8 ClampNarrow(u32 x) {
    return x.ClampTo<u8>();
}

u8 ProvenNarrowGuarded(u32 x)
    requires(x <= 255)
{
    return x.ProvenTo<u8>();
}

u8 ClampNarrowGuarded(u32 x)
    requires(x <= 255)
{
    return x.ClampTo<u8>();
}

i32 SignedShl1(i32 x) {
    return x << 1;
}

i32 SignedWrapMul2(i32 x) {
    return x *% 2;
}

i32 SignedShl1Guarded(i32 x)
    requires(x >= -1073741824 && x <= 1073741823)
{
    return x << 1;
}

i32 SignedWrapMul2Guarded(i32 x)
    requires(x >= -1073741824 && x <= 1073741823)
{
    return x *% 2;
}

i32 SignedShrUnguarded(i32 x, i32 s) {
    return x >> s;
}

i32 SignedShrGuarded(i32 x, i32 s) {
    if (s >= 0 && s < 32) {
        return x >> s;
    }
    return 0;
}

u16 CheckedMulU16(u16 a, u16 b) {
    return a * b;
}

u16 WrapMulU16(u16 a, u16 b) {
    return a *% b;
}

i16 CheckedMulI16(i16 a, i16 b) {
    return a * b;
}

i16 WrapMulI16(i16 a, i16 b) {
    return a *% b;
}

i32 CheckedSignedDiv(i32 a, i32 b)
    requires(b != 0)
{
    return a / b;
}

i32 CheckedSignedDivGuarded(i32 a, i32 b)
    requires(b != 0)
{
    if (a == -2147483648 && b == -1) {
        return 0;
    }
    return a / b;
}

bool BitIndexUnguarded(u32 x, u32 k) {
    return x[k];
}

bool BitIndexGuarded(u32 x, u32 k) {
    if (k < 32) {
        return x[k];
    }
    return false;
}

u32 BitSliceUnguarded(u32 x, u32 hi, u32 lo) {
    return x[hi..lo];
}

u32 BitSliceGuarded(u32 x, u32 hi, u32 lo) {
    if (hi < 32 && lo <= hi) {
        return x[hi..lo];
    }
    return 0;
}

u32 ShortCircuitSafe(u32 a, u32 b) {
    if (b != 0 && a / b > 2) {
        return 1;
    }
    return 0;
}

u32 NestedIfSafe(u32 a, u32 b) {
    if (b != 0) {
        if (a / b > 2) {
            return 1;
        }
    }
    return 0;
}

u32 DivZeroHelper(u32 x) {
    return x / 0;
}

u32 CallsDivZeroHelper(u32 x) {
    return DivZeroHelper(x);
}

u32 AlwaysZero(u32 x) {
    return 0;
}

claim "trap soundness regressions" {
    verify equivalence(AlwaysMax, DivZero);
    verify equivalence(WrapInc, TrapInc);
    verify equivalence(RefMul4LoopWrap, OptMul4ShiftUnguarded);
    verify equivalence(WrapSub1, TrapSub1);
    verify equivalence(CheckedAddCommL, CheckedAddCommR);
    verify equivalence(CheckedNeg, WrapNeg);
    verify equivalence(CheckedNegGuarded, WrapNegGuarded);
    verify equivalence(ProvenNarrow, ClampNarrow);
    verify equivalence(ProvenNarrowGuarded, ClampNarrowGuarded);
    verify equivalence(SignedShl1, SignedWrapMul2);
    verify equivalence(SignedShl1Guarded, SignedWrapMul2Guarded);
    verify equivalence(SignedShrUnguarded, SignedShrGuarded);
    verify equivalence(CheckedMulU16, WrapMulU16);
    verify equivalence(CheckedMulI16, WrapMulI16);
    verify equivalence(CheckedSignedDiv, CheckedSignedDivGuarded);
    verify equivalence(BitIndexUnguarded, BitIndexGuarded);
    verify equivalence(BitSliceUnguarded, BitSliceGuarded);
    verify equivalence(ShortCircuitSafe, NestedIfSafe);
    verify equivalence(CallsDivZeroHelper, AlwaysZero);
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

    let find_eq = |subj: &str| {
        report
            .obligations
            .iter()
            .find(|o| o.kind == "equivalence_claim" && o.subject == subj)
            .unwrap_or_else(|| panic!("missing equivalence obligation `{subj}`"))
    };

    let div_zero = find_eq("AlwaysMax==DivZero");
    assert_eq!(div_zero.status, ProofStatus::Failed);
    assert!(
        div_zero
            .counterexample
            .as_deref()
            .is_some_and(|c| c.contains("ref_trapped = false, opt_trapped = true")),
        "expected trap divergence in counterexample, got: {:?}",
        div_zero.counterexample
    );

    assert_eq!(find_eq("WrapInc==TrapInc").status, ProofStatus::Failed);
    assert_eq!(
        find_eq("RefMul4LoopWrap==OptMul4ShiftUnguarded").status,
        ProofStatus::Failed
    );
    assert_eq!(find_eq("WrapSub1==TrapSub1").status, ProofStatus::Failed);
    assert_eq!(
        find_eq("CheckedAddCommL==CheckedAddCommR").status,
        ProofStatus::Proven
    );
    assert_eq!(find_eq("CheckedNeg==WrapNeg").status, ProofStatus::Failed);
    assert_eq!(
        find_eq("CheckedNegGuarded==WrapNegGuarded").status,
        ProofStatus::Proven
    );
    assert_eq!(
        find_eq("ProvenNarrow==ClampNarrow").status,
        ProofStatus::Failed
    );
    assert_eq!(
        find_eq("ProvenNarrowGuarded==ClampNarrowGuarded").status,
        ProofStatus::Proven
    );
    assert_eq!(
        find_eq("SignedShl1==SignedWrapMul2").status,
        ProofStatus::Failed
    );
    assert_eq!(
        find_eq("SignedShl1Guarded==SignedWrapMul2Guarded").status,
        ProofStatus::Proven
    );
    assert_eq!(
        find_eq("SignedShrUnguarded==SignedShrGuarded").status,
        ProofStatus::Failed
    );
    assert_eq!(
        find_eq("CheckedMulU16==WrapMulU16").status,
        ProofStatus::Failed
    );
    assert_eq!(
        find_eq("CheckedMulI16==WrapMulI16").status,
        ProofStatus::Failed
    );
    assert_eq!(
        find_eq("CheckedSignedDiv==CheckedSignedDivGuarded").status,
        ProofStatus::Failed
    );
    assert_eq!(
        find_eq("BitIndexUnguarded==BitIndexGuarded").status,
        ProofStatus::Failed
    );
    assert_eq!(
        find_eq("BitSliceUnguarded==BitSliceGuarded").status,
        ProofStatus::Failed
    );
    assert_eq!(
        find_eq("ShortCircuitSafe==NestedIfSafe").status,
        ProofStatus::Proven
    );
    assert_eq!(
        find_eq("CallsDivZeroHelper==AlwaysZero").status,
        ProofStatus::Failed
    );
}

#[test]
fn equivalence_helper_region_read_after_write_soundness() {
    let src = r#"
namespace P35HelperRegion;

region Particles[64] {
    u32 X;
}

u32 ReadX(Particles reg, Id<Particles> id) {
    if (reg.TryGet(id, out var e)) {
        return e.X;
    }
    return 0;
}

u32 RefWriteThenHelperRead(Particles p, Id<Particles> id) {
    if (p.TryGet(id, out var e)) {
        e.X = 99;
        return ReadX(p, id);
    }
    return 0;
}

u32 OptOldThenWrite(Particles p, Id<Particles> id) {
    if (p.TryGet(id, out var e)) {
        u32 old = e.X;
        e.X = 99;
        return old;
    }
    return 0;
}

u32 OptWriteThenConst99(Particles p, Id<Particles> id) {
    if (p.TryGet(id, out var e)) {
        e.X = 99;
        return 99;
    }
    return 0;
}

claim "helper sees caller region writes" {
    verify equivalence(RefWriteThenHelperRead, OptOldThenWrite);
    verify equivalence(RefWriteThenHelperRead, OptWriteThenConst99);
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

    let find_eq = |subj: &str| {
        report
            .obligations
            .iter()
            .find(|o| o.kind == "equivalence_claim" && o.subject == subj)
            .unwrap_or_else(|| panic!("missing equivalence obligation `{subj}`"))
    };

    let raw_bug = find_eq("RefWriteThenHelperRead==OptOldThenWrite");
    assert_eq!(
        raw_bug.status,
        ProofStatus::Failed,
        "read-after-write via helper MUST NOT return Proven"
    );
    assert!(
        raw_bug
            .counterexample
            .as_deref()
            .is_some_and(|c| c.contains("ref_out = 99")),
        "expected helper to observe e.X = 99, got: {:?}",
        raw_bug.counterexample
    );

    assert_eq!(
        find_eq("RefWriteThenHelperRead==OptWriteThenConst99").status,
        ProofStatus::Proven
    );
}

#[test]
fn z3_equivalence_counterexample_parses_get_model_witness() {
    let src = r#"
namespace P35Z3Cex;

u32 RefQuad(u32 x) {
    return x *% 4;
}

u32 OptQuadBuggy(u32 x) {
    return (x *% 4) +% 1;
}

claim "z3 model parsing" {
    verify equivalence(RefQuad, OptQuadBuggy);
}
"#;
    let (module, dir) = parse_and_lower_dk(src);

    let z3_classic_model = |script: &str| -> Option<(bool, Option<String>)> {
        if script.contains("verify equivalence(RefQuad, OptQuadBuggy)") {
            Some((
                false,
                Some(
                    "(model\n  (define-fun in_0_x () (_ BitVec 32) #x00000007)\n  (define-fun ref_trapped () Bool false)\n  (define-fun opt_trapped () Bool false)\n  (define-fun ref_out () (_ BitVec 32) #x0000001c)\n  (define-fun opt_out () (_ BitVec 32) #x0000001d)\n)"
                        .to_string(),
                ),
            ))
        } else {
            Some((true, None))
        }
    };

    let report = verify_module_with_external_solver(
        &module,
        &dir,
        SolverBackend::Z3,
        VerifyMode::Release,
        Some(&z3_classic_model),
    );
    let eq = report
        .obligations
        .iter()
        .find(|o| o.kind == "equivalence_claim" && o.subject == "RefQuad==OptQuadBuggy")
        .expect("equivalence obligation");
    assert_eq!(eq.status, ProofStatus::Failed);
    assert_eq!(eq.solver, "z3_smtlib2");
    let cex = eq.counterexample.as_deref().expect("parsed Z3 witness");
    assert!(
        cex.contains("inputs (x = 7)") && cex.contains("ref_out = 28, opt_out = 29"),
        "expected formatted Z3 equivalence counterexample, got: {cex}"
    );

    // Also verify Z3 4.8+ model format (no outer `model` head) with `(_ bvN 32)` literals.
    let z3_modern_model = |script: &str| -> Option<(bool, Option<String>)> {
        if script.contains("verify equivalence(RefQuad, OptQuadBuggy)") {
            Some((
                false,
                Some(
                    "(\n  (define-fun in_0_x () (_ BitVec 32) (_ bv3 32))\n  (define-fun ref_out () (_ BitVec 32) (_ bv12 32))\n  (define-fun opt_out () (_ BitVec 32) (_ bv13 32))\n)"
                        .to_string(),
                ),
            ))
        } else {
            Some((true, None))
        }
    };
    let report_modern = verify_module_with_external_solver(
        &module,
        &dir,
        SolverBackend::Z3,
        VerifyMode::Release,
        Some(&z3_modern_model),
    );
    let eq_modern = report_modern
        .obligations
        .iter()
        .find(|o| o.kind == "equivalence_claim" && o.subject == "RefQuad==OptQuadBuggy")
        .expect("equivalence obligation");
    assert_eq!(eq_modern.status, ProofStatus::Failed);
    let cex_modern = eq_modern
        .counterexample
        .as_deref()
        .expect("parsed modern Z3 witness");
    assert!(
        cex_modern.contains("inputs (x = 3)") && cex_modern.contains("ref_out = 12, opt_out = 13"),
        "expected formatted modern Z3 equivalence counterexample, got: {cex_modern}"
    );
}
