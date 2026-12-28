//! Typed AST definitions for Verid v0.1 (`grammar/verid.ebnf`).

use crate::diag::Span;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub name: Vec<String>,
    pub policy: Option<PolicyDecl>,
    pub imports: Vec<ImportDecl>,
    pub decls: Vec<TopDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyDecl {
    pub args: Vec<Arg>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportTarget {
    Module,
    Alias(String),
    Group(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportDecl {
    pub path: Vec<String>,
    pub target: ImportTarget,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopDecl {
    Unit(UnitDecl),
    Const(ConstDecl),
    Type(TypeDecl),
    Table(TableDecl),
    Effect(EffectDecl),
    Protocol(ProtocolDecl),
    Fn(FnDecl),
    Pipeline(PipelineDecl),
    Law(LawDecl),
    Verify(VerifyDecl),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitDecl {
    pub is_pub: bool,
    pub name: String,
    pub def: Option<UnitExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitOp {
    Mul,
    Div,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitFactor {
    Named { path: Vec<String>, exp: i32 },
    One(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitExpr {
    pub first: UnitFactor,
    pub chain: Vec<(UnitOp, UnitFactor)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstDecl {
    pub is_pub: bool,
    pub name: String,
    pub ty: TypeExpr,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeDecl {
    pub is_pub: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub body: TypeBody,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeBody {
    Alias(TypeExpr),
    Record(Vec<RecordField>),
    Wire {
        attrs: Vec<String>,
        fields: Vec<RecordField>,
    },
    Sum(Vec<VariantItem>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordField {
    pub name: String,
    pub ty: TypeExpr,
    pub props: Vec<AttrItem>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantItem {
    pub name: String,
    pub payload: Vec<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDecl {
    pub is_pub: bool,
    pub name: String,
    pub flavor: TableFlavor,
    pub entries: Vec<TableEntry>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableFlavor {
    Columns,
    Sized {
        capacity: Expr,
        props: Vec<AttrItem>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableEntry {
    Include(Vec<String>, Span),
    Case {
        name: String,
        fields: Vec<RecordField>,
        span: Span,
    },
    Field(Box<RecordField>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectDecl {
    pub is_pub: bool,
    pub name: String,
    pub ops: Vec<EffectOp>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectOp {
    pub name: String,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateKind {
    Initial,
    Normal,
    Terminal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolDecl {
    pub is_pub: bool,
    pub name: String,
    pub states: Vec<StateDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateDecl {
    pub kind: StateKind,
    pub name: String,
    pub transitions: Vec<TransitionItem>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionItem {
    pub event: String,
    pub target: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractClause {
    Requires(Expr, Span),
    Ensures(Expr, Span),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnDecl {
    pub is_pub: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub effects: Option<Vec<AttrItem>>,
    pub contracts: Vec<ContractClause>,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineDecl {
    pub is_pub: bool,
    pub name: String,
    pub params: Vec<Param>,
    pub effects: Option<Vec<AttrItem>>,
    pub steps: Vec<PipelineStep>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipelineStep {
    Step {
        callee: String,
        args: Vec<Arg>,
        span: Span,
    },
    Barrier(Span),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LawDecl {
    pub name: String,
    pub clauses: Vec<LawClause>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuantParam {
    pub name: String,
    pub ty: TypeModified,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LawClause {
    pub params: Vec<QuantParam>,
    pub where_clause: Option<Expr>,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyDecl {
    pub name: String,
    pub stmts: Vec<VerifyStmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyStmt {
    Policy(Vec<Arg>, Span),
    Stmt(Box<Stmt>),
}

// --- Types ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypePrefixMod {
    Mut,
    Untrusted,
    Linear,
    Secret,
}

impl TypePrefixMod {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mut => "mut",
            Self::Untrusted => "untrusted",
            Self::Linear => "linear",
            Self::Secret => "secret",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeExpr {
    pub ok: TypeModified,
    pub err: Option<TypeModified>,
    pub refinement: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeModified {
    pub prefix: Option<TypePrefixMod>,
    pub primary: TypePrimary,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypePrimary {
    Fn {
        params: Vec<TypeExpr>,
        ret: Box<TypeModified>,
    },
    Unit,
    Tuple {
        elems: Vec<TypeExpr>,
        optional: bool,
    },
    Named {
        path: Vec<String>,
        args: Vec<TypeArg>,
        optional: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeArg {
    IntUnit {
        lit: i64,
        chain: Vec<(UnitOp, UnitFactor)>,
    },
    Modified {
        prefix: TypePrefixMod,
        path: Vec<String>,
        args: Vec<TypeArg>,
        optional: bool,
    },
    Nested {
        path: Vec<String>,
        args: Vec<TypeArg>,
        optional: bool,
    },
    OptionalNamed(Vec<String>),
    AtTag {
        base: Vec<String>,
        tag: Vec<String>,
    },
    UnitOrNamed {
        path: Vec<String>,
        exp: Option<i32>,
        chain: Vec<(UnitOp, UnitFactor)>,
    },
}

// --- Statements & Expressions ---

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeKind {
    Exclusive,
    Inclusive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElseBranch {
    ElseIf(Box<Stmt>),
    Block(Block),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimArm {
    pub effect_op: Vec<String>,
    pub params: Vec<String>,
    pub body: ArmBody,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stmt {
    Let {
        pat: Pattern,
        ty: Option<TypeExpr>,
        init: Expr,
        span: Span,
    },
    Mut {
        name: String,
        ty: Option<TypeExpr>,
        init: Expr,
        span: Span,
    },
    Set {
        target: Expr,
        value: Expr,
        span: Span,
    },
    If {
        cond: Expr,
        then_block: Block,
        else_branch: Option<ElseBranch>,
        span: Span,
    },
    While {
        cond: Expr,
        invariants: Vec<Expr>,
        body: Block,
        span: Span,
    },
    For {
        pat: Pattern,
        iter: Expr,
        range: Option<(RangeKind, Expr)>,
        effects: Option<Vec<AttrItem>>,
        body: Block,
        span: Span,
    },
    ParallelFor(Box<Stmt>, Span),
    ParallelBlock(Block, Span),
    Nursery {
        args: Vec<Arg>,
        body: Block,
        span: Span,
    },
    Spawn {
        expr: Expr,
        span: Span,
    },
    Simulate {
        args: Vec<Arg>,
        arms: Vec<SimArm>,
        body: Block,
        span: Span,
    },
    Defer {
        body: Block,
        span: Span,
    },
    Return {
        value: Option<Expr>,
        span: Span,
    },
    Break(Span),
    Continue(Span),
    Assert {
        cond: Expr,
        msg: Option<String>,
        span: Span,
    },
    Expr(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Not,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Coalesce, // ??
    Pipe,     // |>
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Mul,
    Div,
    Rem,
    MulWrap, // *%
    MulSat,  // *|
    Add,
    Sub,
    AddWrap, // +%
    SubWrap, // -%
    AddSat,  // +|
    SubSat,  // -|
    Eq,      // =
    Ne,      // !=
    Lt,
    Le,
    Gt,
    Ge,
    Pow,     // ^
}

impl BinOp {
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Coalesce => "??",
            Self::Pipe => "|>",
            Self::And => "and",
            Self::Or => "or",
            Self::BitAnd => "bit_and",
            Self::BitOr => "bit_or",
            Self::BitXor => "bit_xor",
            Self::Shl => "shl",
            Self::Shr => "shr",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::MulWrap => "*%",
            Self::MulSat => "*|",
            Self::Add => "+",
            Self::Sub => "-",
            Self::AddWrap => "+%",
            Self::SubWrap => "-%",
            Self::AddSat => "+|",
            Self::SubSat => "-|",
            Self::Eq => "=",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Pow => "^",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LambdaParam {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchArm {
    pub pat: Pattern,
    pub guard: Option<Expr>,
    pub body: ArmBody,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArmBody {
    Block(Block),
    Expr(Box<Expr>),
    Return(Option<Box<Expr>>, Span),
    Break(Span),
    Continue(Span),
    Set {
        target: Box<Expr>,
        value: Box<Expr>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldInit {
    pub name: String,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    Named {
        name: String,
        value: Expr,
        span: Span,
    },
    Positional(Expr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttrItem {
    pub name: String,
    pub args: Vec<Arg>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprKind {
    Ident(String),
    IntLit(String),
    FloatLit(String),
    StrLit(String),
    CharLit(String),
    BoolLit(bool),
    NoneLit,
    UnitLit,
    Hole {
        kind: String,
        label: Option<String>,
    },
    Ok(Box<Expr>),
    Err(Box<Expr>),
    Some(Box<Expr>),
    AnonRecord(Vec<FieldInit>),
    TypedRecord {
        target: Box<Expr>,
        fields: Vec<FieldInit>,
    },
    Tuple(Vec<Expr>),
    List(Vec<Expr>),
    Lambda {
        params: Vec<LambdaParam>,
        body: Box<ArmBody>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Field {
        base: Box<Expr>,
        field: String,
    },
    OptChain {
        base: Box<Expr>,
        field: String,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
        range: Option<(RangeKind, Box<Expr>)>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Arg>,
    },
    Try(Box<Expr>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternKind {
    Wildcard,
    IntLit(String),
    CharLit(String),
    StrLit(String),
    BoolLit(bool),
    NoneLit,
    Ok(Box<Pattern>),
    Err(Box<Pattern>),
    Some(Box<Pattern>),
    Tuple(Vec<Pattern>),
    Bind(String),
    Variant {
        path: Vec<String>,
        args: Vec<Pattern>,
    },
}

// --- Pretty printers for contract outlines & diagnostics ---

impl fmt::Display for TypeExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.ok)?;
        if let Some(err) = &self.err {
            write!(f, " ! {err}")?;
        }
        if let Some(w) = &self.refinement {
            write!(f, " where {w}")?;
        }
        Ok(())
    }
}

impl fmt::Display for TypeModified {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(p) = self.prefix {
            write!(f, "{} ", p.as_str())?;
        }
        write!(f, "{}", self.primary)
    }
}

impl fmt::Display for TypePrimary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fn { params, ret } => {
                let ps: Vec<String> = params.iter().map(ToString::to_string).collect();
                write!(f, "fn({}) -> {ret}", ps.join(", "))
            }
            Self::Unit => write!(f, "()"),
            Self::Tuple { elems, optional } => {
                let es: Vec<String> = elems.iter().map(ToString::to_string).collect();
                write!(f, "({}){}", es.join(", "), if *optional { "?" } else { "" })
            }
            Self::Named {
                path,
                args,
                optional,
            } => {
                write!(f, "{}", path.join("."))?;
                if !args.is_empty() {
                    let as_str: Vec<String> = args.iter().map(ToString::to_string).collect();
                    write!(f, "[{}]", as_str.join(", "))?;
                }
                if *optional {
                    write!(f, "?")?;
                }
                Ok(())
            }
        }
    }
}

impl fmt::Display for TypeArg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IntUnit { lit, chain } => {
                write!(f, "{lit}")?;
                fmt_unit_chain(f, chain)
            }
            Self::Modified {
                prefix,
                path,
                args,
                optional,
            } => {
                write!(f, "{} {}", prefix.as_str(), path.join("."))?;
                if !args.is_empty() {
                    let s: Vec<String> = args.iter().map(ToString::to_string).collect();
                    write!(f, "[{}]", s.join(", "))?;
                }
                if *optional {
                    write!(f, "?")?;
                }
                Ok(())
            }
            Self::Nested {
                path,
                args,
                optional,
            } => {
                let s: Vec<String> = args.iter().map(ToString::to_string).collect();
                write!(
                    f,
                    "{}[{}]{}",
                    path.join("."),
                    s.join(", "),
                    if *optional { "?" } else { "" }
                )
            }
            Self::OptionalNamed(p) => write!(f, "{}?", p.join(".")),
            Self::AtTag { base, tag } => write!(f, "{} @ {}", base.join("."), tag.join(".")),
            Self::UnitOrNamed { path, exp, chain } => {
                write!(f, "{}", path.join("."))?;
                if let Some(e) = exp {
                    write!(f, "^{e}")?;
                }
                fmt_unit_chain(f, chain)
            }
        }
    }
}

fn fmt_unit_chain(f: &mut fmt::Formatter<'_>, chain: &[(UnitOp, UnitFactor)]) -> fmt::Result {
    for (op, fac) in chain {
        let sym = match op {
            UnitOp::Mul => "*",
            UnitOp::Div => "/",
        };
        match fac {
            UnitFactor::Named { path, exp } => {
                if *exp == 1 {
                    write!(f, " {sym} {}", path.join("."))?;
                } else {
                    write!(f, " {sym} {}^{exp}", path.join("."))?;
                }
            }
            UnitFactor::One(v) => write!(f, " {sym} {v}")?,
        }
    }
    Ok(())
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ExprKind::Ident(s)
            | ExprKind::IntLit(s)
            | ExprKind::FloatLit(s)
            | ExprKind::StrLit(s)
            | ExprKind::CharLit(s) => write!(f, "{s}"),
            ExprKind::BoolLit(b) => write!(f, "{b}"),
            ExprKind::NoneLit => write!(f, "none"),
            ExprKind::UnitLit => write!(f, "()"),
            ExprKind::Hole { kind, label } => match label {
                Some(l) => write!(f, "{kind}(\"{l}\")"),
                None => write!(f, "{kind}"),
            },
            ExprKind::Ok(e) => write!(f, "ok({e})"),
            ExprKind::Err(e) => write!(f, "err({e})"),
            ExprKind::Some(e) => write!(f, "some({e})"),
            ExprKind::AnonRecord(fields) => {
                let fs: Vec<String> = fields
                    .iter()
                    .map(|fi| format!("{} := {}", fi.name, fi.value))
                    .collect();
                write!(f, "rec {{ {} }}", fs.join(", "))
            }
            ExprKind::TypedRecord { target, fields } => {
                let fs: Vec<String> = fields
                    .iter()
                    .map(|fi| format!("{} := {}", fi.name, fi.value))
                    .collect();
                write!(f, "{target}.{{ {} }}", fs.join(", "))
            }
            ExprKind::Tuple(es) => {
                let s: Vec<String> = es.iter().map(ToString::to_string).collect();
                write!(f, "({})", s.join(", "))
            }
            ExprKind::List(es) => {
                let s: Vec<String> = es.iter().map(ToString::to_string).collect();
                write!(f, "[{}]", s.join(", "))
            }
            ExprKind::Lambda { params, .. } => {
                let ps: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
                write!(f, "fn({}) -> ...", ps.join(", "))
            }
            ExprKind::Match { scrutinee, arms } => {
                let as_str: Vec<String> = arms
                    .iter()
                    .map(|a| format!("case {} -> {}", a.pat, a.body))
                    .collect();
                write!(f, "match {scrutinee} {{ {} }}", as_str.join(", "))
            }
            ExprKind::Unary { op, expr } => match op {
                UnaryOp::Not => write!(f, "not {expr}"),
                UnaryOp::Neg => write!(f, "-{expr}"),
            },
            ExprKind::Binary { op, lhs, rhs } => write!(f, "{lhs} {} {rhs}", op.symbol()),
            ExprKind::Field { base, field } => write!(f, "{base}.{field}"),
            ExprKind::OptChain { base, field } => write!(f, "{base}?.{field}"),
            ExprKind::Index { base, index, range } => match range {
                None => write!(f, "{base}[{index}]"),
                Some((RangeKind::Exclusive, hi)) => write!(f, "{base}[{index}..{hi}]"),
                Some((RangeKind::Inclusive, hi)) => write!(f, "{base}[{index}..={hi}]"),
            },
            ExprKind::Call { callee, args } => {
                let as_str: Vec<String> = args.iter().map(ToString::to_string).collect();
                write!(f, "{callee}({})", as_str.join(", "))
            }
            ExprKind::Try(e) => write!(f, "{e}?"),
        }
    }
}

impl fmt::Display for ArmBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Block(_) => write!(f, "{{ ... }}"),
            Self::Expr(e) => write!(f, "{e}"),
            Self::Return(Some(e), _) => write!(f, "return {e}"),
            Self::Return(None, _) => write!(f, "return"),
            Self::Break(_) => write!(f, "break"),
            Self::Continue(_) => write!(f, "continue"),
            Self::Set { target, value, .. } => write!(f, "set {target} <- {value}"),
        }
    }
}

impl fmt::Display for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            PatternKind::Wildcard => write!(f, "_"),
            PatternKind::IntLit(s)
            | PatternKind::CharLit(s)
            | PatternKind::StrLit(s)
            | PatternKind::Bind(s) => write!(f, "{s}"),
            PatternKind::BoolLit(b) => write!(f, "{b}"),
            PatternKind::NoneLit => write!(f, "none"),
            PatternKind::Ok(p) => write!(f, "ok({p})"),
            PatternKind::Err(p) => write!(f, "err({p})"),
            PatternKind::Some(p) => write!(f, "some({p})"),
            PatternKind::Tuple(ps) => {
                let s: Vec<String> = ps.iter().map(ToString::to_string).collect();
                write!(f, "({})", s.join(", "))
            }
            PatternKind::Variant { path, args } => {
                if args.is_empty() {
                    write!(f, "{}", path.join("."))
                } else {
                    let s: Vec<String> = args.iter().map(ToString::to_string).collect();
                    write!(f, "{}({})", path.join("."), s.join(", "))
                }
            }
        }
    }
}

impl fmt::Display for Arg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Named { name, value, .. } => write!(f, ".{name} := {value}"),
            Self::Positional(e) => write!(f, "{e}"),
        }
    }
}

impl fmt::Display for AttrItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.args.is_empty() {
            write!(f, "{}", self.name)
        } else {
            let s: Vec<String> = self.args.iter().map(ToString::to_string).collect();
            write!(f, "{}({})", self.name, s.join(", "))
        }
    }
}
