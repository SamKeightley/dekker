//! Stage-A Boring Freestanding C11/C23 Backend & Runtime (`primary-c11`).

#![forbid(unsafe_code)]

pub mod emitter;
pub mod runtime_hdr;

pub use emitter::{c11_type_name, emit_c11_module, emit_standalone_c11, mangle_type};
pub use runtime_hdr::emit_primary_runtime_header;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use primary_ir::{
        verify_primary_module, AccessPath, ArithMode, BinOp, ColumnFootprint, ExecProfile, FnDecl,
        ParamDecl, PassMode, PrimaryExpr, PrimaryModule, PrimaryStmt, PrimaryType, ScalarType,
        SchemaDecl, SourceDialect, UnitVec,
    };

    use super::*;

    #[test]
    fn emits_deterministic_restrict_soa_and_tagged_result_c11() {
        let mut m = PrimaryModule::new("soa_demo", SourceDialect::Dekker, ExecProfile::Freestanding)
            .with_standard_ocap_effects();
        let mut fields = BTreeMap::new();
        fields.insert(
            "pos".to_owned(),
            PrimaryType::scalar_with_units(ScalarType::F64, UnitVec::meters()),
        );
        fields.insert(
            "vel".to_owned(),
            PrimaryType::scalar_with_units(ScalarType::F64, UnitVec::meters_per_second()),
        );
        m.schemas.insert(
            "Body".to_owned(),
            SchemaDecl {
                name: "Body".to_owned(),
                brand_param: None,
                states: Default::default(),
                fields,
            },
        );

        let mut footprints = BTreeMap::new();
        footprints.insert(
            "bodies".to_owned(),
            ColumnFootprint::new(&["pos", "vel"], &["pos"], false),
        );

        m.functions.insert(
            "step".to_owned(),
            FnDecl {
                name: "step".to_owned(),
                brand_params: Vec::new(),
                params: vec![
                    ParamDecl {
                        name: "bodies".to_owned(),
                        mode: PassMode::InOut,
                        ty: PrimaryType::ColumnarSlab {
                            name: "Bodies".to_owned(),
                            schema: "Body".to_owned(),
                            capacity: 8,
                        },
                    },
                    ParamDecl {
                        name: "dt".to_owned(),
                        mode: PassMode::Val,
                        ty: PrimaryType::scalar_with_units(ScalarType::F64, UnitVec::seconds()),
                    },
                ],
                ret_ty: PrimaryType::Result {
                    ok: Box::new(PrimaryType::u64_ty()),
                    err: Box::new(PrimaryType::u32_ty()),
                },
                using_caps: None,
                column_footprints: footprints,
                isr_max_stack_bytes: None,
                body: vec![
                    PrimaryStmt::ForRange {
                        var: "i".to_owned(),
                        start: PrimaryExpr::IntLit {
                            val: 0,
                            scalar: ScalarType::U32,
                            units: UnitVec::dimensionless(),
                            line: 10,
                        },
                        end: PrimaryExpr::IntLit {
                            val: 8,
                            scalar: ScalarType::U32,
                            units: UnitVec::dimensionless(),
                            line: 10,
                        },
                        is_columnar_simd: true,
                        body: vec![PrimaryStmt::ColumnWrite {
                            slab: "bodies".to_owned(),
                            column: "pos".to_owned(),
                            index: PrimaryExpr::Var {
                                path: AccessPath::var("i"),
                                pass_mode: None,
                                line: 11,
                            },
                            rhs: PrimaryExpr::Fma {
                                a: Box::new(PrimaryExpr::ColumnRead {
                                    slab: "bodies".to_owned(),
                                    column: "vel".to_owned(),
                                    index: Box::new(PrimaryExpr::Var {
                                        path: AccessPath::var("i"),
                                        pass_mode: None,
                                        line: 11,
                                    }),
                                    line: 11,
                                }),
                                b: Box::new(PrimaryExpr::Var {
                                    path: AccessPath::var("dt"),
                                    pass_mode: None,
                                    line: 11,
                                }),
                                c: Box::new(PrimaryExpr::ColumnRead {
                                    slab: "bodies".to_owned(),
                                    column: "pos".to_owned(),
                                    index: Box::new(PrimaryExpr::Var {
                                        path: AccessPath::var("i"),
                                        pass_mode: None,
                                        line: 11,
                                    }),
                                    line: 11,
                                }),
                                line: 11,
                            },
                            line: 11,
                        }],
                        line: 10,
                    },
                    PrimaryStmt::Return {
                        value: Some(PrimaryExpr::OkVal {
                            val: Box::new(PrimaryExpr::Binary {
                                op: BinOp::Add,
                                mode: ArithMode::CheckedTrap,
                                lhs: Box::new(PrimaryExpr::IntLit {
                                    val: 4,
                                    scalar: ScalarType::U64,
                                    units: UnitVec::dimensionless(),
                                    line: 14,
                                }),
                                rhs: Box::new(PrimaryExpr::IntLit {
                                    val: 4,
                                    scalar: ScalarType::U64,
                                    units: UnitVec::dimensionless(),
                                    line: 14,
                                }),
                                line: 14,
                            }),
                            err_ty: PrimaryType::u32_ty(),
                            line: 14,
                        }),
                        line: 14,
                    },
                ],
                line: 8,
            },
        );

        let verified = verify_primary_module(&m).expect("verifies cleanly");
        let c1 = emit_c11_module(&verified);
        let c2 = emit_c11_module(&verified);
        assert_eq!(c1, c2, "C11 emission must be bit-reproducible");
        assert!(c1.contains("PKR_ALIGNAS(64) double col_pos[8];"));
        assert!(c1.contains("const double* PKR_RESTRICT pkr_col_bodies_vel = bodies->col_vel;"));
        assert!(c1.contains("double* PKR_RESTRICT pkr_col_bodies_pos = bodies->col_pos;"));
        assert!(c1.contains("typedef struct { bool is_err; union { uint64_t ok; uint32_t err; } u; } PkrRes_u64__u32;"));

        let hdr = emit_primary_runtime_header();
        assert!(hdr.contains("PKR_GEN64_RETIRED UINT32_MAX"));
        assert!(hdr.contains("PKR_GEN32_RETIRED ((uint16_t)UINT16_MAX)"));
        assert!(hdr.contains("pkr_ct_select_u64"));
        assert!(hdr.contains("pkr_secure_zeroize"));
    }
}
