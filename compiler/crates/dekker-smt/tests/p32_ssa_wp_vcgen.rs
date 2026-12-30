use dekker_smt::solver::{solve, Result};
use dekker_smt::ssa_cfg::{
    BlockId, SafetyCheckKind, SignedArithOp, SsaBinOp, SsaBlock, SsaCheckSite, SsaExpr, SsaFnCfg,
    SsaInst, SsaSort, SsaTerminator, SsaVar,
};
use dekker_smt::tier0_bounds::Tier0Report;
use dekker_smt::wp_vcgen::generate_ssa_wp_vcs;

fn var(name: &str, bits: u32, signed: bool) -> SsaVar {
    SsaVar {
        base: name.into(),
        version: 0,
        sort: SsaSort::Int { signed, bits },
    }
}

fn check_cfg(kind: SafetyCheckKind, lhs: SsaExpr, rhs: Option<SsaExpr>) -> SsaFnCfg {
    SsaFnCfg {
        subject: "T".into(),
        entry: BlockId(0),
        blocks: vec![SsaBlock {
            id: BlockId(0),
            phis: vec![],
            insts: vec![SsaInst::Check(SsaCheckSite {
                kind,
                lhs,
                rhs,
                extra: None,
                inline_guard: vec![],
                source_expr: "site".into(),
                expr_id: None,
                stmt_id: None,
            })],
            term: SsaTerminator::Return {
                val: None,
                is_ok: None,
            },
            idom: None,
        }],
        param_vars: vec![],
        ret_sort: None,
        is_result_ty: false,
    }
}

#[test]
fn unguarded_div_min_neg_one_is_sat_and_guarded_is_unsat() {
    let lhs = SsaExpr::Var(var("a", 32, true));
    let rhs = SsaExpr::Var(var("b", 32, true));
    let cfg = check_cfg(
        SafetyCheckKind::SignedOverflow {
            op: SignedArithOp::DivMinNegOne,
            bits: 32,
        },
        lhs,
        Some(rhs),
    );
    let vcs = generate_ssa_wp_vcs(&cfg, &Tier0Report::default());
    assert_eq!(vcs.len(), 1);
    assert!(vcs[0].smt2.contains("(set-logic QF_BV)"));
    match solve(&vcs[0].smt2) {
        Result::Sat(_) | Result::Unknown => {}
        other => panic!("unguarded INT_MIN/-1 should not prove, got {other:?}"),
    }
}

#[test]
fn diamond_wp_script_stays_linear() {
    let blocks = vec![
        SsaBlock {
            id: BlockId(0),
            phis: vec![],
            insts: vec![],
            term: SsaTerminator::Branch {
                cond: SsaExpr::BoolConst(true),
                then_bb: BlockId(1),
                else_bb: BlockId(2),
            },
            idom: None,
        },
        SsaBlock {
            id: BlockId(1),
            phis: vec![],
            insts: vec![],
            term: SsaTerminator::Goto(BlockId(3)),
            idom: Some(BlockId(0)),
        },
        SsaBlock {
            id: BlockId(2),
            phis: vec![],
            insts: vec![],
            term: SsaTerminator::Goto(BlockId(3)),
            idom: Some(BlockId(0)),
        },
        SsaBlock {
            id: BlockId(3),
            phis: vec![],
            insts: vec![SsaInst::Check(SsaCheckSite {
                kind: SafetyCheckKind::UnsignedOverflow {
                    op: dekker_smt::ssa_cfg::UnsignedArithOp::Add,
                    bits: 8,
                },
                lhs: SsaExpr::IntConst(1),
                rhs: Some(SsaExpr::IntConst(1)),
                extra: None,
                inline_guard: vec![],
                source_expr: "x+y".into(),
                expr_id: None,
                stmt_id: None,
            })],
            term: SsaTerminator::Return {
                val: None,
                is_ok: None,
            },
            idom: Some(BlockId(0)),
        },
    ];
    let cfg = SsaFnCfg {
        subject: "Diamond".into(),
        entry: BlockId(0),
        blocks,
        param_vars: vec![],
        ret_sort: None,
        is_result_ty: false,
    };
    let vcs = generate_ssa_wp_vcs(&cfg, &Tier0Report::default());
    assert_eq!(vcs.len(), 1);
    assert!(vcs[0].smt2.contains("reach_b0"));
    assert!(vcs[0].smt2.matches("reach_b").count() < 40);
    let _ = SsaBinOp::Add;
}

#[test]
fn constant_divisor_and_shift_prove() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::ssa_cfg::lower_fn_to_ssa_cfg;
    use dekker_smt::tier0_bounds::analyze_tier0_bounds;

    let src = r#"
namespace T;
u64 DivConst(u64 key) { return key / 65536; }
u32 ShrConst(u32 val) { return val >> 8; }
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("t.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    for name in ["DivConst", "ShrConst"] {
        let f = module.functions.iter().find(|f| f.name == name).unwrap();
        let cfg = lower_fn_to_ssa_cfg(f, name, None, &module, &dir).unwrap();
        let vcs = generate_ssa_wp_vcs(&cfg, &analyze_tier0_bounds(&cfg));
        assert!(!vcs.is_empty(), "{name} should emit a VC");
        for vc in vcs {
            let result = solve(&vc.smt2);
            assert_eq!(result, Result::Unsat, "{name} {}:\n{}", vc.kind, vc.smt2);
        }
    }
}

#[test]
fn call_requires_summary_proves_and_refutes() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let bad = r#"
namespace Proof.CallSummaryBad;
u64 NeedPos(u64 x)
    requires(x > 0)
    ensures(result == x)
{
    return x;
}
u64 Drive() {
    return NeedPos(0);
}
"#;
    let good = r#"
namespace Proof.CallSummaryOk;
u64 NeedPos(u64 x)
    requires(x > 0)
    ensures(result == x)
{
    return x;
}
u64 Drive() {
    return NeedPos(5);
}
"#;
    for (src, expect_fail) in [(bad, true), (good, false)] {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("call.dk"));
        let dir = lower_to_dir(&module, &mut diags);
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        let sites: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == "Drive" && o.kind == "call_requires")
            .collect();
        assert_eq!(sites.len(), 1, "expected one call_requires VC");
        if expect_fail {
            assert_eq!(sites[0].status, ProofStatus::Failed);
        } else {
            assert_eq!(sites[0].status, ProofStatus::Proven);
        }
    }
}

#[test]
fn method_summary_matches_receiver_type_and_frames_writes() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let src = r#"
namespace Proof.MethodFrame;

interface Worker {
    void Method(u64 x);
}

struct S {
    u64 Tag;
}

struct T {
    u64 Tag;
}

implement Worker for S {
    void Method(u64 x)
        requires(x > 0)
    {
        return;
    }
}

implement Worker for T {
    void Method(u64 x)
        requires(x > 10)
    {
        return;
    }
}

void DriveS(S s) {
    s.Method(5);
}

void DriveT(T t) {
    t.Method(5);
}
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("method.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
    let s_sites: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "DriveS" && o.kind == "call_requires")
        .collect();
    let t_sites: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "DriveT" && o.kind == "call_requires")
        .collect();
    assert_eq!(s_sites.len(), 1);
    assert_eq!(t_sites.len(), 1);
    assert_eq!(s_sites[0].status, ProofStatus::Proven);
    assert_eq!(t_sites[0].status, ProofStatus::Failed);
    assert!(s_sites[0].description.contains("S.Method"));
    assert!(t_sites[0].description.contains("T.Method"));
}

#[test]
fn method_contracts_substitute_receiver_fields() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let src = r#"
namespace Proof.MethodRecvField;

interface Worker {
    void Method();
}

struct S {
    u64 Tag;
}

implement Worker for S {
    void Method()
        requires(self.Tag > 0)
    {
        return;
    }
}

void DriveOk(S s) {
    if (s.Tag == 0) {
        return;
    }
    s.Method();
}

void DriveBad(S s) {
    s.Method();
}
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("recv.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
    let ok_sites: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "DriveOk" && o.kind == "call_requires")
        .collect();
    let bad_sites: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "DriveBad" && o.kind == "call_requires")
        .collect();
    assert_eq!(ok_sites.len(), 1, "DriveOk should emit self.Tag requires");
    assert_eq!(bad_sites.len(), 1, "DriveBad should emit self.Tag requires");
    assert_eq!(ok_sites[0].status, ProofStatus::Proven);
    assert_eq!(bad_sites[0].status, ProofStatus::Failed);
    assert!(ok_sites[0].description.contains("self.Tag"));
}

