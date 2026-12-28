use std::collections::BTreeMap;

use primary_ir::{
    AccessPath, ArithMode, BinOp, ColumnFootprint, ExecProfile, LinkWidth, PassMode, PrimaryExpr,
    PrimaryModule, PrimaryStmt, PrimaryType, ScalarType, UnitVec,
};

use crate::binchkn::{lower_binchkn_subset, BinchknFn, BinchknSchema, BinchknSubsetModule};
use crate::dekker::{
    lower_dekker_subset, DekkerColumnsDecl, DekkerFnDecl, DekkerRegionDecl, DekkerSubsetModule,
};
use crate::verid::{lower_verid_subset, VeridProc, VeridRecord, VeridSubsetModule, VeridTable};

pub const WIRE_MAGIC_DKBC: u32 = 0x444B_4243;
pub const ERR_BAD_MAGIC: u32 = 1001;
pub const ERR_BAD_LEN: u32 = 1002;
pub const ERR_BAD_MAC: u32 = 2001;

/// Computes the reference constant-time MAC tag used by Workload 3 tests.
pub fn compute_reference_wire_mac(payload_len: u64, secret_key: u64) -> u64 {
    let pub_mix = payload_len ^ 0x9E37_79B9_7F4A_7C15;
    (secret_key ^ pub_mix).wrapping_mul(0xBF58_476D_1CE4_E5B9)
}

// =========================================================================
// WORKLOAD 1: 64B SoA Verlet / Kinematics Integrator with `[m/s]` Units
// =========================================================================

fn particle_fields() -> BTreeMap<String, PrimaryType> {
    let mut fields = BTreeMap::new();
    fields.insert(
        "pos_x".to_owned(),
        PrimaryType::scalar_with_units(ScalarType::F64, UnitVec::meters()),
    );
    fields.insert(
        "vel_x".to_owned(),
        PrimaryType::scalar_with_units(ScalarType::F64, UnitVec::meters_per_second()),
    );
    fields.insert(
        "acc_x".to_owned(),
        PrimaryType::scalar_with_units(ScalarType::F64, UnitVec::meters_per_second_sq()),
    );
    fields
}

fn kinematics_footprints() -> BTreeMap<String, ColumnFootprint> {
    let mut fp = BTreeMap::new();
    fp.insert(
        "particles".to_owned(),
        ColumnFootprint::new(&["pos_x", "vel_x", "acc_x"], &["pos_x", "vel_x"], false),
    );
    fp
}

fn kinematics_params() -> Vec<(PassMode, String, PrimaryType)> {
    vec![
        (
            PassMode::InOut,
            "particles".to_owned(),
            PrimaryType::ColumnarSlab {
                name: "Particles".to_owned(),
                schema: "Particle".to_owned(),
                capacity: 8,
            },
        ),
        (
            PassMode::Val,
            "dt".to_owned(),
            PrimaryType::scalar_with_units(ScalarType::F64, UnitVec::seconds()),
        ),
    ]
}

fn kinematics_body() -> Vec<PrimaryStmt> {
    let idx = || PrimaryExpr::Var {
        path: AccessPath::var("i"),
        pass_mode: None,
        line: 20,
    };
    vec![
        PrimaryStmt::Let {
            name: "pos_sum".to_owned(),
            mutable: true,
            ty: Some(PrimaryType::scalar_with_units(
                ScalarType::F64,
                UnitVec::meters(),
            )),
            init: PrimaryExpr::FloatLit {
                bits: 0.0f64.to_bits(),
                scalar: ScalarType::F64,
                units: UnitVec::meters(),
                line: 15,
            },
            line: 15,
        },
        PrimaryStmt::ForRange {
            var: "i".to_owned(),
            start: PrimaryExpr::IntLit {
                val: 0,
                scalar: ScalarType::U32,
                units: UnitVec::dimensionless(),
                line: 16,
            },
            end: PrimaryExpr::IntLit {
                val: 8,
                scalar: ScalarType::U32,
                units: UnitVec::dimensionless(),
                line: 16,
            },
            is_columnar_simd: true,
            body: vec![
                PrimaryStmt::Let {
                    name: "v_next".to_owned(),
                    mutable: false,
                    ty: Some(PrimaryType::scalar_with_units(
                        ScalarType::F64,
                        UnitVec::meters_per_second(),
                    )),
                    init: PrimaryExpr::Fma {
                        a: Box::new(PrimaryExpr::ColumnRead {
                            slab: "particles".to_owned(),
                            column: "acc_x".to_owned(),
                            index: Box::new(idx()),
                            line: 18,
                        }),
                        b: Box::new(PrimaryExpr::Var {
                            path: AccessPath::var("dt"),
                            pass_mode: None,
                            line: 18,
                        }),
                        c: Box::new(PrimaryExpr::ColumnRead {
                            slab: "particles".to_owned(),
                            column: "vel_x".to_owned(),
                            index: Box::new(idx()),
                            line: 18,
                        }),
                        line: 18,
                    },
                    line: 18,
                },
                PrimaryStmt::ColumnWrite {
                    slab: "particles".to_owned(),
                    column: "vel_x".to_owned(),
                    index: idx(),
                    rhs: PrimaryExpr::Var {
                        path: AccessPath::var("v_next"),
                        pass_mode: None,
                        line: 19,
                    },
                    line: 19,
                },
                PrimaryStmt::Let {
                    name: "p_next".to_owned(),
                    mutable: false,
                    ty: Some(PrimaryType::scalar_with_units(
                        ScalarType::F64,
                        UnitVec::meters(),
                    )),
                    init: PrimaryExpr::Fma {
                        a: Box::new(PrimaryExpr::Var {
                            path: AccessPath::var("v_next"),
                            pass_mode: None,
                            line: 20,
                        }),
                        b: Box::new(PrimaryExpr::Var {
                            path: AccessPath::var("dt"),
                            pass_mode: None,
                            line: 20,
                        }),
                        c: Box::new(PrimaryExpr::ColumnRead {
                            slab: "particles".to_owned(),
                            column: "pos_x".to_owned(),
                            index: Box::new(idx()),
                            line: 20,
                        }),
                        line: 20,
                    },
                    line: 20,
                },
                PrimaryStmt::ColumnWrite {
                    slab: "particles".to_owned(),
                    column: "pos_x".to_owned(),
                    index: idx(),
                    rhs: PrimaryExpr::Var {
                        path: AccessPath::var("p_next"),
                        pass_mode: None,
                        line: 21,
                    },
                    line: 21,
                },
                PrimaryStmt::Assign {
                    target: AccessPath::var("pos_sum"),
                    rhs: PrimaryExpr::Binary {
                        op: BinOp::Add,
                        mode: ArithMode::ProvenUnchecked,
                        lhs: Box::new(PrimaryExpr::Var {
                            path: AccessPath::var("pos_sum"),
                            pass_mode: None,
                            line: 22,
                        }),
                        rhs: Box::new(PrimaryExpr::Var {
                            path: AccessPath::var("p_next"),
                            pass_mode: None,
                            line: 22,
                        }),
                        line: 22,
                    },
                    line: 22,
                },
            ],
            line: 16,
        },
        PrimaryStmt::Return {
            value: Some(PrimaryExpr::Var {
                path: AccessPath::var("pos_sum"),
                pass_mode: None,
                line: 25,
            }),
            line: 25,
        },
    ]
}

pub fn build_workload1_tri_modules() -> (PrimaryModule, PrimaryModule, PrimaryModule) {
    let ret_ty = PrimaryType::scalar_with_units(ScalarType::F64, UnitVec::meters());

    let dk = DekkerSubsetModule {
        namespace: "kinematics_verlet".to_owned(),
        environment: ExecProfile::Freestanding,
        allowed_capabilities: Some(Vec::new()),
        columns: vec![DekkerColumnsDecl {
            name: "Particle".to_owned(),
            has_id_brand: None,
            fields: particle_fields(),
        }],
        regions: vec![DekkerRegionDecl {
            name: "Particles".to_owned(),
            columns_schema: "Particle".to_owned(),
            capacity: 8,
            id_width: LinkWidth::Bits32,
        }],
        functions: vec![DekkerFnDecl {
            name: "integrate_step".to_owned(),
            capabilities: Vec::new(),
            max_stack_bytes: Some(256),
            params: kinematics_params(),
            ret_ty: ret_ty.clone(),
            region_effects: kinematics_footprints(),
            body: kinematics_body(),
            line: 10,
        }],
    };

    let bck = BinchknSubsetModule {
        module_name: "kinematics_verlet".to_owned(),
        profile: ExecProfile::Freestanding,
        ceiling_effects: Some(Vec::new()),
        schemas: vec![BinchknSchema {
            name: "Particle".to_owned(),
            brand_param: None,
            states: Vec::new(),
            fields: particle_fields(),
        }],
        columnar_slabs: vec![("Particles".to_owned(), "Particle".to_owned(), 8)],
        functions: vec![BinchknFn {
            name: "integrate_step".to_owned(),
            brand_params: Vec::new(),
            params: kinematics_params(),
            ret_ty: ret_ty.clone(),
            using_effects: Vec::new(),
            columnar_footprints: kinematics_footprints(),
            isr_budget: Some(256),
            stmts: kinematics_body(),
            line: 10,
        }],
    };

    let vd = VeridSubsetModule {
        name: "kinematics_verlet".to_owned(),
        profile: ExecProfile::Freestanding,
        max_caps: Some(Vec::new()),
        records: vec![VeridRecord {
            name: "Particle".to_owned(),
            arena_brand: None,
            fields: particle_fields(),
        }],
        tables: vec![VeridTable {
            name: "Particles".to_owned(),
            record: "Particle".to_owned(),
            rows: 8,
        }],
        procs: vec![VeridProc {
            name: "integrate_step".to_owned(),
            params: kinematics_params(),
            ret_ty,
            caps: Vec::new(),
            table_contracts: kinematics_footprints(),
            isr_stack_limit: Some(256),
            body: kinematics_body(),
            line: 10,
        }],
    };

    (
        lower_dekker_subset(&dk),
        lower_binchkn_subset(&bck),
        lower_verid_subset(&vd),
    )
}

// =========================================================================
// WORKLOAD 2: Branded Generational Link32 Splice & Saturating-Tombstone ABA
// =========================================================================

fn task_fields() -> BTreeMap<String, PrimaryType> {
    let mut fields = BTreeMap::new();
    fields.insert("weight".to_owned(), PrimaryType::u64_ty());
    fields.insert(
        "next".to_owned(),
        PrimaryType::Option(Box::new(PrimaryType::GenLink {
            schema: "Task".to_owned(),
            brand: "@G".to_owned(),
            width: LinkWidth::Bits32,
        })),
    );
    fields
}

fn make_task_init(weight_expr: PrimaryExpr, brand: &str, line: u32) -> PrimaryExpr {
    let mut fields = BTreeMap::new();
    fields.insert("weight".to_owned(), weight_expr);
    fields.insert(
        "next".to_owned(),
        PrimaryExpr::NoneLit {
            inner_ty: PrimaryType::GenLink {
                schema: "Task".to_owned(),
                brand: brand.to_owned(),
                width: LinkWidth::Bits32,
            },
            line,
        },
    );
    PrimaryExpr::SchemaInit {
        schema: "Task".to_owned(),
        brand: Some(brand.to_owned()),
        state: None,
        fields,
        line,
    }
}

fn u64_lit(v: i64, line: u32) -> PrimaryExpr {
    PrimaryExpr::IntLit {
        val: v,
        scalar: ScalarType::U64,
        units: UnitVec::dimensionless(),
        line,
    }
}

fn u32_lit(v: i64, line: u32) -> PrimaryExpr {
    PrimaryExpr::IntLit {
        val: v,
        scalar: ScalarType::U32,
        units: UnitVec::dimensionless(),
        line,
    }
}

fn add_u64(a: PrimaryExpr, b: PrimaryExpr, line: u32) -> PrimaryExpr {
    PrimaryExpr::Binary {
        op: BinOp::Add,
        mode: ArithMode::CheckedTrap,
        lhs: Box::new(a),
        rhs: Box::new(b),
        line,
    }
}

fn var_expr(name: &str, line: u32) -> PrimaryExpr {
    PrimaryExpr::Var {
        path: AccessPath::var(name),
        pass_mode: None,
        line,
    }
}

fn aba_splice_body() -> Vec<PrimaryStmt> {
    let brand = "@G_task";
    let link_ty = PrimaryType::GenLink {
        schema: "Task".to_owned(),
        brand: brand.to_owned(),
        width: LinkWidth::Bits32,
    };

    vec![
        PrimaryStmt::Let {
            name: "result_acc".to_owned(),
            mutable: true,
            ty: Some(PrimaryType::u64_ty()),
            init: u64_lit(0, 12),
            line: 12,
        },
        PrimaryStmt::GenPoolScope {
            pool_name: "pool".to_owned(),
            schema: "Task".to_owned(),
            brand: brand.to_owned(),
            width: LinkWidth::Bits32,
            capacity: 4,
            body: vec![
                // Phase A: Drive slot 0 across 65,534 mint+destroy cycles (`1 -> 65,535 == UINT16_MAX`),
                // permanently retiring slot 0 as a saturating tombstone!
                PrimaryStmt::Let {
                    name: "last_slot0".to_owned(),
                    mutable: true,
                    ty: Some(link_ty.clone()),
                    init: PrimaryExpr::PoolMint {
                        pool: "pool".to_owned(),
                        init: Box::new(make_task_init(u64_lit(1, 15), brand, 15)),
                        line: 15,
                    },
                    line: 15,
                },
                PrimaryStmt::PoolDestroy {
                    pool: "pool".to_owned(),
                    link: var_expr("last_slot0", 16),
                    line: 16,
                },
                PrimaryStmt::ForRange {
                    var: "cycle".to_owned(),
                    start: u32_lit(0, 17),
                    end: u32_lit(65533, 17),
                    is_columnar_simd: false,
                    body: vec![
                        PrimaryStmt::Assign {
                            target: AccessPath::var("last_slot0"),
                            rhs: PrimaryExpr::PoolMint {
                                pool: "pool".to_owned(),
                                init: Box::new(make_task_init(u64_lit(1, 18), brand, 18)),
                                line: 18,
                            },
                            line: 18,
                        },
                        PrimaryStmt::PoolDestroy {
                            pool: "pool".to_owned(),
                            link: var_expr("last_slot0", 19),
                            line: 19,
                        },
                    ],
                    line: 17,
                },
                // Slot 0 is now saturated at UINT16_MAX (65535); `pool.get(last_slot0)` MUST be None -> 999.
                PrimaryStmt::Let {
                    name: "tombstone_probe".to_owned(),
                    mutable: false,
                    ty: Some(PrimaryType::u64_ty()),
                    init: PrimaryExpr::UnwrapOr {
                        opt: Box::new(PrimaryExpr::PoolGet {
                            pool: "pool".to_owned(),
                            link: Box::new(var_expr("last_slot0", 22)),
                            field: "weight".to_owned(),
                            line: 22,
                        }),
                        fallback: Box::new(u64_lit(999, 22)),
                        line: 22,
                    },
                    line: 22,
                },
                // Phase B: Mint 3 live tasks (automatically skipping retired tombstone slot 0 -> slots 1, 2, 3)
                PrimaryStmt::Let {
                    name: "n1".to_owned(),
                    mutable: false,
                    ty: Some(link_ty.clone()),
                    init: PrimaryExpr::PoolMint {
                        pool: "pool".to_owned(),
                        init: Box::new(make_task_init(
                            add_u64(var_expr("base_weight", 24), u64_lit(10, 24), 24),
                            brand,
                            24,
                        )),
                        line: 24,
                    },
                    line: 24,
                },
                PrimaryStmt::Let {
                    name: "n2".to_owned(),
                    mutable: false,
                    ty: Some(link_ty.clone()),
                    init: PrimaryExpr::PoolMint {
                        pool: "pool".to_owned(),
                        init: Box::new(make_task_init(
                            add_u64(var_expr("base_weight", 25), u64_lit(20, 25), 25),
                            brand,
                            25,
                        )),
                        line: 25,
                    },
                    line: 25,
                },
                PrimaryStmt::Let {
                    name: "n3".to_owned(),
                    mutable: false,
                    ty: Some(link_ty.clone()),
                    init: PrimaryExpr::PoolMint {
                        pool: "pool".to_owned(),
                        init: Box::new(make_task_init(
                            add_u64(var_expr("base_weight", 26), u64_lit(30, 26), 26),
                            brand,
                            26,
                        )),
                        line: 26,
                    },
                    line: 26,
                },
                // Splice n1 ~> next = Some(n2), n2 ~> next = Some(n3)
                PrimaryStmt::LinkStore {
                    pool: "pool".to_owned(),
                    link: var_expr("n1", 28),
                    field: "next".to_owned(),
                    rhs: PrimaryExpr::Some {
                        inner: Box::new(var_expr("n2", 28)),
                        line: 28,
                    },
                    line: 28,
                },
                PrimaryStmt::LinkStore {
                    pool: "pool".to_owned(),
                    link: var_expr("n2", 29),
                    field: "next".to_owned(),
                    rhs: PrimaryExpr::Some {
                        inner: Box::new(var_expr("n3", 29)),
                        line: 29,
                    },
                    line: 29,
                },
                // Splice out n2: mid = (n1~>next) ?? n1; tail = (mid~>next) ?? n1; n1~>next = Some(tail); destroy(n2)
                PrimaryStmt::Let {
                    name: "mid".to_owned(),
                    mutable: false,
                    ty: Some(link_ty.clone()),
                    init: PrimaryExpr::UnwrapOr {
                        opt: Box::new(PrimaryExpr::LinkDeref {
                            pool: "pool".to_owned(),
                            link: Box::new(var_expr("n1", 31)),
                            field: "next".to_owned(),
                            line: 31,
                        }),
                        fallback: Box::new(var_expr("n1", 31)),
                        line: 31,
                    },
                    line: 31,
                },
                PrimaryStmt::Let {
                    name: "tail".to_owned(),
                    mutable: false,
                    ty: Some(link_ty.clone()),
                    init: PrimaryExpr::UnwrapOr {
                        opt: Box::new(PrimaryExpr::LinkDeref {
                            pool: "pool".to_owned(),
                            link: Box::new(var_expr("mid", 32)),
                            field: "next".to_owned(),
                            line: 32,
                        }),
                        fallback: Box::new(var_expr("n1", 32)),
                        line: 32,
                    },
                    line: 32,
                },
                PrimaryStmt::LinkStore {
                    pool: "pool".to_owned(),
                    link: var_expr("n1", 33),
                    field: "next".to_owned(),
                    rhs: PrimaryExpr::Some {
                        inner: Box::new(var_expr("tail", 33)),
                        line: 33,
                    },
                    line: 33,
                },
                PrimaryStmt::PoolDestroy {
                    pool: "pool".to_owned(),
                    link: var_expr("n2", 34),
                    line: 34,
                },
                // Mint n4 into n2's recycled slot (slot 2, now gen 2) and verify stale n2 returns None -> 7
                PrimaryStmt::Let {
                    name: "n4".to_owned(),
                    mutable: false,
                    ty: Some(link_ty.clone()),
                    init: PrimaryExpr::PoolMint {
                        pool: "pool".to_owned(),
                        init: Box::new(make_task_init(
                            add_u64(var_expr("base_weight", 36), u64_lit(400, 36), 36),
                            brand,
                            36,
                        )),
                        line: 36,
                    },
                    line: 36,
                },
                PrimaryStmt::Let {
                    name: "aba_probe".to_owned(),
                    mutable: false,
                    ty: Some(PrimaryType::u64_ty()),
                    init: PrimaryExpr::UnwrapOr {
                        opt: Box::new(PrimaryExpr::PoolGet {
                            pool: "pool".to_owned(),
                            link: Box::new(var_expr("n2", 37)),
                            field: "weight".to_owned(),
                            line: 37,
                        }),
                        fallback: Box::new(u64_lit(7, 37)),
                        line: 37,
                    },
                    line: 37,
                },
                PrimaryStmt::Let {
                    name: "spliced_next".to_owned(),
                    mutable: false,
                    ty: Some(link_ty),
                    init: PrimaryExpr::UnwrapOr {
                        opt: Box::new(PrimaryExpr::LinkDeref {
                            pool: "pool".to_owned(),
                            link: Box::new(var_expr("n1", 38)),
                            field: "next".to_owned(),
                            line: 38,
                        }),
                        fallback: Box::new(var_expr("n1", 38)),
                        line: 38,
                    },
                    line: 38,
                },
                PrimaryStmt::Assign {
                    target: AccessPath::var("result_acc"),
                    rhs: add_u64(
                        add_u64(
                            add_u64(
                                PrimaryExpr::LinkDeref {
                                    pool: "pool".to_owned(),
                                    link: Box::new(var_expr("n1", 40)),
                                    field: "weight".to_owned(),
                                    line: 40,
                                },
                                PrimaryExpr::LinkDeref {
                                    pool: "pool".to_owned(),
                                    link: Box::new(var_expr("spliced_next", 40)),
                                    field: "weight".to_owned(),
                                    line: 40,
                                },
                                40,
                            ),
                            PrimaryExpr::LinkDeref {
                                pool: "pool".to_owned(),
                                link: Box::new(var_expr("n4", 40)),
                                field: "weight".to_owned(),
                                line: 40,
                            },
                            40,
                        ),
                        add_u64(
                            var_expr("tombstone_probe", 40),
                            var_expr("aba_probe", 40),
                            40,
                        ),
                        40,
                    ),
                    line: 40,
                },
            ],
            line: 14,
        },
        PrimaryStmt::Return {
            value: Some(var_expr("result_acc", 43)),
            line: 43,
        },
    ]
}

pub fn build_workload2_tri_modules() -> (PrimaryModule, PrimaryModule, PrimaryModule) {
    let params = vec![(
        PassMode::Val,
        "base_weight".to_owned(),
        PrimaryType::u64_ty(),
    )];
    let ret_ty = PrimaryType::u64_ty();

    let dk = DekkerSubsetModule {
        namespace: "task_splice_aba".to_owned(),
        environment: ExecProfile::Systems,
        allowed_capabilities: Some(Vec::new()),
        columns: vec![DekkerColumnsDecl {
            name: "Task".to_owned(),
            has_id_brand: Some("@G".to_owned()),
            fields: task_fields(),
        }],
        regions: Vec::new(),
        functions: vec![DekkerFnDecl {
            name: "splice_and_retire_aba".to_owned(),
            capabilities: Vec::new(),
            max_stack_bytes: None,
            params: params.clone(),
            ret_ty: ret_ty.clone(),
            region_effects: BTreeMap::new(),
            body: aba_splice_body(),
            line: 10,
        }],
    };

    let bck = BinchknSubsetModule {
        module_name: "task_splice_aba".to_owned(),
        profile: ExecProfile::Systems,
        ceiling_effects: Some(Vec::new()),
        schemas: vec![BinchknSchema {
            name: "Task".to_owned(),
            brand_param: Some("@G".to_owned()),
            states: Vec::new(),
            fields: task_fields(),
        }],
        columnar_slabs: Vec::new(),
        functions: vec![BinchknFn {
            name: "splice_and_retire_aba".to_owned(),
            brand_params: Vec::new(),
            params: params.clone(),
            ret_ty: ret_ty.clone(),
            using_effects: Vec::new(),
            columnar_footprints: BTreeMap::new(),
            isr_budget: None,
            stmts: aba_splice_body(),
            line: 10,
        }],
    };

    let vd = VeridSubsetModule {
        name: "task_splice_aba".to_owned(),
        profile: ExecProfile::Systems,
        max_caps: Some(Vec::new()),
        records: vec![VeridRecord {
            name: "Task".to_owned(),
            arena_brand: Some("@G".to_owned()),
            fields: task_fields(),
        }],
        tables: Vec::new(),
        procs: vec![VeridProc {
            name: "splice_and_retire_aba".to_owned(),
            params,
            ret_ty,
            caps: Vec::new(),
            table_contracts: BTreeMap::new(),
            isr_stack_limit: None,
            body: aba_splice_body(),
            line: 10,
        }],
    };

    (
        lower_dekker_subset(&dk),
        lower_binchkn_subset(&bck),
        lower_verid_subset(&vd),
    )
}

// =========================================================================
// WORKLOAD 3: `T ! E` + `secret` Constant-Time MAC + `@tail` OCap Effects
// =========================================================================

fn res_u64_u32() -> PrimaryType {
    PrimaryType::Result {
        ok: Box::new(PrimaryType::u64_ty()),
        err: Box::new(PrimaryType::u32_ty()),
    }
}

fn parse_header_body() -> Vec<PrimaryStmt> {
    vec![
        PrimaryStmt::If {
            cond: PrimaryExpr::Binary {
                op: BinOp::Ne,
                mode: ArithMode::ProvenUnchecked,
                lhs: Box::new(var_expr("magic", 12)),
                rhs: Box::new(u32_lit(WIRE_MAGIC_DKBC as i64, 12)),
                line: 12,
            },
            then_body: vec![PrimaryStmt::Return {
                value: Some(PrimaryExpr::ErrVal {
                    err: Box::new(u32_lit(ERR_BAD_MAGIC as i64, 13)),
                    ok_ty: PrimaryType::u64_ty(),
                    line: 13,
                }),
                line: 13,
            }],
            else_body: Vec::new(),
            line: 12,
        },
        PrimaryStmt::If {
            cond: PrimaryExpr::Binary {
                op: BinOp::Eq,
                mode: ArithMode::ProvenUnchecked,
                lhs: Box::new(var_expr("payload_len", 15)),
                rhs: Box::new(u64_lit(0, 15)),
                line: 15,
            },
            then_body: vec![PrimaryStmt::Return {
                value: Some(PrimaryExpr::ErrVal {
                    err: Box::new(u32_lit(ERR_BAD_LEN as i64, 16)),
                    ok_ty: PrimaryType::u64_ty(),
                    line: 16,
                }),
                line: 16,
            }],
            else_body: Vec::new(),
            line: 15,
        },
        PrimaryStmt::If {
            cond: PrimaryExpr::Binary {
                op: BinOp::Gt,
                mode: ArithMode::ProvenUnchecked,
                lhs: Box::new(var_expr("payload_len", 18)),
                rhs: Box::new(u64_lit(4096, 18)),
                line: 18,
            },
            then_body: vec![PrimaryStmt::Return {
                value: Some(PrimaryExpr::ErrVal {
                    err: Box::new(u32_lit(ERR_BAD_LEN as i64, 19)),
                    ok_ty: PrimaryType::u64_ty(),
                    line: 19,
                }),
                line: 19,
            }],
            else_body: Vec::new(),
            line: 18,
        },
        PrimaryStmt::Return {
            value: Some(PrimaryExpr::OkVal {
                val: Box::new(var_expr("payload_len", 21)),
                err_ty: PrimaryType::u32_ty(),
                line: 21,
            }),
            line: 21,
        },
    ]
}

fn authenticate_packet_body() -> Vec<PrimaryStmt> {
    let sec_u64 = PrimaryType::Secret(Box::new(PrimaryType::u64_ty()));
    let sec_bool = PrimaryType::Secret(Box::new(PrimaryType::bool_ty()));

    vec![
        // 1. Query monotonic timestamp via @tail Clock OCap effect
        PrimaryStmt::Let {
            name: "ts_ns".to_owned(),
            mutable: false,
            ty: Some(PrimaryType::u64_ty()),
            init: PrimaryExpr::EffectCall {
                effect: "Clock".to_owned(),
                op: "now_ns".to_owned(),
                args: Vec::new(),
                line: 30,
            },
            line: 30,
        },
        // 2. Validate header with `?` early value-error propagation (zero unwinding!)
        PrimaryStmt::Let {
            name: "checked_len".to_owned(),
            mutable: false,
            ty: Some(PrimaryType::u64_ty()),
            init: PrimaryExpr::TryPropagate {
                res: Box::new(PrimaryExpr::Call {
                    callee: "parse_wire_header".to_owned(),
                    args: vec![var_expr("magic", 31), var_expr("payload_len", 31)],
                    line: 31,
                }),
                line: 31,
            },
            line: 31,
        },
        // 3. Constant-time MAC verification over Secret<u64> (zero secret branches!)
        PrimaryStmt::Let {
            name: "pub_mix".to_owned(),
            mutable: false,
            ty: Some(sec_u64.clone()),
            init: PrimaryExpr::WrapSecret {
                inner: Box::new(PrimaryExpr::Binary {
                    op: BinOp::BitXor,
                    mode: ArithMode::Wrapping,
                    lhs: Box::new(var_expr("checked_len", 33)),
                    rhs: Box::new(u64_lit(0x9E37_79B9_7F4A_7C15u64 as i64, 33)),
                    line: 33,
                }),
                line: 33,
            },
            line: 33,
        },
        PrimaryStmt::Let {
            name: "expected_mac".to_owned(),
            mutable: true,
            ty: Some(sec_u64),
            init: PrimaryExpr::Binary {
                op: BinOp::Mul,
                mode: ArithMode::Wrapping,
                lhs: Box::new(PrimaryExpr::Binary {
                    op: BinOp::BitXor,
                    mode: ArithMode::Wrapping,
                    lhs: Box::new(var_expr("secret_key", 34)),
                    rhs: Box::new(var_expr("pub_mix", 34)),
                    line: 34,
                }),
                rhs: Box::new(PrimaryExpr::WrapSecret {
                    inner: Box::new(u64_lit(0xBF58_476D_1CE4_E5B9u64 as i64, 34)),
                    line: 34,
                }),
                line: 34,
            },
            line: 34,
        },
        PrimaryStmt::Let {
            name: "mac_ok".to_owned(),
            mutable: false,
            ty: Some(sec_bool),
            init: PrimaryExpr::CtEq {
                lhs: Box::new(var_expr("expected_mac", 35)),
                rhs: Box::new(var_expr("wire_mac", 35)),
                line: 35,
            },
            line: 35,
        },
        PrimaryStmt::Let {
            name: "status_sec".to_owned(),
            mutable: false,
            ty: Some(PrimaryType::Secret(Box::new(PrimaryType::u32_ty()))),
            init: PrimaryExpr::CtSelect {
                cond_secret: Box::new(var_expr("mac_ok", 36)),
                if_true: Box::new(PrimaryExpr::WrapSecret {
                    inner: Box::new(u32_lit(200, 36)),
                    line: 36,
                }),
                if_false: Box::new(PrimaryExpr::WrapSecret {
                    inner: Box::new(u32_lit(403, 36)),
                    line: 36,
                }),
                line: 36,
            },
            line: 36,
        },
        // Volatile secret scrubbing before audit declassification
        PrimaryStmt::Zeroize {
            var: "expected_mac".to_owned(),
            line: 37,
        },
        PrimaryStmt::Zeroize {
            var: "secret_key".to_owned(),
            line: 38,
        },
        PrimaryStmt::Let {
            name: "status_code".to_owned(),
            mutable: false,
            ty: Some(PrimaryType::u32_ty()),
            init: PrimaryExpr::DeclassifySecret {
                inner: Box::new(var_expr("status_sec", 39)),
                line: 39,
            },
            line: 39,
        },
        // 4. Emit @tail Telemetry audit record
        PrimaryStmt::ExprStmt(PrimaryExpr::EffectCall {
            effect: "Telemetry".to_owned(),
            op: "record".to_owned(),
            args: vec![var_expr("ts_ns", 40), var_expr("status_code", 40)],
            line: 40,
        }),
        PrimaryStmt::If {
            cond: PrimaryExpr::Binary {
                op: BinOp::Eq,
                mode: ArithMode::ProvenUnchecked,
                lhs: Box::new(var_expr("status_code", 41)),
                rhs: Box::new(u32_lit(200, 41)),
                line: 41,
            },
            then_body: vec![PrimaryStmt::Return {
                value: Some(PrimaryExpr::OkVal {
                    val: Box::new(add_u64(
                        var_expr("ts_ns", 42),
                        var_expr("checked_len", 42),
                        42,
                    )),
                    err_ty: PrimaryType::u32_ty(),
                    line: 42,
                }),
                line: 42,
            }],
            else_body: vec![PrimaryStmt::Return {
                value: Some(PrimaryExpr::ErrVal {
                    err: Box::new(u32_lit(ERR_BAD_MAC as i64, 44)),
                    ok_ty: PrimaryType::u64_ty(),
                    line: 44,
                }),
                line: 44,
            }],
            line: 41,
        },
    ]
}

pub fn build_workload3_tri_modules() -> (PrimaryModule, PrimaryModule, PrimaryModule) {
    let parse_params = vec![
        (PassMode::Val, "magic".to_owned(), PrimaryType::u32_ty()),
        (
            PassMode::Val,
            "payload_len".to_owned(),
            PrimaryType::u64_ty(),
        ),
    ];
    let auth_params = vec![
        (PassMode::Val, "magic".to_owned(), PrimaryType::u32_ty()),
        (
            PassMode::Val,
            "payload_len".to_owned(),
            PrimaryType::u64_ty(),
        ),
        (
            PassMode::Secret,
            "secret_key".to_owned(),
            PrimaryType::u64_ty(),
        ),
        (
            PassMode::Secret,
            "wire_mac".to_owned(),
            PrimaryType::u64_ty(),
        ),
    ];
    let ceiling = vec!["Clock".to_owned(), "Telemetry".to_owned()];

    let dk = DekkerSubsetModule {
        namespace: "wire_mac_ocap".to_owned(),
        environment: ExecProfile::Systems,
        allowed_capabilities: Some(ceiling.clone()),
        columns: Vec::new(),
        regions: Vec::new(),
        functions: vec![
            DekkerFnDecl {
                name: "parse_wire_header".to_owned(),
                capabilities: Vec::new(),
                max_stack_bytes: Some(128),
                params: parse_params.clone(),
                ret_ty: res_u64_u32(),
                region_effects: BTreeMap::new(),
                body: parse_header_body(),
                line: 10,
            },
            DekkerFnDecl {
                name: "authenticate_packet".to_owned(),
                capabilities: ceiling.clone(),
                max_stack_bytes: None,
                params: auth_params.clone(),
                ret_ty: res_u64_u32(),
                region_effects: BTreeMap::new(),
                body: authenticate_packet_body(),
                line: 28,
            },
        ],
    };

    let bck = BinchknSubsetModule {
        module_name: "wire_mac_ocap".to_owned(),
        profile: ExecProfile::Systems,
        ceiling_effects: Some(ceiling.clone()),
        schemas: Vec::new(),
        columnar_slabs: Vec::new(),
        functions: vec![
            BinchknFn {
                name: "parse_wire_header".to_owned(),
                brand_params: Vec::new(),
                params: parse_params.clone(),
                ret_ty: res_u64_u32(),
                using_effects: Vec::new(),
                columnar_footprints: BTreeMap::new(),
                isr_budget: Some(128),
                stmts: parse_header_body(),
                line: 10,
            },
            BinchknFn {
                name: "authenticate_packet".to_owned(),
                brand_params: Vec::new(),
                params: auth_params.clone(),
                ret_ty: res_u64_u32(),
                using_effects: ceiling.clone(),
                columnar_footprints: BTreeMap::new(),
                isr_budget: None,
                stmts: authenticate_packet_body(),
                line: 28,
            },
        ],
    };

    let vd = VeridSubsetModule {
        name: "wire_mac_ocap".to_owned(),
        profile: ExecProfile::Systems,
        max_caps: Some(ceiling.clone()),
        records: Vec::new(),
        tables: Vec::new(),
        procs: vec![
            VeridProc {
                name: "parse_wire_header".to_owned(),
                params: parse_params,
                ret_ty: res_u64_u32(),
                caps: Vec::new(),
                table_contracts: BTreeMap::new(),
                isr_stack_limit: Some(128),
                body: parse_header_body(),
                line: 10,
            },
            VeridProc {
                name: "authenticate_packet".to_owned(),
                params: auth_params,
                ret_ty: res_u64_u32(),
                caps: ceiling,
                table_contracts: BTreeMap::new(),
                isr_stack_limit: None,
                body: authenticate_packet_body(),
                line: 28,
            },
        ],
    };

    (
        lower_dekker_subset(&dk),
        lower_binchkn_subset(&bck),
        lower_verid_subset(&vd),
    )
}
