use std::path::PathBuf;

use dekker_dir::lower_to_dir;
use dekker_front::bck_parser::parse_bck_module;
use dekker_front::diag::DiagnosticBag;
use dekker_front::parser::parse_module;
use dekker_smt::ssa_cfg::{lower_fn_to_ssa_cfg, SafetyCheckKind, SsaInst};
use dekker_smt::tier0_bounds::{analyze_tier0_bounds, check_module_tier0_wire_bounds, Tier0Reason};
use dekker_smt::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};

fn lower_fn(src: &str, name: &str) -> dekker_smt::ssa_cfg::SsaFnCfg {
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("t.dk"));
    let dir = lower_to_dir(&module, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("t.dk"));
    let f = module.functions.iter().find(|f| f.name == name).unwrap();
    lower_fn_to_ssa_cfg(f, name, None, &module, &dir).expect("lower")
}

fn lower_bck_fn(src: &str, name: &str) -> dekker_smt::ssa_cfg::SsaFnCfg {
    let mut diags = DiagnosticBag::new();
    let module = parse_bck_module(src, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("t.bck"));
    let dir = lower_to_dir(&module, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("t.bck"));
    let f = module.functions.iter().find(|f| f.name == name).unwrap();
    lower_fn_to_ssa_cfg(f, name, None, &module, &dir).expect("lower bck")
}

#[test]
fn diamond_cfg_builds_phi_and_idoms() {
    let src = r#"
namespace T;
u64 Pick(u64 x, bool c) {
    u64 y = 0;
    if (c) { y = x; } else { y = 1; }
    return y;
}
"#;
    let cfg = lower_fn(src, "Pick");
    assert!(cfg.blocks.len() >= 4);
    assert!(cfg
        .blocks
        .iter()
        .any(|b| !b.phis.is_empty() || b.idom.is_some()));
}

#[test]
fn coalesces_span_bounds_and_div_guarded_mul() {
    let src = r#"
namespace T;
u64 Guarded(u64 price, u64 qty) {
    if (qty == 0 || price > u64.MaxValue / qty) { return 0; }
    return price * qty;
}
"#;
    let cfg = lower_fn(src, "Guarded");
    let report = analyze_tier0_bounds(&cfg);
    assert!(
        report
            .discharged
            .values()
            .any(|r| *r == Tier0Reason::AlgebraicDivGuardedMul),
        "expected AlgebraicDivGuardedMul discharge, got {:?}",
        report.discharged
    );
}

#[test]
fn rosetta_04_wire_parser_discharges_all_wire_and_slice_bounds_in_tier0() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/conformance/binchkn/rosetta/04_wire_parser.bck");
    let src = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));

    let mut diags = DiagnosticBag::new();
    let module = parse_bck_module(&src, &mut diags);
    assert!(
        !diags.has_errors(),
        "{}",
        diags.to_human("04_wire_parser.bck")
    );
    let dir = lower_to_dir(&module, &mut diags);
    assert!(
        !diags.has_errors(),
        "{}",
        diags.to_human("04_wire_parser.bck")
    );

    check_module_tier0_wire_bounds(&module, &dir, &mut diags);
    assert!(
        !diags.has_errors(),
        "valid Rosetta wire parser must emit zero DK-E341 errors: {}",
        diags.to_human("04_wire_parser.bck")
    );

    let decode_fn = module
        .functions
        .iter()
        .find(|f| f.name == "decode_packet")
        .expect("decode_packet");
    let cfg = lower_fn_to_ssa_cfg(decode_fn, "decode_packet", None, &module, &dir)
        .expect("decode_packet SSA CFG");
    let tier0 = analyze_tier0_bounds(&cfg);

    let mut wire_or_slice_sites = Vec::new();
    for block in &cfg.blocks {
        for (idx, inst) in block.insts.iter().enumerate() {
            if let SsaInst::Check(site) = inst {
                if matches!(
                    site.kind,
                    SafetyCheckKind::WireBounds { .. } | SafetyCheckKind::SliceBounds { .. }
                ) {
                    wire_or_slice_sites.push((
                        (block.id, idx),
                        site.source_expr.clone(),
                        &site.kind,
                    ));
                }
            }
        }
    }

    // `decode_packet` performs 6 distinct wire/slice operations (`u32_le(0)` in `must` + `fail`,
    // `u16_le(6)`, `u8(4)`, `u8(5)`, `u64_le(8)`, and `slice(16, body_len)` => 7 AST call sites).
    assert!(
        wire_or_slice_sites.len() >= 6,
        "expected all 6 wire/slice operations in decode_packet, got {:?}",
        wire_or_slice_sites
    );
    for (loc, expr, kind) in &wire_or_slice_sites {
        assert!(
            tier0.discharged.contains_key(loc),
            "wire/slice site `{expr}` ({kind:?}) at {loc:?} should be discharged in Tier-0; report={:?}",
            tier0.discharged
        );
    }
    assert!(
        tier0
            .discharged
            .values()
            .any(|r| matches!(r, Tier0Reason::DominatorCoalescedBound { max_needed: 16 })),
        "fixed-offset header reads should coalesce under `must buf.len >= 16`: {:?}",
        tier0.discharged
    );
    assert!(
        tier0.discharged.iter().any(|(&(bb, idx), reason)| {
            matches!(reason, Tier0Reason::OctagonInterval)
                && matches!(
                    &cfg.blocks[bb.0].insts[idx],
                    SsaInst::Check(site)
                        if matches!(site.kind, SafetyCheckKind::SliceBounds { is_subslice: true })
                )
        }),
        "`buf.slice(16, body_len)` must discharge via OctagonInterval: {:?}",
        tier0.discharged
    );

    let full_report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
    assert!(
        !full_report.has_failures(),
        "04_wire_parser.bck should verify cleanly in Release mode:\n{}",
        full_report.to_human("04_wire_parser.bck")
    );
}

#[test]
fn statically_oob_bck_wire_and_slice_reads_emit_dk_e341() {
    let bad_wire = r#"
@profile(systems)
module wire.bad exports [read_oob]

fn read_oob(buf : Slice[u8]) -> u32 ! u32 {
    must buf.len == 8 else fail 1
    return buf.u32_le(6)
}
"#;
    let bad_slice = r#"
@profile(systems)
module wire.bad_slice exports [slice_oob]

fn slice_oob(buf : Slice[u8]) -> Slice[u8] ! u32 {
    must buf.len <= 16 else fail 1
    return buf.slice(10, 8)
}
"#;
    let bad_subslice = r#"
@profile(systems)
module wire.bad_subslice exports [subslice_oob]

fn subslice_oob(buf : Slice[u8]) -> Slice[u8] ! u32 {
    must buf.len == 12 else fail 1
    return buf.subslice(8, 16)
}
"#;

    for (label, src) in [
        ("bad_wire.bck", bad_wire),
        ("bad_slice.bck", bad_slice),
        ("bad_subslice.bck", bad_subslice),
    ] {
        let mut diags = DiagnosticBag::new();
        let module = parse_bck_module(src, &mut diags);
        assert!(!diags.has_errors(), "{label}: {}", diags.to_human(label));
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{label}: {}", diags.to_human(label));

        check_module_tier0_wire_bounds(&module, &dir, &mut diags);
        let bounds_errs: Vec<_> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E341" && d.category == "bounds")
            .collect();
        assert_eq!(
            bounds_errs.len(),
            1,
            "{label} expected 1 DK-E341 bounds diagnostic, got: {:?}",
            diags.items()
        );
    }

    // Unguarded read with unknown length must NOT fail `dekker0 check` (dev-mode trappable),
    // while failing `dekker0 prove --mode=release`.
    let unguarded = r#"
@profile(systems)
module wire.unguarded exports [read_unguarded]

fn read_unguarded(buf : Slice[u8]) -> u32 {
    return buf.u32_le(0)
}
"#;
    let mut diags = DiagnosticBag::new();
    let module = parse_bck_module(unguarded, &mut diags);
    assert!(!diags.has_errors());
    let dir = lower_to_dir(&module, &mut diags);
    assert!(!diags.has_errors());
    check_module_tier0_wire_bounds(&module, &dir, &mut diags);
    assert!(
        !diags.has_errors(),
        "unknown-length read should stay runtime-trappable in `check`, got: {:?}",
        diags.items()
    );
    let release_report =
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, VerifyMode::Release);
    assert!(
        release_report.obligations.iter().any(|o| {
            o.subject == "read_unguarded"
                && o.kind == "wire_bounds"
                && o.status == ProofStatus::Failed
        }),
        "unknown-length read must fail release-mode proof"
    );
}

