#![forbid(unsafe_code)]

//! DIR -> SSA Basic-Block Control-Flow Graph (CFG) lowering for Phase 3 (`P3.2`).

use std::collections::{BTreeMap, BTreeSet};

use dekker_dir::DirModule;
use dekker_front::ast::{Expr, ExprId, FnBody, FnDecl, Module, Stmt, StmtId};
use dekker_front::diag::DiagnosticBag;
use dekker_front::parser::parse_standalone_expr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub usize);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum SsaSort {
    Int { signed: bool, bits: u32 },
    UnboundedInt,
    Bool,
    Float { bits: u32 },
    Span { elem_bytes: u32 },
    Arena,
    Region(String),
    Opaque,
}

impl SsaSort {
    pub fn is_int(&self) -> bool {
        matches!(self, Self::Int { .. } | Self::UnboundedInt)
    }

    pub fn int_bounds(&self) -> Option<(i128, i128)> {
        match *self {
            Self::Int {
                signed: false,
                bits,
            } if bits > 0 && bits < 128 => Some((0, (1i128 << bits) - 1)),
            Self::Int { signed: true, bits } if bits > 0 && bits < 128 => {
                let lo = -(1i128 << (bits - 1));
                let hi = (1i128 << (bits - 1)) - 1;
                Some((lo, hi))
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SsaVar {
    pub base: String,
    pub version: u32,
    pub sort: SsaSort,
}

impl SsaVar {
    pub fn smt_name(&self) -> String {
        let mut clean = String::with_capacity(self.base.len() + 12);
        clean.push_str("v_");
        for ch in self.base.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                clean.push(ch);
            } else {
                clean.push('_');
            }
        }
        clean.push('_');
        clean.push_str(&self.version.to_string());
        clean
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SsaBinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    AddWrap,
    SubWrap,
    MulWrap,
    AddSat,
    SubSat,
    MulSat,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Implies,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SsaUnOp {
    Not,
    Neg,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SsaConvKind {
    ProvenTo,
    ClampTo,
    TryToPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SsaExpr {
    IntConst(i128),
    BoolConst(bool),
    Var(SsaVar),
    OldVar(String, SsaSort),
    RegionSum {
        region: String,
        col: String,
        old: bool,
    },
    RegionMetric {
        region: String,
        metric: String,
    },
    SpanLen(SsaVar),
    ArenaUsed(SsaVar),
    ArenaCap(SsaVar),
    Unary {
        op: SsaUnOp,
        rhs: Box<SsaExpr>,
        sort: SsaSort,
    },
    Binary {
        op: SsaBinOp,
        lhs: Box<SsaExpr>,
        rhs: Box<SsaExpr>,
        sort: SsaSort,
    },
    Ite {
        cond: Box<SsaExpr>,
        then_val: Box<SsaExpr>,
        else_val: Box<SsaExpr>,
        sort: SsaSort,
    },
    Conversion {
        src: Box<SsaExpr>,
        from_sort: SsaSort,
        to_sort: SsaSort,
        kind: SsaConvKind,
    },
    Uninterp {
        tag: String,
        sort: SsaSort,
    },
}

impl SsaExpr {
    pub fn sort(&self) -> SsaSort {
        match self {
            Self::IntConst(_)
            | Self::RegionSum { .. }
            | Self::RegionMetric { .. }
            | Self::SpanLen(_)
            | Self::ArenaUsed(_)
            | Self::ArenaCap(_) => SsaSort::UnboundedInt,
            Self::BoolConst(_) => SsaSort::Bool,
            Self::Var(v) => v.sort.clone(),
            Self::OldVar(_, s)
            | Self::Unary { sort: s, .. }
            | Self::Binary { sort: s, .. }
            | Self::Ite { sort: s, .. }
            | Self::Conversion { to_sort: s, .. }
            | Self::Uninterp { sort: s, .. } => s.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsignedArithOp {
    Add,
    Mul,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignedArithOp {
    Add,
    Sub,
    Mul,
    Neg,
    DivMinNegOne,
    RemMinNegOne,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyCheckKind {
    UnsignedUnderflow {
        bits: u32,
    },
    UnsignedOverflow {
        op: UnsignedArithOp,
        bits: u32,
    },
    SignedOverflow {
        op: SignedArithOp,
        bits: u32,
    },
    DivByZero {
        signed: bool,
        bits: u32,
        is_rem: bool,
    },
    ShiftWidth {
        signed: bool,
        bits: u32,
        is_left: bool,
    },
    ShiftOverflow {
        signed: bool,
        bits: u32,
    },
    ProvenConversion {
        target_ty: String,
        min_val: i128,
        max_val: i128,
    },
    /// `is_subslice == false`: `idx < len` (`lhs = idx`, `rhs = Some(len)`);
    /// `is_subslice == true`: `start <= cap && slice_len <= cap - start` (`lhs = start`, `rhs = Some(slice_len)`, `extra = Some(cap)`).
    SliceBounds {
        is_subslice: bool,
    },
    /// `is_range == false`: `bit < bits` (`lhs = bit`);
    /// `is_range == true`: `lo <= hi && hi < bits` (`lhs = hi`, `rhs = Some(lo)`).
    BitBounds {
        bits: u32,
        is_range: bool,
    },
    /// `offset + needed_bytes <= span_len` (`lhs = offset`, `rhs = Some(span_len)`).
    WireBounds {
        needed_bytes: u32,
    },
    /// Call-site callee `requires` predicate (`lhs` must hold).
    CallRequires,
    /// Loop invariant predicate (`lhs` must hold). `step` is true on the latch.
    LoopInvariant {
        step: bool,
    },
}

#[derive(Debug, Clone)]
pub struct SsaCheckSite {
    pub kind: SafetyCheckKind,
    pub lhs: SsaExpr,
    pub rhs: Option<SsaExpr>,
    pub extra: Option<SsaExpr>,
    /// Intra-expression short-circuit guards (e.g. `A` on RHS of `A && B`, `!A` on RHS of `A || B`).
    pub inline_guard: Vec<SsaExpr>,
    pub source_expr: String,
    pub expr_id: Option<ExprId>,
    pub stmt_id: Option<StmtId>,
}

#[derive(Debug, Clone)]
pub struct SsaPhi {
    pub dst: SsaVar,
    pub incoming: Vec<(BlockId, SsaExpr)>,
}

#[derive(Debug, Clone)]
pub enum SsaInst {
    Assign { dst: SsaVar, val: SsaExpr },
    Assume { pred: SsaExpr, reason: String },
    Check(SsaCheckSite),
}

#[derive(Debug, Clone)]
pub enum SsaTerminator {
    Goto(BlockId),
    Branch {
        cond: SsaExpr,
        then_bb: BlockId,
        else_bb: BlockId,
    },
    Return {
        val: Option<SsaExpr>,
        is_ok: Option<bool>,
    },
    Unreachable,
}

#[derive(Debug, Clone)]
pub struct SsaBlock {
    pub id: BlockId,
    pub phis: Vec<SsaPhi>,
    pub insts: Vec<SsaInst>,
    pub term: SsaTerminator,
    pub idom: Option<BlockId>,
}

#[derive(Debug, Clone)]
pub struct SsaFnCfg {
    pub subject: String,
    pub entry: BlockId,
    pub blocks: Vec<SsaBlock>,
    pub param_vars: Vec<(String, SsaVar)>,
    pub ret_sort: Option<SsaSort>,
    pub is_result_ty: bool,
}

pub fn lower_fn_to_ssa_cfg(
    f: &FnDecl,
    subject: &str,
    self_ty: Option<&str>,
    module: &Module,
    dir: &DirModule,
) -> Option<SsaFnCfg> {
    let FnBody::Block(stmts) = &f.body else {
        return None;
    };
    let mut lower = Lowerer::new(f, subject, self_ty, module, dir);
    lower.bind_params()?;
    lower.emit_entry_assumes()?;
    lower.lower_scoped_stmts(stmts)?;
    if !lower.terminated {
        lower.terminate(SsaTerminator::Return {
            val: None,
            is_ok: None,
        });
    }
    lower.compute_idoms();
    Some(lower.finish())
}

#[derive(Clone)]
struct ColKeyMeta {
    root: String,
    idx_key: Option<String>,
    col: String,
    index_idents: BTreeSet<String>,
}

struct Lowerer<'a> {
    f: &'a FnDecl,
    subject: String,
    self_ty: Option<&'a str>,
    module: &'a Module,
    dir: &'a DirModule,
    blocks: Vec<SsaBlock>,
    current: BlockId,
    versions: BTreeMap<String, SsaVar>,
    sorts: BTreeMap<String, SsaSort>,
    preds: Vec<Vec<BlockId>>,
    terminated: bool,
    inline_guards: Vec<SsaExpr>,
    param_vars: Vec<(String, SsaVar)>,
    ghost_depth: u32,
    loop_depth: u32,
    loops: Vec<LoopCtx>,
    /// Cursor or foreach binding -> region argument ident.
    cursor_of: BTreeMap<String, String>,
    /// Lexical scope stack of deferred statement blocks (`defer { ... }`), executed LIFO.
    defer_scopes: Vec<Vec<Vec<StmtId>>>,
    in_defer: u32,
    /// Metadata for materialized `col_*` SSA variables to track cross-row `(region, col)` aliasing.
    col_meta: BTreeMap<String, ColKeyMeta>,
    /// Contextual target integer sort from enclosing typed `VarDecl`, `Assign`, `Return`, or call parameter.
    expected_sort: Option<SsaSort>,
}

#[derive(Clone)]
struct LoopCtx {
    #[allow(dead_code)]
    header: BlockId,
    latch: BlockId,
    after: BlockId,
    #[allow(dead_code)]
    step: Option<StmtId>,
    defer_scope_depth: usize,
    exits: Vec<(BlockId, BTreeMap<String, SsaVar>)>,
    latch_incoming: Vec<(BlockId, BTreeMap<String, SsaVar>)>,
}
