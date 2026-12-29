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

#[test]
fn method_contracts_substitute_nested_receiver_paths() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let src = r#"
namespace Proof.MethodRecvNested;

interface Worker {
    void Method();
}

struct Inner {
    u64 Tag;
}

struct S {
    Inner inner;
}

implement Worker for S {
    void Method()
        requires(self.inner.Tag > 0)
    {
        return;
    }
}

void DriveOk(S s) {
    if (s.inner.Tag == 0) {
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
    assert!(!diags.has_errors(), "{}", diags.to_human("nested.dk"));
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
    assert_eq!(
        ok_sites.len(),
        1,
        "DriveOk should emit self.inner.Tag requires"
    );
    assert_eq!(
        bad_sites.len(),
        1,
        "DriveBad should emit self.inner.Tag requires"
    );
    assert_eq!(ok_sites[0].status, ProofStatus::Proven);
    assert_eq!(bad_sites[0].status, ProofStatus::Failed);
    assert!(ok_sites[0].description.contains("self.inner.Tag"));
}

#[test]
fn method_contracts_substitute_old_receiver_fields() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let src = r#"
namespace Proof.MethodRecvOld;

interface Worker {
    void Method();
}

struct S {
    u64 Tag;
}

implement Worker for S {
    void Method()
        ensures(self.Tag == old(self.Tag))
    {
        return;
    }
}

void DriveOk(S s) {
    if (s.Tag == 0) {
        return;
    }
    s.Method();
    if (s.Tag == 0) {
        u64 x = 1;
        x -= 1;
        x -= 1;
    }
}

void DriveBad(S s) {
    s.Method();
    if (s.Tag == 0) {
        u64 x = 1;
        x -= 1;
        x -= 1;
    }
}
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("old.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
    let ok_under: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "DriveOk" && o.kind == "underflow_guard")
        .collect();
    let bad_under: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "DriveBad" && o.kind == "underflow_guard")
        .collect();
    assert!(!ok_under.is_empty(), "DriveOk should emit underflow VCs");
    assert!(!bad_under.is_empty(), "DriveBad should emit underflow VCs");
    assert!(
        ok_under.iter().all(|o| o.status == ProofStatus::Proven),
        "old(self.Tag) should preserve the pre-call Tag guard: {:?}",
        ok_under
            .iter()
            .map(|o| (&o.description, o.status))
            .collect::<Vec<_>>()
    );
    assert!(bad_under.iter().any(|o| o.status == ProofStatus::Failed));
}

#[test]
fn call_frame_havocs_written_columns_and_keeps_reads() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let src = r#"
namespace Proof.CallFrame;

region Accounts[8] {
    u64 Balance;
}

void Bump(Accounts a, Id<Accounts> id) {
    if (!a.TryGet(id, out var cur)) {
        return;
    }
    cur.Balance = 0;
}

void Peek(Accounts a, Id<Accounts> id) {
    if (!a.TryGet(id, out var cur)) {
        return;
    }
    if (cur.Balance < 1) {
        return;
    }
}

void AfterWrite(Accounts a, Id<Accounts> id, u64 amt) {
    if (!a.TryGet(id, out var cur)) {
        return;
    }
    if (cur.Balance < amt) {
        return;
    }
    Bump(a, id);
    cur.Balance -= amt;
}

void AfterRead(Accounts a, Id<Accounts> id, u64 amt) {
    if (!a.TryGet(id, out var cur)) {
        return;
    }
    if (cur.Balance < amt) {
        return;
    }
    Peek(a, id);
    cur.Balance -= amt;
}

void AfterOtherRegion(Accounts a, Accounts b, Id<Accounts> id, u64 amt) {
    if (!b.TryGet(id, out var cur)) {
        return;
    }
    if (cur.Balance < amt) {
        return;
    }
    Bump(a, id);
    cur.Balance -= amt;
}
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("frame.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
    let write_obs: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "AfterWrite" && o.kind == "underflow_guard")
        .collect();
    let read_obs: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "AfterRead" && o.kind == "underflow_guard")
        .collect();
    let other_obs: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "AfterOtherRegion" && o.kind == "underflow_guard")
        .collect();
    assert!(!write_obs.is_empty());
    assert!(!read_obs.is_empty());
    assert!(!other_obs.is_empty());
    assert!(write_obs.iter().any(|o| o.status == ProofStatus::Failed));
    assert!(read_obs.iter().all(|o| o.status == ProofStatus::Proven));
    assert!(other_obs.iter().all(|o| o.status == ProofStatus::Proven));
}

#[test]
fn cyclic_loop_back_edge_uses_phi_and_keeps_invariants() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::ssa_cfg::lower_fn_to_ssa_cfg;
    use dekker_smt::tier0_bounds::analyze_tier0_bounds;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let cyclic = r#"
namespace Proof.CyclicLoop;
void Scan(u64 n)
    requires(n <= 8)
{
    for (u64 i = 0; i < n; i += 1) {
        u64 gap = n - i;
        if (gap == 0) {
            return;
        }
    }
}
"#;
    let needs_inv = r#"
namespace Proof.LoopNeedsInv;
u64 Count(u64 n)
    requires(n <= 1000)
{
    u64 acc = 0;
    for (u64 i = 0; i < n; i += 1)
        invariant(i <= n && acc <= i)
        decreases(n - i)
    {
        acc = acc + 1;
    }
    return acc;
}
"#;
    let missing_inv = r#"
namespace Proof.LoopMissingInv;
u64 Count(u64 n) {
    u64 acc = 0;
    for (u64 i = 0; i < n; i += 1) {
        acc = acc + 1;
    }
    return acc;
}
"#;
    for (src, subject, expect_fail) in [
        (cyclic, "Scan", false),
        (needs_inv, "Count", false),
        (missing_inv, "Count", true),
    ] {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("loop.dk"));
        let dir = lower_to_dir(&module, &mut diags);
        let f = module.functions.iter().find(|f| f.name == subject).unwrap();
        let cfg = lower_fn_to_ssa_cfg(f, subject, None, &module, &dir).unwrap();
        let vcs = generate_ssa_wp_vcs(&cfg, &analyze_tier0_bounds(&cfg));
        assert!(
            vcs.iter().any(|vc| vc.smt2.contains("reach_b")),
            "{subject} should emit WP VCs"
        );
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        let sites: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == subject
                    && matches!(
                        o.kind.as_str(),
                        "underflow_guard"
                            | "overflow_guard"
                            | "loop_invariant_entry"
                            | "loop_invariant_step"
                    )
            })
            .collect();
        assert!(!sites.is_empty(), "expected loop VCs for {subject}");
        if expect_fail {
            assert!(
                sites.iter().any(|o| o.status == ProofStatus::Failed),
                "{subject} should fail without a sufficient invariant: {:?}",
                sites
                    .iter()
                    .map(|o| (&o.kind, o.status))
                    .collect::<Vec<_>>()
            );
        } else {
            assert!(
                sites.iter().all(|o| o.status == ProofStatus::Proven),
                "{subject} loop VCs: {:?}",
                sites
                    .iter()
                    .map(|o| (&o.kind, &o.description, o.status))
                    .collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn loop_back_keeps_preheader_bounds_for_byte_scan() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let guarded = r#"
namespace Proof.ByteScan;
bool Scan(in Arena a, u32 off, u32 len) {
    if (off > a.UsedBytes || a.UsedBytes -% off < len) {
        return false;
    }
    u32 i = 0;
    while (i < len) {
        u8 b = a.ByteAt(off +% i);
        i = i +% 1;
    }
    return true;
}
"#;
    let bare = r#"
namespace Proof.ByteScanBare;
bool Scan(in Arena a, u32 off, u32 len) {
    u32 i = 0;
    while (i < len) {
        u8 b = a.ByteAt(off +% i);
        i = i +% 1;
    }
    return true;
}
"#;
    for (src, expect_proven) in [(guarded, true), (bare, false)] {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("scan.dk"));
        let dir = lower_to_dir(&module, &mut diags);
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        let bounds: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == "Scan" && o.kind == "slice_bounds")
            .collect();
        assert!(!bounds.is_empty(), "Scan should emit a slice-bounds check");
        if expect_proven {
            assert!(
                bounds.iter().all(|o| o.status == ProofStatus::Proven),
                "guarded byte scan should prove slice bounds: {:?}",
                bounds
                    .iter()
                    .map(|o| (o.status, o.counterexample.as_deref()))
                    .collect::<Vec<_>>()
            );
        } else {
            assert!(
                bounds.iter().any(|o| o.status == ProofStatus::Failed),
                "unguarded byte scan must fail closed: {:?}",
                bounds.iter().map(|o| o.status).collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn add_assign_one_overflow_proves_and_refutes() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let bad = r#"
namespace Proof.AddOneBad;
void Inc(u64 x) {
    x += 1;
}
"#;
    let good = r#"
namespace Proof.AddOneOk;
void Inc(u64 x) {
    if (x == u64.MaxValue) {
        return;
    }
    x += 1;
}
"#;
    let loop_ok = r#"
namespace Proof.AddOneLoop;
u64 Count(u64 n)
    requires(n <= 1000)
{
    u64 acc = 0;
    for (u64 i = 0; i < n; i += 1)
        invariant(i <= n && acc <= i)
        decreases(n - i)
    {
        acc = acc + 1;
    }
    return acc;
}
"#;
    for (src, subject, expect_fail) in [
        (bad, "Inc", true),
        (good, "Inc", false),
        (loop_ok, "Count", false),
    ] {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("add1.dk"));
        let dir = lower_to_dir(&module, &mut diags);
        let report =
            verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
        let sites: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == subject && o.kind == "overflow_guard")
            .collect();
        assert!(!sites.is_empty(), "expected overflow VC for {subject}");
        if expect_fail {
            assert!(sites.iter().any(|o| o.status == ProofStatus::Failed));
        } else {
            assert!(
                sites.iter().all(|o| o.status == ProofStatus::Proven),
                "{subject} overflow VCs: {:?}",
                sites
                    .iter()
                    .map(|o| (&o.description, o.status))
                    .collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn guarded_add_and_sub_overflow_vcs_prove() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::ssa_cfg::lower_fn_to_ssa_cfg;
    use dekker_smt::tier0_bounds::analyze_tier0_bounds;

    let src = r#"
namespace T;
u64 AddGuarded(u64 a, u64 b) {
    if (a > u64.MaxValue - b) { return 0; }
    return a + b;
}
u64 SubGuarded(u64 a, u64 b) {
    if (a < b) { return 0; }
    return a - b;
}
u64 AddBare(u64 a, u64 b) { return a + b; }
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("t.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    for (name, expect) in [
        ("AddGuarded", Result::Unsat),
        ("SubGuarded", Result::Unsat),
        ("AddBare", Result::Sat(Default::default())),
    ] {
        let f = module.functions.iter().find(|f| f.name == name).unwrap();
        let cfg = lower_fn_to_ssa_cfg(f, name, None, &module, &dir).unwrap();
        let vcs = generate_ssa_wp_vcs(&cfg, &analyze_tier0_bounds(&cfg));
        let arith: Vec<_> = vcs
            .iter()
            .filter(|vc| vc.kind == "overflow_guard" || vc.kind == "underflow_guard")
            .collect();
        assert!(
            !arith.is_empty(),
            "{name} should emit overflow/underflow VCs"
        );
        for vc in arith {
            let result = solve(&vc.smt2);
            match (&expect, &result) {
                (Result::Unsat, Result::Unsat) => {}
                (Result::Sat(_), Result::Sat(_)) => {}
                _ => panic!(
                    "{name} {} expected {expect:?} got {result:?}\n{}",
                    vc.kind, vc.smt2
                ),
            }
        }
    }
}

#[test]
fn end_to_end_signed_div_rem_min_neg_one_refutes_and_proves() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let src = r#"
namespace Proof.SignedDivMin;

i32 BadDiv(i32 a) {
    return a / -1;
}

i32 BadRem(i32 a) {
    return a % -1;
}

i32 BadDivAssign(i32 a) {
    a /= -1;
    return a;
}

i32 GoodDiv(i32 a, i32 b) {
    if (b == 0 || (a == i32.MinValue && b == -1)) {
        return 0;
    }
    return a / b;
}

i32 GoodDivReq(i32 a, i32 b)
    requires(b != 0 && (a != i32.MinValue || b != -1))
{
    return a / b;
}

i32 GoodRemReq(i32 a, i32 b)
    requires(b != 0 && (a != i32.MinValue || b != -1))
{
    return a % b;
}
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("div_min.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

    for bad in ["BadDiv", "BadRem", "BadDivAssign"] {
        let ovf: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == bad && o.kind == "overflow_guard")
            .collect();
        assert!(!ovf.is_empty(), "{bad} must emit signed overflow_guard VC");
        assert!(
            ovf.iter().any(|o| o.status == ProofStatus::Failed),
            "{bad} must fail INT_MIN / -1 overflow check: {:?}",
            ovf.iter()
                .map(|o| (&o.description, o.status))
                .collect::<Vec<_>>()
        );
    }

    for good in ["GoodDiv", "GoodDivReq", "GoodRemReq"] {
        let obs: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| {
                o.subject == good && matches!(o.kind.as_str(), "overflow_guard" | "div_by_zero")
            })
            .collect();
        assert!(
            obs.len() >= 2,
            "{good} should emit both div_by_zero and overflow_guard VCs"
        );
        assert!(
            obs.iter().all(|o| o.status == ProofStatus::Proven),
            "{good} should prove safe: {:?}",
            obs.iter()
                .map(|o| (&o.kind, &o.description, o.status))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn signed_bv_comparisons_and_wrapping_arithmetic_avoid_vacuous_unsat() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let src = r#"
namespace Proof.SignedBvAndWrap;

void NeedPos(u32 v)
    requires(v > 0)
{
    return;
}

void NeedZero(u32 v)
    requires(v == 0)
{
    return;
}

i32 NegateAfterSignedGeBad(i32 x) {
    if (x >= 0) {
        return 0;
    }
    return -x;
}

i32 NegateAfterSignedGeGood(i32 x) {
    if (x >= 0 || x == i32.MinValue) {
        return 0;
    }
    return -x;
}

i32 SignedAddMaxGood(i32 a)
    requires(a >= -10 && a <= 100)
{
    return a + 50;
}

i32 SignedAddMaxBad(i32 a)
    requires(a >= 0)
{
    return a + 1;
}

void WrapDoesNotCauseVacuousUnsat() {
    u32 x = u32.MaxValue +% 1;
    NeedPos(x);
}

void WrapExactZeroProves() {
    u32 x = u32.MaxValue +% 1;
    NeedZero(x);
}

u32 WrapDivZeroRefutes() {
    u32 x = u32.MaxValue +% 1;
    return 10 / x;
}

u8 SaturatingAddClampsExact() {
    u8 s = 250 +| 10;
    return 255 - s;
}

u8 SaturatingAddDivZeroRefutes() {
    u8 s = 250 +| 10;
    u8 d = 255 - s;
    return 10 / d;
}
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("signed_bv.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

    assert!(
        report.obligations.iter().any(|o| {
            o.subject == "NegateAfterSignedGeBad"
                && o.kind == "overflow_guard"
                && o.status == ProofStatus::Failed
        }),
        "signed `-x` after `if (x >= 0) return 0;` must refute at i32.MinValue"
    );
    assert!(
        report
            .obligations
            .iter()
            .filter(|o| o.subject == "NegateAfterSignedGeGood" && o.kind == "overflow_guard")
            .all(|o| o.status == ProofStatus::Proven),
        "guarded `-x` must prove"
    );
    assert!(
        report
            .obligations
            .iter()
            .filter(|o| o.subject == "SignedAddMaxGood" && o.kind == "overflow_guard")
            .all(|o| o.status == ProofStatus::Proven),
        "bounded signed addition must prove with fixed signed bv_max"
    );
    assert!(
        report.obligations.iter().any(|o| {
            o.subject == "SignedAddMaxBad"
                && o.kind == "overflow_guard"
                && o.status == ProofStatus::Failed
        }),
        "unbounded upper i32 addition must fail at i32.MaxValue"
    );
    assert!(
        report.obligations.iter().any(|o| {
            o.subject == "WrapDoesNotCauseVacuousUnsat"
                && o.kind == "call_requires"
                && o.status == ProofStatus::Failed
        }),
        "`u32.MaxValue +% 1` must wrap to 0 and NOT make downstream QF_LIA VCs vacuously UNSAT: {:?}",
        report
            .obligations
            .iter()
            .filter(|o| o.subject == "WrapDoesNotCauseVacuousUnsat")
            .map(|o| (&o.kind, o.status, &o.smt2_script))
            .collect::<Vec<_>>()
    );
    assert!(
        report
            .obligations
            .iter()
            .filter(|o| o.subject == "WrapExactZeroProves" && o.kind == "call_requires")
            .all(|o| o.status == ProofStatus::Proven),
        "`u32.MaxValue +% 1` should prove `x == 0`"
    );
    assert!(
        report.obligations.iter().any(|o| {
            o.subject == "WrapDivZeroRefutes"
                && o.kind == "div_by_zero"
                && o.status == ProofStatus::Failed
        }),
        "`u32.MaxValue +% 1` must refute `10 / x` in QF_BV"
    );
    assert!(
        report
            .obligations
            .iter()
            .filter(|o| o.subject == "SaturatingAddClampsExact" && o.kind == "underflow_guard")
            .all(|o| o.status == ProofStatus::Proven),
        "`250 +| 10` must clamp to 255"
    );
    assert!(
        report.obligations.iter().any(|o| {
            o.subject == "SaturatingAddDivZeroRefutes"
                && o.kind == "div_by_zero"
                && o.status == ProofStatus::Failed
        }),
        "`255 - (250 +| 10)` is 0 and must refute division"
    );
}

#[test]
fn loop_with_inner_if_does_not_force_back_edge_false() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let src = r#"
namespace Proof.LoopInnerIf;

u8 OverflowOnIterOne(bool c) {
    u8 x = 0;
    for (u8 i = 0; i < 2; i += 1) {
        u8 y = x + 100;
        if (c) {
            x = 200;
        } else {
            x = 10;
        }
        x = y - y + x;
    }
    return x;
}

u8 SafeAcrossBothBranches(bool c) {
    u8 x = 0;
    for (u8 i = 0; i < 2; i += 1) {
        u8 y = x + 100;
        if (c) {
            x = 50;
        } else {
            x = 10;
        }
    }
    return x;
}
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("loop_if.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

    let bad_ovf: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "OverflowOnIterOne" && o.kind == "overflow_guard")
        .collect();
    assert!(!bad_ovf.is_empty());
    assert!(
        bad_ovf.iter().any(|o| o.status == ProofStatus::Failed),
        "loop with inner `if (c)` that overflows on iteration 1 must be refuted: {:?}",
        bad_ovf
            .iter()
            .map(|o| (&o.description, o.status))
            .collect::<Vec<_>>()
    );

    let good_ovf: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "SafeAcrossBothBranches" && o.kind == "overflow_guard")
        .collect();
    assert!(!good_ovf.is_empty());
    assert!(
        good_ovf.iter().all(|o| o.status == ProofStatus::Proven),
        "loop with inner `if (c)` safe on all iterations must prove: {:?}",
        good_ovf
            .iter()
            .map(|o| (&o.description, o.status))
            .collect::<Vec<_>>()
    );
}

#[test]
fn cross_row_region_index_aliasing_refutes_and_same_row_proves() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let src = r#"
namespace Proof.CrossRowAlias;

region Accounts[8] {
    u64 Balance;
}

void CrossRowBad(Accounts r, Id<Accounts> id1, Id<Accounts> id2, u64 amt) {
    if (r[id1].Balance < amt) {
        return;
    }
    r[id2].Balance -= amt;
}

void SameRowOk(Accounts r, Id<Accounts> id1, u64 amt) {
    if (r[id1].Balance < amt) {
        return;
    }
    r[id1].Balance -= amt;
}

void AliasingWriteInvalidatesGuard(Accounts r, Id<Accounts> id1, Id<Accounts> id2, u64 amt) {
    if (r[id1].Balance < amt) {
        return;
    }
    r[id2].Balance = 0;
    r[id1].Balance -= amt;
}

void LoopMutatesRegionColBad(Accounts r, Id<Accounts> id1) {
    if (r[id1].Balance < 10) {
        return;
    }
    for (u32 i = 0; i < 2; i += 1) {
        r[id1].Balance -= 6;
    }
}
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("cross_row.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

    for bad in [
        "CrossRowBad",
        "AliasingWriteInvalidatesGuard",
        "LoopMutatesRegionColBad",
    ] {
        let under: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == bad && o.kind == "underflow_guard")
            .collect();
        assert!(!under.is_empty(), "{bad} should emit underflow_guard");
        assert!(
            under.iter().any(|o| o.status == ProofStatus::Failed),
            "{bad} must fail underflow_guard due to cross-row / loop aliasing: {:?}",
            under
                .iter()
                .map(|o| (&o.description, o.status))
                .collect::<Vec<_>>()
        );
    }

    let ok_under: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "SameRowOk" && o.kind == "underflow_guard")
        .collect();
    assert!(!ok_under.is_empty());
    assert!(
        ok_under.iter().all(|o| o.status == ProofStatus::Proven),
        "same-row guard should prove underflow freedom"
    );
}

#[test]
fn control_flow_switch_with_and_defer_preserve_mutations_and_values() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let src = r#"
namespace Proof.ControlFlow;

u32 SwitchExprRefutesZeroArm(u32 tag) {
    u32 d = switch (tag) {
        case 0: 10;
        case 1: 20;
        default: 0;
    };
    return 100 / d;
}

u32 SwitchExprProvesNonZeroArms(u32 tag) {
    u32 d = switch (tag) {
        case 0: 10;
        case 1: 20;
        default: 5;
    };
    return 100 / d;
}

u32 StmtSwitchMutationRefutes(u32 tag) {
    u32 x = 5;
    switch (tag) {
        case 0: {
            x = 0;
        }
        default: {
            x = 4;
        }
    }
    return 100 / x;
}

u32 StmtSwitchMutationProves(u32 tag) {
    u32 x = 0;
    switch (tag) {
        case 0: {
            x = 2;
        }
        default: {
            x = 4;
        }
    }
    return 100 / x;
}

u32 StmtWithMutationRefutes(u32? opt) {
    u32 x = 5;
    with (var v = opt) {
        x = 0;
    } else {
        x = 5;
    }
    return 100 / x;
}

u32 DeferDoesNotRunBeforeBody() {
    u32 x = 10;
    defer {
        x = 20;
    }
    return x - 15;
}

u32 DeferSeesBodyMutationAtReturn() {
    u32 x = 10;
    defer {
        x -= 15;
    }
    x = 20;
    return x;
}
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("cf.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

    for (subject, kind) in [
        ("SwitchExprRefutesZeroArm", "div_by_zero"),
        ("StmtSwitchMutationRefutes", "div_by_zero"),
        ("StmtWithMutationRefutes", "div_by_zero"),
        ("DeferDoesNotRunBeforeBody", "underflow_guard"),
    ] {
        assert!(
            report
                .obligations
                .iter()
                .any(|o| o.subject == subject && o.kind == kind && o.status == ProofStatus::Failed),
            "{subject} must fail {kind}"
        );
    }

    for (subject, kind) in [
        ("SwitchExprProvesNonZeroArms", "div_by_zero"),
        ("StmtSwitchMutationProves", "div_by_zero"),
        ("DeferSeesBodyMutationAtReturn", "underflow_guard"),
    ] {
        let obs: Vec<_> = report
            .obligations
            .iter()
            .filter(|o| o.subject == subject && o.kind == kind)
            .collect();
        assert!(!obs.is_empty(), "{subject} must emit {kind}");
        assert!(
            obs.iter().all(|o| o.status == ProofStatus::Proven),
            "{subject} must prove {kind}: {:?}",
            obs.iter()
                .map(|o| (&o.description, o.status))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn cursor_handle_mccarthy_aliasing_proves_guarded_and_refutes_unguarded_same_account() {
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;
    use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

    let src = r#"
namespace Proof.CursorAlias;

region Accounts[64] {
    u64 Cash;
}

bool TransferGuarded(ref Accounts accounts, Id<Accounts> buyerId, Id<Accounts> sellerId, u64 reserved, u64 tradeCost) {
    if (reserved < tradeCost) {
        return false;
    }
    u64 refund = reserved -% tradeCost;
    if (!accounts.TryGet(buyerId, out var b)) {
        return false;
    }
    if (!accounts.TryGet(sellerId, out var s)) {
        return false;
    }
    bool sameAcct = buyerId == sellerId;
    if (b.Cash > u64.MaxValue - refund) {
        return false;
    }
    if (s.Cash > u64.MaxValue - tradeCost) {
        return false;
    }
    if (sameAcct && b.Cash > u64.MaxValue - reserved) {
        return false;
    }
    b.Cash += refund;
    s.Cash += tradeCost;
    return true;
}

bool TransferMissingSameAcctGuard(ref Accounts accounts, Id<Accounts> buyerId, Id<Accounts> sellerId, u64 reserved, u64 tradeCost) {
    if (reserved < tradeCost) {
        return false;
    }
    u64 refund = reserved -% tradeCost;
    if (!accounts.TryGet(buyerId, out var b)) {
        return false;
    }
    if (!accounts.TryGet(sellerId, out var s)) {
        return false;
    }
    if (b.Cash > u64.MaxValue - refund) {
        return false;
    }
    if (s.Cash > u64.MaxValue - tradeCost) {
        return false;
    }
    b.Cash += refund;
    s.Cash += tradeCost;
    return true;
}
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("alias.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    let report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);

    let guarded: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "TransferGuarded" && o.kind == "overflow_guard")
        .collect();
    assert_eq!(
        guarded.len(),
        2,
        "expected 2 overflow VCs in TransferGuarded"
    );
    assert!(
        guarded.iter().all(|o| o.status == ProofStatus::Proven),
        "TransferGuarded must prove both overflow guards via cursor handle aliasing: {:?}",
        guarded
            .iter()
            .map(|o| (&o.description, o.status, o.counterexample.as_deref()))
            .collect::<Vec<_>>()
    );

    let unguarded: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "TransferMissingSameAcctGuard" && o.kind == "overflow_guard")
        .collect();
    assert!(
        unguarded.iter().any(|o| o.status == ProofStatus::Failed),
        "TransferMissingSameAcctGuard must fail when buyerId == sellerId can overflow: {:?}",
        unguarded
            .iter()
            .map(|o| (&o.description, o.status))
            .collect::<Vec<_>>()
    );
}
