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

