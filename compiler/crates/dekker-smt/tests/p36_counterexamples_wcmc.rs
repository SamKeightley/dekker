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

