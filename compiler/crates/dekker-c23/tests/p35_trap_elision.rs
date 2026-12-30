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
        }
    }

    // Partial-VC fail-closed sites:
    for (fname, kind) in [
        ("SignedDivOnlyDivByZero", ProvenTrapKind::DivByZero),
        ("SignedDivOnlyOverflow", ProvenTrapKind::ArithOverflow),
        ("SignedRemOnlyDivByZero", ProvenTrapKind::DivByZero),
        ("ShlOnlyShiftBounds", ProvenTrapKind::ShiftBounds),
        ("ShlOnlyOverflow", ProvenTrapKind::ArithOverflow),
    ] {
        let (exprs, _) = collect_fn_nodes(&module, fname);
        for eid in exprs {
            if matches!(module.arena.expr(eid), Expr::Binary { .. }) {
                proven.record_expr_trap(eid, None, None, kind);
            }
        }
    }
    let (_, div_assign_stmts) = collect_fn_nodes(&module, "SignedDivAssignOnlyDivByZero");
    for sid in div_assign_stmts {
        if matches!(
            module.arena.stmt(sid),
            Stmt::Assign {
                op: AssignOp::DivAssign,
                ..
            }
        ) {
            proven.record_stmt_trap(sid, None, None, ProvenTrapKind::DivByZero);
        }
    }

    let c23 = emit_c23_with_options(
        &module,
        &dir,
        &C23EmitOptions {
            proven_ops: Some(proven),
            ..C23EmitOptions::default()
        },
    );

    let u_body = extract_c_fn_body(&c23, "dk_ProvenUnsigned");
    assert!(u_body.contains("dk_unchecked_add_u"), "{u_body}");
    assert!(u_body.contains("dk_unchecked_sub_u"), "{u_body}");
    assert!(u_body.contains("dk_unchecked_mul_u"), "{u_body}");
    assert!(u_body.contains("dk_unchecked_div_u"), "{u_body}");
    assert!(u_body.contains("dk_unchecked_rem_u"), "{u_body}");
    assert!(u_body.contains("dk_unchecked_shl_u"), "{u_body}");
    assert!(u_body.contains("dk_unchecked_shr_u"), "{u_body}");
    assert!(u_body.contains("dk_bit_index_unchecked_u"), "{u_body}");
    assert!(u_body.contains("dk_bit_slice_unchecked_u"), "{u_body}");
    assert!(
        !u_body.contains("_trap_"),
        "unexpected trap in ProvenUnsigned:\n{u_body}"
    );
    assert!(!u_body.contains("dk_bit_index_u("), "{u_body}");
    assert!(!u_body.contains("dk_bit_slice_u("), "{u_body}");

    let s_body = extract_c_fn_body(&c23, "dk_ProvenSigned");
    assert!(s_body.contains("dk_unchecked_add_i"), "{s_body}");
    assert!(s_body.contains("dk_unchecked_sub_i"), "{s_body}");
    assert!(s_body.contains("dk_unchecked_mul_i"), "{s_body}");
    assert!(s_body.contains("dk_unchecked_neg_i"), "{s_body}");
    assert!(s_body.contains("dk_unchecked_div_i"), "{s_body}");
    assert!(s_body.contains("dk_unchecked_rem_i"), "{s_body}");
    assert!(s_body.contains("dk_unchecked_shl_i"), "{s_body}");
    assert!(s_body.contains("dk_unchecked_shr_i"), "{s_body}");
    assert!(
        !s_body.contains("_trap_"),
        "unexpected trap in ProvenSigned:\n{s_body}"
    );

    // Fail-closed assertions: partial VCs MUST retain checked traps!
    let partial_div_dbz = extract_c_fn_body(&c23, "dk_SignedDivOnlyDivByZero");
    assert!(
        partial_div_dbz.contains("dk_div_trap_i"),
        "{partial_div_dbz}"
    );
    assert!(
        !partial_div_dbz.contains("dk_unchecked_div_i"),
        "{partial_div_dbz}"
    );

    let partial_div_ovf = extract_c_fn_body(&c23, "dk_SignedDivOnlyOverflow");
    assert!(
        partial_div_ovf.contains("dk_div_trap_i"),
        "{partial_div_ovf}"
    );
    assert!(
        !partial_div_ovf.contains("dk_unchecked_div_i"),
        "{partial_div_ovf}"
    );

    let partial_rem = extract_c_fn_body(&c23, "dk_SignedRemOnlyDivByZero");
    assert!(partial_rem.contains("dk_rem_trap_i"), "{partial_rem}");
    assert!(!partial_rem.contains("dk_unchecked_rem_i"), "{partial_rem}");

    let partial_div_assign = extract_c_fn_body(&c23, "dk_SignedDivAssignOnlyDivByZero");
    assert!(
        partial_div_assign.contains("dk_div_trap_i"),
        "{partial_div_assign}"
    );
    assert!(
        !partial_div_assign.contains("dk_unchecked_div_i"),
        "{partial_div_assign}"
    );

    let partial_shl_bounds = extract_c_fn_body(&c23, "dk_ShlOnlyShiftBounds");
    assert!(
        partial_shl_bounds.contains("dk_shl_trap_u"),
        "{partial_shl_bounds}"
    );
    assert!(
        !partial_shl_bounds.contains("dk_unchecked_shl_u"),
        "{partial_shl_bounds}"
    );

    let partial_shl_ovf = extract_c_fn_body(&c23, "dk_ShlOnlyOverflow");
    assert!(
        partial_shl_ovf.contains("dk_shl_trap_u"),
        "{partial_shl_ovf}"
    );
    assert!(
        !partial_shl_ovf.contains("dk_unchecked_shl_u"),
        "{partial_shl_ovf}"
    );

    let sibling = extract_c_fn_body(&c23, "dk_UnprovenSibling");
    assert!(sibling.contains("dk_add_trap_u"), "{sibling}");
    assert!(sibling.contains("dk_div_trap_u"), "{sibling}");
    assert!(sibling.contains("dk_bit_index_u("), "{sibling}");
    assert!(sibling.contains("dk_bit_slice_u("), "{sibling}");
    assert!(!sibling.contains("dk_unchecked_"), "{sibling}");

    compile_and_run_strict_c11(&c23, "dk_arith_multi_vc");
}

#[test]
fn dk_proven_span_index_slice_set_and_elem_ptr_elision() {
    let src = r#"
namespace P35.SpanElision;

struct Pt {
    u32 X;
    u32 Y;
}

[Monotonic]
region Data[8] {
    u32 Val;
    Pt Pos;
}

u32 ProvenSpanOps(Span<u32> sp, ReadOnlySpan<u32> ro, Span<Pt> pts) {
    sp[0] = 10;
    sp[0] += 5;
    var sub = sp.Slice(0, 2);
    var rsub = ro.Slice(0, 2);
    pts[0].X = 20;
    pts[0].X += 7;
    return sub[0] + rsub[1] + pts[0].X;
}

u32 UnprovenSpanOps(Span<u32> sp, ReadOnlySpan<u32> ro, Span<Pt> pts) {
    sp[0] = 10;
    sp[0] += 5;
    var sub = sp.Slice(0, 2);
    var rsub = ro.Slice(0, 2);
    pts[0].X = 20;
    pts[0].X += 7;
    return sub[0] + rsub[1] + pts[0].X;
}

i32 Main() {
    using var d = Data.Init();
    var a = d.Spawn();
    var b = d.Spawn();
    d[a].Val = 1;
    d[b].Val = 30;
    d[a].Pos = Pt { X = 0, Y = 0 };
    d[b].Pos = Pt { X = 0, Y = 0 };
    var sp = d.ColumnSpan(Val);
    var pts = d.ColumnSpan(Pos);
    u32 r1 = ProvenSpanOps(sp, sp.AsReadOnly(), pts);
    if (r1 != 72) { return 1; }
    u32 r2 = UnprovenSpanOps(sp, sp.AsReadOnly(), pts);
    if (r2 != 72) { return 2; }
    return 0;
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let mut proven = ProvenOps::default();

    let (exprs, stmts) = collect_fn_nodes(&module, "ProvenSpanOps");
    for eid in exprs {
        match module.arena.expr(eid) {
            Expr::BitIndex { .. } | Expr::Call { .. } => {
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::SliceBounds);
            }
            Expr::Binary {
                op: BinaryOp::Add, ..
            } => {
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow);
            }
            _ => {}
        }
    }
    for sid in stmts {
        if let Stmt::Assign { op, .. } = module.arena.stmt(sid) {
            proven.record_stmt_trap(sid, None, None, ProvenTrapKind::SliceBounds);
            if matches!(op, AssignOp::AddAssign) {
                proven.record_stmt_trap(sid, None, None, ProvenTrapKind::ArithOverflow);
            }
        }
    }

    let c23 = emit_c23_with_options(
        &module,
        &dir,
        &C23EmitOptions {
            proven_ops: Some(proven),
            ..C23EmitOptions::default()
        },
    );

    let p_body = extract_c_fn_body(&c23, "dk_ProvenSpanOps");
    assert!(
        p_body.contains("dk_span_set_unchecked_uint32_t"),
        "{p_body}"
    );
    assert!(
        p_body.contains("dk_span_slice_unchecked_uint32_t"),
        "{p_body}"
    );
    assert!(
        p_body.contains("dk_rospan_slice_unchecked_uint32_t"),
        "{p_body}"
    );
    assert!(
        p_body.contains("dk_span_get_unchecked_uint32_t"),
        "{p_body}"
    );
    assert!(
        p_body.contains("dk_rospan_get_unchecked_uint32_t"),
        "{p_body}"
    );
    assert!(p_body.contains("dk_span_elem_ptr_unchecked_Pt"), "{p_body}");
    assert!(
        !p_body.contains("dk_assert("),
        "unexpected dk_assert in ProvenSpanOps:\n{p_body}"
    );
    assert!(!p_body.contains("dk_span_set_uint32_t("), "{p_body}");
    assert!(!p_body.contains("dk_span_get_uint32_t("), "{p_body}");
    assert!(!p_body.contains("dk_rospan_get_uint32_t("), "{p_body}");
    assert!(!p_body.contains("dk_span_slice_uint32_t("), "{p_body}");
    assert!(!p_body.contains("dk_rospan_slice_uint32_t("), "{p_body}");
    assert!(!p_body.contains("dk_span_elem_ptr_Pt("), "{p_body}");
    assert!(!p_body.contains("_trap_"), "{p_body}");

    let u_body = extract_c_fn_body(&c23, "dk_UnprovenSpanOps");
    assert!(u_body.contains("dk_span_set_uint32_t("), "{u_body}");
    assert!(u_body.contains("dk_span_slice_uint32_t("), "{u_body}");
    assert!(u_body.contains("dk_rospan_slice_uint32_t("), "{u_body}");
    assert!(u_body.contains("dk_span_get_uint32_t("), "{u_body}");
    assert!(u_body.contains("dk_rospan_get_uint32_t("), "{u_body}");
    assert!(u_body.contains("dk_span_elem_ptr_Pt("), "{u_body}");
    assert!(u_body.contains("dk_assert("), "{u_body}");

    compile_and_run_strict_c11(&c23, "dk_span_elision");
}

#[test]
fn dk_div_strength_reduction_all_four_plans_and_boundary_values() {
    let src = r#"
namespace P35.DivStrength;

u32 DivPow2U(u32 n) { return n / 8; }
u32 RemPow2U(u32 n) { return n % 8; }
i32 DivNonNegPow2I(i32 n) { return n / 4; }
i32 RemNonNegPow2I(i32 n) { return n % 4; }
i32 DivBranchlessI(i32 n) { return n / 4; }
i32 RemBranchlessI(i32 n) { return n % 4; }
u32 DivMagic3(u32 n) { return n / 3; }
u32 RemMagic3(u32 n) { return n % 3; }
u32 DivMagic10(u32 n) { return n / 10; }
u32 RemMagic10(u32 n) { return n % 10; }
u32 DivMagic7Add(u32 n) { return n / 7; }
u32 RemMagic7Add(u32 n) { return n % 7; }
u32 DivMagic14Add33Bit(u32 n) { return n / 14; }
i32 PartialSignedDivNotReduced(i32 n) { return n / 4; }
u64 Magic32RejectedOnU64(u64 n) { return n / 7; }

i32 CheckU32Val(u32 n) {
    if (DivPow2U(n) != n / 8) { return 1; }
    if (RemPow2U(n) != n % 8) { return 2; }
    if (DivMagic3(n) != n / 3) { return 3; }
    if (RemMagic3(n) != n % 3) { return 4; }
    if (DivMagic10(n) != n / 10) { return 5; }
    if (RemMagic10(n) != n % 10) { return 6; }
    if (DivMagic7Add(n) != n / 7) { return 7; }
    if (RemMagic7Add(n) != n % 7) { return 8; }
    if (DivMagic14Add33Bit(n) != n / 14) { return 9; }
    return 0;
}

i32 CheckI32Val(i32 n) {
    if (DivBranchlessI(n) != n / 4) { return 10; }
    if (RemBranchlessI(n) != n % 4) { return 11; }
    if (n >= 0) {
        if (DivNonNegPow2I(n) != n / 4) { return 12; }
        if (RemNonNegPow2I(n) != n % 4) { return 13; }
    }
    return 0;
}

i32 Main() {
    if (CheckU32Val(0) != 0) { return 1; }
    if (CheckU32Val(1) != 0) { return 2; }
    if (CheckU32Val(2) != 0) { return 3; }
    if (CheckU32Val(3) != 0) { return 4; }
    if (CheckU32Val(6) != 0) { return 5; }
    if (CheckU32Val(7) != 0) { return 6; }
    if (CheckU32Val(8) != 0) { return 7; }
    if (CheckU32Val(9) != 0) { return 8; }
    if (CheckU32Val(10) != 0) { return 9; }
    if (CheckU32Val(13) != 0) { return 10; }
    if (CheckU32Val(14) != 0) { return 11; }
    if (CheckU32Val(15) != 0) { return 12; }
    if (CheckU32Val(1000000) != 0) { return 13; }
    if (CheckU32Val(2147483647) != 0) { return 14; }
    if (CheckU32Val(2147483648) != 0) { return 15; }
    if (CheckU32Val(4294967294) != 0) { return 16; }
    if (CheckU32Val(4294967295) != 0) { return 17; }

    if (CheckI32Val(0) != 0) { return 20; }
    if (CheckI32Val(1) != 0) { return 21; }
    if (CheckI32Val(3) != 0) { return 22; }
    if (CheckI32Val(4) != 0) { return 23; }
    if (CheckI32Val(7) != 0) { return 24; }
    if (CheckI32Val(-1) != 0) { return 25; }
    if (CheckI32Val(-3) != 0) { return 26; }
    if (CheckI32Val(-4) != 0) { return 27; }
    if (CheckI32Val(-7) != 0) { return 28; }
    if (CheckI32Val(2147483647) != 0) { return 29; }
    i32 nearMin = -2147483647;
    i32 min32 = nearMin - 1;
    if (CheckI32Val(min32) != 0) { return 30; }

    if (PartialSignedDivNotReduced(-7) != -1) { return 31; }
    if (Magic32RejectedOnU64(42949672960) != 6135667565) { return 32; }
    return 0;
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let mut proven = ProvenOps::default();

    let attach_div = |proven: &mut ProvenOps,
                      fname: &str,
                      signed: bool,
                      record_overflow: bool,
                      plan: DivStrengthPlan| {
        let (exprs, _) = collect_fn_nodes(&module, fname);
        for eid in exprs {
            if matches!(
                module.arena.expr(eid),
                Expr::Binary {
                    op: BinaryOp::Div | BinaryOp::Rem,
                    ..
                }
            ) {
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::DivByZero);
                if signed && record_overflow {
                    proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow);
                }
                proven.div_plans.insert(eid, plan.clone());
            }
        }
    };

    attach_div(
        &mut proven,
        "DivPow2U",
        false,
        false,
        DivStrengthPlan::UnsignedShift { k: 3 },
    );
    attach_div(
        &mut proven,
        "RemPow2U",
        false,
        false,
        DivStrengthPlan::UnsignedShift { k: 3 },
    );
    attach_div(
        &mut proven,
        "DivNonNegPow2I",
        true,
        true,
        DivStrengthPlan::SignedNonNegShift { k: 2 },
    );
    attach_div(
        &mut proven,
        "RemNonNegPow2I",
        true,
        true,
        DivStrengthPlan::SignedNonNegShift { k: 2 },
    );
    attach_div(
        &mut proven,
        "DivBranchlessI",
        true,
        true,
        DivStrengthPlan::SignedPow2Branchless { k: 2, bits: 32 },
    );
    attach_div(
        &mut proven,
        "RemBranchlessI",
        true,
        true,
        DivStrengthPlan::SignedPow2Branchless { k: 2, bits: 32 },
    );
    let plan3 = DivStrengthPlan::UnsignedMagicMulU32 {
        divisor: 3,
        magic: 0xAAAA_AAAB,
        add_indicator: false,
        post_shift: 1,
    };
    attach_div(&mut proven, "DivMagic3", false, false, plan3.clone());
    attach_div(&mut proven, "RemMagic3", false, false, plan3);

    let plan10 = DivStrengthPlan::UnsignedMagicMulU32 {
        divisor: 10,
        magic: 0xCCCC_CCCD,
        add_indicator: false,
        post_shift: 3,
    };
    attach_div(&mut proven, "DivMagic10", false, false, plan10.clone());
    attach_div(&mut proven, "RemMagic10", false, false, plan10);

    let plan7 = DivStrengthPlan::UnsignedMagicMulU32 {
        divisor: 7,
        magic: 0x2492_4925,
        add_indicator: true,
        post_shift: 3,
    };
    attach_div(&mut proven, "DivMagic7Add", false, false, plan7.clone());
    attach_div(&mut proven, "RemMagic7Add", false, false, plan7);

    // Also verify passing full 33-bit magic (0x1_2492_4925) works identically for add_indicator=true
    attach_div(
        &mut proven,
        "DivMagic14Add33Bit",
        false,
        false,
        DivStrengthPlan::UnsignedMagicMulU32 {
            divisor: 14,
            magic: 0x1_2492_4925,
            add_indicator: true,
            post_shift: 4,
        },
    );

    // Fail-closed: signed div with ONLY DivByZero MUST NOT apply DivStrengthPlan!
    attach_div(
        &mut proven,
        "PartialSignedDivNotReduced",
        true,
        false,
        DivStrengthPlan::SignedPow2Branchless { k: 2, bits: 32 },
    );

    // Fail-closed: UnsignedMagicMulU32 MUST NOT truncate u64!
    attach_div(
        &mut proven,
        "Magic32RejectedOnU64",
        false,
        false,
        DivStrengthPlan::UnsignedMagicMulU32 {
            divisor: 7,
            magic: 0x2492_4925,
            add_indicator: true,
            post_shift: 3,
        },
    );

    let c23 = emit_c23_with_options(
        &module,
        &dir,
        &C23EmitOptions {
            proven_ops: Some(proven),
            ..C23EmitOptions::default()
        },
    );

    assert!(extract_c_fn_body(&c23, "dk_DivPow2U").contains(">> 3u"));
    assert!(extract_c_fn_body(&c23, "dk_RemPow2U").contains("& 7ULL"));
    assert!(extract_c_fn_body(&c23, "dk_DivNonNegPow2I").contains(">> 2u"));
    assert!(extract_c_fn_body(&c23, "dk_RemNonNegPow2I").contains("& 3ULL"));
    assert!(extract_c_fn_body(&c23, "dk_DivBranchlessI").contains("dk_div_pow2_branchless_i"));
    assert!(extract_c_fn_body(&c23, "dk_RemBranchlessI").contains("dk_rem_pow2_branchless_i"));
    assert!(extract_c_fn_body(&c23, "dk_DivMagic3").contains("dk_div_magic_u32"));
    assert!(extract_c_fn_body(&c23, "dk_RemMagic3").contains("dk_rem_magic_u32"));
    assert!(extract_c_fn_body(&c23, "dk_DivMagic10").contains("dk_div_magic_u32"));
    assert!(extract_c_fn_body(&c23, "dk_RemMagic10").contains("dk_rem_magic_u32"));
    assert!(extract_c_fn_body(&c23, "dk_DivMagic7Add").contains("dk_div_magic_add_u32"));
    assert!(extract_c_fn_body(&c23, "dk_RemMagic7Add").contains("dk_rem_magic_add_u32"));
    assert!(extract_c_fn_body(&c23, "dk_DivMagic14Add33Bit").contains("dk_div_magic_add_u32"));

    let partial = extract_c_fn_body(&c23, "dk_PartialSignedDivNotReduced");
    assert!(partial.contains("dk_div_trap_i"), "{partial}");
    assert!(!partial.contains("dk_div_pow2_branchless_i"), "{partial}");

    let u64_body = extract_c_fn_body(&c23, "dk_Magic32RejectedOnU64");
    assert!(u64_body.contains("dk_unchecked_div_u"), "{u64_body}");
    assert!(!u64_body.contains("dk_div_magic_"), "{u64_body}");

    compile_and_run_strict_c11(&c23, "dk_div_strength_all4");
}

#[test]
fn dk_superopt_all_three_rewrites_and_single_eval_of_impure_operands() {
    let src = r#"
namespace P35.Superopt;

[Monotonic]
region Counter[4] {
    u32 Calls;
}

u32 NextVal(ref Counter c, Id<Counter> id, u32 val) {
    c[id].Calls += 1;
    return val;
}

u32 SuperBitOr(u32 a, u32 b) {
    return (a & b) + (a ^ b);
}

u32 SuperWrapAdd(u32 a, u32 b) {
    return (a & b) +% (a | b);
}

u32 SuperFloorAvgU(u32 a, u32 b) {
    return ((a ^ b) >> 1) + (a & b);
}

i32 SuperFloorAvgI(i32 a, i32 b) {
    return ((a ^ b) >> 1) + (a & b);
}

u32 ImpureBitOrSingleEval(ref Counter c, Id<Counter> id) {
    return (NextVal(ref c, id, 240) & NextVal(ref c, id, 15)) + (NextVal(ref c, id, 240) ^ NextVal(ref c, id, 15));
}

u32 ImpureAvgSingleEval(ref Counter c, Id<Counter> id) {
    return ((NextVal(ref c, id, 4294967294) ^ NextVal(ref c, id, 4294967295)) >> 1) + (NextVal(ref c, id, 4294967294) & NextVal(ref c, id, 4294967295));
}

i32 Main() {
    if (SuperBitOr(240, 15) != 255) { return 1; }
    if (SuperBitOr(170, 85) != 255) { return 2; }
    if (SuperWrapAdd(4294967295, 5) != 4) { return 3; }
    if (SuperFloorAvgU(4294967295, 4294967295) != 4294967295) { return 4; }
    if (SuperFloorAvgU(4294967295, 4294967294) != 4294967294) { return 5; }
    if (SuperFloorAvgU(10, 20) != 15) { return 6; }
    if (SuperFloorAvgI(-3, -2) != -3) { return 7; }
    if (SuperFloorAvgI(-1, 0) != -1) { return 8; }
    if (SuperFloorAvgI(2147483647, 2147483647) != 2147483647) { return 9; }

    using var c = Counter.Init();
    var id = c.Spawn();
    c[id].Calls = 0;
    u32 r1 = ImpureBitOrSingleEval(ref c, id);
    if (r1 != 255) { return 10; }
    if (c[id].Calls != 2) { return 11; }

    c[id].Calls = 0;
    u32 r2 = ImpureAvgSingleEval(ref c, id);
    if (r2 != 4294967294) { return 12; }
    if (c[id].Calls != 2) { return 13; }
    return 0;
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let mut proven = ProvenOps::default();

    let first_ret_expr = |fname: &str| -> ExprId {
        let f = module.functions.iter().find(|f| f.name == fname).unwrap();
        let FnBody::Block(stmts) = &f.body else {
            panic!("expected block");
        };
        let Stmt::Return(Some(eid)) = module.arena.stmt(stmts[0]) else {
            panic!("expected return");
        };
        *eid
    };

    // Helper: extract (a, b) from `(a & b) + ...` or `((a ^ b) >> 1) + ...`
    let unwrap_grouped = |mut id: ExprId| -> ExprId {
        while let Expr::Grouped(inner) = module.arena.expr(id) {
            id = *inner;
        }
        id
    };

    // SuperBitOr: (a & b) + (a ^ b)
    let e_or = first_ret_expr("SuperBitOr");
    let Expr::Binary { lhs, .. } = module.arena.expr(e_or) else {
        panic!("expected binary");
    };
    let Expr::Binary { lhs: a, rhs: b, .. } = module.arena.expr(unwrap_grouped(*lhs)) else {
        panic!("expected bitand");
    };
    proven.superopt_rewrites.insert(
        e_or,
        SuperoptRewrite::BitOrFromAndPlusXor { lhs: *a, rhs: *b },
    );

    // SuperWrapAdd: (a & b) +% (a | b)
    let e_wadd = first_ret_expr("SuperWrapAdd");
    let Expr::Binary { lhs, .. } = module.arena.expr(e_wadd) else {
        panic!("expected binary");
    };
    let Expr::Binary { lhs: a, rhs: b, .. } = module.arena.expr(unwrap_grouped(*lhs)) else {
        panic!("expected bitand");
    };
    proven.superopt_rewrites.insert(
        e_wadd,
        SuperoptRewrite::WrapAddFromAndPlusOr { lhs: *a, rhs: *b },
    );

    // SuperFloorAvgU & SuperFloorAvgI: ((a ^ b) >> 1) + (a & b)
    for fname in ["SuperFloorAvgU", "SuperFloorAvgI"] {
        let e_avg = first_ret_expr(fname);
        let Expr::Binary { rhs, .. } = module.arena.expr(e_avg) else {
            panic!("expected binary");
        };
        let Expr::Binary { lhs: a, rhs: b, .. } = module.arena.expr(unwrap_grouped(*rhs)) else {
            panic!("expected bitand");
        };
        proven.superopt_rewrites.insert(
            e_avg,
            SuperoptRewrite::OverflowFreeFloorAvg { lhs: *a, rhs: *b },
        );
    }

    // ImpureBitOrSingleEval
    let e_imp_or = first_ret_expr("ImpureBitOrSingleEval");
    let Expr::Binary { lhs, .. } = module.arena.expr(e_imp_or) else {
        panic!("expected binary");
    };
    let Expr::Binary { lhs: a, rhs: b, .. } = module.arena.expr(unwrap_grouped(*lhs)) else {
        panic!("expected bitand");
    };
    proven.superopt_rewrites.insert(
        e_imp_or,
        SuperoptRewrite::BitOrFromAndPlusXor { lhs: *a, rhs: *b },
    );

    // ImpureAvgSingleEval
    let e_imp_avg = first_ret_expr("ImpureAvgSingleEval");
    let Expr::Binary { rhs, .. } = module.arena.expr(e_imp_avg) else {
        panic!("expected binary");
    };
    let Expr::Binary { lhs: a, rhs: b, .. } = module.arena.expr(unwrap_grouped(*rhs)) else {
        panic!("expected bitand");
    };
    proven.superopt_rewrites.insert(
        e_imp_avg,
        SuperoptRewrite::OverflowFreeFloorAvg { lhs: *a, rhs: *b },
    );

    let c23 = emit_c23_with_options(
        &module,
        &dir,
        &C23EmitOptions {
            proven_ops: Some(proven),
            ..C23EmitOptions::default()
        },
    );

    let bitor_body = extract_c_fn_body(&c23, "dk_SuperBitOr");
    assert!(bitor_body.contains("dk_superopt_bitor_u"), "{bitor_body}");
    assert!(!bitor_body.contains("_trap_"), "{bitor_body}");

    let wadd_body = extract_c_fn_body(&c23, "dk_SuperWrapAdd");
    assert!(wadd_body.contains("dk_superopt_wrap_add_u"), "{wadd_body}");
    assert!(!wadd_body.contains("_trap_"), "{wadd_body}");

    let avgu_body = extract_c_fn_body(&c23, "dk_SuperFloorAvgU");
    assert!(avgu_body.contains("dk_superopt_floor_avg_u"), "{avgu_body}");
    assert!(!avgu_body.contains("_trap_"), "{avgu_body}");

    let avgi_body = extract_c_fn_body(&c23, "dk_SuperFloorAvgI");
    assert!(avgi_body.contains("dk_superopt_floor_avg_i"), "{avgi_body}");
    assert!(!avgi_body.contains("_trap_"), "{avgi_body}");

    let imp_or_body = extract_c_fn_body(&c23, "dk_ImpureBitOrSingleEval");
    assert_eq!(
        imp_or_body.matches("dk_NextVal(").count(),
        2,
        "{imp_or_body}"
    );

    let imp_avg_body = extract_c_fn_body(&c23, "dk_ImpureAvgSingleEval");
    assert_eq!(
        imp_avg_body.matches("dk_NextVal(").count(),
        2,
        "{imp_avg_body}"
    );

    compile_and_run_strict_c11(&c23, "dk_superopt_single_eval");
}

#[test]
fn bck_proven_arith_div_superopt_and_slice_wire_loads_compile_and_run() {
    let src = r#"
@profile(systems)
module p35.bck_elision exports [proven_arith, proven_wire_parse, unproven_wire_parse]

fn proven_arith(a : u32, b : u32, x : i32) -> u32 {
    let sum : u32 := a + b
    let diff : u32 := sum - b
    let q_shift : u32 := diff / 8
    let q_magic : u32 := diff / 7
    let avg : u32 := a + b
    let neg_x : i32 := -x
    let sdiv : i32 := neg_x / 4
    var acc : u32 := q_shift + q_magic + avg
    acc += 1
    if sdiv < 0 {
        return acc
    }
    return 0
}

fn partial_signed_div(x : i32, d : i32) -> i32 {
    return x / d
}

fn proven_wire_parse(buf : Slice[u8], vals : Slice[u32]) -> u64 {
    let b0 : u64 := buf.u8(0)
    let b1 : u64 := buf[1]
    let w16 : u64 := buf.u16_le(2)
    let w32 : u64 := buf.u32_le(4)
    let w64 : u64 := buf.u64_le(8)
    let tail : Slice[u8] := buf.slice(2, 6)
    let mid : Slice[u8] := buf.subslice(4, 8)
    let v0 : u64 := vals[0]
    let v1 : u64 := vals[1]
    let vsub : Slice[u32] := vals.slice(0, 2)
    let vmid : Slice[u32] := vals.subslice(0, 2)
    let t0 : u64 := tail[0]
    let m0 : u64 := mid[0]
    let vs0 : u64 := vsub[0]
    let vm1 : u64 := vmid[1]
    if tail.len == 6 and mid.len == 4 and vsub.len == 2 and vmid.len == 2 {
        return b0 + b1 + w16 + w32 + w64 + t0 + m0 + v0 + v1 + vs0 + vm1
    }
    return 0
}

fn unproven_wire_parse(buf : Slice[u8]) -> u64 {
    let b0 : u64 := buf.u8(0)
    let w16 : u64 := buf.u16_le(2)
    let w32 : u64 := buf.u32_le(4)
    let w64 : u64 := buf.u64_le(8)
    let tail : Slice[u8] := buf.slice(2, 6)
    let mid : Slice[u8] := buf.subslice(4, 8)
    let t0 : u64 := tail[0]
    let m0 : u64 := mid[0]
    if tail.len == 6 and mid.len == 4 {
        return b0 + w16 + w32 + w64 + t0 + m0
    }
    return 0
}

verify p35_bck_runtime {
    check proven_arith(56, 8, 12) == 48
    check partial_signed_div(-20, 4) == -5

    var raw := columnar_new[u8, 16]()
    // b0=1, b1=2, w16=0x0403 (1027), w32=0x08070605 (134678021), w64=0x0000000000000010 (16)
    raw.push(1)
    raw.push(2)
    raw.push(3)
    raw.push(4)
    raw.push(5)
    raw.push(6)
    raw.push(7)
    raw.push(8)
    raw.push(16)
    raw.push(0)
    raw.push(0)
    raw.push(0)
    raw.push(0)
    raw.push(0)
    raw.push(0)
    raw.push(0)

    var nums := columnar_new[u32, 4]()
    nums.push(100)
    nums.push(200)

    let r_proven : u64 := proven_wire_parse(raw.as_slice(), nums.as_slice())
    let r_unproven : u64 := unproven_wire_parse(raw.as_slice())
    // proven adds b1(2) + v0(100) + v1(200) + vs0(100) + vm1(200) = 602 more than unproven
    check r_proven == r_unproven + 602
}
"#;
    let (module, dir) = parse_and_lower_bck(src);
    let mut proven = ProvenOps::default();

    // Mark all traps, div plans, bit bounds, and superopt in `proven_arith`
    let (pa_exprs, pa_stmts) = collect_fn_nodes(&module, "proven_arith");
    let mut avg_init_eid = None;
    for &sid in &pa_stmts {
        if let Stmt::VarDecl { name, init, .. } = module.arena.stmt(sid) {
            if module.arena.text.resolve(*name) == "avg" {
                avg_init_eid = Some(*init);
            }
        }
    }
    for eid in pa_exprs {
        if Some(eid) == avg_init_eid {
            if let Expr::Binary { lhs, rhs, .. } = module.arena.expr(eid) {
                proven.superopt_rewrites.insert(
                    eid,
                    SuperoptRewrite::OverflowFreeFloorAvg {
                        lhs: *lhs,
                        rhs: *rhs,
                    },
                );
                continue;
            }
        }
        match module.arena.expr(eid) {
            Expr::Unary {
                op: UnaryOp::Neg, ..
            } => proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow),
            Expr::BitIndex { .. } | Expr::BitSlice { .. } => {
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::BitBounds);
            }
            Expr::Binary {
                op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul,
                ..
            } => {
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow);
            }
            Expr::Binary {
                op: BinaryOp::Div,
                rhs,
                ..
            } => {
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::DivByZero);
                if let Expr::IntLit(raw) = module.arena.expr(*rhs) {
                    match raw.as_str() {
                        "8" => {
                            proven
                                .div_plans
                                .insert(eid, DivStrengthPlan::UnsignedShift { k: 3 });
                        }
                        "7" => {
                            proven.div_plans.insert(
                                eid,
                                DivStrengthPlan::UnsignedMagicMulU32 {
                                    divisor: 7,
                                    magic: 0x2492_4925,
                                    add_indicator: true,
                                    post_shift: 3,
                                },
                            );
                        }
                        "4" => {
                            proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow);
                            proven.div_plans.insert(
                                eid,
                                DivStrengthPlan::SignedPow2Branchless { k: 2, bits: 32 },
                            );
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    for sid in pa_stmts {
        if matches!(
            module.arena.stmt(sid),
            Stmt::Assign {
                op: AssignOp::AddAssign,
                ..
            }
        ) {
            proven.record_stmt_trap(sid, None, None, ProvenTrapKind::ArithOverflow);
        }
    }

    // Fail-closed partial VC on `partial_signed_div`: ONLY DivByZero (no ArithOverflow)
    let (psd_exprs, _) = collect_fn_nodes(&module, "partial_signed_div");
    for eid in psd_exprs {
        if matches!(
            module.arena.expr(eid),
            Expr::Binary {
                op: BinaryOp::Div,
                ..
            }
        ) {
            proven.record_expr_trap(eid, None, None, ProvenTrapKind::DivByZero);
        }
    }

    // Mark all Slice[u8] / Slice[u32] bounds & addition overflow in `proven_wire_parse`
    let (pw_exprs, _) = collect_fn_nodes(&module, "proven_wire_parse");
    for eid in pw_exprs {
        match module.arena.expr(eid) {
            Expr::Call { .. } | Expr::BitIndex { .. } => {
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::SliceBounds);
            }
            Expr::Binary {
                op: BinaryOp::Add, ..
            } => {
                proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow);
            }
            _ => {}
        }
    }

    let c_code = emit_c23_with_options(
        &module,
        &dir,
        &C23EmitOptions {
            proven_ops: Some(proven),
            ..C23EmitOptions::default()
        },
    );

    let pa_body = extract_c_fn_body(&c_code, "bck_proven_arith");
    assert!(pa_body.contains("dk_unchecked_add_u"), "{pa_body}");
    assert!(pa_body.contains("dk_unchecked_sub_u"), "{pa_body}");
    assert!(pa_body.contains(">> 3u"), "{pa_body}");
    assert!(pa_body.contains("dk_div_magic_add_u32"), "{pa_body}");
    assert!(pa_body.contains("dk_superopt_floor_avg_u"), "{pa_body}");
    assert!(pa_body.contains("dk_unchecked_neg_i"), "{pa_body}");
    assert!(pa_body.contains("dk_div_pow2_branchless_i"), "{pa_body}");
    assert!(
        !pa_body.contains("_trap_"),
        "unexpected trap in bck_proven_arith:\n{pa_body}"
    );

    let psd_body = extract_c_fn_body(&c_code, "bck_partial_signed_div");
    assert!(psd_body.contains("dk_div_trap_i"), "{psd_body}");
    assert!(!psd_body.contains("dk_unchecked_div_i"), "{psd_body}");

    let pw_body = extract_c_fn_body(&c_code, "bck_proven_wire_parse");
    assert!(
        pw_body.contains("dk_bck_slice_u8_get_unchecked("),
        "{pw_body}"
    );
    assert!(
        pw_body.contains("dk_bck_slice_u16_le_unchecked("),
        "{pw_body}"
    );
    assert!(
        pw_body.contains("dk_bck_slice_u32_le_unchecked("),
        "{pw_body}"
    );
    assert!(
        pw_body.contains("dk_bck_slice_u64_le_unchecked("),
        "{pw_body}"
    );
    assert!(pw_body.contains("dk_bck_slice_sub_unchecked("), "{pw_body}");
    assert!(
        pw_body.contains("dk_bck_slice_subslice_unchecked("),
        "{pw_body}"
    );
    assert!(
        pw_body.contains("DkBckSlice_u32_get_unchecked("),
        "{pw_body}"
    );
    assert!(
        pw_body.contains("DkBckSlice_u32_sub_unchecked("),
        "{pw_body}"
    );
    assert!(
        pw_body.contains("DkBckSlice_u32_subslice_unchecked("),
        "{pw_body}"
    );
    assert!(!pw_body.contains("dk_bck_slice_u8_get("), "{pw_body}");
    assert!(!pw_body.contains("dk_bck_slice_u16_le("), "{pw_body}");
    assert!(!pw_body.contains("dk_bck_slice_u32_le("), "{pw_body}");
    assert!(!pw_body.contains("dk_bck_slice_u64_le("), "{pw_body}");
    assert!(!pw_body.contains("dk_bck_slice_sub("), "{pw_body}");
    assert!(!pw_body.contains("dk_bck_slice_subslice("), "{pw_body}");
    assert!(!pw_body.contains("dk_assert("), "{pw_body}");
    assert!(!pw_body.contains("_trap_"), "{pw_body}");

    let uw_body = extract_c_fn_body(&c_code, "bck_unproven_wire_parse");
    assert!(uw_body.contains("dk_bck_slice_u8_get("), "{uw_body}");
    assert!(uw_body.contains("dk_bck_slice_u16_le("), "{uw_body}");
    assert!(uw_body.contains("dk_bck_slice_u32_le("), "{uw_body}");
    assert!(uw_body.contains("dk_bck_slice_u64_le("), "{uw_body}");
    assert!(uw_body.contains("dk_bck_slice_sub("), "{uw_body}");
    assert!(uw_body.contains("dk_bck_slice_subslice("), "{uw_body}");
    assert!(!uw_body.contains("_unchecked"), "{uw_body}");

    compile_and_run_strict_c11(&c_code, "bck_wire_and_arith");
}

#[test]
fn span_keyed_proven_ops_fallback_works_for_dk_and_bck_without_cross_fn_bleed() {
    let dk_src = r#"
namespace P35.SpanKeyed;

u32 SpanProven(u32 a, u32 b) {
    return (a + b) / 7;
}

u32 SpanOther(u32 a, u32 b) {
    return (a + b) / 7;
}

i32 Main() {
    if (SpanProven(20, 1) != 3) { return 1; }
    if (SpanOther(20, 1) != 3) { return 2; }
    return 0;
}
"#;
    let (module, dir) = parse_and_lower_dk(dk_src);
    let mut proven = ProvenOps::default();
    let (exprs, _) = collect_fn_nodes(&module, "SpanProven");
    for eid in exprs {
        let sp = module.arena.expr_span(eid);
        match module.arena.expr(eid) {
            Expr::Binary {
                op: BinaryOp::Add, ..
            } => {
                proven
                    .span_traps
                    .entry(("SpanProven".to_string(), (sp.start, sp.end)))
                    .or_default()
                    .insert(ProvenTrapKind::ArithOverflow);
            }
            Expr::Binary {
                op: BinaryOp::Div, ..
            } => {
                proven
                    .span_traps
                    .entry(("SpanProven".to_string(), (sp.start, sp.end)))
                    .or_default()
                    .insert(ProvenTrapKind::DivByZero);
                proven.span_div_plans.insert(
                    ("SpanProven".to_string(), (sp.start, sp.end)),
                    DivStrengthPlan::UnsignedMagicMulU32 {
                        divisor: 7,
                        magic: 0x2492_4925,
                        add_indicator: true,
                        post_shift: 3,
                    },
                );
            }
            _ => {}
        }
    }
    let c23 = emit_c23_with_options(
        &module,
        &dir,
        &C23EmitOptions {
            proven_ops: Some(proven),
            ..C23EmitOptions::default()
        },
    );
    let p_body = extract_c_fn_body(&c23, "dk_SpanProven");
    assert!(p_body.contains("dk_unchecked_add_u"), "{p_body}");
    assert!(p_body.contains("dk_div_magic_add_u32"), "{p_body}");
    assert!(!p_body.contains("_trap_"), "{p_body}");

    let o_body = extract_c_fn_body(&c23, "dk_SpanOther");
    assert!(o_body.contains("dk_add_trap_u"), "{o_body}");
    assert!(o_body.contains("dk_div_trap_u"), "{o_body}");

    compile_and_run_strict_c11(&c23, "dk_span_keyed_fallback");

    // Also verify span-keyed fallback in Clean `.bck` (including `span_traps` + `span_div_plans`
    // and zero cross-function bleed between `span_proven` and `span_other`).
    let bck_src = r#"
@profile(systems)
module p35.bck_span_keyed exports [span_proven, span_other]

fn span_proven(a : u32, b : u32) -> u32 {
    return (a + b) / 7
}

fn span_other(a : u32, b : u32) -> u32 {
    return (a + b) / 7
}

verify p35_bck_span_fallback {
    check span_proven(20, 1) == 3
    check span_other(20, 1) == 3
}
"#;
    let (bck_mod, bck_dir) = parse_and_lower_bck(bck_src);
    let mut bck_proven = ProvenOps::default();
    let (bck_exprs, _) = collect_fn_nodes(&bck_mod, "span_proven");
    for eid in bck_exprs {
        let sp = bck_mod.arena.expr_span(eid);
        match bck_mod.arena.expr(eid) {
            Expr::Binary {
                op: BinaryOp::Add, ..
            } => {
                bck_proven
                    .span_traps
                    .entry(("span_proven".to_string(), (sp.start, sp.end)))
                    .or_default()
                    .insert(ProvenTrapKind::ArithOverflow);
            }
            Expr::Binary {
                op: BinaryOp::Div, ..
            } => {
                bck_proven
                    .span_traps
                    .entry(("span_proven".to_string(), (sp.start, sp.end)))
                    .or_default()
                    .insert(ProvenTrapKind::DivByZero);
                bck_proven.span_div_plans.insert(
                    ("span_proven".to_string(), (sp.start, sp.end)),
                    DivStrengthPlan::UnsignedMagicMulU32 {
                        divisor: 7,
                        magic: 0x2492_4925,
                        add_indicator: true,
                        post_shift: 3,
                    },
                );
            }
            _ => {}
        }
    }
    let bck_c = emit_c23_with_options(
        &bck_mod,
        &bck_dir,
        &C23EmitOptions {
            proven_ops: Some(bck_proven),
            ..C23EmitOptions::default()
        },
    );
    let bp_body = extract_c_fn_body(&bck_c, "bck_span_proven");
    assert!(bp_body.contains("dk_unchecked_add_u"), "{bp_body}");
    assert!(bp_body.contains("dk_div_magic_add_u32"), "{bp_body}");
    assert!(!bp_body.contains("_trap_"), "{bp_body}");

    let bo_body = extract_c_fn_body(&bck_c, "bck_span_other");
    assert!(bo_body.contains("dk_add_trap_u"), "{bo_body}");
    assert!(bo_body.contains("dk_div_trap_u"), "{bo_body}");

    compile_and_run_strict_c11(&bck_c, "bck_span_keyed_fallback");
}

#[test]
fn ubsan_clean_unchecked_helpers_across_narrow_and_wide_signed_unsigned_widths() {
    let src = r#"
namespace P35.WidthUbsan;

i8 NarrowSigned(i8 a, i8 b, i8 sh) {
    i8 s = a + b;
    i8 d = s - b;
    i8 m = d * 2;
    i8 n = -m;
    i8 l = n << sh;
    i8 r = l >> sh;
    i8 q = r / 4;
    i8 rem = r % 4;
    return q + rem;
}

i64 WideSigned(i64 a, i64 sh) {
    i64 l = a << sh;
    i64 r = l >> sh;
    i64 q = r / 4;
    i64 rem = r % 4;
    return q + rem;
}

u8 NarrowUnsigned(u8 a, u8 b) {
    u8 s = a + b;
    u8 q = s / 7;
    u8 rem = s % 7;
    return q + rem;
}

i32 Main() {
    // NarrowSigned(-10, 3, 1): d=-10, m=-20, n=20, l=40, r=20, q=5, rem=0 -> 5
    if (NarrowSigned(-10, 3, 1) != 5) { return 1; }
    // NarrowSigned(11, 2, 1): d=11, m=22, n=-22, l=-44, r=-22, q=-5, rem=-2 -> -7
    if (NarrowSigned(11, 2, 1) != -7) { return 2; }
    // WideSigned(-7, 2): l=-28, r=-7, q=-1, rem=-3 -> -4
    if (WideSigned(-7, 2) != -4) { return 3; }
    // NarrowUnsigned(200, 55): s=255, 255/7=36, 255%7=3 -> 39
    if (NarrowUnsigned(200, 55) != 39) { return 4; }
    return 0;
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let mut proven = ProvenOps::default();

    for fname in ["NarrowSigned", "WideSigned", "NarrowUnsigned"] {
        let (exprs, _) = collect_fn_nodes(&module, fname);
        for eid in exprs {
            match module.arena.expr(eid) {
                Expr::Unary {
                    op: UnaryOp::Neg, ..
                }
                | Expr::Binary {
                    op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul,
                    ..
                } => proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow),
                Expr::Binary {
                    op: BinaryOp::Shl, ..
                } => {
                    proven.record_expr_trap(eid, None, None, ProvenTrapKind::ShiftBounds);
                    proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow);
                }
                Expr::Binary {
                    op: BinaryOp::Shr, ..
                } => proven.record_expr_trap(eid, None, None, ProvenTrapKind::ShiftBounds),
                Expr::Binary {
                    op: BinaryOp::Div | BinaryOp::Rem,
                    ..
                } => {
                    proven.record_expr_trap(eid, None, None, ProvenTrapKind::DivByZero);
                    if fname != "NarrowUnsigned" {
                        proven.record_expr_trap(eid, None, None, ProvenTrapKind::ArithOverflow);
                        let bits = if fname == "NarrowSigned" { 8 } else { 64 };
                        proven
                            .div_plans
                            .insert(eid, DivStrengthPlan::SignedPow2Branchless { k: 2, bits });
                    } else {
                        proven.div_plans.insert(
                            eid,
                            DivStrengthPlan::UnsignedMagicMulU32 {
                                divisor: 7,
                                magic: 0x2492_4925,
                                add_indicator: true,
                                post_shift: 3,
                            },
                        );
                    }
                }
                _ => {}
            }
        }
    }

    let c23 = emit_c23_with_options(
        &module,
        &dir,
        &C23EmitOptions {
            proven_ops: Some(proven),
            ..C23EmitOptions::default()
        },
    );

    for c_fn in ["dk_NarrowSigned", "dk_WideSigned", "dk_NarrowUnsigned"] {
        let body = extract_c_fn_body(&c23, c_fn);
        assert!(
            !body.contains("_trap_"),
            "unexpected trap in {c_fn}:\n{body}"
        );
    }

    compile_and_run_strict_c11(&c23, "ubsan_widths");
}

#[test]
fn dmeta_verified_extern_emits_extern_prototype_in_dk_and_bck() {
    use dekker_dir::dmeta::{decode_dmeta, encode_dmeta};
    use dekker_dir::sha256::sha256;

    // 1. Classic `.dk` library stub decoded from proof-verified vs unverified `.dmeta`
    let dk_lib_src = r#"
[ModulePolicy(Deterministic = true)]
namespace Demo.ExternLib;
pub u32 DoubleIt(u32 x) requires(x < 1000) ensures(result == x + x) {
    return x + x;
}
"#;
    let (dk_mod, dk_dir) = parse_and_lower_dk(dk_lib_src);
    let verified_dk_bytes = encode_dmeta(
        &dk_mod,
        &dk_dir,
        "demo.externlib",
        "0.1.0",
        sha256(b"own"),
        sha256(b"pkg"),
        1,
        true,
        &[],
    );
    let verified_dk_art = decode_dmeta(&verified_dk_bytes).expect("decode verified dk .dmeta");
    let mut diags = DiagnosticBag::new();
    let stub_dk_dir = lower_to_dir(&verified_dk_art.stub_module, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("stub.dk"));
    let c_verified_dk = emit_c23(&verified_dk_art.stub_module, &stub_dk_dir);
    assert!(
        c_verified_dk.contains("extern uint32_t dk_DoubleIt(uint32_t x);"),
        "verified .dmeta stub must emit extern C prototype in Classic .dk:\n{c_verified_dk}"
    );
    assert!(
        c_verified_dk.contains("external proof-verified .dmeta symbol"),
        "verified .dmeta stub comment expected:\n{c_verified_dk}"
    );

    let unverified_dk_bytes = encode_dmeta(
        &dk_mod,
        &dk_dir,
        "demo.externlib",
        "0.1.0",
        sha256(b"own"),
        sha256(b"pkg"),
        1,
        false,
        &[],
    );
    let unverified_dk_art =
        decode_dmeta(&unverified_dk_bytes).expect("decode unverified dk .dmeta");
    let mut diags_u = DiagnosticBag::new();
    let stub_u_dir = lower_to_dir(&unverified_dk_art.stub_module, &mut diags_u);
    assert!(!diags_u.has_errors(), "{}", diags_u.to_human("stub_u.dk"));
    let c_unverified_dk = emit_c23(&unverified_dk_art.stub_module, &stub_u_dir);
    assert!(
        !c_unverified_dk.contains("extern uint32_t dk_DoubleIt("),
        "unverified .dmeta stub must not emit extern prototype:\n{c_unverified_dk}"
    );

    // 2. Clean `.bck` library stub decoded from proof-verified `.dmeta`
    let bck_lib_src = r#"
module demo.bcklib exports [double_it]

fn double_it(x : u32) -> u32 {
    return x + x
}
"#;
    let (bck_mod, bck_dir) = parse_and_lower_bck(bck_lib_src);
    let verified_bck_bytes = encode_dmeta(
        &bck_mod,
        &bck_dir,
        "demo.bcklib",
        "0.1.0",
        sha256(b"own"),
        sha256(b"pkg"),
        1,
        true,
        &[],
    );
    let verified_bck_art = decode_dmeta(&verified_bck_bytes).expect("decode verified bck .dmeta");
    let mut diags_b = DiagnosticBag::new();
    let stub_bck_dir = lower_to_dir(&verified_bck_art.stub_module, &mut diags_b);
    assert!(!diags_b.has_errors(), "{}", diags_b.to_human("stub.bck"));
    let c_verified_bck = emit_c23(&verified_bck_art.stub_module, &stub_bck_dir);
    assert!(
        c_verified_bck.contains("extern uint32_t ")
            && c_verified_bck.contains("double_it(uint32_t x);"),
        "verified .dmeta stub must emit extern C prototype in Clean .bck:\n{c_verified_bck}"
    );
    assert!(
        c_verified_bck.contains("external proof-verified .dmeta symbol"),
        "verified .dmeta stub comment expected in Clean .bck:\n{c_verified_bck}"
    );
}

#[test]
fn bck_verify_check_equivalence_compiles_and_runs_strict_c11() {
    let src = r#"
module p35.bck_equiv_emit exports [ref_mul2, opt_mul2]

fn ref_mul2(x : u32) -> u32 {
    return x + x
}

fn opt_mul2(x : u32) -> u32 {
    return x * 2
}

verify equiv_check_suite {
    check equivalence(ref_mul2, opt_mul2)
    check ref_mul2(21) == opt_mul2(21)
}
"#;
    let (module, dir) = parse_and_lower_bck(src);
    let c23 = emit_c23(&module, &dir);
    assert!(
        c23.contains(
            "/* check equivalence(ref_mul2, opt_mul2) verified statically by dekker-smt */"
        ),
        "expected compile-time comment for check equivalence in .bck C23:\n{c23}"
    );
    assert!(
        !c23.contains("dk_assert((bool)(equivalence("),
        "must not emit uncompilable runtime equivalence(...) call:\n{c23}"
    );
    compile_and_run_strict_c11(&c23, "bck_verify_check_equivalence");
}
