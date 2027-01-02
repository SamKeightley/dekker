use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

use dekker_dir::lower_to_dir;
use dekker_front::diag::DiagnosticBag;
use dekker_front::parse_module_for_path;
use dekker_front::parser::parse_module;
use dekker_smt::budget::compute_memory_budget;
use dekker_smt::counterexample::{format_vc_counterexample, parse_z3_get_model};
use dekker_smt::{
    verify_module, verify_module_with_external_solver, verify_module_with_mode, ProofStatus,
    SolverBackend, VerifyMode,
};

fn parse_and_lower_dk(src: &str) -> (dekker_front::ast::Module, dekker_dir::DirModule) {
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("test.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("test.dk"));
    (module, dir)
}

fn parse_and_lower_bck(src: &str) -> (dekker_front::ast::Module, dekker_dir::DirModule) {
    let mut diags = DiagnosticBag::new();
    let module = parse_module_for_path(Path::new("test.bck"), src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("test.bck"));
    let dir = lower_to_dir(&module, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("test.bck"));
    (module, dir)
}

fn extract_fenced<'a>(text: &'a str, lang: &str) -> &'a str {
    let open = format!("```{lang}\n");
    text.split_once(&open)
        .and_then(|(_, rest)| rest.split_once("\n```").map(|(body, _)| body))
        .unwrap_or_else(|| panic!("expected fenced ```{lang} block in:\n{text}"))
}

#[test]
fn classic_dk_failing_ssa_wp_generates_parseable_and_lowerable_snippet_including_int_min() {
    let src = r#"
namespace Counterexample.Classic;

u32 AddUnsafe(u32 a, u32 b) {
    return a + b;
}

i32 NegUnsafe(i32 x) {
    return -x;
}

i32 DivUnsafe(i32 a, i32 b) {
    return a / b;
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let report = verify_module(&module, &dir, SolverBackend::Builtin);
    assert_eq!(report.overall_status(), "FAILED");

    for subject in ["AddUnsafe", "NegUnsafe", "DivUnsafe"] {
        let ob = report
            .obligations
            .iter()
            .find(|o| o.subject == subject && o.status == ProofStatus::Failed)
            .unwrap_or_else(|| panic!("expected failed obligation for {subject}"));
        let cex = ob
            .counterexample
            .as_deref()
            .unwrap_or_else(|| panic!("expected counterexample for {subject}"));
        let snippet = extract_fenced(cex, "dekker");
        assert!(
            snippet.contains("namespace Counterexample;")
                && snippet.contains("void ReproCounterexample()")
                && snippet.contains("i32 Main()"),
            "unexpected Classic snippet for {subject}:\n{snippet}"
        );
        assert!(
            snippet.contains(&format!("{subject}(")),
            "expected snippet to invoke `{subject}`:\n{snippet}"
        );
        let mut d = DiagnosticBag::new();
        let repro_mod = parse_module(snippet, &mut d);
        assert!(
            !d.has_errors(),
            "Classic snippet for {subject} failed to parse:\n{snippet}\n{}",
            d.to_human("repro.dk")
        );
        let repro_dir = lower_to_dir(&repro_mod, &mut d);
        assert!(
            !d.has_errors(),
            "Classic snippet for {subject} failed to lower:\n{snippet}\n{}",
            d.to_human("repro.dk")
        );
        assert!(repro_dir.functions.iter().any(|f| f.name == "Main"));
        assert!(repro_dir
            .functions
            .iter()
            .any(|f| f.name == "ReproCounterexample"));
    }

    // Explicitly verify INT_MIN (`i32::MIN`) and `i64::MIN` across all SMT encodings:
    // `#x...`, `#b...`, `(_ bvN W)`, and `(- N)`.
    let neg_fn = module
        .functions
        .iter()
        .find(|f| f.name == "NegUnsafe")
        .unwrap();
    for raw_int_min in [
        "#x80000000",
        "#b10000000000000000000000000000000",
        "(_ bv2147483648 32)",
        "(- 2147483648)",
    ] {
        let values = BTreeMap::from([("v_x_0".to_string(), raw_int_min.to_string())]);
        let formatted = format_vc_counterexample(
            &module,
            &dir,
            Some(neg_fn),
            "NegUnsafe",
            "overflow_guard",
            "SSA WP counterexample for `-x`".to_string(),
            &values,
            "(set-logic QF_BV)\n(declare-const v_x_0 (_ BitVec 32))\n(check-sat)\n",
        );
        let snippet = extract_fenced(&formatted, "dekker");
        assert!(
            snippet.contains("i32 x = (-2147483647 - 1);"),
            "expected safe i32::MIN encoding for {raw_int_min}, got:\n{snippet}"
        );
        let mut d = DiagnosticBag::new();
        let m = parse_module(snippet, &mut d);
        assert!(!d.has_errors(), "{}", d.to_human("int_min.dk"));
        let _ = lower_to_dir(&m, &mut d);
        assert!(!d.has_errors(), "{}", d.to_human("int_min.dk"));
    }

    // Verify `i64::MIN` encoding as well.
    let (i64_mod, i64_dir) = parse_and_lower_dk(
        r#"
namespace Counterexample.I64Min;
i64 Neg64(i64 v) { return -v; }
"#,
    );
    let neg64_fn = &i64_mod.functions[0];
    for raw_i64_min in ["#x8000000000000000", "(- 9223372036854775808)"] {
        let values = BTreeMap::from([("v_v_0".to_string(), raw_i64_min.to_string())]);
        let formatted = format_vc_counterexample(
            &i64_mod,
            &i64_dir,
            Some(neg64_fn),
            "Neg64",
            "overflow_guard",
            "SSA WP counterexample for `-v`".to_string(),
            &values,
            "(set-logic QF_LIA)\n(declare-const v_v_0 Int)\n(check-sat)\n",
        );
        let snippet = extract_fenced(&formatted, "dekker");
        assert!(
            snippet.contains("i64 v = (-9223372036854775807 - 1);"),
            "expected safe i64::MIN encoding for {raw_i64_min}, got:\n{snippet}"
        );
        let mut d = DiagnosticBag::new();
        let m = parse_module(snippet, &mut d);
        assert!(!d.has_errors(), "{}", d.to_human("i64_min.dk"));
        let _ = lower_to_dir(&m, &mut d);
        assert!(!d.has_errors(), "{}", d.to_human("i64_min.dk"));
    }
}

#[test]
fn clean_bck_failing_obligation_generates_parseable_and_lowerable_bck_snippet() {
    let src = r#"@profile(systems)
module demo.repro exports [div_unsafe, neg_unsafe, read_slice]

fn div_unsafe(a : u32, b : u32) -> u32 {
    return a / b
}

fn neg_unsafe(x : i32) -> i32 {
    return -x
}

fn read_slice(buf : Slice[u8], idx : usize) -> u8 {
    return buf[idx]
}
"#;
    let (module, dir) = parse_and_lower_bck(src);
    let report = verify_module(&module, &dir, SolverBackend::Builtin);
    assert_eq!(report.overall_status(), "FAILED");

    for subject in ["div_unsafe", "neg_unsafe", "read_slice"] {
        let ob = report
            .obligations
            .iter()
            .find(|o| o.subject == subject && o.status == ProofStatus::Failed)
            .unwrap_or_else(|| panic!("expected failed obligation for `{subject}`"));
        let cex = ob
            .counterexample
            .as_deref()
            .unwrap_or_else(|| panic!("expected counterexample for `{subject}`"));
        let snippet = extract_fenced(cex, "bck");
        assert!(
            snippet.contains("@profile(systems)")
                && snippet.contains("module counterexample exports [repro_counterexample]")
                && snippet.contains("fn repro_counterexample()")
                && snippet.contains("verify \"repro_counterexample\"")
                && snippet.contains("check true")
                && snippet.contains(":="),
            "unexpected Clean .bck snippet for {subject}:\n{snippet}"
        );
        let mut d = DiagnosticBag::new();
        let repro_mod = parse_module_for_path(Path::new("repro.bck"), snippet, &mut d);
        assert!(
            !d.has_errors(),
            "Clean .bck snippet for {subject} failed to parse:\n{snippet}\n{}",
            d.to_human("repro.bck")
        );
        let _ = lower_to_dir(&repro_mod, &mut d);
        assert!(
            !d.has_errors(),
            "Clean .bck snippet for {subject} failed to lower:\n{snippet}\n{}",
            d.to_human("repro.bck")
        );
    }

    // Also verify `i32::MIN` formatting inside Clean `.bck` snippet.
    let neg_fn = module
        .functions
        .iter()
        .find(|f| f.name == "neg_unsafe")
        .unwrap();
    let values = BTreeMap::from([("v_x_0".to_string(), "(- 2147483648)".to_string())]);
    let formatted = format_vc_counterexample(
        &module,
        &dir,
        Some(neg_fn),
        "neg_unsafe",
        "overflow_guard",
        "SSA WP counterexample for `-x`".to_string(),
        &values,
        "(set-logic QF_LIA)\n(declare-const v_x_0 Int)\n(check-sat)\n",
    );
    let snippet = extract_fenced(&formatted, "bck");
    assert!(
        snippet.contains("let x: i32 := (-2147483647 - 1)"),
        "expected safe i32::MIN binding in .bck snippet:\n{snippet}"
    );
    let mut d = DiagnosticBag::new();
    let repro_mod = parse_module_for_path(Path::new("repro.bck"), snippet, &mut d);
    assert!(!d.has_errors(), "{}", d.to_human("repro.bck"));
    let _ = lower_to_dir(&repro_mod, &mut d);
    assert!(!d.has_errors(), "{}", d.to_human("repro.bck"));

    // Verify uninterpreted sorts omit runnable snippets.
    let uninterpreted = BTreeMap::from([
        ("v_x_0".to_string(), "@U!0".to_string()),
        ("arr".to_string(), "(_ as-array k!0)".to_string()),
    ]);
    let omitted = format_vc_counterexample(
        &module,
        &dir,
        Some(neg_fn),
        "neg_unsafe",
        "overflow_guard",
        "uninterpreted witness".to_string(),
        &uninterpreted,
        "(set-logic QF_UF)\n(declare-const v_x_0 U)\n(check-sat)\n",
    );
    assert!(omitted.contains("witness:"));
    assert!(!omitted.contains("runnable Dekker snippet"));
    assert!(!omitted.contains("```bck"));
}

#[test]
fn parse_z3_get_model_decodes_standard_and_modern_z3_models() {
    let raw_classic = r#"
sat
(model
  (define-fun v_a_0 () (_ BitVec 32) #x80000000)
  (define-fun v_b_0 () Int (- 1))
  (define-fun v_flag_0 () Bool true)
  (define-fun v_bits_0 () (_ BitVec 4) #b1010)
  (define-fun v_idx_0 () (_ BitVec 32) (_ bv42 32))
  (define-fun helper ((x!0 Int)) Int (+ x!0 1))
)
"#;
    let parsed = parse_z3_get_model(raw_classic);
    assert_eq!(parsed.get("v_a_0").map(String::as_str), Some("#x80000000"));
    assert_eq!(parsed.get("v_b_0").map(String::as_str), Some("(- 1)"));
    assert_eq!(parsed.get("v_flag_0").map(String::as_str), Some("true"));
    assert_eq!(parsed.get("v_bits_0").map(String::as_str), Some("#b1010"));
    assert_eq!(
        parsed.get("v_idx_0").map(String::as_str),
        Some("(_ bv42 32)")
    );
    assert!(
        !parsed.contains_key("helper"),
        "non-zero-arity helper functions must be skipped"
    );

    // Z3 4.8+ omits the outer `model` head: `((define-fun ...))`.
    let raw_modern = r#"
(
  (define-fun v_x_0 () Int (- 2147483648))
  (define-fun v_u_0 () U @U!0)
  (define-fun arr () (Array Int Int) (_ as-array k!0))
)
"#;
    let parsed_modern = parse_z3_get_model(raw_modern);
    assert_eq!(
        parsed_modern.get("v_x_0").map(String::as_str),
        Some("(- 2147483648)")
    );
    assert_eq!(parsed_modern.get("v_u_0").map(String::as_str), Some("@U!0"));
    assert_eq!(
        parsed_modern.get("arr").map(String::as_str),
        Some("(_ as-array k!0)")
    );

    // Malformed s-expression returns an empty map rather than panicking.
    assert!(parse_z3_get_model("(model (define-fun broken").is_empty());

    // End-to-end: feed parsed Z3 model into `format_vc_counterexample`.
    let (module, dir) = parse_and_lower_dk(
        r#"
namespace Z3.ModelTest;
i32 DivSigned(i32 a, i32 b) { return a / b; }
"#,
    );
    let formatted = format_vc_counterexample(
        &module,
        &dir,
        Some(&module.functions[0]),
        "DivSigned",
        "overflow_guard",
        "signed division overflow".to_string(),
        &parsed,
        "(set-logic QF_BV)\n(declare-const v_a_0 (_ BitVec 32))\n(declare-const v_b_0 (_ BitVec 32))\n(check-sat)\n",
    );
    let snippet = extract_fenced(&formatted, "dekker");
    assert!(snippet.contains("i32 a = (-2147483647 - 1);"));
    assert!(snippet.contains("i32 b = -1;"));
    let mut d = DiagnosticBag::new();
    let m = parse_module(snippet, &mut d);
    assert!(!d.has_errors(), "{}", d.to_human("z3_repro.dk"));
    let _ = lower_to_dir(&m, &mut d);
    assert!(!d.has_errors(), "{}", d.to_human("z3_repro.dk"));
}

#[test]
fn wcmc_max_memory_bytes_proves_bounded_resizable_and_dag_scratch_and_refutes_overflow() {
    // Bounded `[Resizable(256)]` starts at 64 slots (`656` B) but has WCMC bound at 256 slots:
    //   256 * 8 (col) + 256 * 2 (gen) + ceil(256 / 64) * 16 (live/retired) = 2048 + 512 + 64 = 2624 B.
    // Call DAG:
    //   Main (scratch 1024) -> if (c) { BranchA (scratch 2048) } else { BranchB (scratch 4096) }
    //   Total flat scratch = 7168 B, but peak call-DAG scratch = 1024 + 4096 = 5120 B!
    // Stack: Main (64+32+4+16-aligned = 112) + BranchB (64+32=96) = 208 B (let's read exact from report).
    let src_pass = r#"
[ModulePolicy(MaxMemoryBytes = 16384)]
namespace Wcmc.BoundedPass;

[Resizable(256)]
region Items[64] {
    u64 Value;
}

void BranchA() {
    using var s = Arena.Scratch(2048);
}

void BranchB() {
    using var s = Arena.Scratch(4096);
}

void Main(bool c) {
    using var outer = Arena.Scratch(1024);
    if (c) {
        BranchA();
    } else {
        BranchB();
    }
}
"#;
    let (module, dir) = parse_and_lower_dk(src_pass);
    let budget = compute_memory_budget(&module, &dir);
    assert_eq!(budget.max_memory_limit, Some(16_384));
    assert!(budget.unbounded_resizable_regions.is_empty());
    assert_eq!(budget.total_scratch_arena_bytes, 7_168);
    assert_eq!(budget.peak_scratch_arena_bytes, 5_120);

    let report = verify_module(&module, &dir, SolverBackend::Builtin);
    let mem_ob = report
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .expect("expected memory_budget obligation");
    assert_eq!(mem_ob.status, ProofStatus::Proven, "{mem_ob:?}");
    assert!(mem_ob.smt2_script.contains("(set-logic QF_LIA)"));
    assert!(mem_ob
        .smt2_script
        .contains("(declare-const peak_stack Int)"));
    assert!(mem_ob
        .smt2_script
        .contains("(declare-const region_bytes Int)"));
    assert!(mem_ob
        .smt2_script
        .contains("(assert (= region_bytes 2624))"));
    assert!(mem_ob
        .smt2_script
        .contains("(assert (= peak_scratch 5120))"));
    assert!(mem_ob.smt2_script.contains("(assert (= max_mem 16384))"));

    // Now set `MaxMemoryBytes = 6500`: would pass if using initial capacity 64 (656 + 5120 + ~192 = 5968),
    // but MUST FAIL under WCMC using bounded `resizable_max_capacity = 256` (2624 + 5120 + stack > 6500)!
    let src_fail = src_pass.replace("MaxMemoryBytes = 16384", "MaxMemoryBytes = 6500");
    let (fail_mod, fail_dir) = parse_and_lower_dk(&src_fail);
    let fail_report = verify_module(&fail_mod, &fail_dir, SolverBackend::Builtin);
    let fail_ob = fail_report
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .expect("expected memory_budget obligation");
    assert_eq!(fail_ob.status, ProofStatus::Failed);
    let cex = fail_ob
        .counterexample
        .as_deref()
        .expect("expected byte breakdown counterexample");
    assert!(
        cex.contains("stack=")
            && cex.contains("regions=2624")
            && cex.contains("overlay_saved=0")
            && cex.contains("scratch=5120")
            && cex.contains("channels=0")
            && cex.contains("> MaxMemoryBytes=6500"),
        "expected full component breakdown, got:\n{cex}"
    );

    // Dev mode downgrades `Failed` to `CheckedTrap`.
    let dev_report = verify_module_with_mode(
        &fail_mod,
        &fail_dir,
        SolverBackend::Builtin,
        VerifyMode::Dev,
    );
    let dev_ob = dev_report
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .unwrap();
    assert_eq!(dev_ob.status, ProofStatus::CheckedTrap);
}

#[test]
fn wcmc_max_memory_bytes_fails_closed_on_recursion_and_unbounded_resizable() {
    // 1. Recursion -> fail closed!
    let rec_src = r#"
[ModulePolicy(MaxMemoryBytes = 1048576)]
namespace Wcmc.Recursive;

void Spin(u64 n) {
    if (n > 0) {
        Spin(n - 1);
    }
}
"#;
    let (rec_mod, rec_dir) = parse_and_lower_dk(rec_src);
    let rec_report = verify_module(&rec_mod, &rec_dir, SolverBackend::Builtin);
    let rec_ob = rec_report
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .expect("expected memory_budget obligation");
    assert_eq!(rec_ob.status, ProofStatus::Failed);
    assert!(rec_ob.smt2_script.contains("(set-logic QF_LIA)"));
    assert!(rec_ob
        .smt2_script
        .contains("(declare-const unbounded_memory Bool)"));
    assert!(rec_ob.smt2_script.contains("(assert unbounded_memory)"));
    assert!(
        rec_ob.description.contains("Spin")
            && rec_ob
                .counterexample
                .as_deref()
                .is_some_and(|c| c.contains("Spin")),
        "expected recursive function `Spin` named in diagnostic: {rec_ob:?}"
    );

    // 2. Unbounded `[Resizable]` region (missing Max capacity) -> fail closed!
    let unb_src = r#"
[ModulePolicy(MaxMemoryBytes = 1048576)]
namespace Wcmc.UnboundedResizable;

[Resizable]
region Growable[64] {
    u64 Payload;
}

void Main() {}
"#;
    let (unb_mod, unb_dir) = parse_and_lower_dk(unb_src);
    let unb_budget = compute_memory_budget(&unb_mod, &unb_dir);
    assert_eq!(unb_budget.unbounded_resizable_regions, vec!["Growable"]);

    let unb_report = verify_module(&unb_mod, &unb_dir, SolverBackend::Builtin);
    let unb_ob = unb_report
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .expect("expected memory_budget obligation");
    assert_eq!(unb_ob.status, ProofStatus::Failed);
    assert!(unb_ob
        .smt2_script
        .contains("(declare-const unbounded_memory Bool)"));
    assert!(unb_ob.smt2_script.contains("(assert unbounded_memory)"));
    assert!(
        unb_ob.description.contains("Growable")
            && unb_ob
                .counterexample
                .as_deref()
                .is_some_and(|c| c.contains("Growable")),
        "expected unbounded region `Growable` named in diagnostic: {unb_ob:?}"
    );
}

#[test]
fn max_stack_and_max_memory_emit_qf_lia_and_solve_via_builtin_and_z3_double() {
    let src = r#"
[ModulePolicy(MaxStackBytes = 256, MaxMemoryBytes = 32768)]
namespace Budget.Z3Double;

region Jobs[64] {
    u64 Cost;
}

void Leaf(u64 x) {
    u64 tmp = x;
}

void Root(u64 x) {
    using var ch = Channel<OwnedId<Jobs>, 64>.Init();
    Leaf(x);
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let budget = compute_memory_budget(&module, &dir);
    assert_eq!(budget.total_channel_vm_bytes, 12_288);

    // 1. Builtin solver proves both `stack_budget` and `memory_budget` with genuine QF_LIA scripts.
    // Note: Root frame = align(64 + 8 + 320, 16) = 400 bytes > 256 -> stack_budget fails, memory_budget proves.
    let builtin_report = verify_module(&module, &dir, SolverBackend::Builtin);
    let stack_ob = builtin_report
        .obligations
        .iter()
        .find(|o| o.kind == "stack_budget")
        .expect("expected stack_budget");
    assert_eq!(stack_ob.status, ProofStatus::Failed);
    assert!(stack_ob.smt2_script.contains("(set-logic QF_LIA)"));
    assert!(stack_ob.smt2_script.contains("(declare-const frame_0 Int)"));
    assert!(stack_ob.smt2_script.contains("(declare-const frame_1 Int)"));
    assert!(stack_ob
        .smt2_script
        .contains("(assert (> (+ frame_0 frame_1) max_stack))"));

    let mem_ob = builtin_report
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .expect("expected memory_budget");
    assert_eq!(mem_ob.status, ProofStatus::Proven);
    assert!(mem_ob.smt2_script.contains("(set-logic QF_LIA)"));
    assert!(mem_ob
        .smt2_script
        .contains("(assert (= channel_bytes 12288))"));

    // 2. External Z3 test double receives the QF_LIA scripts and decides them deterministically.
    let src_fit = src.replace("MaxStackBytes = 256", "MaxStackBytes = 1024");
    let (fit_mod, fit_dir) = parse_and_lower_dk(&src_fit);
    let seen_scripts: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let seen_clone = Rc::clone(&seen_scripts);
    let z3_unsat_double = move |script: &str| -> Option<(bool, Option<String>)> {
        seen_clone.borrow_mut().push(script.to_string());
        Some((true, None))
    };
    let z3_report = verify_module_with_external_solver(
        &fit_mod,
        &fit_dir,
        SolverBackend::Z3,
        VerifyMode::Release,
        Some(&z3_unsat_double),
    );
    let z3_stack = z3_report
        .obligations
        .iter()
        .find(|o| o.kind == "stack_budget")
        .unwrap();
    let z3_mem = z3_report
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .unwrap();
    assert_eq!(z3_stack.status, ProofStatus::Proven);
    assert_eq!(z3_stack.solver, "z3_smtlib2");
    assert_eq!(z3_mem.status, ProofStatus::Proven);
    assert_eq!(z3_mem.solver, "z3_smtlib2");
    let recorded = seen_scripts.borrow();
    assert!(
        recorded
            .iter()
            .any(|s| s.contains("MaxStackBytes") && s.contains("(set-logic QF_LIA)")),
        "external Z3 double should receive stack_budget QF_LIA script"
    );
    assert!(
        recorded
            .iter()
            .any(|s| s.contains("MaxMemoryBytes") && s.contains("(set-logic QF_LIA)")),
        "external Z3 double should receive memory_budget QF_LIA script"
    );

    // 3. External Z3 test double returning `sat` fails both obligations and preserves breakdown.
    let z3_sat_double = |_script: &str| -> Option<(bool, Option<String>)> {
        Some((
            false,
            Some("(model (define-fun max_mem () Int 10))".to_string()),
        ))
    };
    let z3_fail = verify_module_with_external_solver(
        &fit_mod,
        &fit_dir,
        SolverBackend::Z3,
        VerifyMode::Release,
        Some(&z3_sat_double),
    );
    assert_eq!(
        z3_fail
            .obligations
            .iter()
            .find(|o| o.kind == "stack_budget")
            .unwrap()
            .status,
        ProofStatus::Failed
    );
    let z3_fail_mem = z3_fail
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .unwrap();
    assert_eq!(z3_fail_mem.status, ProofStatus::Failed);
    assert!(z3_fail_mem
        .counterexample
        .as_deref()
        .is_some_and(|c| c.contains("MaxMemoryBytes=32768")));
}

#[test]
fn clean_bck_fixed_slabs_spsc_ring_and_max_scratch_are_accounted_in_budget() {
    let src = r#"@profile(systems)
module budget.bck_slabs exports [Node, run]

schema Node {
    id : u64
    weight : u32
}

@max_scratch 512
fn run() {
    var col : Columnar[u64, 32] := columnar_fixed()
    var ring : SpscRing[u32, 16] := spsc_new()
    var nodes : topology[Node, 8] @G := topology_new()
    return
}
"#;
    let (module, dir) = parse_and_lower_bck(src);
    let rep = compute_memory_budget(&module, &dir);
    // Columnar[u64, 32]: align(32*8 + 8, 8) = 264 B
    // topology[Node, 8]: Node = align(8 + 4, 8) = 16 B -> align(8*(16 + 5) + 4, 8) = align(172, 8) = 176 B
    // Total bck slab bytes = 264 + 176 = 440 B
    assert_eq!(rep.total_region_bytes, 440);
    // SpscRing[u32, 16]: align(16*4 + 24, 8) = 88 B
    assert_eq!(rep.total_channel_vm_bytes, 88);
    // `@max_scratch 512`
    assert_eq!(rep.peak_scratch_arena_bytes, 512);
}

#[test]
fn wcmc_non_literal_const_expr_and_dynamic_arena_scratch_fail_closed() {
    // 1. Module `const` identifier `OneMbConst` in `Arena.Scratch(OneMbConst)` must be counted accurately.
    let src_const = r#"
[ModulePolicy(MaxMemoryBytes = 65536)]
namespace Wcmc.ConstScratch;

const u64 OneMbConst = 1048576;

void Main() {
    using var s = Arena.Scratch(OneMbConst);
}
"#;
    let (m_const, d_const) = parse_and_lower_dk(src_const);
    let b_const = compute_memory_budget(&m_const, &d_const);
    assert!(b_const.unbounded_scratch_sites.is_empty());
    assert_eq!(b_const.peak_scratch_arena_bytes, 1_048_576);
    assert_eq!(b_const.total_scratch_arena_bytes, 1_048_576);
    let rep_const = verify_module(&m_const, &d_const, SolverBackend::Builtin);
    let ob_const = rep_const
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .expect("expected memory_budget obligation");
    assert_eq!(ob_const.status, ProofStatus::Failed);
    assert!(ob_const
        .counterexample
        .as_deref()
        .is_some_and(|c| c.contains("scratch=1048576") && c.contains("> MaxMemoryBytes=65536")));

    // Raising the budget above 1 MB + stack proves it.
    let src_const_ok = src_const.replace("MaxMemoryBytes = 65536", "MaxMemoryBytes = 2097152");
    let (m_const_ok, d_const_ok) = parse_and_lower_dk(&src_const_ok);
    let rep_const_ok = verify_module(&m_const_ok, &d_const_ok, SolverBackend::Builtin);
    let ob_const_ok = rep_const_ok
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .unwrap();
    assert_eq!(ob_const_ok.status, ProofStatus::Proven, "{ob_const_ok:?}");

    // 2. Constant arithmetic `Arena.Scratch(4 * 1024)` must evaluate to 4096 bytes.
    let src_arith = r#"
[ModulePolicy(MaxMemoryBytes = 2048)]
namespace Wcmc.ArithScratch;

void Main() {
    using var s = Arena.Scratch(4 * 1024);
}
"#;
    let (m_arith, d_arith) = parse_and_lower_dk(src_arith);
    let b_arith = compute_memory_budget(&m_arith, &d_arith);
    assert!(b_arith.unbounded_scratch_sites.is_empty());
    assert_eq!(b_arith.peak_scratch_arena_bytes, 4_096);
    assert_eq!(b_arith.total_scratch_arena_bytes, 4_096);
    let rep_arith = verify_module(&m_arith, &d_arith, SolverBackend::Builtin);
    let ob_arith = rep_arith
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .unwrap();
    assert_eq!(ob_arith.status, ProofStatus::Failed);
    assert!(ob_arith
        .counterexample
        .as_deref()
        .is_some_and(|c| c.contains("scratch=4096") && c.contains("> MaxMemoryBytes=2048")));

    // 3. Dynamic runtime variable `Arena.Scratch(n)` MUST fail closed (never `Proven`)!
    let src_dyn = r#"
[ModulePolicy(MaxMemoryBytes = 1073741824)]
namespace Wcmc.DynScratch;

void DynScratch(u64 n) {
    using var s = Arena.Scratch(n);
}
"#;
    let (m_dyn, d_dyn) = parse_and_lower_dk(src_dyn);
    let b_dyn = compute_memory_budget(&m_dyn, &d_dyn);
    assert_eq!(b_dyn.unbounded_scratch_sites, vec!["DynScratch"]);
    let rep_dyn = verify_module(&m_dyn, &d_dyn, SolverBackend::Builtin);
    let ob_dyn = rep_dyn
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .unwrap();
    assert_eq!(ob_dyn.status, ProofStatus::Failed);
    assert!(ob_dyn
        .smt2_script
        .contains("(declare-const unbounded_memory Bool)"));
    assert!(
        ob_dyn.description.contains("DynScratch")
            && ob_dyn
                .counterexample
                .as_deref()
                .is_some_and(|c| c.contains("DynScratch")),
        "expected function name `DynScratch` in diagnostic: {ob_dyn:?}"
    );
    let dev_dyn = verify_module_with_mode(&m_dyn, &d_dyn, SolverBackend::Builtin, VerifyMode::Dev);
    assert_eq!(
        dev_dyn
            .obligations
            .iter()
            .find(|o| o.kind == "memory_budget")
            .unwrap()
            .status,
        ProofStatus::CheckedTrap
    );
}

#[test]
fn wcmc_simultaneous_region_instances_multiply_region_bytes() {
    // `Buf[128]` single instance: 128*8 (col) + 128*2 (gen) + 2*16 (live/retired) = 1312 B.
    // Two simultaneously live instances (`using var a = Buf.Init(); using var b = Buf.Init();`) = 2624 B.
    // `MaxMemoryBytes = 2000` fits 1x `Buf` (1312 + stack) but MUST FAIL for 2x `Buf` (2624 + stack)!
    let src_two = r#"
[ModulePolicy(MaxMemoryBytes = 2000)]
namespace Wcmc.MultiInstance;

region Buf[128] {
    u64 Val;
}

void Main() {
    using var a = Buf.Init();
    using var b = Buf.Init();
    Print(a.LiveCount + b.LiveCount);
}
"#;
    let (m_two, d_two) = parse_and_lower_dk(src_two);
    let b_two = compute_memory_budget(&m_two, &d_two);
    assert_eq!(b_two.total_region_bytes, 1_312);

    let rep_two = verify_module(&m_two, &d_two, SolverBackend::Builtin);
    let ob_two = rep_two
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .expect("expected memory_budget obligation");
    assert_eq!(ob_two.status, ProofStatus::Failed);
    assert!(
        ob_two
            .counterexample
            .as_deref()
            .is_some_and(|c| c.contains("regions=2624") && c.contains("> MaxMemoryBytes=2000")),
        "expected 2x region bytes (2624) in counterexample: {ob_two:?}"
    );

    // Budget fitting 2x `Buf` + stack proves cleanly.
    let src_two_ok = src_two.replace("MaxMemoryBytes = 2000", "MaxMemoryBytes = 4096");
    let (m_two_ok, d_two_ok) = parse_and_lower_dk(&src_two_ok);
    let rep_two_ok = verify_module(&m_two_ok, &d_two_ok, SolverBackend::Builtin);
    assert_eq!(
        rep_two_ok
            .obligations
            .iter()
            .find(|o| o.kind == "memory_budget")
            .unwrap()
            .status,
        ProofStatus::Proven
    );

    // Cross-call simultaneous instances (`Parent` holds `a` while calling `Child` which holds `b`) => 2x.
    let src_call = r#"
[ModulePolicy(MaxMemoryBytes = 2000)]
namespace Wcmc.CrossCallInstance;

region Buf[128] {
    u64 Val;
}

void Child() {
    using var b = Buf.Init();
    Print(b.LiveCount);
}

void Parent() {
    using var a = Buf.Init();
    Child();
    Print(a.LiveCount);
}
"#;
    let (m_call, d_call) = parse_and_lower_dk(src_call);
    let rep_call = verify_module(&m_call, &d_call, SolverBackend::Builtin);
    let ob_call = rep_call
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .unwrap();
    assert_eq!(ob_call.status, ProofStatus::Failed);
    assert!(ob_call
        .counterexample
        .as_deref()
        .is_some_and(|c| c.contains("regions=2624")));

    // Mutually exclusive branches (`if/else`) only keep 1 live instance at a time => 1x (1312 B).
    let src_excl = r#"
[ModulePolicy(MaxMemoryBytes = 2000)]
namespace Wcmc.ExclusiveInstance;

region Buf[128] {
    u64 Val;
}

void Main(bool c) {
    if (c) {
        using var a = Buf.Init();
        Print(a.LiveCount);
    } else {
        using var b = Buf.Init();
        Print(b.LiveCount);
    }
}
"#;
    let (m_excl, d_excl) = parse_and_lower_dk(src_excl);
    let rep_excl = verify_module(&m_excl, &d_excl, SolverBackend::Builtin);
    let ob_excl = rep_excl
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .unwrap();
    assert_eq!(ob_excl.status, ProofStatus::Proven, "{ob_excl:?}");
    assert!(ob_excl
        .smt2_script
        .contains("(assert (= region_bytes 1312))"));
}

#[test]
fn wcmc_parallel_block_sums_concurrent_scratch_allocations() {
    // Concurrent callees inside `parallel { WorkerA(); WorkerB(); }` with outer 1024 B scratch:
    // peak = 1024 + (4096 + 2048) = 7168 B (NOT 1024 + max(4096, 2048) = 5120 B).
    let src = r#"
[ModulePolicy(MaxMemoryBytes = 6000)]
namespace Wcmc.ParallelScratch;

void WorkerA() {
    using var s = Arena.Scratch(4096);
}

void WorkerB() {
    using var s = Arena.Scratch(2048);
}

void Main() {
    using var outer = Arena.Scratch(1024);
    parallel {
        WorkerA();
        WorkerB();
    }
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let budget = compute_memory_budget(&module, &dir);
    assert_eq!(budget.peak_scratch_arena_bytes, 7_168);

    let rep = verify_module(&module, &dir, SolverBackend::Builtin);
    let ob = rep
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .expect("expected memory_budget obligation");
    assert_eq!(ob.status, ProofStatus::Failed);
    assert!(
        ob.counterexample
            .as_deref()
            .is_some_and(|c| c.contains("scratch=7168") && c.contains("> MaxMemoryBytes=6000")),
        "expected summed parallel scratch 7168 in counterexample: {ob:?}"
    );

    // Direct scratch allocations as concurrent branches inside `parallel { ... }` also sum.
    let src_direct = r#"
[ModulePolicy(MaxMemoryBytes = 6000)]
namespace Wcmc.ParallelDirectScratch;

void Main() {
    parallel {
        using var a = Arena.Scratch(4096);
        using var b = Arena.Scratch(4096);
    }
}
"#;
    let (m_dir, d_dir) = parse_and_lower_dk(src_direct);
    let b_dir = compute_memory_budget(&m_dir, &d_dir);
    assert_eq!(b_dir.peak_scratch_arena_bytes, 8_192);
    let rep_dir = verify_module(&m_dir, &d_dir, SolverBackend::Builtin);
    assert_eq!(
        rep_dir
            .obligations
            .iter()
            .find(|o| o.kind == "memory_budget")
            .unwrap()
            .status,
        ProofStatus::Failed
    );
}

#[test]
fn wcmc_bck_columnar_new_accounts_for_default_cap_times_element_size() {
    // `BigStruct` has 4 x `u64` = 32 bytes -> `columnar_new[BigStruct]()` uses
    // `DEFAULT_BCK_POOL_CAP = 256` matching `bck_emit.rs` -> `256 * 32 + 8 = 8200` bytes.
    let src = r#"@profile(systems)
module budget.bck_columnar_new exports [BigStruct, run]

schema BigStruct {
    a : u64
    b : u64
    c : u64
    d : u64
}

fn run() {
    let xs := columnar_new[BigStruct]()
    return
}
"#;
    let (module, mut dir) = parse_and_lower_bck(src);
    let rep = compute_memory_budget(&module, &dir);
    assert_eq!(
        rep.peak_scratch_arena_bytes,
        256 * 32 + 8,
        "columnar_new[BigStruct]() must account for 256 * sizeof(BigStruct) + 8 = 8200 B"
    );

    // Enforce `MaxMemoryBytes = 4096`: MUST FAIL at 8200 B!
    dir.policy.max_memory_bytes = Some(4_096);
    let fail_rep = verify_module(&module, &dir, SolverBackend::Builtin);
    let fail_ob = fail_rep
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .expect("expected memory_budget obligation");
    assert_eq!(fail_ob.status, ProofStatus::Failed);
    assert!(fail_ob
        .counterexample
        .as_deref()
        .is_some_and(|c| c.contains("scratch=8200") && c.contains("> MaxMemoryBytes=4096")));

    // Enforce `MaxMemoryBytes = 16384`: fits 8200 B + stack frame cleanly -> Proven.
    dir.policy.max_memory_bytes = Some(16_384);
    let pass_rep = verify_module(&module, &dir, SolverBackend::Builtin);
    let pass_ob = pass_rep
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .unwrap();
    assert_eq!(pass_ob.status, ProofStatus::Proven, "{pass_ob:?}");

    // 1-arg omitted-cap `spsc_ring[u32]()` and `topology[BigStruct]()` default to 256 slots too.
    let src_default_pools = r#"@profile(systems)
module budget.bck_default_pools exports [BigStruct, run]

schema BigStruct {
    a : u64
    b : u64
    c : u64
    d : u64
}

fn run() {
    var ring := spsc_new[u32]()
    var pool := topology_new[BigStruct]()
    return
}
"#;
    let (m_dp, d_dp) = parse_and_lower_bck(src_default_pools);
    let b_dp = compute_memory_budget(&m_dp, &d_dp);
    // SpscRing[u32, 256]: align(256*4 + 24, 8) = 1048 B
    assert_eq!(b_dp.total_channel_vm_bytes, 256 * 4 + 24);
    // topology[BigStruct, 256]: align(256*(32+5) + 4, 8) = align(9476, 8) = 9480 B
    assert_eq!(b_dp.total_region_bytes, 9_480);
}

#[test]
fn wcmc_for_range_and_with_binders_shadow_module_const_in_arena_scratch() {
    let src = r#"
[ModulePolicy(MaxMemoryBytes = 1024)]
namespace Wcmc.ShadowLoop;

void Main(u64 n) {
    u64 sz = 16;
    for (var sz in 0..n) {
        using var s = Arena.Scratch(sz);
    }
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let budget = compute_memory_budget(&module, &dir);
    assert_eq!(
        budget.unbounded_scratch_sites,
        vec!["Main"],
        "for-range loop binder `sz` must shadow outer constant `sz = 16`"
    );
    let rep = verify_module(&module, &dir, SolverBackend::Builtin);
    let ob = rep
        .obligations
        .iter()
        .find(|o| o.kind == "memory_budget")
        .expect("expected memory_budget obligation");
    assert_eq!(ob.status, ProofStatus::Failed);
}

#[test]
fn dmeta_verified_extern_skips_todo_hole_while_unverified_and_spoofed_fail_closed() {
    use dekker_dir::dmeta::{decode_dmeta, encode_dmeta};
    use dekker_dir::sha256::sha256;

    let lib_src = r#"
[ModulePolicy(Deterministic = true)]
namespace Demo.VerifiedDep;
pub u32 DoubleSafe(u32 x) requires(x < 1000) ensures(result == x + x) {
    return x + x;
}
"#;
    let (lib_mod, lib_dir) = parse_and_lower_dk(lib_src);

    // 1. Proof-verified `.dmeta` stub passes `verify_module_with_mode(..., Release)` with zero `todo_hole`.
    let verified_bytes = encode_dmeta(
        &lib_mod,
        &lib_dir,
        "demo.verified_dep",
        "0.1.0",
        sha256(b"own"),
        sha256(b"pkg"),
        1,
        true,
        &[],
    );
    let verified_art = decode_dmeta(&verified_bytes).expect("decode verified .dmeta");
    let mut diags = DiagnosticBag::new();
    let verified_dir = lower_to_dir(&verified_art.stub_module, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("stub.dk"));
    let verified_rep = verify_module_with_mode(
        &verified_art.stub_module,
        &verified_dir,
        SolverBackend::Builtin,
        VerifyMode::Release,
    );
    assert!(
        !verified_rep
            .obligations
            .iter()
            .any(|o| o.kind == "todo_hole"),
        "proof-verified .dmeta stub must not emit todo_hole: {:?}",
        verified_rep.obligations
    );
    assert!(!verified_rep.has_unimplemented());
    assert!(!verified_rep.has_failures());

    // 2. Unverified `.dmeta` stub (`proof_verified = false`) MUST fail closed with `todo_hole`.
    let unverified_bytes = encode_dmeta(
        &lib_mod,
        &lib_dir,
        "demo.verified_dep",
        "0.1.0",
        sha256(b"own"),
        sha256(b"pkg"),
        1,
        false,
        &[],
    );
    let unverified_art = decode_dmeta(&unverified_bytes).expect("decode unverified .dmeta");
    let mut u_diags = DiagnosticBag::new();
    let unverified_dir = lower_to_dir(&unverified_art.stub_module, &mut u_diags);
    assert!(!u_diags.has_errors(), "{}", u_diags.to_human("stub_u.dk"));
    let unverified_rep = verify_module_with_mode(
        &unverified_art.stub_module,
        &unverified_dir,
        SolverBackend::Builtin,
        VerifyMode::Release,
    );
    assert!(
        unverified_rep
            .obligations
            .iter()
            .any(|o| o.kind == "todo_hole" && o.status == ProofStatus::Unimplemented),
        "unverified .dmeta stub must stay fail-closed with todo_hole: {:?}",
        unverified_rep.obligations
    );

    // 3. Source-authored `[__dmeta_verified_extern] ... todo;` with the EXACT SAME
    //    namespace, policy, and signature as the cached genuine `.dmeta` stub MUST still
    //    fail closed (no proof-cache key collision bypass!).
    let spoof_same_sig_src = r#"
[ModulePolicy(Deterministic = true)]
namespace Demo.VerifiedDep;
[__dmeta_verified_extern]
pub u32 DoubleSafe(u32 x) requires(x < 1000) ensures(result == x + x) todo;
"#;
    let (spoof_mod, spoof_dir) = parse_and_lower_dk(spoof_same_sig_src);
    let spoof_rep = verify_module_with_mode(
        &spoof_mod,
        &spoof_dir,
        SolverBackend::Builtin,
        VerifyMode::Release,
    );
    assert!(
        spoof_rep
            .obligations
            .iter()
            .any(|o| o.kind == "todo_hole" && o.status == ProofStatus::Unimplemented),
        "source-spoofed [__dmeta_verified_extern] matching cached .dmeta signature must fail closed: {:?}",
        spoof_rep.obligations
    );

    // 4. Reverse order (spoof verified first, then genuine `.dmeta` verified extern):
    //    spoofed cache entry MUST NOT poison genuine `.dmeta` verification!
    let spoof_rev_src = r#"
[ModulePolicy(Deterministic = true)]
namespace Demo.VerifiedDepRev;
[__dmeta_verified_extern]
pub u32 DoubleSafe(u32 x) requires(x < 1000) ensures(result == x + x) todo;
"#;
    let (spoof_rev_mod, spoof_rev_dir) = parse_and_lower_dk(spoof_rev_src);
    let spoof_rev_rep = verify_module_with_mode(
        &spoof_rev_mod,
        &spoof_rev_dir,
        SolverBackend::Builtin,
        VerifyMode::Release,
    );
    assert!(spoof_rev_rep
        .obligations
        .iter()
        .any(|o| o.kind == "todo_hole" && o.status == ProofStatus::Unimplemented));

    let lib_rev_src = r#"
[ModulePolicy(Deterministic = true)]
namespace Demo.VerifiedDepRev;
pub u32 DoubleSafe(u32 x) requires(x < 1000) ensures(result == x + x) {
    return x + x;
}
"#;
    let (lib_rev_mod, lib_rev_dir) = parse_and_lower_dk(lib_rev_src);
    let verified_rev_bytes = encode_dmeta(
        &lib_rev_mod,
        &lib_rev_dir,
        "demo.verified_dep_rev",
        "0.1.0",
        sha256(b"own_rev"),
        sha256(b"pkg_rev"),
        1,
        true,
        &[],
    );
    let verified_rev_art = decode_dmeta(&verified_rev_bytes).expect("decode rev verified .dmeta");
    let mut rev_diags = DiagnosticBag::new();
    let verified_rev_dir = lower_to_dir(&verified_rev_art.stub_module, &mut rev_diags);
    assert!(!rev_diags.has_errors(), "{}", rev_diags.to_human("rev.dk"));
    let verified_rev_rep = verify_module_with_mode(
        &verified_rev_art.stub_module,
        &verified_rev_dir,
        SolverBackend::Builtin,
        VerifyMode::Release,
    );
    assert!(
        !verified_rev_rep.has_unimplemented() && !verified_rev_rep.has_failures(),
        "prior spoofed source must not poison proof cache for genuine verified .dmeta stub: {:?}",
        verified_rev_rep.obligations
    );
}

#[test]
fn z3_injected_get_model_produces_runnable_dekker_counterexample() {
    let src = r#"
namespace Demo.Z3Model;

pub u32 UnsafeAdd(u32 a, u32 b) {
    return a + b;
}
"#;
    let (module, dir) = parse_and_lower_dk(src);
    let z3_sat_double = |_script: &str| -> Option<(bool, Option<String>)> {
        Some((
            false,
            Some(
                "(model\n  (define-fun v_a_0 () (_ BitVec 32) #xffffffff)\n  (define-fun v_b_0 () (_ BitVec 32) #x00000001)\n)"
                    .to_string(),
            ),
        ))
    };
    let rep = verify_module_with_external_solver(
        &module,
        &dir,
        SolverBackend::Z3,
        VerifyMode::Release,
        Some(&z3_sat_double),
    );
    let ob = rep
        .obligations
        .iter()
        .find(|o| o.subject == "UnsafeAdd" && o.status == ProofStatus::Failed)
        .expect("expected failed UnsafeAdd obligation");
    assert_eq!(ob.status, ProofStatus::Failed);
    assert_eq!(ob.solver, "z3_smtlib2");
    let cex = ob
        .counterexample
        .as_deref()
        .expect("expected runnable counterexample from Z3 get-model");
    assert!(
        cex.contains("```dekker")
            && cex.contains("UnsafeAdd(")
            && cex.contains("4294967295")
            && cex.contains("1"),
        "expected runnable Dekker snippet parsed from Z3 (get-model), got:\n{cex}"
    );
}
