//! Unified Verified Core IR & Constitutional Gate (`primary-ir`)
//! shared by **Dekker (`.dk`)**, **Binchkn v3.0 (`.bck`)**, and **Verid (`.vd`)**.

#![forbid(unsafe_code)]

pub mod ast;
pub mod diag;
pub mod outline;
pub mod types;
pub mod verify;

pub use ast::{
    ArithMode, BinOp, ColumnFootprint, ColumnarSlabDecl, EffectInterface, EffectOpDecl, FnDecl,
    GuardCmp, MustGuard, ParamDecl, PrimaryExpr, PrimaryModule, PrimaryStmt, SchemaDecl,
    VariantDecl,
};
pub use diag::{format_agent_diag_jsonl, DiagCode, PrimaryDiag};
pub use outline::{emit_contract_outline, format_outline_type};
pub use types::{
    AccessPath, ExecProfile, LinkWidth, PassMode, PathStep, PrimaryType, ScalarType, SourceDialect,
    UnitVec,
};
pub use verify::{
    verify_primary_module, ColumnAccessKind, ParamRestrictCert, RestrictProof, VerifiedModule,
};

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    fn base_task_module(dialect: SourceDialect) -> PrimaryModule {
        let mut m = PrimaryModule::new("constitutional_suite", dialect, ExecProfile::Systems)
            .with_standard_ocap_effects();
        let mut fields = BTreeMap::new();
        fields.insert("val".to_owned(), PrimaryType::u64_ty());
        fields.insert(
            "next".to_owned(),
            PrimaryType::Option(Box::new(PrimaryType::GenLink {
                schema: "Task".to_owned(),
                brand: "@G".to_owned(),
                width: LinkWidth::Bits64,
            })),
        );
        m.schemas.insert(
            "Task".to_owned(),
            SchemaDecl {
                name: "Task".to_owned(),
                brand_param: Some("@G".to_owned()),
                states: BTreeSet::new(),
                fields,
            },
        );
        m
    }

    fn expect_code(m: &PrimaryModule, expected: DiagCode) {
        let err = verify_primary_module(m).expect_err("expected constitutional gate rejection");
        assert!(
            err.iter().any(|d| d.code == expected),
            "expected {:?}, got {:?}",
            expected,
            err
        );
    }

    #[test]
    fn law_01_rejects_link_forgery() {
        let mut m = base_task_module(SourceDialect::Binchkn);
        m.functions.insert(
            "forge".to_owned(),
            FnDecl {
                name: "forge".to_owned(),
                brand_params: vec!["@G".to_owned()],
                params: Vec::new(),
                ret_ty: PrimaryType::GenLink {
                    schema: "Task".to_owned(),
                    brand: "@G".to_owned(),
                    width: LinkWidth::Bits64,
                },
                using_caps: None,
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: vec![PrimaryStmt::Return {
                    value: Some(PrimaryExpr::IntLit {
                        val: 7,
                        scalar: ScalarType::U64,
                        units: UnitVec::dimensionless(),
                        line: 10,
                    }),
                    line: 10,
                }],
                line: 9,
            },
        );
        expect_code(&m, DiagCode::LinkForgery);
    }

    #[test]
    fn law_02_rejects_existential_brand_escape() {
        let mut m = base_task_module(SourceDialect::Dekker);
        let mut init_fields = BTreeMap::new();
        init_fields.insert(
            "val".to_owned(),
            PrimaryExpr::IntLit {
                val: 1,
                scalar: ScalarType::U64,
                units: UnitVec::dimensionless(),
                line: 6,
            },
        );
        init_fields.insert(
            "next".to_owned(),
            PrimaryExpr::NoneLit {
                inner_ty: PrimaryType::GenLink {
                    schema: "Task".to_owned(),
                    brand: "@G_local".to_owned(),
                    width: LinkWidth::Bits64,
                },
                line: 6,
            },
        );
        m.functions.insert(
            "escape".to_owned(),
            FnDecl {
                name: "escape".to_owned(),
                brand_params: Vec::new(),
                params: Vec::new(),
                ret_ty: PrimaryType::GenLink {
                    schema: "Task".to_owned(),
                    brand: String::new(),
                    width: LinkWidth::Bits64,
                },
                using_caps: None,
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: vec![PrimaryStmt::GenPoolScope {
                    pool_name: "pool".to_owned(),
                    schema: "Task".to_owned(),
                    brand: "@G_local".to_owned(),
                    width: LinkWidth::Bits64,
                    capacity: 4,
                    body: vec![
                        PrimaryStmt::Let {
                            name: "h".to_owned(),
                            mutable: false,
                            ty: None,
                            init: PrimaryExpr::PoolMint {
                                pool: "pool".to_owned(),
                                init: Box::new(PrimaryExpr::SchemaInit {
                                    schema: "Task".to_owned(),
                                    brand: Some("@G_local".to_owned()),
                                    state: None,
                                    fields: init_fields,
                                    line: 6,
                                }),
                                line: 6,
                            },
                            line: 6,
                        },
                        PrimaryStmt::Return {
                            value: Some(PrimaryExpr::Var {
                                path: AccessPath::var("h"),
                                pass_mode: None,
                                line: 7,
                            }),
                            line: 7,
                        },
                    ],
                    line: 5,
                }],
                line: 4,
            },
        );
        expect_code(&m, DiagCode::BrandEscape);
    }

    #[test]
    fn law_03_and_04_reject_brand_mismatch_and_dead_pool_deref() {
        let mut m = base_task_module(SourceDialect::Verid);
        m.functions.insert(
            "mismatch".to_owned(),
            FnDecl {
                name: "mismatch".to_owned(),
                brand_params: vec!["@G1".to_owned(), "@G2".to_owned()],
                params: vec![
                    ParamDecl {
                        name: "pool1".to_owned(),
                        mode: PassMode::In,
                        ty: PrimaryType::GenPool {
                            schema: "Task".to_owned(),
                            brand: "@G1".to_owned(),
                            width: LinkWidth::Bits64,
                            capacity: 4,
                        },
                    },
                    ParamDecl {
                        name: "h2".to_owned(),
                        mode: PassMode::Val,
                        ty: PrimaryType::GenLink {
                            schema: "Task".to_owned(),
                            brand: "@G2".to_owned(),
                            width: LinkWidth::Bits64,
                        },
                    },
                ],
                ret_ty: PrimaryType::u64_ty(),
                using_caps: None,
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: vec![PrimaryStmt::Return {
                    value: Some(PrimaryExpr::LinkDeref {
                        pool: "pool1".to_owned(),
                        link: Box::new(PrimaryExpr::Var {
                            path: AccessPath::var("h2"),
                            pass_mode: None,
                            line: 8,
                        }),
                        field: "val".to_owned(),
                        line: 8,
                    }),
                    line: 8,
                }],
                line: 5,
            },
        );
        expect_code(&m, DiagCode::BrandMismatch);

        let mut m_dead = base_task_module(SourceDialect::Binchkn);
        m_dead.functions.insert(
            "dead".to_owned(),
            FnDecl {
                name: "dead".to_owned(),
                brand_params: vec!["@G_dead".to_owned()],
                params: vec![ParamDecl {
                    name: "h".to_owned(),
                    mode: PassMode::Val,
                    ty: PrimaryType::GenLink {
                        schema: "Task".to_owned(),
                        brand: "@G_dead".to_owned(),
                        width: LinkWidth::Bits64,
                    },
                }],
                ret_ty: PrimaryType::u64_ty(),
                using_caps: None,
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: vec![PrimaryStmt::Return {
                    value: Some(PrimaryExpr::LinkDeref {
                        pool: "ghost_pool".to_owned(),
                        link: Box::new(PrimaryExpr::Var {
                            path: AccessPath::var("h"),
                            pass_mode: None,
                            line: 5,
                        }),
                        field: "val".to_owned(),
                        line: 5,
                    }),
                    line: 5,
                }],
                line: 4,
            },
        );
        expect_code(&m_dead, DiagCode::DeadPoolDeref);
    }

    #[test]
    fn law_05_06_07_08_second_class_alias_immut_and_iso() {
        // Law 5: Second-class escape in return type
        let mut m5 = base_task_module(SourceDialect::Binchkn);
        m5.functions.insert(
            "ret_borrow".to_owned(),
            FnDecl {
                name: "ret_borrow".to_owned(),
                brand_params: Vec::new(),
                params: Vec::new(),
                ret_ty: PrimaryType::Borrowed {
                    mode: PassMode::In,
                    inner: Box::new(PrimaryType::u64_ty()),
                },
                using_caps: None,
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: Vec::new(),
                line: 3,
            },
        );
        expect_code(&m5, DiagCode::SecondClassEscape);

        // Law 6: Alias overlap on `inout` + `in`
        let mut m6 = base_task_module(SourceDialect::Dekker);
        m6.functions.insert(
            "callee".to_owned(),
            FnDecl {
                name: "callee".to_owned(),
                brand_params: Vec::new(),
                params: vec![
                    ParamDecl {
                        name: "a".to_owned(),
                        mode: PassMode::InOut,
                        ty: PrimaryType::u64_ty(),
                    },
                    ParamDecl {
                        name: "b".to_owned(),
                        mode: PassMode::In,
                        ty: PrimaryType::u64_ty(),
                    },
                ],
                ret_ty: PrimaryType::Unit,
                using_caps: None,
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: Vec::new(),
                line: 2,
            },
        );
        m6.functions.insert(
            "caller".to_owned(),
            FnDecl {
                name: "caller".to_owned(),
                brand_params: Vec::new(),
                params: vec![ParamDecl {
                    name: "x".to_owned(),
                    mode: PassMode::InOut,
                    ty: PrimaryType::u64_ty(),
                }],
                ret_ty: PrimaryType::Unit,
                using_caps: None,
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: vec![PrimaryStmt::ExprStmt(PrimaryExpr::Call {
                    callee: "callee".to_owned(),
                    args: vec![
                        PrimaryExpr::Var {
                            path: AccessPath::var("x"),
                            pass_mode: Some(PassMode::InOut),
                            line: 8,
                        },
                        PrimaryExpr::Var {
                            path: AccessPath::var("x"),
                            pass_mode: Some(PassMode::In),
                            line: 8,
                        },
                    ],
                    line: 8,
                })],
                line: 6,
            },
        );
        expect_code(&m6, DiagCode::AliasOverlap);

        // Law 7: Immutable mutation
        let mut m7 = base_task_module(SourceDialect::Verid);
        m7.functions.insert(
            "immut".to_owned(),
            FnDecl {
                name: "immut".to_owned(),
                brand_params: Vec::new(),
                params: vec![ParamDecl {
                    name: "x".to_owned(),
                    mode: PassMode::In,
                    ty: PrimaryType::u64_ty(),
                }],
                ret_ty: PrimaryType::Unit,
                using_caps: None,
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: vec![PrimaryStmt::Assign {
                    target: AccessPath::var("x"),
                    rhs: PrimaryExpr::IntLit {
                        val: 9,
                        scalar: ScalarType::U64,
                        units: UnitVec::dimensionless(),
                        line: 4,
                    },
                    line: 4,
                }],
                line: 3,
            },
        );
        expect_code(&m7, DiagCode::ImmutMutation);

        // Law 8: Affine `iso` double consumption
        let mut m8 = base_task_module(SourceDialect::Binchkn);
        m8.functions.insert(
            "sink".to_owned(),
            FnDecl {
                name: "sink".to_owned(),
                brand_params: Vec::new(),
                params: vec![ParamDecl {
                    name: "tok".to_owned(),
                    mode: PassMode::Iso,
                    ty: PrimaryType::u64_ty(),
                }],
                ret_ty: PrimaryType::Unit,
                using_caps: None,
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: Vec::new(),
                line: 2,
            },
        );
        m8.functions.insert(
            "use_twice".to_owned(),
            FnDecl {
                name: "use_twice".to_owned(),
                brand_params: Vec::new(),
                params: vec![ParamDecl {
                    name: "tok".to_owned(),
                    mode: PassMode::Iso,
                    ty: PrimaryType::u64_ty(),
                }],
                ret_ty: PrimaryType::Unit,
                using_caps: None,
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: vec![
                    PrimaryStmt::ExprStmt(PrimaryExpr::Call {
                        callee: "sink".to_owned(),
                        args: vec![PrimaryExpr::Var {
                            path: AccessPath::var("tok"),
                            pass_mode: Some(PassMode::Iso),
                            line: 7,
                        }],
                        line: 7,
                    }),
                    PrimaryStmt::ExprStmt(PrimaryExpr::Call {
                        callee: "sink".to_owned(),
                        args: vec![PrimaryExpr::Var {
                            path: AccessPath::var("tok"),
                            pass_mode: Some(PassMode::Iso),
                            line: 8,
                        }],
                        line: 8,
                    }),
                ],
                line: 6,
            },
        );
        expect_code(&m8, DiagCode::UseAfterMove);
    }

    #[test]
    fn law_09_10_11_12_units_caps_secret_and_isr() {
        // Law 9: Unit mismatch (`[m] + [m/s]`)
        let mut m9 = base_task_module(SourceDialect::Dekker);
        m9.functions.insert(
            "bad_units".to_owned(),
            FnDecl {
                name: "bad_units".to_owned(),
                brand_params: Vec::new(),
                params: Vec::new(),
                ret_ty: PrimaryType::scalar_with_units(ScalarType::F64, UnitVec::meters()),
                using_caps: None,
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: vec![PrimaryStmt::Return {
                    value: Some(PrimaryExpr::Binary {
                        op: BinOp::Add,
                        mode: ArithMode::ProvenUnchecked,
                        lhs: Box::new(PrimaryExpr::FloatLit {
                            bits: 1.0f64.to_bits(),
                            scalar: ScalarType::F64,
                            units: UnitVec::meters(),
                            line: 4,
                        }),
                        rhs: Box::new(PrimaryExpr::FloatLit {
                            bits: 2.0f64.to_bits(),
                            scalar: ScalarType::F64,
                            units: UnitVec::meters_per_second(),
                            line: 4,
                        }),
                        line: 4,
                    }),
                    line: 4,
                }],
                line: 3,
            },
        );
        expect_code(&m9, DiagCode::UnitMismatch);

        // Law 10: OCap escalation
        let mut m10 = base_task_module(SourceDialect::Verid);
        m10.functions.insert(
            "ungranted_clock".to_owned(),
            FnDecl {
                name: "ungranted_clock".to_owned(),
                brand_params: Vec::new(),
                params: Vec::new(),
                ret_ty: PrimaryType::u64_ty(),
                using_caps: Some(BTreeSet::new()),
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: vec![PrimaryStmt::Return {
                    value: Some(PrimaryExpr::EffectCall {
                        effect: "Clock".to_owned(),
                        op: "now_ns".to_owned(),
                        args: Vec::new(),
                        line: 5,
                    }),
                    line: 5,
                }],
                line: 4,
            },
        );
        expect_code(&m10, DiagCode::CapEscalation);

        // Law 11: Secret branch rejection
        let mut m11 = base_task_module(SourceDialect::Binchkn);
        m11.functions.insert(
            "secret_if".to_owned(),
            FnDecl {
                name: "secret_if".to_owned(),
                brand_params: Vec::new(),
                params: vec![ParamDecl {
                    name: "flag".to_owned(),
                    mode: PassMode::Secret,
                    ty: PrimaryType::bool_ty(),
                }],
                ret_ty: PrimaryType::u64_ty(),
                using_caps: None,
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: None,
                body: vec![
                    PrimaryStmt::If {
                        cond: PrimaryExpr::Var {
                            path: AccessPath::var("flag"),
                            pass_mode: None,
                            line: 6,
                        },
                        then_body: vec![PrimaryStmt::Return {
                            value: Some(PrimaryExpr::IntLit {
                                val: 1,
                                scalar: ScalarType::U64,
                                units: UnitVec::dimensionless(),
                                line: 7,
                            }),
                            line: 7,
                        }],
                        else_body: Vec::new(),
                        line: 6,
                    },
                    PrimaryStmt::Return {
                        value: Some(PrimaryExpr::IntLit {
                            val: 0,
                            scalar: ScalarType::U64,
                            units: UnitVec::dimensionless(),
                            line: 9,
                        }),
                        line: 9,
                    },
                ],
                line: 4,
            },
        );
        expect_code(&m11, DiagCode::SecretBranch);

        // Law 12: ISR stack budget & non-ISR-safe effect violation
        let mut m12 = base_task_module(SourceDialect::Dekker);
        let mut caps = BTreeSet::new();
        caps.insert("Telemetry".to_owned());
        m12.functions.insert(
            "timer_isr".to_owned(),
            FnDecl {
                name: "timer_isr".to_owned(),
                brand_params: Vec::new(),
                params: Vec::new(),
                ret_ty: PrimaryType::Unit,
                using_caps: Some(caps),
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: Some(32),
                body: vec![
                    PrimaryStmt::ScratchScope {
                        arena_name: "big_buf".to_owned(),
                        max_bytes: 256,
                        body: Vec::new(),
                        line: 6,
                    },
                    PrimaryStmt::ExprStmt(PrimaryExpr::EffectCall {
                        effect: "Telemetry".to_owned(),
                        op: "record".to_owned(),
                        args: vec![
                            PrimaryExpr::IntLit {
                                val: 1,
                                scalar: ScalarType::U64,
                                units: UnitVec::dimensionless(),
                                line: 7,
                            },
                            PrimaryExpr::IntLit {
                                val: 200,
                                scalar: ScalarType::U32,
                                units: UnitVec::dimensionless(),
                                line: 7,
                            },
                        ],
                        line: 7,
                    }),
                ],
                line: 4,
            },
        );
        let errs = verify_primary_module(&m12).unwrap_err();
        assert!(errs.iter().any(|d| d.code == DiagCode::IsrViolation));
        let jsonl = format_agent_diag_jsonl(&errs, &m12.name, m12.dialect);
        assert!(jsonl.contains("\"code\":\"E_ISR_VIOLATION\""));
        assert!(jsonl.contains("\"dialect\":\"dekker\""));
    }
}
