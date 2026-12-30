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

