//! Comprehensive unit + integration test suite for `verid-front`, `verid-sema`, and `verid0`.

#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use verid_front::{collect_holes, format_holes_json, lex_verid, parse_module_str};
use verid_sema::{check_module, emit_vdi_outline, DiagCode, SemaError};

fn rosetta_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("rosetta")
}

fn check_src(src: &str) -> Result<String, SemaError> {
    let module = parse_module_str(src, "test.vd").expect("expected valid LL(1) syntax");
    let report = check_module(&module)?;
    Ok(emit_vdi_outline(&module, &report))
}

fn expect_sema_err(src: &str, expected: DiagCode) {
    let module = parse_module_str(src, "trap.vd").expect("trap program must parse cleanly");
    match check_module(&module) {
        Ok(_) => panic!("expected semantic failure [{}], but check_module succeeded", expected.as_str()),
        Err(err) => assert_eq!(
            err.code,
            expected,
            "expected [{}], got [{}]: {}",
            expected.as_str(),
            err.code.as_str(),
            err.message
        ),
    }
}

// =============================================================================
// 1. Rosetta Corpus Verification (All 5 Standalone `.vd` Programs)
// =============================================================================

#[test]
fn rosetta_01_kinematics_dsp_parses_and_verifies() {
    let path = rosetta_dir().join("01_kinematics_dsp.vd");
    let src = fs::read_to_string(&path).unwrap();
    let module = parse_module_str(&src, "01_kinematics_dsp.vd").unwrap();
    let report = check_module(&module).unwrap();
    let outline = emit_vdi_outline(&module, &report);
    assert!(outline.contains("module Rosetta.KinematicsDsp"));
    assert!(outline.contains("unit newton := kg * m / s^2"));
    assert!(outline.contains("pub fn step_kinematics("));
    assert!(outline.contains("pub pipeline tick_physics_dsp("));
}

#[test]
fn rosetta_02_telemetry_gateway_parses_and_verifies() {
    let path = rosetta_dir().join("02_telemetry_gateway.vd");
    let src = fs::read_to_string(&path).unwrap();
    let module = parse_module_str(&src, "02_telemetry_gateway.vd").unwrap();
    let report = check_module(&module).unwrap();
    let outline = emit_vdi_outline(&module, &report);
    assert!(outline.contains("pub fn run_gateway_epoch("));
    // Verify `replay_gateway_deterministic` Locally Discharged Clock, Net, Store via `simulate`!
    let replay_caps = &report.fn_caps["replay_gateway_deterministic"];
    assert!(replay_caps.transitive_effects.is_empty());
    assert_eq!(replay_caps.expanded_caps, vec!["Write(IngressQueue)".to_owned()]);
}

#[test]
fn rosetta_03_escrow_ledger_parses_and_verifies() {
    let path = rosetta_dir().join("03_escrow_ledger.vd");
    let src = fs::read_to_string(&path).unwrap();
    let module = parse_module_str(&src, "03_escrow_ledger.vd").unwrap();
    let report = check_module(&module).unwrap();
    let outline = emit_vdi_outline(&module, &report);
    assert!(outline.contains("pub protocol EscrowProto"));
    assert!(outline.contains("-> linear Id[Escrows @ Funded] ! LedgerErr"));
    assert!(outline.contains("-> Id[Escrows @ Released] ! LedgerErr"));
}

#[test]
fn rosetta_04_wire_parser_parses_and_verifies() {
    let path = rosetta_dir().join("04_wire_parser.vd");
    let src = fs::read_to_string(&path).unwrap();
    let module = parse_module_str(&src, "04_wire_parser.vd").unwrap();
    let report = check_module(&module).unwrap();
    let outline = emit_vdi_outline(&module, &report);
    assert!(outline.contains("pub type WireHeader wire(big_endian, packed)"));
    assert!(outline.contains("raw: untrusted Slice[u8]"));
}

#[test]
fn rosetta_05_verification_specs_parses_and_verifies() {
    let path = rosetta_dir().join("05_verification_specs.vd");
    let src = fs::read_to_string(&path).unwrap();
    let module = parse_module_str(&src, "05_verification_specs.vd").unwrap();
    let report = check_module(&module).unwrap();
    let outline = emit_vdi_outline(&module, &report);
    assert!(outline.contains("law EscrowConservationMetamorphic"));
    assert!(outline.contains("verify DeterministicEscrowWireReplay"));
}

// =============================================================================
// 2. Front-End Continuation Lexer, LL(1) Precedence Traps, JSONL & Holes
// =============================================================================

#[test]
fn lexer_continuation_suppresses_newlines_deterministically() {
    let src = "module T.Lex\nfn f(x: u32,\ny: u32) -> u32\nrequires x > 0\n{\nreturn x\n|> g()\n?? 0\n}\n";
    let toks = lex_verid(src, "lex.vd").unwrap();
    assert!(parse_module_str(src, "lex.vd").is_ok());
    assert!(!toks.is_empty());
}

#[test]
fn parser_rejects_unparenthesized_and_or_mixing() {
    let src = "module T.BadLogic\nfn f(a: bool, b: bool, c: bool) -> bool {\n    return a and b or c\n}\n";
    let err = parse_module_str(src, "bad_logic.vd").unwrap_err();
    assert_eq!(err.code, "E_AMBIGUOUS_PRECEDENCE");
    let jsonl = err.to_agent_jsonl();
    assert!(jsonl.contains("\"code\":\"E_AMBIGUOUS_PRECEDENCE\""));
    assert!(jsonl.contains("\"loc\":\"bad_logic.vd:3:"));
}

#[test]
fn parser_rejects_c_style_equals_in_let_with_fix_hint() {
    let src = "module T.BadBind\nfn f() -> u32 {\n    let x = 5\n    return x\n}\n";
    let err = parse_module_str(src, "bad_bind.vd").unwrap_err();
    assert_eq!(err.code, "E_SYNTAX");
    assert!(err.fix.contains(":="));
}

#[test]
fn hole_inspector_extracts_synthesis_holes_and_context() {
    let src = r#"module T.Holes

effect Clock {
    fn now() -> u64
}

pub fn compute(limit: u32) -> u32
    with [Clock]
    requires limit > 0
{
    let delta : u32 := ?
    return todo("finish step accumulation")
}
"#;
    let module = parse_module_str(src, "holes.vd").unwrap();
    let holes = collect_holes(&module);
    assert_eq!(holes.len(), 2);
    assert_eq!(holes[0].kind, "?");
    assert_eq!(holes[0].expected_type, "u32");
    assert_eq!(holes[0].enclosing_fn, "compute");
    assert_eq!(holes[1].kind, "todo");
    assert_eq!(holes[1].label.as_deref(), Some("finish step accumulation"));
    let json = format_holes_json(&holes);
    assert!(json.starts_with("{\"holes\":["));
    assert!(json.contains("\"active_capabilities\":[\"Clock\"]"));
    assert!(json.contains("\"requires limit > 0\""));
}

// =============================================================================
// 3. Negative Freeze 0.2 Semantic Traps (All 12 Required Error Families)
// =============================================================================

#[test]
fn trap_e_link_forgery_rejects_int_to_id_assignment_and_indexing() {
    let src_assign = r#"module Trap.LinkForge1
table Accounts[16] {
    bal: u64,
}
fn forge() -> Id[Accounts] {
    return 42
}
"#;
    expect_sema_err(src_assign, DiagCode::LinkForgery);

    let src_raw_index = r#"module Trap.LinkForge2
table Accounts[16] {
    bal: u64,
}
fn bad_idx(a: Accounts) -> u64 {
    return a[0].bal
}
"#;
    expect_sema_err(src_raw_index, DiagCode::LinkForgery);

    let src_cast = r#"module Trap.LinkForge3
table Accounts[16] {
    bal: u64,
}
fn bad_cast(x: u32) -> Id[Accounts] {
    return x.as_id()
}
"#;
    expect_sema_err(src_cast, DiagCode::LinkForgery);
}

#[test]
fn trap_e_brand_escape_rejects_return_and_outer_mutation_of_scoped_handle() {
    let src_ret = r#"module Trap.BrandEscape1
table Accounts[16] {
    bal: u64,
}
fn leak_return() -> Id[Accounts] {
    mut local_pool := Accounts.scoped()
    let h := local_pool.mint()
    return h
}
"#;
    expect_sema_err(src_ret, DiagCode::BrandEscape);

    let src_outer_set = r#"module Trap.BrandEscape2
table Accounts[16] {
    bal: u64,
}
fn leak_outer_slot() {
    mut escaped : Id[Accounts]? := none
    if true {
        mut inner_pool := Accounts.scoped()
        let h := inner_pool.mint()
        set escaped <- some(h)
    }
}
"#;
    expect_sema_err(src_outer_set, DiagCode::BrandEscape);
}

#[test]
fn trap_e_brand_mismatch_rejects_cross_pool_and_cross_table_handles() {
    let src_cross_pool = r#"module Trap.BrandMismatch1
table Accounts[16] {
    bal: u64,
}
fn cross_pools(pool_a: mut Accounts, pool_b: mut Accounts) -> u64
    with [Write(Accounts)]
{
    let id_a := pool_a.mint()
    return pool_b[id_a].bal
}
"#;
    expect_sema_err(src_cross_pool, DiagCode::BrandMismatch);

    let src_cross_table = r#"module Trap.BrandMismatch2
table Accounts[16] { bal: u64 }
table Orders[16] { qty: u64 }
fn wrong_table(orders: Orders, acct_id: Id[Accounts]) -> u64 {
    return orders[acct_id].qty
}
"#;
    expect_sema_err(src_cross_table, DiagCode::BrandMismatch);
}

#[test]
fn trap_e_second_class_escape_rejects_mut_in_record_table_and_return() {
    let src_record = r#"module Trap.SecondClass1
table Accounts[16] { bal: u64 }
type Stashed record {
    borrowed: mut Accounts,
}
"#;
    expect_sema_err(src_record, DiagCode::SecondClassEscape);

    let src_return = r#"module Trap.SecondClass2
table Accounts[16] { bal: u64 }
fn leak_borrow(a: mut Accounts) -> mut Accounts {
    return a
}
"#;
    expect_sema_err(src_return, DiagCode::SecondClassEscape);
}

#[test]
fn trap_e_alias_overlap_rejects_duplicate_mut_call_and_nursery_race() {
    let src_call = r#"module Trap.Alias1
table Accounts[16] { bal: u64 }
fn transfer_pools(a: mut Accounts, b: mut Accounts) with [Write(Accounts)] {}
fn caller(p: mut Accounts) with [Write(Accounts)] {
    transfer_pools(p, p)
}
"#;
    expect_sema_err(src_call, DiagCode::AliasOverlap);

    let src_nursery = r#"module Trap.Alias2
table Queue[16] { v: u32 }
fn producer(q: mut Queue) with [Write(Queue)] {}
fn consumer(q: mut Queue) with [Write(Queue)] {}
fn race(q: mut Queue) with [Write(Queue)] {
    nursery {
        spawn producer(q)
        spawn consumer(q)
    }
}
"#;
    expect_sema_err(src_nursery, DiagCode::AliasOverlap);
}

#[test]
fn trap_e_immut_mutation_rejects_mutating_let_and_passing_immut_to_mut() {
    let src_let = r#"module Trap.Immut1
fn bad() -> u32 {
    let x : u32 := 10
    set x <- 20
    return x
}
"#;
    expect_sema_err(src_let, DiagCode::ImmutMutation);

    let src_pass = r#"module Trap.Immut2
table Accounts[16] { bal: u64 }
fn writer(a: mut Accounts) with [Write(Accounts)] {}
fn reader(a: Accounts) {
    writer(a)
}
"#;
    expect_sema_err(src_pass, DiagCode::ImmutMutation);
}

#[test]
fn trap_e_use_after_move_rejects_double_consume_branch_and_loop_move() {
    let src_double = r#"module Trap.Move1
protocol P {
    initial state Open { on close -> Closed }
    terminal state Closed {}
}
table Items[8] { v: u32 }
fn double_use(items: mut Items, h: linear Id[Items @ Open]) -> Id[Items @ Closed]
    with [Write(Items)]
{
    let _ := items.transition(h, P.close)
    return items.transition(h, P.close)
}
"#;
    expect_sema_err(src_double, DiagCode::UseAfterMove);

    let src_branch = r#"module Trap.Move2
protocol P {
    initial state Open { on close -> Closed }
    terminal state Closed {}
}
table Items[8] { v: u32 }
fn branch_use(items: mut Items, h: linear Id[Items @ Open], flag: bool) -> u32
    with [Write(Items)]
{
    if flag {
        let _ := items.transition(h, P.close)
    }
    return items[h].v
}
"#;
    expect_sema_err(src_branch, DiagCode::UseAfterMove);

    let src_loop = r#"module Trap.Move3
protocol P {
    initial state Open { on close -> Closed }
    terminal state Closed {}
}
table Items[8] { v: u32 }
fn loop_move(items: mut Items, h: linear Id[Items @ Open])
    with [Write(Items)]
{
    mut i : u32 := 0
    while i < 2 {
        let _ := items.transition(h, P.close)
        set i <- i + 1
    }
}
"#;
    expect_sema_err(src_loop, DiagCode::UseAfterMove);
}

#[test]
fn trap_e_unit_mismatch_rejects_bad_dimensions_and_accepts_derived_algebra() {
    let src_good = r#"module Good.Units
unit m
unit s
unit kg
unit newton := kg * m / s^2

fn calc_force(mass: f32[kg], dist: f32[m], dt: f32[s]) -> f32[newton] {
    let vel := dist / dt
    let acc := vel / dt
    return mass * acc
}
"#;
    assert!(check_src(src_good).is_ok());

    let src_bad_add = r#"module Trap.Units1
unit m
unit s
fn bad(d: f32[m], t: f32[s]) -> f32[m] {
    return d + t
}
"#;
    expect_sema_err(src_bad_add, DiagCode::UnitMismatch);

    let src_bad_ret = r#"module Trap.Units2
unit usd_cents
unit epoch_ms
fn bad(ts: u64[epoch_ms]) -> u64[usd_cents] {
    return ts
}
"#;
    expect_sema_err(src_bad_ret, DiagCode::UnitMismatch);
}

#[test]
fn trap_e_secret_branch_rejects_branching_and_indexing_on_secret() {
    let src_branch = r#"module Trap.Secret1
fn leak_timing(key: Secret[u64]) -> bool {
    if key = 0 {
        return true
    }
    return false
}
"#;
    expect_sema_err(src_branch, DiagCode::SecretBranch);

    let src_index = r#"module Trap.Secret2
fn leak_cache(sbox: Slice[u8], idx: secret u32) -> u8 {
    return sbox[idx]
}
"#;
    expect_sema_err(src_index, DiagCode::SecretBranch);
}

#[test]
fn trap_e_untrusted_deref_rejects_raw_indexing_and_trusted_coercion() {
    let src_idx = r#"module Trap.Untrusted1
fn raw_read(pkt: untrusted Slice[u8]) -> u8 {
    return pkt[0]
}
"#;
    expect_sema_err(src_idx, DiagCode::UntrustedDeref);

    let src_pass = r#"module Trap.Untrusted2
fn parse_trusted(buf: Slice[u8]) -> u32 {
    return buf.len
}
fn ingress(pkt: untrusted Slice[u8]) -> u32 {
    return parse_trusted(pkt)
}
"#;
    expect_sema_err(src_pass, DiagCode::UntrustedDeref);
}

#[test]
fn trap_e_loop_ctrl_rejects_break_and_continue_outside_loops() {
    let src_break = r#"module Trap.Loop1
fn stray_break() {
    break
}
"#;
    expect_sema_err(src_break, DiagCode::LoopCtrl);

    let src_continue = r#"module Trap.Loop2
fn stray_continue() {
    continue
}
"#;
    expect_sema_err(src_continue, DiagCode::LoopCtrl);
}

#[test]
fn trap_e_cap_escalation_enforces_transitive_with_and_policy_forbid() {
    let src_undeclared = r#"module Trap.Cap1
effect Clock {
    fn now() -> u64
}
fn leaf() -> u64 with [Clock] {
    return Clock.now()
}
fn sneaky_caller() -> u64 {
    return leaf()
}
"#;
    expect_sema_err(src_undeclared, DiagCode::CapEscalation);

    let src_policy_forbid = r#"module Trap.Cap2
policy [
    .forbid := [Net],
]
effect Net {
    fn ping() -> u32
}
fn disallowed() -> u32 with [Net] {
    return Net.ping()
}
"#;
    expect_sema_err(src_policy_forbid, DiagCode::CapEscalation);

    let src_missing_table_write = r#"module Trap.Cap3
table Accounts[16] { bal: u64 }
fn sneaky_write(a: mut Accounts, id: Id[Accounts]) {
    set a[id].bal <- 0
}
"#;
    expect_sema_err(src_missing_table_write, DiagCode::CapEscalation);
}

// =============================================================================
// 4. End-to-End `verid0` CLI Subcommand Tests
// =============================================================================

#[test]
fn cli_verid0_check_sema_and_outline_on_rosetta_corpus() {
    let bin = env!("CARGO_BIN_EXE_verid0");
    let dir = rosetta_dir();

    let out_check = Command::new(bin)
        .arg("check")
        .arg(&dir)
        .output()
        .expect("run verid0 check");
    assert!(
        out_check.status.success(),
        "verid0 check failed: {}",
        String::from_utf8_lossy(&out_check.stderr)
    );
    let stdout_check = String::from_utf8_lossy(&out_check.stdout);
    assert!(stdout_check.contains("01_kinematics_dsp.vd"));
    assert!(stdout_check.contains("05_verification_specs.vd"));

    let out_sema = Command::new(bin)
        .arg("sema")
        .arg(&dir)
        .output()
        .expect("run verid0 sema");
    assert!(out_sema.status.success());
    let stdout_sema = String::from_utf8_lossy(&out_sema.stdout);
    assert!(stdout_sema.contains("SEMA OK [Freeze 0.2]"));

    let out_outline = Command::new(bin)
        .arg("outline")
        .arg(dir.join("03_escrow_ledger.vd"))
        .output()
        .expect("run verid0 outline");
    assert!(out_outline.status.success());
    let stdout_outline = String::from_utf8_lossy(&out_outline.stdout);
    assert!(stdout_outline.contains("// Verid Expanded Contract Outline (.vdi)"));
    assert!(stdout_outline.contains("pub fn fund_escrow("));
}

#[test]
fn cli_verid0_agent_diag_and_hole_json_flags() {
    let bin = env!("CARGO_BIN_EXE_verid0");
    let scratch_dir = std::env::temp_dir().join("verid0_cli_test_scratch");
    let _ = fs::create_dir_all(&scratch_dir);

    let hole_file = scratch_dir.join("draft_hole.vd");
    fs::write(
        &hole_file,
        "module Draft.Hole\npub fn answer(x: u32) -> u32\nrequires x > 0\n{\n    return ?\n}\n",
    )
    .unwrap();

    let out_holes = Command::new(bin)
        .args(["check", "--hole-json"])
        .arg(&hole_file)
        .output()
        .expect("run verid0 check --hole-json");
    assert!(out_holes.status.success());
    let holes_stdout = String::from_utf8_lossy(&out_holes.stdout);
    assert!(holes_stdout.contains("\"holes\":["));
    assert!(holes_stdout.contains("\"enclosing_fn\":\"answer\""));
    assert!(holes_stdout.contains("\"expected_type\":\"u32\""));

    let bad_file = scratch_dir.join("bad_unit.vd");
    fs::write(
        &bad_file,
        "module Draft.BadUnit\nunit m\nunit s\nfn oops(a: f32[m], b: f32[s]) -> f32[m] {\n    return a + b\n}\n",
    )
    .unwrap();

    let out_diag = Command::new(bin)
        .args(["check", "--agent-diag"])
        .arg(&bad_file)
        .output()
        .expect("run verid0 check --agent-diag");
    assert!(!out_diag.status.success());
    let diag_stdout = String::from_utf8_lossy(&out_diag.stdout);
    assert!(diag_stdout.trim().starts_with("{\"code\":\"E_UNIT_MISMATCH\""));
    assert!(diag_stdout.contains("\"loc\":"));
    assert!(diag_stdout.contains("\"msg\":"));
    assert!(diag_stdout.contains("\"fix\":"));

    let _ = fs::remove_dir_all(&scratch_dir);
}

