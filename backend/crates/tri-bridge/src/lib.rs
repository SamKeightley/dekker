//! 3-Language Frontend Adapters (`Dekker`, `Binchkn v3.0`, `Verid`) & Differential Parity Suite.

#![forbid(unsafe_code)]

pub mod binchkn;
pub mod dekker;
pub mod verid;
pub mod workloads;

pub use binchkn::{lower_binchkn_subset, BinchknFn, BinchknSchema, BinchknSubsetModule};
pub use dekker::{
    lower_dekker_subset, DekkerColumnsDecl, DekkerFnDecl, DekkerRegionDecl, DekkerSubsetModule,
};
pub use verid::{lower_verid_subset, VeridProc, VeridRecord, VeridSubsetModule, VeridTable};
pub use workloads::{
    build_workload1_tri_modules, build_workload2_tri_modules, build_workload3_tri_modules,
    compute_reference_wire_mac, ERR_BAD_LEN, ERR_BAD_MAC, ERR_BAD_MAGIC, WIRE_MAGIC_DKBC,
};

use primary_bcast::{disassemble_bcast, lower_to_bcast, BcastModule};
use primary_c11::emit_c11_module;
use primary_ir::{
    emit_contract_outline, verify_primary_module, PrimaryDiag, PrimaryModule, VerifiedModule,
};

/// End-to-end verified compilation artifact across Stage-A C11 and Stage-B 16B BCAST RVSDG.
#[derive(Debug, Clone)]
pub struct TriCompiledArtifact {
    pub verified: VerifiedModule,
    pub contract_outline: String,
    pub stage_a_c11: String,
    pub stage_b_bcast: BcastModule,
    pub stage_b_disasm: String,
}

/// Runs the unified constitutional gate (`verify_primary_module`) and lowers to both
/// Stage-A freestanding C11 and Stage-B 16-byte BCAST RVSDG.
pub fn compile_tri_pipeline(
    module: &PrimaryModule,
) -> Result<TriCompiledArtifact, Vec<PrimaryDiag>> {
    let verified = verify_primary_module(module)?;
    let contract_outline = emit_contract_outline(&verified);
    let stage_a_c11 = emit_c11_module(&verified);
    let stage_b_bcast = lower_to_bcast(&verified);
    let stage_b_disasm = disassemble_bcast(&stage_b_bcast);
    Ok(TriCompiledArtifact {
        verified,
        contract_outline,
        stage_a_c11,
        stage_b_bcast,
        stage_b_disasm,
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use primary_bcast::{
        disassemble_bcast, lower_to_bcast, BcastEffectHandler, BcastEvalError, BcastEvaluator,
        BcastSlabState, BcastVal, NoopEffectHandler,
    };
    use primary_c11::{emit_c11_module, emit_standalone_c11};
    use primary_ir::{emit_contract_outline, verify_primary_module, PrimaryModule, VerifiedModule};

    use super::*;

    fn strip_provenance_comment(c_src: &str) -> &str {
        match c_src.find('\n') {
            Some(idx) => &c_src[idx + 1..],
            None => c_src,
        }
    }

    fn verify_tri_equivalence(
        dk: &PrimaryModule,
        bck: &PrimaryModule,
        vd: &PrimaryModule,
    ) -> (VerifiedModule, VerifiedModule, VerifiedModule) {
        let v_dk = verify_primary_module(dk).expect("Dekker module passes constitutional gate");
        let v_bck = verify_primary_module(bck).expect("Binchkn module passes constitutional gate");
        let v_vd = verify_primary_module(vd).expect("Verid module passes constitutional gate");

        let out_dk = emit_contract_outline(&v_dk);
        let out_bck = emit_contract_outline(&v_bck);
        let out_vd = emit_contract_outline(&v_vd);
        assert!(out_dk.contains("(.dki)"));
        assert!(out_bck.contains("(.bcki)"));
        assert!(out_vd.contains("(.vdi)"));

        // Stage-A C11 body parity across all 3 dialects!
        let c_dk = emit_c11_module(&v_dk);
        let c_bck = emit_c11_module(&v_bck);
        let c_vd = emit_c11_module(&v_vd);
        assert_eq!(
            strip_provenance_comment(&c_dk),
            strip_provenance_comment(&c_bck),
            "Dekker and Binchkn must lower to identical canonical Stage-A C11"
        );
        assert_eq!(
            strip_provenance_comment(&c_bck),
            strip_provenance_comment(&c_vd),
            "Binchkn and Verid must lower to identical canonical Stage-A C11"
        );

        // Stage-B 16-byte BCAST RVSDG node stream parity across all 3 dialects!
        let b_dk = lower_to_bcast(&v_dk);
        let b_bck = lower_to_bcast(&v_bck);
        let b_vd = lower_to_bcast(&v_vd);
        assert_eq!(b_dk.nodes, b_bck.nodes, "Dekker == Binchkn 16B BCAST nodes");
        assert_eq!(b_bck.nodes, b_vd.nodes, "Binchkn == Verid 16B BCAST nodes");

        let dis = disassemble_bcast(&b_dk);
        assert!(dis.contains("64B Cache Line"));

        (v_dk, v_bck, v_vd)
    }

    #[derive(Debug, Clone)]
    enum HostCompiler {
        ClangOrGcc(PathBuf),
        MsvcCl(PathBuf),
    }

    fn discover_host_c_compiler() -> Option<HostCompiler> {
        for cand in ["clang", "gcc"] {
            if let Ok(out) = Command::new(cand).arg("--version").output() {
                if out.status.success() {
                    return Some(HostCompiler::ClangOrGcc(PathBuf::from(cand)));
                }
            }
        }
        let win_llvm = Path::new(r"C:\Program Files\LLVM\bin\clang.exe");
        if win_llvm.exists() {
            if let Ok(out) = Command::new(win_llvm).arg("--version").output() {
                if out.status.success() {
                    return Some(HostCompiler::ClangOrGcc(win_llvm.to_path_buf()));
                }
            }
        }
        if let Ok(out) = Command::new("cl").output() {
            if out.status.success() || !out.stderr.is_empty() {
                return Some(HostCompiler::MsvcCl(PathBuf::from("cl")));
            }
        }
        None
    }

    fn compile_and_run_c11(test_tag: &str, full_c_source: &str) -> Option<Vec<u64>> {
        let cc = discover_host_c_compiler()?;
        let base_dir = std::env::var("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("c11-diff-harness");
        std::fs::create_dir_all(&base_dir).expect("create c11 diff dir");

        let src_path = base_dir.join(format!("{test_tag}.c"));
        let exe_ext = if cfg!(windows) { ".exe" } else { "" };
        let bin_path = base_dir.join(format!("{test_tag}{exe_ext}"));
        std::fs::write(&src_path, full_c_source.as_bytes()).expect("write C11 source");

        let compile_out = match cc {
            HostCompiler::ClangOrGcc(bin) => Command::new(bin)
                .args([
                    "-std=c11",
                    "-O2",
                    "-Wall",
                    "-Wextra",
                    "-Wpedantic",
                    "-Werror",
                    "-fno-strict-aliasing",
                    "-fwrapv",
                ])
                .arg(&src_path)
                .arg("-o")
                .arg(&bin_path)
                .output()
                .expect("invoke clang/gcc"),
            HostCompiler::MsvcCl(bin) => Command::new(bin)
                .args(["/nologo", "/std:c11", "/W4", "/WX"])
                .arg(&src_path)
                .arg(format!("/Fe:{}", bin_path.display()))
                .current_dir(&base_dir)
                .output()
                .expect("invoke cl"),
        };

        assert!(
            compile_out.status.success(),
            "Stage-A C11 failed strict C11 compilation for {test_tag}:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&compile_out.stdout),
            String::from_utf8_lossy(&compile_out.stderr)
        );

        let run_out = Command::new(&bin_path)
            .output()
            .expect("execute compiled Stage-A C11 binary");
        assert!(
            run_out.status.success(),
            "Stage-A C11 binary trapped unexpectedly for {test_tag}"
        );

        let stdout = String::from_utf8_lossy(&run_out.stdout);
        let nums: Vec<u64> = stdout
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.trim().parse::<u64>().expect("parse u64 line"))
            .collect();
        Some(nums)
    }

    #[test]
    fn differential_workload_1_soa_verlet_kinematics_all_3_languages() {
        let (dk, bck, vd) = build_workload1_tri_modules();
        let (v_dk, v_bck, v_vd) = verify_tri_equivalence(&dk, &bck, &vd);

        let mut bcast_bits = Vec::new();
        for vmod in [&v_dk, &v_bck, &v_vd] {
            let bcast = lower_to_bcast(vmod);
            let mut eval = BcastEvaluator::new(&bcast);
            let mut slab = BcastSlabState::new(8);
            slab.set_column(
                "pos_x",
                (0..8).map(|i| BcastVal::f64((i as f64) * 1.5)).collect(),
            );
            slab.set_column(
                "vel_x",
                (0..8)
                    .map(|i| BcastVal::f64((i as f64) * 0.5 + 1.0))
                    .collect(),
            );
            slab.set_column("acc_x", (0..8).map(|_| BcastVal::f64(2.0)).collect());
            eval.mount_slab("particles_slab", slab);

            let mut noop = NoopEffectHandler;
            let res = eval
                .invoke(
                    "integrate_step",
                    vec![
                        BcastVal::SlabRef("particles_slab".to_owned()),
                        BcastVal::f64(0.25),
                    ],
                    &mut noop,
                )
                .expect("BCAST evaluates Workload 1");
            match res {
                BcastVal::Float { bits, .. } => bcast_bits.push(bits),
                other => panic!("expected Float result, got {other:?}"),
            }
        }
        assert_eq!(bcast_bits[0], bcast_bits[1]);
        assert_eq!(bcast_bits[1], bcast_bits[2]);
        // Analytical check:
        // For i=0..8, v_next[i] = 2.0*0.25 + (0.5*i + 1.0) = 1.5 + 0.5*i
        // p_next[i] = (1.5 + 0.5*i)*0.25 + 1.5*i = 0.375 + 1.625*i
        // Sum_{i=0..7} (0.375 + 1.625*i) = 8*0.375 + 1.625*28 = 3.0 + 45.5 = 48.5!
        assert_eq!(f64::from_bits(bcast_bits[0]), 48.5);

        let mut c_unit = emit_standalone_c11(&v_dk);
        c_unit.push_str(
            r#"
#include <stdio.h>
int main(void) {
    static PkrSlab_Particle_8 slab;
    uint32_t i = 0;
    double sum = 0.0;
    uint64_t bits = 0ULL;
    for (i = 0; i < 8U; ++i) {
        slab.col_pos_x[i] = (double)i * 1.5;
        slab.col_vel_x[i] = (double)i * 0.5 + 1.0;
        slab.col_acc_x[i] = 2.0;
    }
    sum = pkr_fn_integrate_step(&slab, 0.25);
    pkr_byte_copy(&bits, &sum, sizeof(uint64_t));
    printf("%llu\n", (unsigned long long)bits);
    return 0;
}
"#,
        );

        if let Some(c_out) = compile_and_run_c11("w1_kinematics", &c_unit) {
            assert_eq!(
                c_out,
                vec![bcast_bits[0]],
                "Stage-A native C11 and Stage-B BCAST must be IEEE-754 bit-identical"
            );
        }
    }

    #[test]
    fn differential_workload_2_branded_link_splice_and_saturating_tombstone_aba() {
        let (dk, bck, vd) = build_workload2_tri_modules();
        let (v_dk, v_bck, v_vd) = verify_tri_equivalence(&dk, &bck, &vd);

        let mut bcast_results = Vec::new();
        for vmod in [&v_dk, &v_bck, &v_vd] {
            let bcast = lower_to_bcast(vmod);
            let mut eval = BcastEvaluator::new(&bcast);
            let mut noop = NoopEffectHandler;
            let res = eval
                .invoke(
                    "splice_and_retire_aba",
                    vec![BcastVal::u64(100)],
                    &mut noop,
                )
                .expect("BCAST evaluates Workload 2");
            bcast_results.push(res.as_u64_bits());
        }
        // Expected: w1(110) + w3(130) + w4(500) + tombstone_probe(999) + aba_probe(7) = 1746
        assert_eq!(bcast_results, vec![1746, 1746, 1746]);

        let mut c_unit = emit_standalone_c11(&v_bck);
        c_unit.push_str(
            r#"
#include <stdio.h>
int main(void) {
    uint64_t out = pkr_fn_splice_and_retire_aba(100ULL);
    printf("%llu\n", (unsigned long long)out);
    return 0;
}
"#,
        );

        if let Some(c_out) = compile_and_run_c11("w2_splice_aba", &c_unit) {
            assert_eq!(
                c_out,
                vec![1746],
                "Stage-A native C11 and Stage-B BCAST must agree on saturating-tombstone ABA & link splice"
            );
        }
    }

    struct MockOcapHost {
        fixed_now_ns: u64,
        telemetry_log: Vec<(u64, u32)>,
    }

    impl BcastEffectHandler for MockOcapHost {
        fn handle_effect(
            &mut self,
            effect: &str,
            op: &str,
            args: &[BcastVal],
        ) -> Result<BcastVal, BcastEvalError> {
            match (effect, op) {
                ("Clock", "now_ns") => Ok(BcastVal::u64(self.fixed_now_ns)),
                ("Telemetry", "record") => {
                    let ts = args[0].as_u64_bits();
                    let code = args[1].as_u64_bits() as u32;
                    self.telemetry_log.push((ts, code));
                    Ok(BcastVal::Unit)
                }
                _ => Err(BcastEvalError {
                    trap_code: "E_UNEXPECTED_EFFECT",
                    line: 0,
                    detail: format!("{effect}.{op}"),
                }),
            }
        }
    }

    #[test]
    fn differential_workload_3_constant_time_mac_and_tail_ocap_effects() {
        let (dk, bck, vd) = build_workload3_tri_modules();
        let (v_dk, v_bck, v_vd) = verify_tri_equivalence(&dk, &bck, &vd);

        let secret_key = 0xA5A5_5A5A_F0F0_0F0Fu64;
        let payload_len = 64u64;
        let valid_mac = compute_reference_wire_mac(payload_len, secret_key);
        let forged_mac = valid_mac ^ 1u64;
        let fixed_ts = 1_700_000_500u64;

        for vmod in [&v_dk, &v_bck, &v_vd] {
            let bcast = lower_to_bcast(vmod);
            let mut eval = BcastEvaluator::new(&bcast);
            let mut host = MockOcapHost {
                fixed_now_ns: fixed_ts,
                telemetry_log: Vec::new(),
            };

            // Case 1: Authentic MAC -> Ok(fixed_ts + 64), Telemetry(ts, 200)
            let ok_res = eval
                .invoke(
                    "authenticate_packet",
                    vec![
                        BcastVal::u32(WIRE_MAGIC_DKBC),
                        BcastVal::u64(payload_len),
                        BcastVal::Secret(Box::new(BcastVal::u64(secret_key))),
                        BcastVal::Secret(Box::new(BcastVal::u64(valid_mac))),
                    ],
                    &mut host,
                )
                .expect("eval authentic");
            assert_eq!(
                ok_res,
                BcastVal::Result {
                    is_err: false,
                    payload: Box::new(BcastVal::u64(fixed_ts + payload_len)),
                }
            );

            // Case 2: Tampered MAC -> Err(ERR_BAD_MAC), Telemetry(ts, 403)
            let bad_mac_res = eval
                .invoke(
                    "authenticate_packet",
                    vec![
                        BcastVal::u32(WIRE_MAGIC_DKBC),
                        BcastVal::u64(payload_len),
                        BcastVal::Secret(Box::new(BcastVal::u64(secret_key))),
                        BcastVal::Secret(Box::new(BcastVal::u64(forged_mac))),
                    ],
                    &mut host,
                )
                .expect("eval forged");
            assert_eq!(
                bad_mac_res,
                BcastVal::Result {
                    is_err: true,
                    payload: Box::new(BcastVal::u32(ERR_BAD_MAC)),
                }
            );

            // Case 3: Bad Header Magic -> `?` early-returns Err(ERR_BAD_MAGIC), no Telemetry event!
            let bad_hdr_res = eval
                .invoke(
                    "authenticate_packet",
                    vec![
                        BcastVal::u32(0xDEAD_BEEF),
                        BcastVal::u64(payload_len),
                        BcastVal::Secret(Box::new(BcastVal::u64(secret_key))),
                        BcastVal::Secret(Box::new(BcastVal::u64(valid_mac))),
                    ],
                    &mut host,
                )
                .expect("eval bad header");
            assert_eq!(
                bad_hdr_res,
                BcastVal::Result {
                    is_err: true,
                    payload: Box::new(BcastVal::u32(ERR_BAD_MAGIC)),
                }
            );
            assert_eq!(
                host.telemetry_log,
                vec![(fixed_ts, 200), (fixed_ts, 403)],
                "early '?' propagation must short-circuit before Telemetry effect"
            );
        }

        let mut c_unit = emit_standalone_c11(&v_vd);
        c_unit.push_str(&format!(
            r#"
#include <stdio.h>

typedef struct {{
    uint64_t fixed_now;
    uint32_t count;
    uint32_t codes[4];
}} HostState;

static uint64_t mock_now_ns(void* ctx) {{
    const HostState* st = (const HostState*)ctx;
    return st->fixed_now;
}}

static void mock_telemetry_record(void* ctx, uint64_t ts_ns, uint32_t code) {{
    HostState* st = (HostState*)ctx;
    (void)ts_ns;
    if (st->count < 4U) {{
        st->codes[st->count] = code;
        st->count += 1U;
    }}
}}

int main(void) {{
    HostState st = {{ .fixed_now = {fixed_ts}ULL, .count = 0U, .codes = {{ 0U, 0U, 0U, 0U }} }};
    const PkrEffectVTable_Clock clock_vt = {{ .now_ns = mock_now_ns, .ctx = &st }};
    const PkrEffectVTable_Telemetry tel_vt = {{ .record = mock_telemetry_record, .ctx = &st }};

    PkrRes_u64__u32 r1 = pkr_fn_authenticate_packet(0x444B4243U, 64ULL, {secret_key}ULL, {valid_mac}ULL, &clock_vt, &tel_vt);
    PkrRes_u64__u32 r2 = pkr_fn_authenticate_packet(0x444B4243U, 64ULL, {secret_key}ULL, {forged_mac}ULL, &clock_vt, &tel_vt);
    PkrRes_u64__u32 r3 = pkr_fn_authenticate_packet(0xDEADBEEFU, 64ULL, {secret_key}ULL, {valid_mac}ULL, &clock_vt, &tel_vt);

    printf("%llu\n", (unsigned long long)(r1.is_err ? 1ULL : 0ULL));
    printf("%llu\n", (unsigned long long)r1.u.ok);
    printf("%llu\n", (unsigned long long)(r2.is_err ? 1ULL : 0ULL));
    printf("%llu\n", (unsigned long long)r2.u.err);
    printf("%llu\n", (unsigned long long)(r3.is_err ? 1ULL : 0ULL));
    printf("%llu\n", (unsigned long long)r3.u.err);
    printf("%llu\n", (unsigned long long)st.count);
    printf("%llu\n", (unsigned long long)st.codes[0]);
    printf("%llu\n", (unsigned long long)st.codes[1]);
    return 0;
}}
"#
        ));

        if let Some(c_out) = compile_and_run_c11("w3_mac_ocap", &c_unit) {
            assert_eq!(
                c_out,
                vec![
                    0,
                    fixed_ts + payload_len,
                    1,
                    ERR_BAD_MAC as u64,
                    1,
                    ERR_BAD_MAGIC as u64,
                    2,
                    200,
                    403
                ],
                "Stage-A native C11 and Stage-B BCAST must agree bit-for-bit on T!E, secret MAC, and @tail OCap vtables"
            );
        }
    }

    #[test]
    fn differential_sealed_pool_must_guard_and_header_include_pipeline() {
        use primary_c11::emit_primary_runtime_header;
        use primary_ir::{
            AccessPath, ArithMode, BinOp, ExecProfile, GuardCmp, MustGuard, PassMode, PrimaryExpr,
            PrimaryStmt, PrimaryType, ScalarType, UnitVec,
        };
        use std::collections::BTreeMap;

        let mut fields = BTreeMap::new();
        fields.insert("code".to_owned(), PrimaryType::u64_ty());

        let body = vec![
            PrimaryStmt::Must(MustGuard {
                lhs: PrimaryExpr::Var {
                    path: AccessPath::var("seed"),
                    pass_mode: None,
                    line: 10,
                },
                cmp: GuardCmp::Gt,
                rhs: PrimaryExpr::IntLit {
                    val: 0,
                    scalar: ScalarType::U64,
                    units: UnitVec::dimensionless(),
                    line: 10,
                },
                line: 10,
            }),
            PrimaryStmt::Let {
                name: "out_val".to_owned(),
                mutable: true,
                ty: Some(PrimaryType::u64_ty()),
                init: PrimaryExpr::IntLit {
                    val: 0,
                    scalar: ScalarType::U64,
                    units: UnitVec::dimensionless(),
                    line: 11,
                },
                line: 11,
            },
            PrimaryStmt::SealedPoolScope {
                pool_name: "lut".to_owned(),
                schema: "Entry".to_owned(),
                brand: "@G_sealed".to_owned(),
                pow2_capacity: 4,
                body: vec![
                    PrimaryStmt::Let {
                        name: "c0".to_owned(),
                        mutable: false,
                        ty: None,
                        init: PrimaryExpr::SealedMint {
                            pool: "lut".to_owned(),
                            init: Box::new(PrimaryExpr::SchemaInit {
                                schema: "Entry".to_owned(),
                                brand: Some("@G_sealed".to_owned()),
                                state: None,
                                fields: {
                                    let mut m = BTreeMap::new();
                                    m.insert(
                                        "code".to_owned(),
                                        PrimaryExpr::Binary {
                                            op: BinOp::Add,
                                            mode: ArithMode::Saturating,
                                            lhs: Box::new(PrimaryExpr::Var {
                                                path: AccessPath::var("seed"),
                                                pass_mode: None,
                                                line: 14,
                                            }),
                                            rhs: Box::new(PrimaryExpr::IntLit {
                                                val: 25,
                                                scalar: ScalarType::U64,
                                                units: UnitVec::dimensionless(),
                                                line: 14,
                                            }),
                                            line: 14,
                                        },
                                    );
                                    m
                                },
                                line: 14,
                            }),
                            line: 14,
                        },
                        line: 14,
                    },
                    PrimaryStmt::ScratchScope {
                        arena_name: "tmp_scratch".to_owned(),
                        max_bytes: 64,
                        body: vec![PrimaryStmt::Assign {
                            target: AccessPath::var("out_val"),
                            rhs: PrimaryExpr::SealedRead {
                                pool: "lut".to_owned(),
                                coord: Box::new(PrimaryExpr::Var {
                                    path: AccessPath::var("c0"),
                                    pass_mode: None,
                                    line: 18,
                                }),
                                field: "code".to_owned(),
                                line: 18,
                            },
                            line: 18,
                        }],
                        line: 17,
                    },
                ],
                line: 12,
            },
            PrimaryStmt::Return {
                value: Some(PrimaryExpr::Var {
                    path: AccessPath::var("out_val"),
                    pass_mode: None,
                    line: 22,
                }),
                line: 22,
            },
        ];

        let dk_mod = lower_dekker_subset(&DekkerSubsetModule {
            namespace: "sealed_lut".to_owned(),
            environment: ExecProfile::Freestanding,
            allowed_capabilities: Some(Vec::new()),
            columns: vec![DekkerColumnsDecl {
                name: "Entry".to_owned(),
                has_id_brand: Some("@G".to_owned()),
                fields,
            }],
            regions: Vec::new(),
            functions: vec![DekkerFnDecl {
                name: "lookup_entry".to_owned(),
                capabilities: Vec::new(),
                max_stack_bytes: Some(512),
                params: vec![(PassMode::Val, "seed".to_owned(), PrimaryType::u64_ty())],
                ret_ty: PrimaryType::u64_ty(),
                region_effects: BTreeMap::new(),
                body,
                line: 8,
            }],
        });

        let art = compile_tri_pipeline(&dk_mod).expect("compile_tri_pipeline succeeds");
        let mut eval = BcastEvaluator::new(&art.stage_b_bcast);
        let mut noop = NoopEffectHandler;
        let bcast_val = eval
            .invoke("lookup_entry", vec![BcastVal::u64(17)], &mut noop)
            .expect("BCAST evaluates SealedPool + MustGuard");
        assert_eq!(bcast_val.as_u64_bits(), 42);

        // Write `primary_runtime.h` into diff dir and compile `art.stage_a_c11` via `#include "primary_runtime.h"`.
        let base_dir = std::env::var("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("c11-diff-harness");
        std::fs::create_dir_all(&base_dir).expect("create c11 diff dir");
        std::fs::write(
            base_dir.join("primary_runtime.h"),
            emit_primary_runtime_header().as_bytes(),
        )
        .expect("write primary_runtime.h");

        let mut c_src = art.stage_a_c11.clone();
        c_src.push_str(
            r#"
#include <stdio.h>
int main(void) {
    printf("%llu\n", (unsigned long long)pkr_fn_lookup_entry(17ULL));
    return 0;
}
"#,
        );
        if let Some(c_out) = compile_and_run_c11("w4_sealed_header", &c_src) {
            assert_eq!(c_out, vec![42]);
        }
    }
}
