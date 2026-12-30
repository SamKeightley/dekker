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

/// Extracts the full definition body of a C function (`<c_fn_name>(` ... matching `}`).
fn extract_c_fn_body<'a>(c_code: &'a str, c_fn_name: &str) -> &'a str {
    let sig_marker = format!("{c_fn_name}(");
    let mut search_from = 0usize;
    while let Some(rel) = c_code[search_from..].find(&sig_marker) {
        let start = search_from + rel;
        let rest = &c_code[start..];
        let Some(brace_or_semi) = rest.find(['{', ';']) else {
            break;
        };
        if rest.as_bytes()[brace_or_semi] == b';' {
            search_from = start + brace_or_semi + 1;
            continue;
        }
        let mut depth = 0i32;
        for (idx, b) in rest.bytes().enumerate().skip(brace_or_semi) {
            if b == b'{' {
                depth += 1;
            } else if b == b'}' {
                depth -= 1;
                if depth == 0 {
                    return &rest[..=idx];
                }
            }
        }
        break;
    }
    panic!("C function `{c_fn_name}` definition not found in emitted C:\n{c_code}");
}

fn compile_and_run_strict_c11(c_code: &str, tag: &str) {
    let poc_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("poc");
    let tmp_dir = std::env::temp_dir();
    let pid = std::process::id();
    let c_path = tmp_dir.join(format!("dekker_p35_{tag}_{pid}.c"));
    let exe_ext = if cfg!(windows) { ".exe" } else { "" };
    let exe_path = tmp_dir.join(format!("dekker_p35_{tag}_{pid}{exe_ext}"));
    std::fs::write(&c_path, c_code).expect("write temp C file");

    let mut clang_bin = "clang".to_string();
    if cfg!(windows) && Command::new("clang").arg("--version").output().is_err() {
        let llvm_clang = PathBuf::from(r"C:\Program Files\LLVM\bin\clang.exe");
        if llvm_clang.exists() {
            clang_bin = llvm_clang.to_string_lossy().into_owned();
        }
    }

    let mut cmd = Command::new(&clang_bin);
    cmd.args([
        "-std=c11",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Wpedantic",
        "-Wtype-limits",
        "-Werror",
        "-I",
        poc_dir.to_str().unwrap(),
        c_path.to_str().unwrap(),
        "-o",
        exe_path.to_str().unwrap(),
    ]);
    if !cfg!(windows) {
        cmd.args(["-lm", "-lpthread"]);
    }
    let compile_out = cmd
        .output()
        .expect("invoke clang for strict C11 verification");
    if !compile_out.status.success() {
        let _ = std::fs::remove_file(&c_path);
        let _ = std::fs::remove_file(&exe_path);
        panic!(
            "clang strict C11 compile failed ({tag}):\n{}\n--- C ---\n{c_code}",
            String::from_utf8_lossy(&compile_out.stderr)
        );
    }

    let run_out = Command::new(&exe_path)
        .output()
        .expect("execute clang-compiled strict C11 binary");
    let _ = std::fs::remove_file(&exe_path);
    assert!(
        run_out.status.success(),
        "clang binary failed ({tag}):\nstdout:\n{}\nstderr:\n{}\n--- C ---\n{c_code}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );

    // Second clang pass with strict UndefinedBehaviorSanitizer (`-fsanitize=undefined -fno-sanitize-recover=all`)
    let ubsan_exe = tmp_dir.join(format!("dekker_p35_{tag}_{pid}_ubsan{exe_ext}"));
    let mut ubsan_cmd = Command::new(&clang_bin);
    ubsan_cmd.args([
        "-std=c11",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Wpedantic",
        "-Wtype-limits",
        "-Werror",
        "-fsanitize=undefined",
        "-fno-sanitize-recover=all",
        "-I",
        poc_dir.to_str().unwrap(),
        c_path.to_str().unwrap(),
        "-o",
        ubsan_exe.to_str().unwrap(),
    ]);
    if !cfg!(windows) {
        ubsan_cmd.args(["-lm", "-lpthread"]);
    }
    if let Ok(ubsan_compile) = ubsan_cmd.output() {
        if ubsan_compile.status.success() {
            let ubsan_run = Command::new(&ubsan_exe)
                .output()
                .expect("execute UBSan-compiled strict C11 binary");
            let _ = std::fs::remove_file(&ubsan_exe);
            assert!(
                ubsan_run.status.success(),
                "clang UBSan binary failed ({tag}):\nstdout:\n{}\nstderr:\n{}\n--- C ---\n{c_code}",
                String::from_utf8_lossy(&ubsan_run.stdout),
                String::from_utf8_lossy(&ubsan_run.stderr)
            );
        } else {
            let _ = std::fs::remove_file(&ubsan_exe);
        }
    }

    if cfg!(windows) {
        let obj_path = tmp_dir.join(format!("dekker_p35_{tag}_{pid}.obj"));
        let msvc_exe = tmp_dir.join(format!("dekker_p35_{tag}_{pid}_msvc.exe"));
        let mut cl_cmd = Command::new("cl");
        cl_cmd.args([
            "/nologo",
            "/std:c11",
            "/W4",
            "/WX",
            "/experimental:external",
            "/external:W0",
            &format!("/external:I{}", poc_dir.to_str().unwrap()),
            &format!("/I{}", poc_dir.to_str().unwrap()),
            c_path.to_str().unwrap(),
            &format!("/Fo{}", obj_path.to_str().unwrap()),
            &format!("/Fe{}", msvc_exe.to_str().unwrap()),
        ]);
        if let Ok(cl_out) = cl_cmd.output() {
            let _ = std::fs::remove_file(&obj_path);
            if !cl_out.status.success() {
                let _ = std::fs::remove_file(&c_path);
                let _ = std::fs::remove_file(&msvc_exe);
                panic!(
                    "MSVC cl /std:c11 /W4 /WX compile failed ({tag}):\nstdout:\n{}\nstderr:\n{}\n--- C ---\n{c_code}",
                    String::from_utf8_lossy(&cl_out.stdout),
                    String::from_utf8_lossy(&cl_out.stderr)
                );
            }
            let msvc_run = Command::new(&msvc_exe)
                .output()
                .expect("execute MSVC-compiled binary");
            let _ = std::fs::remove_file(&msvc_exe);
            assert!(
                msvc_run.status.success(),
                "MSVC binary failed ({tag}):\nstdout:\n{}\nstderr:\n{}\n--- C ---\n{c_code}",
                String::from_utf8_lossy(&msvc_run.stdout),
                String::from_utf8_lossy(&msvc_run.stderr)
            );
        }
    }

    let _ = std::fs::remove_file(&c_path);
}

#[test]
fn dk_proven_ops_none_is_byte_identical_and_emits_no_unchecked_helpers() {
    let src = r#"
namespace P35.Baseline;

u32 AddChecked(u32 a, u32 b) {
    return a + b;
}

i32 Main() {
    if (AddChecked(2, 3) != 5) { return 1; }
    return 0;
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let c_default = emit_c23(&module, &dir);
    let c_none = emit_c23_with_options(
        &module,
        &dir,
        &C23EmitOptions {
            proven_ops: None,
            ..C23EmitOptions::default()
        },
    );
    assert_eq!(c_default, c_none);
    assert!(!c_default.contains("dk_unchecked_"));
    assert!(c_default.contains("dk_add_trap_u"));
}

#[test]
fn dk_proven_arith_shifts_unary_bits_and_fail_closed_multi_vc() {
    let src = r#"
namespace P35.ArithElision;

u32 ProvenUnsigned(u32 a, u32 b, u32 d, u32 sh) {
    u32 s = a + b;
    u32 sub = s - b;
    u32 prod = sub * 3;
    u32 q = prod / d;
    u32 rem = prod % d;
    u32 sl = q << sh;
    u32 sr = sl >> sh;
    u32 acc = sr;
    acc += rem;
    acc -= 1;
    acc *= 2;
    acc /= d;
    bool bit = acc[0];
    u32 nib = acc[3..0];
    if (bit) { return nib; }
    return nib;
}

i32 ProvenSigned(i32 a, i32 b, i32 d, i32 sh) {
    i32 s = a + b;
    i32 sub = s - b;
    i32 prod = sub * 2;
    i32 neg = -prod;
    i32 q = neg / d;
    i32 rem = neg % d;
    i32 sl = q << sh;
    i32 sr = sl >> sh;
    i32 acc = sr;
    acc += rem;
    acc /= d;
    return acc;
}

i32 SignedDivOnlyDivByZero(i32 a, i32 d) {
    return a / d;
}

i32 SignedDivOnlyOverflow(i32 a, i32 d) {
    return a / d;
}

i32 SignedRemOnlyDivByZero(i32 a, i32 d) {
    return a % d;
}

i32 SignedDivAssignOnlyDivByZero(i32 a, i32 d) {
    i32 acc = a;
    acc /= d;
    return acc;
}

u32 ShlOnlyShiftBounds(u32 a, u32 sh) {
    return a << sh;
}

u32 ShlOnlyOverflow(u32 a, u32 sh) {
    return a << sh;
}

u32 UnprovenSibling(u32 a, u32 b, u32 d) {
    u32 s = a + b;
    u32 q = s / d;
    bool bit = q[0];
    u32 nib = q[3..0];
    if (bit) { return nib; }
    return nib;
}

i32 Main() {
    u32 u = ProvenUnsigned(10, 4, 2, 1);
    if (u != 14) { return 1; }
    i32 s = ProvenSigned(10, 4, 2, 1);
    if (s != -5) { return 2; }
    if (SignedDivOnlyDivByZero(-20, 4) != -5) { return 3; }
    if (SignedDivOnlyOverflow(-20, 4) != -5) { return 4; }
    if (SignedRemOnlyDivByZero(-21, 4) != -1) { return 5; }
    if (SignedDivAssignOnlyDivByZero(-20, 4) != -5) { return 6; }
    if (ShlOnlyShiftBounds(3, 2) != 12) { return 7; }
    if (ShlOnlyOverflow(3, 2) != 12) { return 8; }
    if (UnprovenSibling(10, 4, 2) != 7) { return 9; }
    return 0;
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let mut proven = ProvenOps::default();

    // Record all traps for ProvenUnsigned
    let (u_exprs, u_stmts) = collect_fn_nodes(&module, "ProvenUnsigned");
    for eid in u_exprs {
        match module.arena.expr(eid) {
            Expr::Binary {
                op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul,
                ..
            } => proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow),
            Expr::Binary {
                op: BinaryOp::Div | BinaryOp::Rem,
                ..
            } => proven.record_expr_trap(eid, None, None, ProvenTrapKind::DivByZero),
            Expr::Binary {
                op: BinaryOp::Shl, ..
            } => {
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::ShiftBounds);
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow);
            }
            Expr::Binary {
                op: BinaryOp::Shr, ..
            } => proven.record_expr_trap(eid, None, None, ProvenTrapKind::ShiftBounds),
            Expr::BitIndex { .. } | Expr::BitSlice { .. } => {
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::BitBounds);
            }
            _ => {}
        }
    }
    for sid in u_stmts {
        if let Stmt::Assign { op, .. } = module.arena.stmt(sid) {
            match op {
                AssignOp::AddAssign | AssignOp::SubAssign | AssignOp::MulAssign => {
                    proven.record_stmt_trap(sid, None, None, ProvenTrapKind::ArithOverflow);
                }
                AssignOp::DivAssign => {
                    proven.record_stmt_trap(sid, None, None, ProvenTrapKind::DivByZero);
                }
                AssignOp::Assign => {}
            }
        }
    }

    // Record all required traps for ProvenSigned (BOTH DivByZero + ArithOverflow on /, %, /=,
    // BOTH ShiftBounds + ArithOverflow on <<, ArithOverflow on unary -)
    let (s_exprs, s_stmts) = collect_fn_nodes(&module, "ProvenSigned");
    for eid in s_exprs {
        match module.arena.expr(eid) {
            Expr::Binary {
                op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul,
                ..
            }
            | Expr::Unary {
                op: UnaryOp::Neg, ..
            } => proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow),
            Expr::Binary {
                op: BinaryOp::Div | BinaryOp::Rem,
                ..
            } => {
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::DivByZero);
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow);
            }
            Expr::Binary {
                op: BinaryOp::Shl, ..
            } => {
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::ShiftBounds);
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow);
            }
            Expr::Binary {
                op: BinaryOp::Shr, ..
            } => proven.record_expr_trap(eid, None, None, ProvenTrapKind::ShiftBounds),
            _ => {}
        }
    }
    for sid in s_stmts {
        if let Stmt::Assign { op, .. } = module.arena.stmt(sid) {
            match op {
                AssignOp::AddAssign | AssignOp::SubAssign | AssignOp::MulAssign => {
                    proven.record_stmt_trap(sid, None, None, ProvenTrapKind::ArithOverflow);
                }
                AssignOp::DivAssign => {
                    proven.record_stmt_trap(sid, None, None, ProvenTrapKind::DivByZero);
                    proven.record_stmt_trap(sid, None, None, ProvenTrapKind::ArithOverflow);
                }
                AssignOp::Assign => {}
            }
