//! Stage-B 16-Byte (`128-Bit`) Flat RVSDG Intermediate Representation (`primary-bcast`).
//!
//! Implements Binchkn v3.0 Chapter 15's cache-dense 16-byte `BcastNode` (`4 nodes / 64B cache line`)
//! across all 32 orthogonal opcodes in 6 families, plus lowering from `VerifiedModule`,
//! deterministic cache-line RVSDG disassembly, and a standalone reference evaluator.

#![forbid(unsafe_code)]

pub mod disasm;
pub mod eval;
pub mod lower;

use std::collections::BTreeMap;

use primary_ir::{ArithMode, LinkWidth, PassMode, PrimaryType, ScalarType};

pub use disasm::disassemble_bcast;
pub use eval::{
    BcastEffectHandler, BcastEvalError, BcastEvaluator, BcastSlabState, BcastVal, NoopEffectHandler,
};
pub use lower::lower_to_bcast;

/// Exact 16-byte (`128-bit`) flat RVSDG node (`4 nodes / 64-byte cache line`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BcastNode {
    pub opcode: u8,
    pub flags: u8,
    pub type_id: u16,
    pub in_a: u32,
    pub in_b: u32,
    pub in_c: u32,
}

const _: () = assert!(core::mem::size_of::<BcastNode>() == 16);
const _: () = assert!(core::mem::align_of::<BcastNode>() == 4);

pub const BCAST_NONE_OPERAND: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BcastFamily {
    TerminalsAndHoles,
    PureValueAlgebra,
    AggregatesAndLinks,
    StructuredRegions,
    GuardsAndExits,
    EffectsAndRollbacks,
}

impl BcastFamily {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TerminalsAndHoles => "F0_TERMINALS",
            Self::PureValueAlgebra => "F1_VALUE_ALG",
            Self::AggregatesAndLinks => "F2_AGG_LINKS",
            Self::StructuredRegions => "F3_REGIONS",
            Self::GuardsAndExits => "F4_GUARDS",
            Self::EffectsAndRollbacks => "F5_EFFECTS",
        }
    }
}

/// Complete reconciled 32-opcode `BCAST` RVSDG algebra (`0..=31`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BcastOpcode {
    // Family 0: Terminals & Holes (4)
    Const = 0,
    Param = 1,
    SymRef = 2,
    Hole = 3,

    // Family 1: Pure Value Algebra (9)
    Add = 4,
    Sub = 5,
    Mul = 6,
    Div = 7,
    Fma = 8,
    BitLogic = 9,
    Cmp = 10,
    Select = 11,
    Grad = 12,

    // Family 2: Aggregates & Links (6)
    Pack = 13,
    Field = 14,
    MorphState = 15,
    LinkTrapOp = 16,
    LinkOptGet = 17,
    Diachronic = 18,

    // Family 3: Structured Regions (6)
    Gamma = 19,
    Theta = 20,
    OmegaSimd = 21,
    ParNursery = 22,
    Stratum = 23,
    FnRegion = 24,

    // Family 4: Guards & Exits (4)
    Must = 25,
    FailRet = 26,
    Contract = 27,
    ForkLaw = 28,

    // Family 5: Effects & Rollbacks (3)
    EffCall = 29,
    Handle = 30,
    Compensate = 31,
}

impl BcastOpcode {
    pub const ALL: [Self; 32] = [
        Self::Const,
        Self::Param,
        Self::SymRef,
        Self::Hole,
        Self::Add,
        Self::Sub,
        Self::Mul,
        Self::Div,
        Self::Fma,
        Self::BitLogic,
        Self::Cmp,
        Self::Select,
        Self::Grad,
        Self::Pack,
        Self::Field,
        Self::MorphState,
        Self::LinkTrapOp,
        Self::LinkOptGet,
        Self::Diachronic,
        Self::Gamma,
        Self::Theta,
        Self::OmegaSimd,
        Self::ParNursery,
        Self::Stratum,
        Self::FnRegion,
        Self::Must,
        Self::FailRet,
        Self::Contract,
        Self::ForkLaw,
        Self::EffCall,
        Self::Handle,
        Self::Compensate,
    ];

    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(b: u8) -> Option<Self> {
        if (b as usize) < Self::ALL.len() {
            Some(Self::ALL[b as usize])
        } else {
            None
        }
    }

    pub const fn mnemonic(self) -> &'static str {
        match self {
            Self::Const => "CONST",
            Self::Param => "PARAM",
            Self::SymRef => "SYM_REF",
            Self::Hole => "HOLE",
            Self::Add => "ADD",
            Self::Sub => "SUB",
            Self::Mul => "MUL",
            Self::Div => "DIV",
            Self::Fma => "FMA",
            Self::BitLogic => "BIT_LOGIC",
            Self::Cmp => "CMP",
            Self::Select => "SELECT",
            Self::Grad => "GRAD",
            Self::Pack => "PACK",
            Self::Field => "FIELD",
            Self::MorphState => "MORPH_STATE",
            Self::LinkTrapOp => "LINK_TRAP_OP",
            Self::LinkOptGet => "LINK_OPT_GET",
            Self::Diachronic => "DIACHRONIC",
            Self::Gamma => "GAMMA",
            Self::Theta => "THETA",
            Self::OmegaSimd => "OMEGA_SIMD",
            Self::ParNursery => "PAR_NURSERY",
            Self::Stratum => "STRATUM",
            Self::FnRegion => "FN_REGION",
            Self::Must => "MUST",
            Self::FailRet => "FAIL_RET",
            Self::Contract => "CONTRACT",
            Self::ForkLaw => "FORK_LAW",
            Self::EffCall => "EFF_CALL",
            Self::Handle => "HANDLE",
            Self::Compensate => "COMPENSATE",
        }
    }

    pub const fn family(self) -> BcastFamily {
        match self {
            Self::Const | Self::Param | Self::SymRef | Self::Hole => {
                BcastFamily::TerminalsAndHoles
            }
            Self::Add
            | Self::Sub
            | Self::Mul
            | Self::Div
            | Self::Fma
            | Self::BitLogic
            | Self::Cmp
            | Self::Select
            | Self::Grad => BcastFamily::PureValueAlgebra,
            Self::Pack
            | Self::Field
            | Self::MorphState
            | Self::LinkTrapOp
            | Self::LinkOptGet
            | Self::Diachronic => BcastFamily::AggregatesAndLinks,
            Self::Gamma
            | Self::Theta
            | Self::OmegaSimd
            | Self::ParNursery
            | Self::Stratum
            | Self::FnRegion => BcastFamily::StructuredRegions,
            Self::Must | Self::FailRet | Self::Contract | Self::ForkLaw => {
                BcastFamily::GuardsAndExits
            }
            Self::EffCall | Self::Handle | Self::Compensate => BcastFamily::EffectsAndRollbacks,
        }
    }
}

/// Escape stratum bits (`S0..S3` in `flags` bits `0..=1`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeStratum {
    S0Register = 0,
    S1Scratch = 1,
    S2ScopedPool = 2,
    S3ModuleSlab = 3,
}

/// Packed `flags: u8` helper (`[1:0]=stratum`, `[4:2]=pass_mode`, `[5]=pure`, `[7:6]=sub_op`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BcastFlags(pub u8);

impl BcastFlags {
    pub const fn pack(
        stratum: EscapeStratum,
        mode: PassMode,
        pure_region: bool,
        sub_op: u8,
    ) -> Self {
        let s = (stratum as u8) & 0b11;
        let m = match mode {
            PassMode::Val => 0,
            PassMode::In => 1,
            PassMode::InOut => 2,
            PassMode::Iso => 3,
            PassMode::Secret => 4,
        };
        let p = if pure_region { 1u8 } else { 0u8 };
        let sub = sub_op & 0b11;
        Self(s | (m << 2) | (p << 5) | (sub << 6))
    }

    pub const fn pure_sub(sub_op: u8) -> Self {
        Self::pack(EscapeStratum::S0Register, PassMode::Val, true, sub_op)
    }

    pub const fn sub_op(self) -> u8 {
        (self.0 >> 6) & 0b11
    }

    pub const fn is_pure(self) -> bool {
        ((self.0 >> 5) & 1) != 0
    }

    pub const fn arith_mode(self) -> ArithMode {
        match self.sub_op() {
            0 => ArithMode::CheckedTrap,
            1 => ArithMode::ProvenUnchecked,
            2 => ArithMode::Wrapping,
            _ => ArithMode::Saturating,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TypeInternEntry {
    pub byte_size: u32,
    pub align: u16,
    pub unit_vec_id: u16,
    pub brand_id: u16,
    pub ty: PrimaryType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BcastConst {
    Unit,
    Bool(bool),
    Int { val: i64, scalar: ScalarType },
    Float { bits: u64, scalar: ScalarType },
    SigmaInit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BcastRegion {
    pub label: String,
    pub steps: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackKind {
    Schema {
        schema: String,
        field_names: Vec<String>,
        field_nodes: Vec<u32>,
    },
    Variant {
        variant: String,
        case_name: String,
        payload_node: Option<u32>,
    },
    OptionSome,
    OptionNone,
    ResultOk,
    ResultErr,
    WrapSecret,
    DeclassifySecret,
    UnwrapOr {
        fallback_node: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldOpKind {
    SchemaFieldRead {
        field: String,
    },
    SchemaPathWrite {
        var_name: String,
        field: String,
    },
    ColumnRead {
        slab: String,
        column: String,
    },
    ColumnWrite {
        slab: String,
        column: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkOpKind {
    PoolMint {
        pool: String,
    },
    PoolDestroy {
        pool: String,
    },
    LinkDeref {
        pool: String,
        field: String,
    },
    LinkStore {
        pool: String,
        field: String,
    },
    PoolOptGet {
        pool: String,
        field: String,
    },
    SealedMint {
        pool: String,
    },
    SealedRead {
        pool: String,
        field: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StratumKind {
    GenPool {
        pool_name: String,
        schema: String,
        width: LinkWidth,
        capacity: u32,
    },
    SealedPool {
        pool_name: String,
        schema: String,
        pow2_capacity: u32,
    },
    ScratchArena {
        arena_name: String,
        max_bytes: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopKind {
    ForRange {
        var_name: String,
        start_node: u32,
        end_node: u32,
    },
    While {
        cond_region: u32,
        cond_node: u32,
        max_iters: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallDesc {
    pub callee: String,
    pub arg_nodes: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffCallDesc {
    pub effect: String,
    pub op: String,
    pub arg_nodes: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MorphDesc {
    pub base_var: String,
    pub next_state: String,
    pub updates: Vec<(String, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnEntry {
    pub name: String,
    pub fn_node: u32,
    pub body_region: u32,
    pub param_names: Vec<String>,
    pub param_modes: Vec<PassMode>,
}

#[derive(Debug, Clone)]
pub struct BcastModule {
    pub name: String,
    pub dialect: String,
    pub profile: String,
    /// Flat 16-byte RVSDG node array (`4 nodes / 64B cache line`).
    pub nodes: Vec<BcastNode>,
    pub types: Vec<TypeInternEntry>,
    pub consts: Vec<BcastConst>,
    pub symbols: Vec<String>,
    pub regions: Vec<BcastRegion>,
    pub packs: Vec<PackKind>,
    pub field_ops: Vec<FieldOpKind>,
    pub link_ops: Vec<LinkOpKind>,
    pub strata: Vec<StratumKind>,
    pub loops: Vec<LoopKind>,
    pub calls: Vec<CallDesc>,
    pub eff_calls: Vec<EffCallDesc>,
    pub morphs: Vec<MorphDesc>,
    pub functions: BTreeMap<String, FnEntry>,
}

impl BcastModule {
    pub fn cache_lines_64b(&self) -> usize {
        self.nodes.len().div_ceil(4)
    }

    pub fn raw_node_bytes(&self) -> usize {
        self.nodes.len() * core::mem::size_of::<BcastNode>()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use primary_ir::{
        verify_primary_module, AccessPath, ArithMode, BinOp, ExecProfile, FnDecl, ParamDecl,
        PassMode, PrimaryExpr, PrimaryModule, PrimaryStmt, PrimaryType, ScalarType, SourceDialect,
        UnitVec,
    };

    use super::*;

    #[test]
    fn bcast_node_is_16_bytes_and_covers_all_32_opcodes() {
        assert_eq!(core::mem::size_of::<BcastNode>(), 16);
        assert_eq!(BcastOpcode::ALL.len(), 32);

        let mut fam_counts: BTreeMap<BcastFamily, usize> = BTreeMap::new();
        for (idx, op) in BcastOpcode::ALL.iter().copied().enumerate() {
            assert_eq!(op.as_u8() as usize, idx);
            assert_eq!(BcastOpcode::from_u8(idx as u8), Some(op));
            *fam_counts.entry(op.family()).or_default() += 1;
        }
        assert_eq!(fam_counts[&BcastFamily::TerminalsAndHoles], 4);
        assert_eq!(fam_counts[&BcastFamily::PureValueAlgebra], 9);
        assert_eq!(fam_counts[&BcastFamily::AggregatesAndLinks], 6);
        assert_eq!(fam_counts[&BcastFamily::StructuredRegions], 6);
        assert_eq!(fam_counts[&BcastFamily::GuardsAndExits], 4);
        assert_eq!(fam_counts[&BcastFamily::EffectsAndRollbacks], 3);
    }

    #[test]
    fn lowers_disassembles_and_evaluates_bcast_rvsdg() {
        let mut m = PrimaryModule::new("bcast_smoke", SourceDialect::Binchkn, ExecProfile::Systems)
            .with_standard_ocap_effects();
        m.functions.insert(
            "mac_accumulate".to_owned(),
            FnDecl {
                name: "mac_accumulate".to_owned(),
                brand_params: Vec::new(),
                params: vec![
                    ParamDecl {
                        name: "a".to_owned(),
                        mode: PassMode::Val,
                        ty: PrimaryType::u64_ty(),
                    },
                    ParamDecl {
                        name: "b".to_owned(),
                        mode: PassMode::Val,
                        ty: PrimaryType::u64_ty(),
                    },
                ],
                ret_ty: PrimaryType::u64_ty(),
                using_caps: Some(BTreeSet::new()),
                column_footprints: BTreeMap::new(),
                isr_max_stack_bytes: Some(128),
                body: vec![PrimaryStmt::Return {
                    value: Some(PrimaryExpr::Binary {
                        op: BinOp::Add,
                        mode: ArithMode::CheckedTrap,
                        lhs: Box::new(PrimaryExpr::Binary {
                            op: BinOp::Mul,
                            mode: ArithMode::CheckedTrap,
                            lhs: Box::new(PrimaryExpr::Var {
                                path: AccessPath::var("a"),
                                pass_mode: None,
                                line: 4,
                            }),
                            rhs: Box::new(PrimaryExpr::Var {
                                path: AccessPath::var("b"),
                                pass_mode: None,
                                line: 4,
                            }),
                            line: 4,
                        }),
                        rhs: Box::new(PrimaryExpr::IntLit {
                            val: 7,
                            scalar: ScalarType::U64,
                            units: UnitVec::dimensionless(),
                            line: 4,
                        }),
                        line: 4,
                    }),
                    line: 4,
                }],
                line: 2,
            },
        );

        let verified = verify_primary_module(&m).expect("verifies");
        let bcast = lower_to_bcast(&verified);
        let disasm = disassemble_bcast(&bcast);
        assert!(disasm.contains("64B Cache Line 000"));
        assert!(disasm.contains("FN_REGION"));

        let mut eval = BcastEvaluator::new(&bcast);
        let mut noop = NoopEffectHandler;
        let out = eval
            .invoke(
                "mac_accumulate",
                vec![BcastVal::u64(6), BcastVal::u64(7)],
                &mut noop,
            )
            .expect("evaluates cleanly");
        assert_eq!(out, BcastVal::u64(49));
    }
}
