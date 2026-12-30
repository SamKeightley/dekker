use dekker_dir::lower_to_dir;
use dekker_front::diag::DiagnosticBag;
use dekker_front::parser::parse_module;
use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

fn prove(src: &str) -> dekker_smt::VerificationReport {
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("summary.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release)
}

#[test]
fn caller_uses_callee_ensures_summary() {
    let report = prove(
        r#"
namespace Proof.SummaryOk;
u64 Id(u64 x)
    ensures(result == x)
{
    return x;
}
u64 UseEnsures()
    ensures(result == 3)
{
    return Id(3);
}
"#,
    );
    let ensures: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "UseEnsures" && o.kind == "ensures")
        .collect();
    assert!(!ensures.is_empty());
    assert!(
        ensures.iter().all(|o| o.status == ProofStatus::Proven),
        "caller should prove ensures from the callee summary: {:?}",
        ensures
            .iter()
            .map(|o| (&o.description, o.status))
            .collect::<Vec<_>>()
    );
}

#[test]
fn caller_does_not_use_callee_body_without_ensures() {
    let report = prove(
        r#"
namespace Proof.SummaryBody;
u64 Hidden(u64 x) {
    return x;
}
u64 UseBody()
    ensures(result == 3)
{
    return Hidden(3);
}
"#,
    );
    assert!(
        report.obligations.iter().any(|o| {
            o.subject == "UseBody" && o.kind == "ensures" && o.status == ProofStatus::Failed
        }),
        "caller must not read the callee body when the summary has no ensures"
    );
}

#[test]
fn interface_call_checks_interface_requires() {
    let report = prove(
        r#"
namespace Proof.SummaryIface;

interface Worker {
    u64 Method(u64 x)
        requires(x > 0)
        ensures(result == x);
}

struct S {
    u64 Tag;
}

implement Worker for S {
    u64 Method(u64 x)
        requires(x > 0)
        ensures(result == x)
    {
        return x;
    }
}

u64 Drive(Worker w) {
    return w.Method(0);
}
"#,
    );
    assert!(
        report.obligations.iter().any(|o| {
            o.subject == "Drive" && o.kind == "call_requires" && o.status == ProofStatus::Failed
        }),
        "interface call should check the interface requires summary: {:?}",
        report
            .obligations
            .iter()
            .filter(|o| o.subject == "Drive")
            .map(|o| (&o.kind, &o.description, o.status))
            .collect::<Vec<_>>()
    );
}

#[test]
fn call_requires_resolves_module_consts_and_param_fields() {
    let report = prove(
        r#"
namespace Proof.SummaryFieldsAndConsts;

const u64 LIMIT = 100;

struct Config {
    u64 Threshold;
}

region Accounts[8] {
    u64 Balance;
}

u64 NeedBelowLimit(u64 x)
    requires(x < LIMIT)
{
    return x;
}

u8 FirstFour(Span<u8> s)
    requires(s.Len >= 4)
{
    return s[0];
}

u8 ArenaHead(in Arena buf)
    requires(buf.UsedBytes >= 4)
{
    return buf.ByteAt(0);
}

u64 UseConfig(Config st)
    requires(st.Threshold > 0)
{
    return st.Threshold;
}

u32 RequireLive(Accounts r)
    requires(r.LiveCount > 0)
{
    return r.LiveCount;
}

void CallersOk(Span<u8> s, in Arena buf, Config st, Accounts r) {
    if (s.Len < 4 || buf.UsedBytes < 4 || st.Threshold == 0 || r.LiveCount == 0) {
        return;
    }
    u64 a = NeedBelowLimit(99);
    u8 b = FirstFour(s);
    u8 c = ArenaHead(buf);
    u64 d = UseConfig(st);
    u32 e = RequireLive(r);
}

void CallerConstBad() {
    u64 a = NeedBelowLimit(100);
}

void CallerSpanBad(Span<u8> s) {
    u8 b = FirstFour(s);
}

void CallerStructBad(Config st) {
    u64 d = UseConfig(st);
}

void CallerRegionBad(Accounts r) {
    u32 e = RequireLive(r);
}
"#,
    );

    let ok_reqs: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "CallersOk" && o.kind == "call_requires")
        .collect();
    assert_eq!(
        ok_reqs.len(),
        5,
        "CallersOk should emit 5 call_requires obligations, got {:?}",
        ok_reqs
            .iter()
            .map(|o| (&o.description, o.status))
            .collect::<Vec<_>>()
    );
    assert!(
        ok_reqs.iter().all(|o| o.status == ProofStatus::Proven),
        "all 5 guarded call_requires should prove: {:?}",
        ok_reqs
            .iter()
            .map(|o| (&o.description, o.status))
            .collect::<Vec<_>>()
    );

    for bad in [
        "CallerConstBad",
        "CallerSpanBad",
        "CallerStructBad",
        "CallerRegionBad",
    ] {
        assert!(
            report.obligations.iter().any(|o| {
                o.subject == bad && o.kind == "call_requires" && o.status == ProofStatus::Failed
            }),
            "{bad} must fail call_requires"
        );
    }
}

#[test]
fn unlowerable_call_requires_fails_closed_instead_of_dropping() {
    let report = prove(
        r#"
namespace Proof.UnlowerableRequires;

bool OpaquePred(u64 x) {
    return x > 0;
}

u64 CalleeWithCallInRequires(u64 x)
    requires(OpaquePred(x))
{
    return x;
}

u64 Caller(u64 x) {
    return CalleeWithCallInRequires(x);
}
"#,
    );

    let reqs: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "Caller" && o.kind == "call_requires")
        .collect();
    assert_eq!(
        reqs.len(),
        1,
        "unlowerable callee requires must emit a fail-closed call_requires VC"
    );
    assert_eq!(
        reqs[0].status,
        ProofStatus::Failed,
        "unlowerable callee requires must fail closed"
    );
}

#[test]
fn mutated_by_value_param_in_ensures_uses_fresh_skolem_while_old_binds_arg() {
    let report = prove(
        r#"
namespace Proof.MutatedParamEnsures;

u64 BumpLocalCopy(u64 p)
    requires(p < 100)
    ensures(result == p)
{
    p = p + 1;
    return p;
}

u64 BumpWithOldContract(u64 p)
    requires(p < 100)
    ensures(result == p && p == old(p) + 1)
{
    p = p + 1;
    return p;
}

void CallerCannotEquateMutatedParamWithPreCallArg() {
    u64 r = BumpLocalCopy(5);
    if (r == 5) {
        return;
    }
    u64 z = 0;
    z -= 1;
}

void CallerProvesFromOldParamContract() {
    u64 r = BumpWithOldContract(5);
    u64 diff = r - 6;
}
"#,
    );

    assert!(
        report.obligations.iter().any(|o| {
            o.subject == "CallerCannotEquateMutatedParamWithPreCallArg"
                && o.kind == "underflow_guard"
                && o.status == ProofStatus::Failed
        }),
        "mutated by-value param `p` in `ensures(result == p)` must NOT bind `p` to pre-call arg `5`"
    );

    let ok_under: Vec<_> = report
        .obligations
        .iter()
        .filter(|o| o.subject == "CallerProvesFromOldParamContract" && o.kind == "underflow_guard")
        .collect();
    assert!(!ok_under.is_empty());
    assert!(
        ok_under.iter().all(|o| o.status == ProofStatus::Proven),
        "`old(p)` in `ensures(result == p && p == old(p) + 1)` should bind pre-call arg `5` while `p` shares one fresh Skolem: {:?}",
        ok_under
            .iter()
            .map(|o| (&o.description, o.status))
            .collect::<Vec<_>>()
    );
}
