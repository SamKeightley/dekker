#![forbid(unsafe_code)]

use std::path::Path;

use dekker_dir::lower_to_dir;
use dekker_front::diag::DiagnosticBag;
use dekker_front::parse_module_for_path;
use dekker_smt::concolic::{run_guided_fuzz, GuidedFuzzConfig};

fn fuzz_source(
    filename: &str,
    source: &str,
    cfg: GuidedFuzzConfig,
) -> dekker_smt::concolic::GuidedFuzzReport {
    let mut diags = DiagnosticBag::new();
    let module = parse_module_for_path(Path::new(filename), source, &mut diags);
    assert!(
        !diags.has_errors(),
        "source `{filename}` failed to parse:\n{}",
        diags.to_human(filename)
    );
    let dir = lower_to_dir(&module, &mut diags);
    assert!(
        !diags.has_errors(),
        "source `{filename}` failed DIR lowering:\n{}",
        diags.to_human(filename)
    );
    run_guided_fuzz(&module, &dir, &cfg)
}

#[test]
fn concolic_punches_through_32bit_magic_header_guard_to_find_underflow() {
    let src = r#"
namespace Fuzz.MagicHeader;

pub u32 ParsePacket(u32 magic, u32 payload) {
    if (magic == 0xCAFEBABE && payload > 100) {
        u32 x = payload - 200;
        return x;
    }
    return 0;
}
"#;

    let report = fuzz_source(
        "magic_header.dk",
        src,
        GuidedFuzzConfig {
            max_seeds: 32,
            ..GuidedFuzzConfig::default()
        },
    );

    assert_eq!(report.targets_fuzzed, vec!["ParsePacket".to_string()]);
    assert!(
        report.smt_flips_solved >= 1,
        "expected SMT to solve at least one branch flip:\n{}",
        report.to_human("magic_header.dk")
    );
    let finding = report
        .findings
        .iter()
        .find(|f| f.function == "ParsePacket" && f.kind == "arith_underflow")
        .unwrap_or_else(|| {
            panic!(
                "expected arith_underflow finding:\n{}",
                report.to_human("magic_header.dk")
            )
        });
    assert_eq!(
        finding.inputs.get("magic").map(String::as_str),
        Some("0xCAFEBABE"),
        "expected concrete witness magic = 0xCAFEBABE: {:?}",
        finding.inputs
    );
    let payload: u32 = finding
        .inputs
        .get("payload")
        .expect("payload witness")
        .parse()
        .expect("payload must be decimal in 101..=199");
    assert!(
        (101..200).contains(&payload),
        "expected payload in 101..200, got {payload}"
    );
    assert!(
        finding.repro_snippet.contains("ParsePacket(0xCAFEBABE,"),
        "unexpected repro snippet: {}",
        finding.repro_snippet
    );

    let json = report.to_json("magic_header.dk");
    assert!(json.contains("\"function\": \"ParsePacket\""), "{json}");
    assert!(json.contains("\"kind\": \"arith_underflow\""), "{json}");
    assert!(json.contains("\"magic\": \"0xCAFEBABE\""), "{json}");
}

#[test]
fn concolic_punches_bck_slice_2byte_magic_prefix_to_hit_wire_oob() {
    let src = r#"@profile(systems)
module fuzz.wire_parser exports [parse_frame]

fn parse_frame(buf : Slice[u8]) -> u32 {
    must buf.len >= 2 else return 0
    let b0 := buf.u8(0)
    let b1 := buf.u8(1)
    if (b0 == 0x50) and (b1 == 0x4B) {
        let hdr := buf.u32_le(2)
        return hdr
    }
    return 0
}
"#;

    let report = fuzz_source(
        "wire_parser.bck",
        src,
        GuidedFuzzConfig {
            max_seeds: 48,
            ..GuidedFuzzConfig::default()
        },
    );

    assert_eq!(report.targets_fuzzed, vec!["parse_frame".to_string()]);
    assert!(
        report.smt_flips_solved >= 2,
        "expected SMT flips through len >= 2 and magic prefix:\n{}",
        report.to_human("wire_parser.bck")
    );
    let finding = report
        .findings
        .iter()
        .find(|f| f.function == "parse_frame" && f.kind == "wire_oob")
        .unwrap_or_else(|| {
            panic!(
                "expected wire_oob finding after passing 2-byte magic prefix:\n{}",
                report.to_human("wire_parser.bck")
            )
        });
    let buf_witness = finding
        .inputs
        .get("buf")
        .expect("buf witness must be recorded");
    assert!(
        buf_witness.contains("0x50, 0x4B"),
        "witness must contain the 2-byte magic prefix [0x50, 0x4B]: {buf_witness}"
    );
    assert!(
        finding
            .repro_snippet
            .contains("parse_frame(bytes([0x50, 0x4B"),
        "expected runnable .bck repro snippet: {}",
        finding.repro_snippet
    );
}

#[test]
fn concolic_punches_bck_u32_le_magic_header_bytes() {
    let src = r#"@profile(systems)
module fuzz.zip_magic exports [parse_zip]

fn parse_zip(buf : Slice[u8]) -> u32 {
    must buf.len >= 4 else return 0
    let sig := buf.u32_le(0)
    if sig == 0x504B0304 {
        let extra := buf.u32_le(4)
        return extra
    }
    return 0
}
"#;

    let report = fuzz_source(
        "zip_magic.bck",
        src,
        GuidedFuzzConfig {
            max_seeds: 32,
            ..GuidedFuzzConfig::default()
        },
    );

    let finding = report
        .findings
        .iter()
        .find(|f| f.function == "parse_zip" && f.kind == "wire_oob")
        .unwrap_or_else(|| {
            panic!(
                "expected wire_oob after punching u32_le(0) == 0x504B0304:\n{}",
                report.to_human("zip_magic.bck")
            )
        });
    let buf_witness = finding.inputs.get("buf").expect("buf witness");
    assert!(
        buf_witness.contains("0x04, 0x03, 0x4B, 0x50"),
        "little-endian bytes of 0x504B0304 must be [0x04, 0x03, 0x4B, 0x50]: {buf_witness}"
    );
}

#[test]
fn concolic_respects_requires_contracts_with_zero_false_positives() {
    let src = r#"
namespace Fuzz.Guarded;

pub u32 SafeSubtract(u32 a, u32 b)
    requires(a >= b)
    ensures(result <= a)
{
    return a - b;
}

pub u32 SafeDiv(u32 num, u32 den)
    requires(den > 0)
{
    return num / den;
}
"#;

    let report = fuzz_source(
        "guarded.dk",
        src,
        GuidedFuzzConfig {
            max_seeds: 32,
            ..GuidedFuzzConfig::default()
        },
    );

    assert_eq!(
        report.targets_fuzzed,
        vec!["SafeSubtract".to_string(), "SafeDiv".to_string()]
    );
    assert!(
        report.seeds_executed >= 4,
        "expected seeds to execute on guarded functions"
    );
    assert!(
        report.findings.is_empty(),
        "properly guarded functions must produce zero false positives:\n{}",
        report.to_human("guarded.dk")
    );
}

#[test]
fn concolic_detects_ensures_violation_and_is_deterministic() {
    let src = r#"
namespace Fuzz.EnsuresBug;

pub u32 BadClamp(u32 x)
    ensures(result <= 100)
{
    if (x == 0x1337BEEF) {
        return 101;
    }
    if (x > 100) {
        return 100;
    }
    return x;
}
"#;

    let cfg = GuidedFuzzConfig {
        max_seeds: 32,
        rng_seed: 0x0102_0304_0506_0708,
        ..GuidedFuzzConfig::default()
    };
    let r1 = fuzz_source("ensures_bug.dk", src, cfg.clone());
    let r2 = fuzz_source("ensures_bug.dk", src, cfg);

    assert_eq!(r1.findings, r2.findings);
    assert_eq!(r1.seeds_executed, r2.seeds_executed);
    assert_eq!(r1.branches_covered, r2.branches_covered);
    assert_eq!(r1.smt_flips_solved, r2.smt_flips_solved);
    assert_eq!(r1.to_json("ensures_bug.dk"), r2.to_json("ensures_bug.dk"));

    let finding = r1
        .findings
        .iter()
        .find(|f| f.function == "BadClamp" && f.kind == "ensures_violated")
        .unwrap_or_else(|| {
            panic!(
                "expected ensures_violated finding:\n{}",
                r1.to_human("ensures_bug.dk")
            )
        });
    assert_eq!(
        finding.inputs.get("x").map(String::as_str),
        Some("0x1337BEEF")
    );
}

#[test]
fn concolic_fuzzes_wire_struct_param_and_respects_refinement_types() {
    let src = r#"
namespace Fuzz.WireAndRefinement;

[Endian(Big)]
wire struct FrameHdr {
    u32 Tag;
    u32 Len;
}

type NonZeroU32 = u32 where self > 0;

pub u32 CheckWire(FrameHdr hdr) {
    if (hdr.Tag == 0xDEADBEEF && hdr.Len > 10) {
        u32 body = hdr.Len - 50;
        return body;
    }
    return 0;
}

pub u32 SafeRecip(NonZeroU32 d) {
    return 1000 / d;
}
"#;

    let report = fuzz_source(
        "wire_refinement.dk",
        src,
        GuidedFuzzConfig {
            max_seeds: 32,
            ..GuidedFuzzConfig::default()
        },
    );

    assert!(
        report.targets_fuzzed.contains(&"CheckWire".to_string()),
        "wire struct function must be auto-discovered: {:?}",
        report.targets_fuzzed
    );
    assert!(
        report.targets_fuzzed.contains(&"SafeRecip".to_string()),
        "refined-param function must be auto-discovered: {:?}",
        report.targets_fuzzed
    );
    let wire_finding = report
        .findings
        .iter()
        .find(|f| f.function == "CheckWire" && f.kind == "arith_underflow")
        .unwrap_or_else(|| {
            panic!(
                "expected arith_underflow in CheckWire:\n{}",
                report.to_human("wire_refinement.dk")
            )
        });
    assert!(
        wire_finding
            .inputs
            .get("hdr")
            .is_some_and(|v| v.contains("0xDEADBEEF")),
        "expected hdr witness with Tag = 0xDEADBEEF: {:?}",
        wire_finding.inputs
    );
    assert!(
        !report.findings.iter().any(|f| f.function == "SafeRecip"),
        "refinement type `NonZeroU32` must prevent div-by-zero false positives:\n{}",
        report.to_human("wire_refinement.dk")
    );
}

#[test]
fn concolic_evaluates_int_max_and_min_value_guards_with_zero_false_positives() {
    let src = r#"
namespace Fuzz.IntBounds;

pub u32 SafeInc(u32 a) {
    if (a == u32.MaxValue) {
        return 0;
    }
    return a + 1;
}

pub u32 SafeAdd(u32 a, u32 b) {
    if (a > u32.MaxValue - b) {
        return 0;
    }
    return a + b;
}

pub i32 SafeNeg(i32 x) {
    if (x == i32.MinValue) {
        return 0;
    }
    return -x;
}
"#;

    let report = fuzz_source(
        "int_bounds.dk",
        src,
        GuidedFuzzConfig {
            max_seeds: 32,
            ..GuidedFuzzConfig::default()
        },
    );

    assert_eq!(
        report.targets_fuzzed,
        vec![
            "SafeInc".to_string(),
            "SafeAdd".to_string(),
            "SafeNeg".to_string(),
        ]
    );
    assert!(
        report.findings.is_empty(),
        "u32.MaxValue / i32.MinValue guards must produce 0 findings:\n{}",
        report.to_human("int_bounds.dk")
    );
}

#[test]
fn concolic_bck_subslice_uses_half_open_start_end_semantics() {
    let valid_src = r#"@profile(systems)
module fuzz.subslice_valid exports [valid_subslice]

fn valid_subslice(s : Slice[u8]) -> u16 {
    must s.len >= 8 else return 0
    let sub := s.subslice(4, 6)
    return sub.u16_le(0)
}
"#;

    let valid_report = fuzz_source(
        "subslice_valid.bck",
        valid_src,
        GuidedFuzzConfig {
            max_seeds: 32,
            ..GuidedFuzzConfig::default()
        },
    );
    assert_eq!(valid_report.targets_fuzzed, vec!["valid_subslice"]);
    assert!(
        valid_report.findings.is_empty(),
        "valid s.subslice(4, 6) on len >= 8 must produce 0 findings:\n{}",
        valid_report.to_human("subslice_valid.bck")
    );

    let invalid_src = r#"@profile(systems)
module fuzz.subslice_invalid exports [invalid_subslice]

fn invalid_subslice(s : Slice[u8]) -> usize {
    must s.len >= 8 else return 0
    let sub := s.subslice(4, 2)
    return sub.len
}
"#;

    let invalid_report = fuzz_source(
        "subslice_invalid.bck",
        invalid_src,
        GuidedFuzzConfig {
            max_seeds: 32,
            ..GuidedFuzzConfig::default()
        },
    );
    assert_eq!(invalid_report.targets_fuzzed, vec!["invalid_subslice"]);
    assert!(
        invalid_report
            .findings
            .iter()
            .any(|f| f.function == "invalid_subslice" && f.kind == "slice_oob"),
        "inverted s.subslice(4, 2) must trap slice_oob:\n{}",
        invalid_report.to_human("subslice_invalid.bck")
    );
}

#[test]
fn concolic_bck_slice_get_traps_when_unguarded_and_passes_when_guarded() {
    let src = r#"@profile(systems)
module fuzz.slice_get exports [get_unguarded, get_guarded]

fn get_unguarded(s : Slice[u8], i : usize) -> u8? {
    return s.get(i)
}

fn get_guarded(s : Slice[u8], i : usize) -> u8? {
    if i < s.len {
        return s.get(i)
    }
    return none
}
"#;

    let report = fuzz_source(
        "slice_get.bck",
        src,
        GuidedFuzzConfig {
            max_seeds: 32,
            ..GuidedFuzzConfig::default()
        },
    );
    assert_eq!(
        report.targets_fuzzed,
        vec!["get_unguarded".to_string(), "get_guarded".to_string()]
    );
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.function == "get_unguarded" && f.kind == "slice_oob"),
        "unguarded s.get(i) must report slice_oob:\n{}",
        report.to_human("slice_get.bck")
    );
    assert!(
        !report.findings.iter().any(|f| f.function == "get_guarded"),
        "guarded `if i < s.len {{ return s.get(i) }}` must produce 0 findings:\n{}",
        report.to_human("slice_get.bck")
    );
}
