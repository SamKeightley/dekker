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
