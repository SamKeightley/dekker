#![forbid(unsafe_code)]

//! Comprehensive P3.5 (`#16` — `U4`, `U5`, `R036`) codegen tests verifying:
//! - Fail-closed multi-VC trap elision in Classic `.dk` and Clean `.bck`
//! - `Span<T>` / `ReadOnlySpan<T>` and `.bck` `Slice[u8]` / `Slice[T]` unchecked lowering
//! - All 4 `DivStrengthPlan` variants (including `UnsignedMagicMulU32` with both
//!   `add_indicator = false` and `add_indicator = true` on boundary values up to `u32::MAX`)
//! - All 3 `SuperoptRewrite` variants with verified single-evaluation semantics
//! - Span-keyed `ProvenOps` fallback (`span_traps` / `span_div_plans`)
//! - Strict C11 (`clang -std=c11 -O2 -Wall -Wextra -Wpedantic -Wtype-limits -Werror`
//!   and MSVC `cl /std:c11 /W4 /WX`) compilation and runtime execution.

use std::path::PathBuf;
use std::process::Command;

use dekker_c23::{emit_c23, emit_c23_with_options, C23EmitOptions};
use dekker_dir::lower_to_dir;
use dekker_dir::proven_ops::{DivStrengthPlan, ProvenOps, ProvenTrapKind, SuperoptRewrite};
use dekker_front::ast::{
    AssignOp, AstArena, BinaryOp, Expr, ExprId, FnBody, Module, Stmt, StmtId, UnaryOp,
};
use dekker_front::bck_parser::parse_bck_module;
use dekker_front::diag::DiagnosticBag;
use dekker_front::parser::parse_module;

fn parse_and_lower_dk(src: &str) -> (Module, dekker_dir::DirModule) {
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(
        !diags.has_errors(),
        "unexpected .dk parse errors: {}",
        diags.to_human("test.dk")
    );
    let dir = lower_to_dir(&module, &mut diags);
    assert!(
        !diags.has_errors(),
        "unexpected .dk dir errors: {}",
        diags.to_human("test.dk")
    );
    (module, dir)
}

fn parse_and_lower_bck(src: &str) -> (Module, dekker_dir::DirModule) {
    let mut diags = DiagnosticBag::new();
    let module = parse_bck_module(src, &mut diags);
    assert!(
        !diags.has_errors(),
        "unexpected .bck parse errors: {}",
        diags.to_human("test.bck")
    );
    let dir = lower_to_dir(&module, &mut diags);
    assert!(
        !diags.has_errors(),
        "unexpected .bck dir errors: {}",
        diags.to_human("test.bck")
    );
    (module, dir)
}

fn walk_expr(arena: &AstArena, eid: ExprId, out: &mut Vec<ExprId>) {
    out.push(eid);
    match arena.expr(eid) {
        Expr::Grouped(a)
        | Expr::Ref(a)
        | Expr::Move(a)
        | Expr::Try(a)
        | Expr::Unary { rhs: a, .. }
        | Expr::Field { base: a, .. }
        | Expr::OptionalField { base: a, .. }
        | Expr::NumericConversion { receiver: a, .. }
        | Expr::ErrVal(a)
        | Expr::OkVal(Some(a)) => walk_expr(arena, *a, out),
        Expr::Binary { lhs, rhs, .. } => {
            walk_expr(arena, *lhs, out);
            walk_expr(arena, *rhs, out);
        }
        Expr::BitIndex { base, bit } => {
            walk_expr(arena, *base, out);
            walk_expr(arena, *bit, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            walk_expr(arena, *base, out);
            walk_expr(arena, *hi, out);
            walk_expr(arena, *lo, out);
        }
        Expr::Call { callee, args } => {
            walk_expr(arena, *callee, out);
            for &a in args {
                walk_expr(arena, a, out);
            }
        }
        Expr::StructLit { fields, .. } => {
            for (_, fe) in fields {
                walk_expr(arena, *fe, out);
            }
        }
        _ => {}
    }
}

fn walk_stmts(
    arena: &AstArena,
    stmts: &[StmtId],
    exprs: &mut Vec<ExprId>,
    out_stmts: &mut Vec<StmtId>,
) {
    for &sid in stmts {
        out_stmts.push(sid);
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => walk_expr(arena, *init, exprs),
            Stmt::Assign { target, value, .. } => {
                walk_expr(arena, *target, exprs);
                walk_expr(arena, *value, exprs);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => walk_expr(arena, *e, exprs),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                walk_expr(arena, *cond, exprs);
                walk_stmts(arena, then_body, exprs, out_stmts);
                walk_stmts(arena, else_body, exprs, out_stmts);
            }
            Stmt::While { cond, body } => {
                walk_expr(arena, *cond, exprs);
                walk_stmts(arena, body, exprs, out_stmts);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                walk_expr(arena, *start, exprs);
                walk_expr(arena, *end, exprs);
                walk_stmts(arena, body, exprs, out_stmts);
            }
            _ => {}
        }
    }
}

fn collect_fn_nodes(module: &Module, fn_name: &str) -> (Vec<ExprId>, Vec<StmtId>) {
    let func = module
        .functions
        .iter()
        .find(|f| f.name == fn_name)
        .unwrap_or_else(|| panic!("function `{fn_name}` not found"));
    let mut exprs = Vec::new();
    let mut stmts = Vec::new();
    if let FnBody::Block(body) = &func.body {
        walk_stmts(&module.arena, body, &mut exprs, &mut stmts);
    }
    (exprs, stmts)
}

