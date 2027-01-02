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

#[test]
fn tier0_dominator_scope_polarity_dynamic_offset_and_u8_max_soundness() {
    // 1. Non-dominating branch must NOT leak `verified_min` after join,
    //    and unverified Check must NOT upgrade `verified_min`.
    let non_dom = r#"
@profile(systems)
module wire.nondom exports [leak_after_if, unverified_chain, wrong_polarity, dynamic_off]

fn leak_after_if(buf : Slice[u8], flag : bool) -> u64 {
    if flag {
        if buf.len >= 64 {
            let ok := buf.u64_le(0)
            return ok
        }
    }
    return buf.u64_le(56)
}

fn unverified_chain(buf : Slice[u8]) -> u32 {
    let a := buf.u64_le(0)
    if a == 0 {
        return 0
    }
    return buf.u32_le(0)
}

fn wrong_polarity(buf : Slice[u8]) -> u32 {
    if buf.len < 16 {
        return buf.u32_le(0)
    }
    return 0
}

fn dynamic_off(buf : Slice[u8], off : usize) -> u32 ! u32 {
    must buf.len >= 16 else fail 1
    return buf.u32_le(off)
}
"#;
    for (fn_name, needle) in [
        ("leak_after_if", "56"),
        ("unverified_chain", "u32_le"),
        ("wrong_polarity", "u32_le"),
        ("dynamic_off", "off"),
    ] {
        let cfg = lower_bck_fn(non_dom, fn_name);
        let tier0 = analyze_tier0_bounds(&cfg);
        let mut target_locs = Vec::new();
        for block in &cfg.blocks {
            for (idx, inst) in block.insts.iter().enumerate() {
                if let SsaInst::Check(s) = inst {
                    if matches!(s.kind, SafetyCheckKind::WireBounds { .. })
                        && s.source_expr.contains(needle)
                    {
                        target_locs.push(((block.id, idx), s.source_expr.clone()));
                    }
                }
            }
        }
        assert!(
            !target_locs.is_empty(),
            "{fn_name} should have WireBounds site matching `{needle}`"
        );
        for (loc, expr) in target_locs {
            assert!(
                !tier0.discharged.contains_key(&loc),
                "{fn_name} WireBounds `{expr}` at {loc:?} must NOT be discharged in Tier-0: {:?}",
                tier0.discharged
            );
        }
    }

    // 2. Direct SSA CFG soundness checks: signed index without `idx >= 0` and
    //    `u8` `a <= 500 - b` / `a <= 1000 / b` must NOT discharge in Tier-0.
    use dekker_smt::ssa_cfg::{
        BlockId, SsaBinOp, SsaBlock, SsaCheckSite, SsaExpr, SsaFnCfg, SsaSort, SsaTerminator,
        SsaVar, UnsignedArithOp,
    };

    let span_v = SsaVar {
        base: "s".into(),
        version: 0,
        sort: SsaSort::Span { elem_bytes: 1 },
    };
    let idx_v = SsaVar {
        base: "idx".into(),
        version: 0,
        sort: SsaSort::Int {
            signed: true,
            bits: 32,
        },
    };
    let signed_idx_cfg = SsaFnCfg {
        subject: "SignedIdxNoLowerBound".into(),
        entry: BlockId(0),
        blocks: vec![SsaBlock {
            id: BlockId(0),
            phis: vec![],
            insts: vec![
                SsaInst::Assume {
                    pred: SsaExpr::Binary {
                        op: SsaBinOp::Ge,
                        lhs: Box::new(SsaExpr::SpanLen(span_v.clone())),
                        rhs: Box::new(SsaExpr::IntConst(4)),
                        sort: SsaSort::Bool,
                    },
                    reason: "requires".into(),
                },
                SsaInst::Assume {
                    pred: SsaExpr::Binary {
                        op: SsaBinOp::Lt,
                        lhs: Box::new(SsaExpr::Var(idx_v.clone())),
                        rhs: Box::new(SsaExpr::IntConst(4)),
                        sort: SsaSort::Bool,
                    },
                    reason: "if_then".into(),
                },
                SsaInst::Check(SsaCheckSite {
                    kind: SafetyCheckKind::SliceBounds { is_subslice: false },
                    lhs: SsaExpr::Var(idx_v),
                    rhs: Some(SsaExpr::SpanLen(span_v)),
                    extra: None,
                    inline_guard: vec![],
                    source_expr: "s[idx]".into(),
                    expr_id: None,
                    stmt_id: None,
                }),
            ],
            term: SsaTerminator::Return {
                val: None,
                is_ok: None,
            },
            idom: None,
        }],
        param_vars: vec![],
        ret_sort: None,
        is_result_ty: false,
    };
    let idx_tier0 = analyze_tier0_bounds(&signed_idx_cfg);
    assert!(
        idx_tier0.discharged.is_empty(),
        "signed index without `idx >= 0` must NOT discharge in Tier-0: {:?}",
        idx_tier0.discharged
    );

    let a_u8 = SsaVar {
        base: "a".into(),
        version: 0,
        sort: SsaSort::Int {
            signed: false,
            bits: 8,
        },
    };
    let b_u8 = SsaVar {
        base: "b".into(),
        version: 0,
        sort: SsaSort::Int {
            signed: false,
            bits: 8,
        },
    };
    let oversized_u8_cfg = SsaFnCfg {
        subject: "OversizedMinuendAndDivOnU8".into(),
        entry: BlockId(0),
        blocks: vec![SsaBlock {
            id: BlockId(0),
            phis: vec![],
            insts: vec![
                SsaInst::Assume {
                    pred: SsaExpr::Binary {
                        op: SsaBinOp::Le,
                        lhs: Box::new(SsaExpr::Var(a_u8.clone())),
                        rhs: Box::new(SsaExpr::Binary {
                            op: SsaBinOp::Sub,
                            lhs: Box::new(SsaExpr::IntConst(500)),
                            rhs: Box::new(SsaExpr::Var(b_u8.clone())),
                            sort: SsaSort::UnboundedInt,
                        }),
                        sort: SsaSort::Bool,
                    },
                    reason: "requires".into(),
                },
                SsaInst::Assume {
                    pred: SsaExpr::Binary {
                        op: SsaBinOp::Gt,
                        lhs: Box::new(SsaExpr::Var(b_u8.clone())),
                        rhs: Box::new(SsaExpr::IntConst(0)),
                        sort: SsaSort::Bool,
                    },
                    reason: "requires".into(),
                },
                SsaInst::Assume {
                    pred: SsaExpr::Binary {
                        op: SsaBinOp::Le,
                        lhs: Box::new(SsaExpr::Var(a_u8.clone())),
                        rhs: Box::new(SsaExpr::Binary {
                            op: SsaBinOp::Div,
                            lhs: Box::new(SsaExpr::IntConst(1000)),
                            rhs: Box::new(SsaExpr::Var(b_u8.clone())),
                            sort: SsaSort::UnboundedInt,
                        }),
                        sort: SsaSort::Bool,
                    },
                    reason: "requires".into(),
                },
                SsaInst::Check(SsaCheckSite {
                    kind: SafetyCheckKind::UnsignedOverflow {
                        op: UnsignedArithOp::Add,
                        bits: 8,
                    },
                    lhs: SsaExpr::Var(a_u8.clone()),
                    rhs: Some(SsaExpr::Var(b_u8.clone())),
                    extra: None,
                    inline_guard: vec![],
                    source_expr: "a + b".into(),
                    expr_id: None,
                    stmt_id: None,
                }),
                SsaInst::Check(SsaCheckSite {
                    kind: SafetyCheckKind::UnsignedOverflow {
                        op: UnsignedArithOp::Mul,
                        bits: 8,
                    },
                    lhs: SsaExpr::Var(a_u8),
                    rhs: Some(SsaExpr::Var(b_u8)),
                    extra: None,
                    inline_guard: vec![],
                    source_expr: "a * b".into(),
                    expr_id: None,
                    stmt_id: None,
                }),
            ],
            term: SsaTerminator::Return {
                val: None,
                is_ok: None,
            },
            idom: None,
        }],
        param_vars: vec![],
        ret_sort: None,
        is_result_ty: false,
    };
    let u8_tier0 = analyze_tier0_bounds(&oversized_u8_cfg);
    assert!(
        u8_tier0.discharged.is_empty(),
        "`a <= 500 - b` and `a <= 1000 / b` on u8 must NOT discharge `a + b <= 255` or `a * b <= 255`: {:?}",
        u8_tier0.discharged
    );
}
