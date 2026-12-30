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

