use std::collections::{BTreeMap, BTreeSet};

use crate::types::{
    AccessPath, ExecProfile, LinkWidth, PassMode, PrimaryType, ScalarType, SourceDialect, UnitVec,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ArithMode {
    CheckedTrap,
    ProvenUnchecked,
    Wrapping,
    Saturating,
}

impl ArithMode {
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::CheckedTrap => 0,
            Self::ProvenUnchecked => 1,
            Self::Wrapping => 2,
            Self::Saturating => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    BitAnd,
    BitOr,
    BitXor,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl BinOp {
    pub const fn is_comparison(self) -> bool {
        matches!(
            self,
            Self::Eq | Self::Ne | Self::Lt | Self::Le | Self::Gt | Self::Ge
        )
    }

    pub const fn is_bitwise(self) -> bool {
        matches!(self, Self::BitAnd | Self::BitOr | Self::BitXor)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GuardCmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MustGuard {
    pub lhs: PrimaryExpr,
    pub cmp: GuardCmp,
    pub rhs: PrimaryExpr,
    pub line: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColumnFootprint {
    pub reads: BTreeSet<String>,
    pub writes: BTreeSet<String>,
    pub mutates_layout: bool,
}

impl ColumnFootprint {
    pub fn new(reads: &[&str], writes: &[&str], mutates_layout: bool) -> Self {
        Self {
            reads: reads.iter().map(|s| (*s).to_owned()).collect(),
            writes: writes.iter().map(|s| (*s).to_owned()).collect(),
            mutates_layout,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectOpDecl {
    pub name: String,
    pub params: Vec<PrimaryType>,
    pub ret: PrimaryType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectInterface {
    pub name: String,
    pub is_tail_resumptive: bool,
    pub is_isr_safe: bool,
    pub ops: BTreeMap<String, EffectOpDecl>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaDecl {
    pub name: String,
    pub brand_param: Option<String>,
    pub states: BTreeSet<String>,
    pub fields: BTreeMap<String, PrimaryType>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantDecl {
    pub name: String,
    pub cases: BTreeMap<String, Option<PrimaryType>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnarSlabDecl {
    pub name: String,
    pub schema: String,
    pub capacity: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamDecl {
    pub name: String,
    pub mode: PassMode,
    pub ty: PrimaryType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrimaryExpr {
    BoolLit {
        val: bool,
        line: u32,
    },
    IntLit {
        val: i64,
        scalar: ScalarType,
        units: UnitVec,
        line: u32,
    },
    FloatLit {
        bits: u64,
        scalar: ScalarType,
        units: UnitVec,
        line: u32,
    },
    Var {
        path: AccessPath,
        pass_mode: Option<PassMode>,
        line: u32,
    },
    /// Explicit forgery attempt (always rejected by `E_LINK_FORGERY`).
    RawLinkForge {
        raw_bits: u64,
        target_ty: PrimaryType,
        line: u32,
    },
    Binary {
        op: BinOp,
        mode: ArithMode,
        lhs: Box<PrimaryExpr>,
        rhs: Box<PrimaryExpr>,
        line: u32,
    },
    Fma {
        a: Box<PrimaryExpr>,
        b: Box<PrimaryExpr>,
        c: Box<PrimaryExpr>,
        line: u32,
    },
    CtEq {
        lhs: Box<PrimaryExpr>,
        rhs: Box<PrimaryExpr>,
        line: u32,
    },
    CtSelect {
        cond_secret: Box<PrimaryExpr>,
        if_true: Box<PrimaryExpr>,
        if_false: Box<PrimaryExpr>,
        line: u32,
    },
    WrapSecret {
        inner: Box<PrimaryExpr>,
        line: u32,
    },
    DeclassifySecret {
        inner: Box<PrimaryExpr>,
        line: u32,
    },
    Some {
        inner: Box<PrimaryExpr>,
        line: u32,
    },
    NoneLit {
        inner_ty: PrimaryType,
        line: u32,
    },
    IsSome {
        expr: Box<PrimaryExpr>,
        line: u32,
    },
    UnwrapOr {
        opt: Box<PrimaryExpr>,
        fallback: Box<PrimaryExpr>,
        line: u32,
    },
    OkVal {
        val: Box<PrimaryExpr>,
        err_ty: PrimaryType,
        line: u32,
    },
    ErrVal {
        err: Box<PrimaryExpr>,
        ok_ty: PrimaryType,
        line: u32,
    },
    TryPropagate {
        res: Box<PrimaryExpr>,
        line: u32,
    },
    SchemaInit {
        schema: String,
        brand: Option<String>,
        state: Option<String>,
        fields: BTreeMap<String, PrimaryExpr>,
        line: u32,
    },
    VariantInit {
        variant: String,
        case_name: String,
        payload: Option<Box<PrimaryExpr>>,
        line: u32,
    },
    ColumnRead {
        slab: String,
        column: String,
        index: Box<PrimaryExpr>,
        line: u32,
    },
    PoolMint {
        pool: String,
        init: Box<PrimaryExpr>,
        line: u32,
    },
    PoolGet {
        pool: String,
        link: Box<PrimaryExpr>,
        field: String,
        line: u32,
    },
    LinkDeref {
        pool: String,
        link: Box<PrimaryExpr>,
        field: String,
        line: u32,
    },
    SealedMint {
        pool: String,
        init: Box<PrimaryExpr>,
        line: u32,
    },
    SealedRead {
        pool: String,
        coord: Box<PrimaryExpr>,
        field: String,
        line: u32,
    },
    MorphState {
        base_var: String,
        next_state: String,
        updated_fields: BTreeMap<String, PrimaryExpr>,
        line: u32,
    },
    Call {
        callee: String,
        args: Vec<PrimaryExpr>,
        line: u32,
    },
    EffectCall {
        effect: String,
        op: String,
        args: Vec<PrimaryExpr>,
        line: u32,
    },
}

impl PrimaryExpr {
    pub fn line(&self) -> u32 {
        match self {
            Self::BoolLit { line, .. }
            | Self::IntLit { line, .. }
            | Self::FloatLit { line, .. }
            | Self::Var { line, .. }
            | Self::RawLinkForge { line, .. }
            | Self::Binary { line, .. }
            | Self::Fma { line, .. }
            | Self::CtEq { line, .. }
            | Self::CtSelect { line, .. }
            | Self::WrapSecret { line, .. }
            | Self::DeclassifySecret { line, .. }
            | Self::Some { line, .. }
            | Self::NoneLit { line, .. }
            | Self::IsSome { line, .. }
            | Self::UnwrapOr { line, .. }
            | Self::OkVal { line, .. }
            | Self::ErrVal { line, .. }
            | Self::TryPropagate { line, .. }
            | Self::SchemaInit { line, .. }
            | Self::VariantInit { line, .. }
            | Self::ColumnRead { line, .. }
            | Self::PoolMint { line, .. }
            | Self::PoolGet { line, .. }
            | Self::LinkDeref { line, .. }
            | Self::SealedMint { line, .. }
            | Self::SealedRead { line, .. }
            | Self::MorphState { line, .. }
            | Self::Call { line, .. }
            | Self::EffectCall { line, .. } => *line,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrimaryStmt {
    Let {
        name: String,
        mutable: bool,
        ty: Option<PrimaryType>,
        init: PrimaryExpr,
        line: u32,
    },
    Assign {
        target: AccessPath,
        rhs: PrimaryExpr,
        line: u32,
    },
    ColumnWrite {
        slab: String,
        column: String,
        index: PrimaryExpr,
        rhs: PrimaryExpr,
        line: u32,
    },
    PoolDestroy {
        pool: String,
        link: PrimaryExpr,
        line: u32,
    },
    LinkStore {
        pool: String,
        link: PrimaryExpr,
        field: String,
        rhs: PrimaryExpr,
        line: u32,
    },
    GenPoolScope {
        pool_name: String,
        schema: String,
        brand: String,
        width: LinkWidth,
        capacity: u32,
        body: Vec<PrimaryStmt>,
        line: u32,
    },
    SealedPoolScope {
        pool_name: String,
        schema: String,
        brand: String,
        pow2_capacity: u32,
        body: Vec<PrimaryStmt>,
        line: u32,
    },
    ScratchScope {
        arena_name: String,
        max_bytes: u32,
        body: Vec<PrimaryStmt>,
        line: u32,
    },
    Must(MustGuard),
    If {
        cond: PrimaryExpr,
        then_body: Vec<PrimaryStmt>,
        else_body: Vec<PrimaryStmt>,
        line: u32,
    },
    ForRange {
        var: String,
        start: PrimaryExpr,
        end: PrimaryExpr,
        is_columnar_simd: bool,
        body: Vec<PrimaryStmt>,
        line: u32,
    },
    While {
        cond: PrimaryExpr,
        max_iters: u32,
        body: Vec<PrimaryStmt>,
        line: u32,
    },
    Zeroize {
        var: String,
        line: u32,
    },
    ExprStmt(PrimaryExpr),
    Return {
        value: Option<PrimaryExpr>,
        line: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnDecl {
    pub name: String,
    pub brand_params: Vec<String>,
    pub params: Vec<ParamDecl>,
    pub ret_ty: PrimaryType,
    pub using_caps: Option<BTreeSet<String>>,
    pub column_footprints: BTreeMap<String, ColumnFootprint>,
    pub isr_max_stack_bytes: Option<u32>,
    pub body: Vec<PrimaryStmt>,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrimaryModule {
    pub name: String,
    pub dialect: SourceDialect,
    pub profile: ExecProfile,
    pub module_ceiling_caps: Option<BTreeSet<String>>,
    pub schemas: BTreeMap<String, SchemaDecl>,
    pub variants: BTreeMap<String, VariantDecl>,
    pub slabs: BTreeMap<String, ColumnarSlabDecl>,
    pub effects: BTreeMap<String, EffectInterface>,
    pub functions: BTreeMap<String, FnDecl>,
}

impl PrimaryModule {
    pub fn new(name: &str, dialect: SourceDialect, profile: ExecProfile) -> Self {
        Self {
            name: name.to_owned(),
            dialect,
            profile,
            module_ceiling_caps: None,
            schemas: BTreeMap::new(),
            variants: BTreeMap::new(),
            slabs: BTreeMap::new(),
            effects: BTreeMap::new(),
            functions: BTreeMap::new(),
        }
    }

    /// Registers the standard 5 `@tail` OCap effect interfaces (`Clock`, `Net`, `Store`, `Mmio`, `Telemetry`).
    pub fn with_standard_ocap_effects(mut self) -> Self {
        let mut clock_ops = BTreeMap::new();
        clock_ops.insert(
            "now_ns".to_owned(),
            EffectOpDecl {
                name: "now_ns".to_owned(),
                params: Vec::new(),
                ret: PrimaryType::u64_ty(),
            },
        );
        self.effects.insert(
            "Clock".to_owned(),
            EffectInterface {
                name: "Clock".to_owned(),
                is_tail_resumptive: true,
                is_isr_safe: true,
                ops: clock_ops,
            },
        );

        let mut mmio_ops = BTreeMap::new();
        mmio_ops.insert(
            "read32".to_owned(),
            EffectOpDecl {
                name: "read32".to_owned(),
                params: vec![PrimaryType::u64_ty()],
                ret: PrimaryType::u32_ty(),
            },
        );
        mmio_ops.insert(
            "write32".to_owned(),
            EffectOpDecl {
                name: "write32".to_owned(),
                params: vec![PrimaryType::u64_ty(), PrimaryType::u32_ty()],
                ret: PrimaryType::Unit,
            },
        );
        self.effects.insert(
            "Mmio".to_owned(),
            EffectInterface {
                name: "Mmio".to_owned(),
                is_tail_resumptive: true,
                is_isr_safe: true,
                ops: mmio_ops,
            },
        );

        let mut telemetry_ops = BTreeMap::new();
        telemetry_ops.insert(
            "record".to_owned(),
            EffectOpDecl {
                name: "record".to_owned(),
                params: vec![PrimaryType::u64_ty(), PrimaryType::u32_ty()],
                ret: PrimaryType::Unit,
            },
        );
        self.effects.insert(
            "Telemetry".to_owned(),
            EffectInterface {
                name: "Telemetry".to_owned(),
                is_tail_resumptive: true,
                is_isr_safe: false,
                ops: telemetry_ops,
            },
        );

        let mut net_ops = BTreeMap::new();
        net_ops.insert(
            "send_word".to_owned(),
            EffectOpDecl {
                name: "send_word".to_owned(),
                params: vec![PrimaryType::u64_ty()],
                ret: PrimaryType::u32_ty(),
            },
        );
        self.effects.insert(
            "Net".to_owned(),
            EffectInterface {
                name: "Net".to_owned(),
                is_tail_resumptive: true,
                is_isr_safe: false,
                ops: net_ops,
            },
        );

        let mut store_ops = BTreeMap::new();
        store_ops.insert(
            "put_kv".to_owned(),
            EffectOpDecl {
                name: "put_kv".to_owned(),
                params: vec![PrimaryType::u64_ty(), PrimaryType::u64_ty()],
                ret: PrimaryType::bool_ty(),
            },
        );
        self.effects.insert(
            "Store".to_owned(),
            EffectInterface {
                name: "Store".to_owned(),
                is_tail_resumptive: true,
                is_isr_safe: false,
                ops: store_ops,
            },
        );

        self
    }
}
