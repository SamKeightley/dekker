//! Freeze 0.2 unified semantic checker for Clean C-Brace (`.bck`) modules and
//! cross-dialect Binchkn laws (`@G` brands, `Link[T @G]`, second-class `in`/`mut`/`iso`,
//! slice-origin escape, `secret T` taint, `state`/`e@State`, `using [...]`, `@isr`, `??` holes).

use std::collections::{BTreeMap, BTreeSet};

use crate::comptime::ConstValue;
use dekker_front::ast::{
    AssignOp, Attr, BckTypeMeta, BinaryOp, ContractClause, ContractKind, ExecProfile, Expr, ExprId,
    FnBody, FnDecl, GenericParam, InterpPart, Module, OwnershipCap, ParamMode, Stmt, StmtId,
    StructDecl, SwitchArm, SwitchPattern, SyntaxStyle, TypeRef, UnaryOp,
};
use dekker_front::diag::{is_bck_builtin_type_name, DiagnosticBag, Span};

/// Metadata captured for each typed synthesis hole (`??`) to power `dekker check --hole-json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BckHoleInfo {
    pub fn_name: String,
    pub expected_ty: String,
    pub caps: Vec<String>,
    pub locals: Vec<(String, String)>,
    pub span: Span,
}

/// Complete semantic verification artifacts produced by `check_bck_module_full` for `DirModule`.
#[derive(Debug, Default)]
pub(crate) struct BckCheckOutput {
    pub(crate) holes: Vec<BckHoleInfo>,
    pub(crate) expr_types: BTreeMap<ExprId, TypeRef>,
    pub(crate) resolved_struct_lits: BTreeMap<ExprId, String>,
    pub(crate) const_values: BTreeMap<String, ConstValue>,
}

/// Runs Freeze 0.2 semantic verification over a `SyntaxStyle::Clean` module,
/// returning collected typed-hole metadata.
pub fn check_bck_module(module: &Module, diags: &mut DiagnosticBag) -> Vec<BckHoleInfo> {
    check_bck_module_full(module, diags).holes
}

/// Runs Freeze 0.2 semantic verification and returns holes, inferred `expr_types`,
/// `resolved_struct_lits`, and evaluated constants for `DirModule`.
pub(crate) fn check_bck_module_full(module: &Module, diags: &mut DiagnosticBag) -> BckCheckOutput {
    let mut checker = BckChecker::new(module, diags);
    checker.run();
    BckCheckOutput {
        holes: checker.holes,
        expr_types: checker.expr_types,
        resolved_struct_lits: checker.resolved_struct_lits,
        const_values: checker.const_values,
    }
}

/// Abelian physical unit dimension exponent vector (`base_unit -> non_zero_exponent`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
struct BckUnitDim(BTreeMap<String, i32>);

impl BckUnitDim {
    fn dimensionless() -> Self {
        Self(BTreeMap::new())
    }

    fn base(name: &str) -> Self {
        let mut m = BTreeMap::new();
        m.insert(name.to_string(), 1);
        Self(m)
    }

    fn is_dimensionless(&self) -> bool {
        self.0.is_empty()
    }

    fn mul(&self, other: &Self) -> Option<Self> {
        let mut out = self.0.clone();
        for (k, &v) in &other.0 {
            let next = out.get(k).copied().unwrap_or(0).checked_add(v)?;
            if next == 0 {
                out.remove(k);
            } else {
                out.insert(k.clone(), next);
            }
        }
        Some(Self(out))
    }

    fn div(&self, other: &Self) -> Option<Self> {
        let mut out = self.0.clone();
        for (k, &v) in &other.0 {
            let next = out.get(k).copied().unwrap_or(0).checked_sub(v)?;
            if next == 0 {
                out.remove(k);
            } else {
                out.insert(k.clone(), next);
            }
        }
        Some(Self(out))
    }

    fn pow(&self, exp: i32) -> Option<Self> {
        if exp == 0 {
            return Some(Self::dimensionless());
        }
        let mut out = BTreeMap::new();
        for (k, &v) in &self.0 {
            let next = v.checked_mul(exp)?;
            if next != 0 {
                out.insert(k.clone(), next);
            }
        }
        Some(Self(out))
    }

    fn display_bck(&self) -> String {
        if self.0.is_empty() {
            return "1".to_string();
        }
        let mut num = Vec::new();
        let mut den = Vec::new();
        for (k, &v) in &self.0 {
            if v > 0 {
                for _ in 0..v {
                    num.push(k.clone());
                }
            } else if v < 0 {
                for _ in 0..v.unsigned_abs() {
                    den.push(k.clone());
                }
            }
        }
        let num_s = if num.is_empty() {
            "1".to_string()
        } else {
            num.join(" * ")
        };
        if den.is_empty() {
            num_s
        } else {
            format!("{num_s} / {}", den.join(" * "))
        }
    }
}

fn is_forbidden_unit_atom(name: &str) -> bool {
    is_bck_builtin_type_name(name)
        || matches!(
            name,
            "u8" | "u16"
                | "u32"
                | "u64"
                | "usize"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "isize"
                | "f32"
                | "f64"
                | "bool"
                | "unit"
                | "void"
                | "Text"
                | "Str"
                | "str"
                | "Slice"
                | "Columnar"
                | "Link"
                | "topology"
                | "Topology"
                | "SealedPool"
                | "Option"
                | "Mmio"
                | "SpscRing"
                | "ReadFile"
                | "WriteDir"
                | "Lines"
        )
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum UnitTok {
    Ident(String),
    Int(i32),
    LParen,
    RParen,
    Star,
    Slash,
    Caret,
}

fn tokenize_unit_expr(raw: &str) -> Result<Vec<UnitTok>, ()> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'(' => {
                out.push(UnitTok::LParen);
                i += 1;
            }
            b')' => {
                out.push(UnitTok::RParen);
                i += 1;
            }
            b'*' => {
                out.push(UnitTok::Star);
                i += 1;
            }
            b'/' => {
                out.push(UnitTok::Slash);
                i += 1;
            }
            b'^' => {
                out.push(UnitTok::Caret);
                i += 1;
            }
            b'+' | b'-' if i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() => {
                let neg = b == b'-';
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let val: i32 = raw[start..i].parse().map_err(|_| ())?;
                out.push(UnitTok::Int(if neg { -val } else { val }));
            }
            c if c.is_ascii_digit() => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let val: i32 = raw[start..i].parse().map_err(|_| ())?;
                out.push(UnitTok::Int(val));
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                out.push(UnitTok::Ident(raw[start..i].to_string()));
            }
            _ => return Err(()),
        }
    }
    Ok(out)
}

struct UnitExprParser<'a> {
    toks: &'a [UnitTok],
    pos: usize,
    declared_units: &'a BTreeMap<String, Option<String>>,
    visiting: &'a mut BTreeSet<String>,
}

impl<'a> UnitExprParser<'a> {
    fn peek(&self) -> Option<&'a UnitTok> {
        self.toks.get(self.pos)
    }

    /// `unit_expr := unit_prod ('/' unit_prod)*`
    /// In Binchkn SI notation (`f32[m / s * s]`), `*` binds tighter than `/`
    /// so both `m / s * s` and `m / (s * s)` denote `m * s^-2`.
    fn parse_expr(&mut self) -> Result<BckUnitDim, ()> {
        let mut acc = self.parse_prod()?;
        while matches!(self.peek(), Some(UnitTok::Slash)) {
            self.pos += 1;
            let rhs = self.parse_prod()?;
            acc = acc.div(&rhs).ok_or(())?;
        }
        Ok(acc)
    }

    fn parse_prod(&mut self) -> Result<BckUnitDim, ()> {
        let mut acc = self.parse_factor()?;
        while matches!(self.peek(), Some(UnitTok::Star)) {
            self.pos += 1;
            let rhs = self.parse_factor()?;
            acc = acc.mul(&rhs).ok_or(())?;
        }
        Ok(acc)
    }

    fn parse_factor(&mut self) -> Result<BckUnitDim, ()> {
        let base = self.parse_atom()?;
        if matches!(self.peek(), Some(UnitTok::Caret)) {
            self.pos += 1;
            let Some(UnitTok::Int(exp)) = self.peek() else {
                return Err(());
            };
            let exp = *exp;
            self.pos += 1;
            base.pow(exp).ok_or(())
        } else {
            Ok(base)
        }
    }

    fn parse_atom(&mut self) -> Result<BckUnitDim, ()> {
        match self.peek() {
            Some(UnitTok::LParen) => {
                self.pos += 1;
                let inner = self.parse_expr()?;
                if !matches!(self.peek(), Some(UnitTok::RParen)) {
                    return Err(());
                }
                self.pos += 1;
                Ok(inner)
            }
            Some(UnitTok::Int(1)) => {
                self.pos += 1;
                Ok(BckUnitDim::dimensionless())
            }
            Some(UnitTok::Ident(name)) => {
                let name = name.clone();
                self.pos += 1;
                if is_forbidden_unit_atom(&name) {
                    return Err(());
                }
                if let Some(Some(derived)) = self.declared_units.get(&name) {
                    if !self.visiting.insert(name.clone()) {
                        return Err(());
                    }
                    let res = parse_unit_dim_inner(derived, self.declared_units, self.visiting);
                    self.visiting.remove(&name);
                    res
                } else {
                    Ok(BckUnitDim::base(&name))
                }
            }
            _ => Err(()),
        }
    }
}

fn parse_unit_dim_inner(
    raw: &str,
    declared_units: &BTreeMap<String, Option<String>>,
    visiting: &mut BTreeSet<String>,
) -> Result<BckUnitDim, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(());
    }
    let toks = tokenize_unit_expr(trimmed)?;
    if toks.is_empty() {
        return Err(());
    }
    let mut parser = UnitExprParser {
        toks: &toks,
        pos: 0,
        declared_units,
        visiting,
    };
    let dim = parser.parse_expr()?;
    if parser.pos != toks.len() {
        return Err(());
    }
    Ok(dim)
}

fn parse_unit_dim(
    raw: &str,
    declared_units: &BTreeMap<String, Option<String>>,
) -> Result<BckUnitDim, ()> {
    let mut visiting = BTreeSet::new();
    parse_unit_dim_inner(raw, declared_units, &mut visiting)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum IntKind {
    U8,
    U16,
    U32,
    U64,
    Usize,
    I8,
    I16,
    I32,
    I64,
    Isize,
}

impl IntKind {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "u8" | "byte" => Some(Self::U8),
            "u16" => Some(Self::U16),
            "u32" => Some(Self::U32),
            "u64" => Some(Self::U64),
            "usize" => Some(Self::Usize),
            "i8" => Some(Self::I8),
            "i16" => Some(Self::I16),
            "i32" => Some(Self::I32),
            "i64" => Some(Self::I64),
            "isize" => Some(Self::Isize),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::Usize => "usize",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::Isize => "isize",
        }
    }

    fn is_signed(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::Isize
        )
    }

    fn byte_size(self) -> u64 {
        match self {
            Self::U8 | Self::I8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::U32 | Self::I32 => 4,
            Self::U64 | Self::Usize | Self::I64 | Self::Isize => 8,
        }
    }

    /// Lossless unsigned wire widening (`u8 -> u16/u32/u64/usize`, `u16 -> u32/u64/usize`,
    /// `u32 -> u64/usize`) plus exact identity.
    fn can_widen_to(self, target: Self) -> bool {
        self == target
            || matches!(
                (self, target),
                (Self::U8, Self::U16 | Self::U32 | Self::U64 | Self::Usize)
                    | (Self::U16, Self::U32 | Self::U64 | Self::Usize)
                    | (Self::U32, Self::U64 | Self::Usize)
            )
    }

    fn common_with(self, other: Self) -> Option<Self> {
        if self.can_widen_to(other) {
            Some(other)
        } else if other.can_widen_to(self) {
            Some(self)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BckTy {
    Unit,
    Bool,
    Int {
        kind: IntKind,
        unit: BckUnitDim,
    },
    Float {
        bits: u8,
        unit: BckUnitDim,
    },
    Str,
    IntLit {
        signed_only: bool,
        unit: BckUnitDim,
    },
    FloatLit {
        unit: BckUnitDim,
    },
    Slice(Box<BckQualTy>),
    Columnar {
        elem: Box<BckQualTy>,
        cap: Option<String>,
    },
    Topology {
        elem: String,
        cap: Option<String>,
        brand: Option<String>,
    },
    Link {
        target: String,
        brand: Option<String>,
    },
    Mmio(String),
    SpscRing {
        elem: Box<BckQualTy>,
        cap: String,
    },
    ReadFile,
    WriteDir,
    Lines,
    BuiltinErr(String),
    Schema {
        name: String,
        brand: Option<String>,
        state: Option<String>,
    },
    Variant {
        name: String,
        type_args: Vec<BckQualTy>,
    },
    TypeParam(String),
    Optional(Box<BckQualTy>),
    Result {
        ok: Box<BckQualTy>,
        err: Box<BckTy>,
    },
    Unknown,
}

impl BckTy {
    fn display_bck(&self) -> String {
        match self {
            Self::Unit => "unit".to_string(),
            Self::Bool => "bool".to_string(),
            Self::Int { kind, unit } => {
                if unit.is_dimensionless() {
                    kind.as_str().to_string()
                } else {
                    format!("{}[{}]", kind.as_str(), unit.display_bck())
                }
            }
            Self::Float { bits, unit } => {
                if unit.is_dimensionless() {
                    format!("f{bits}")
                } else {
                    format!("f{bits}[{}]", unit.display_bck())
                }
            }
            Self::Str => "Text".to_string(),
            Self::IntLit { unit, .. } => {
                if unit.is_dimensionless() {
                    "i64".to_string()
                } else {
                    format!("i64[{}]", unit.display_bck())
                }
            }
            Self::FloatLit { unit } => {
                if unit.is_dimensionless() {
                    "f32".to_string()
                } else {
                    format!("f32[{}]", unit.display_bck())
                }
            }
            Self::Slice(elem) => format!("Slice[{}]", elem.display_bck()),
            Self::Columnar { elem, cap: None } => format!("Columnar[{}]", elem.display_bck()),
            Self::Columnar {
                elem,
                cap: Some(cap),
            } => format!("Columnar[{}, {cap}]", elem.display_bck()),
            Self::Topology { elem, cap, brand } => {
                let inner = match cap {
                    Some(c) => format!("{elem}, {c}"),
                    None => elem.clone(),
                };
                match brand {
                    Some(b) => format!("topology[{inner}] @{b}"),
                    None => format!("topology[{inner}]"),
                }
            }
            Self::Link { target, brand } => match brand {
                Some(b) => format!("Link[{target} @{b}]"),
                None => format!("Link[{target}]"),
            },
            Self::Mmio(dev) => format!("Mmio[{dev}]"),
            Self::SpscRing { elem, cap } => format!("SpscRing[{}, {cap}]", elem.display_bck()),
            Self::ReadFile => "ReadFile".to_string(),
            Self::WriteDir => "WriteDir".to_string(),
            Self::Lines => "Lines".to_string(),
            Self::BuiltinErr(n) | Self::TypeParam(n) => n.clone(),
            Self::Schema { name, brand, state } => {
                let mut s = name.clone();
                if let Some(st) = state {
                    s.push('@');
                    s.push_str(st);
                } else if let Some(b) = brand {
                    s.push_str("[@");
                    s.push_str(b);
                    s.push(']');
                }
                s
            }
            Self::Variant { name, type_args } => {
                if type_args.is_empty() {
                    name.clone()
                } else {
                    let args: Vec<String> = type_args.iter().map(BckQualTy::display_bck).collect();
                    format!("{name}[{}]", args.join(", "))
                }
            }
            Self::Optional(inner) => format!("{}?", inner.display_bck()),
            Self::Result { ok, err } => format!("{} ! {}", ok.display_bck(), err.display_bck()),
            Self::Unknown => "<unknown>".to_string(),
        }
    }

    fn to_type_ref(&self, span: Span) -> TypeRef {
        match self {
            Self::Unit => TypeRef {
                name: "unit".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Bool => TypeRef {
                name: "bool".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Int { kind, unit } => TypeRef {
                name: kind.as_str().to_string(),
                unit: (!unit.is_dimensionless()).then(|| unit.display_bck()),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Float { bits, unit } => TypeRef {
                name: format!("f{bits}"),
                unit: (!unit.is_dimensionless()).then(|| unit.display_bck()),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Str => TypeRef {
                name: "Text".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::IntLit { unit, .. } => TypeRef {
                name: "i64".to_string(),
                unit: (!unit.is_dimensionless()).then(|| unit.display_bck()),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::FloatLit { unit } => TypeRef {
                name: "f32".to_string(),
                unit: (!unit.is_dimensionless()).then(|| unit.display_bck()),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Slice(elem) => TypeRef {
                name: "Slice".to_string(),
                unit: Some(elem.display_bck()),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Columnar { elem, cap } => TypeRef {
                name: "Columnar".to_string(),
                unit: Some(match cap {
                    Some(c) => format!("{}, {c}", elem.display_bck()),
                    None => elem.display_bck(),
                }),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Topology { elem, cap, brand } => TypeRef {
                name: "topology".to_string(),
                unit: Some(match (cap, brand) {
                    (Some(c), Some(b)) => format!("{elem}, {c} @{b}"),
                    (Some(c), None) => format!("{elem}, {c}"),
                    (None, Some(b)) => format!("{elem} @{b}"),
                    (None, None) => elem.clone(),
                }),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Link { target, brand } => TypeRef {
                name: "Link".to_string(),
                unit: Some(match brand {
                    Some(b) => format!("{target} @{b}"),
                    None => target.clone(),
                }),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Mmio(dev) => TypeRef {
                name: "Mmio".to_string(),
                unit: Some(dev.clone()),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::SpscRing { elem, cap } => TypeRef {
                name: "SpscRing".to_string(),
                unit: Some(format!("{}, {cap}", elem.display_bck())),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::ReadFile => TypeRef {
                name: "ReadFile".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::WriteDir => TypeRef {
                name: "WriteDir".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Lines => TypeRef {
                name: "Lines".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::BuiltinErr(n) | Self::TypeParam(n) => TypeRef {
                name: n.clone(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Schema { name, .. } => TypeRef {
                name: name.clone(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Variant { name, type_args } => TypeRef {
                name: name.clone(),
                unit: (!type_args.is_empty()).then(|| {
                    type_args
                        .iter()
                        .map(BckQualTy::display_bck)
                        .collect::<Vec<_>>()
                        .join(", ")
                }),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
            Self::Optional(inner) => {
                let mut tr = inner.ty.to_type_ref(span);
                tr.optional = true;
                tr
            }
            Self::Result { ok, err } => {
                let mut tr = ok.ty.to_type_ref(span);
                tr.error_ty = Some(Box::new(err.to_type_ref(span)));
                tr
            }
            Self::Unknown => TypeRef {
                name: "<unknown>".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
        }
    }

    fn unit_dim(&self) -> Option<&BckUnitDim> {
        match self {
            Self::Int { unit, .. }
            | Self::Float { unit, .. }
            | Self::IntLit { unit, .. }
            | Self::FloatLit { unit } => Some(unit),
            _ => None,
        }
    }

    fn materialize_default(&self) -> Self {
        match self {
            Self::IntLit { unit, .. } => Self::Int {
                kind: IntKind::I64,
                unit: unit.clone(),
            },
            Self::FloatLit { unit } => Self::Float {
                bits: 32,
                unit: unit.clone(),
            },
            Self::Slice(elem) => Self::Slice(Box::new(elem.materialize_default())),
            Self::Columnar { elem, cap } => Self::Columnar {
                elem: Box::new(elem.materialize_default()),
                cap: cap.clone(),
            },
            Self::SpscRing { elem, cap } => Self::SpscRing {
                elem: Box::new(elem.materialize_default()),
                cap: cap.clone(),
            },
            Self::Variant { name, type_args } => Self::Variant {
                name: name.clone(),
                type_args: type_args
                    .iter()
                    .map(BckQualTy::materialize_default)
                    .collect(),
            },
            Self::Optional(inner) => Self::Optional(Box::new(inner.materialize_default())),
            Self::Result { ok, err } => Self::Result {
                ok: Box::new(ok.materialize_default()),
                err: Box::new(err.materialize_default()),
            },
            other => other.clone(),
        }
    }

    fn with_substituted_brand(&self, from: &str, to: &str) -> Self {
        match self {
            Self::Link {
                target,
                brand: Some(b),
            } if b == from => Self::Link {
                target: target.clone(),
                brand: Some(to.to_string()),
            },
            Self::Topology {
                elem,
                cap,
                brand: Some(b),
            } if b == from => Self::Topology {
                elem: elem.clone(),
                cap: cap.clone(),
                brand: Some(to.to_string()),
            },
            Self::Schema {
                name,
                brand: Some(b),
                state,
            } if b == from => Self::Schema {
                name: name.clone(),
                brand: Some(to.to_string()),
                state: state.clone(),
            },
            Self::Optional(inner) => {
                Self::Optional(Box::new(inner.with_substituted_brand(from, to)))
            }
            Self::Slice(elem) => Self::Slice(Box::new(elem.with_substituted_brand(from, to))),
            Self::Columnar { elem, cap } => Self::Columnar {
                elem: Box::new(elem.with_substituted_brand(from, to)),
                cap: cap.clone(),
            },
            Self::SpscRing { elem, cap } => Self::SpscRing {
                elem: Box::new(elem.with_substituted_brand(from, to)),
                cap: cap.clone(),
            },
            Self::Variant { name, type_args } => Self::Variant {
                name: name.clone(),
                type_args: type_args
                    .iter()
                    .map(|ta| ta.with_substituted_brand(from, to))
                    .collect(),
            },
            Self::Result { ok, err } => Self::Result {
                ok: Box::new(ok.with_substituted_brand(from, to)),
                err: Box::new(err.with_substituted_brand(from, to)),
            },
            other => other.clone(),
        }
    }

    fn mentions_brand(&self, brand_name: &str) -> bool {
        match self {
            Self::Link { brand: Some(b), .. }
            | Self::Topology { brand: Some(b), .. }
            | Self::Schema { brand: Some(b), .. } => b == brand_name,
            Self::Optional(inner) | Self::Slice(inner) => inner.ty.mentions_brand(brand_name),
            Self::Columnar { elem, .. } | Self::SpscRing { elem, .. } => {
                elem.ty.mentions_brand(brand_name)
            }
            Self::Variant { type_args, .. } => {
                type_args.iter().any(|t| t.ty.mentions_brand(brand_name))
            }
            Self::Result { ok, err } => {
                ok.ty.mentions_brand(brand_name) || err.mentions_brand(brand_name)
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BckQualTy {
    ty: BckTy,
    cap: Option<OwnershipCap>,
    is_secret: bool,
}

impl BckQualTy {
    fn plain(ty: BckTy) -> Self {
        Self {
            ty,
            cap: None,
            is_secret: false,
        }
    }

    fn materialize_default(&self) -> Self {
        Self {
            ty: self.ty.materialize_default(),
            cap: self.cap,
            is_secret: self.is_secret,
        }
    }

    fn with_substituted_brand(&self, from: &str, to: &str) -> Self {
        Self {
            ty: self.ty.with_substituted_brand(from, to),
            cap: self.cap,
            is_secret: self.is_secret,
        }
    }

    fn display_bck(&self) -> String {
        let mut out = String::new();
        if let Some(cap) = self.cap {
            match cap {
                OwnershipCap::Iso => out.push_str("iso "),
                OwnershipCap::Mut => out.push_str("mut "),
                OwnershipCap::Val => out.push_str("val "),
            }
        }
        if self.is_secret {
            out.push_str("secret ");
        }
        out.push_str(&self.ty.display_bck());
        out
    }
}

/// Tracks slice backing storage origin (with lexical scope depth for local owners)
/// to enforce `DK-E311` (`E_REF_ESCAPE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SliceOrigin {
    None,
    Param,
    Local(usize),
}

impl SliceOrigin {
    fn local_depth(self) -> Option<usize> {
        match self {
            Self::Local(d) => Some(d),
            _ => None,
        }
    }

    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Self::Local(a), Self::Local(b)) => Self::Local(a.max(b)),
            (Self::Local(d), _) | (_, Self::Local(d)) => Self::Local(d),
            (Self::Param, _) | (_, Self::Param) => Self::Param,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone)]
struct BckVal {
    ty: BckTy,
    cap: Option<OwnershipCap>,
    is_secret: bool,
    origin: SliceOrigin,
    is_mutable_place: bool,
    local_owner_depth: Option<usize>,
    has_iso_ownership: bool,
}

impl BckVal {
    fn rvalue(ty: BckTy) -> Self {
        Self {
            ty,
            cap: None,
            is_secret: false,
            origin: SliceOrigin::None,
            is_mutable_place: false,
            local_owner_depth: None,
            has_iso_ownership: true,
        }
    }

    fn unknown() -> Self {
        Self::rvalue(BckTy::Unknown)
    }
}

#[derive(Debug, Clone)]
struct SchemaFieldInfo {
    name: String,
    qly: BckQualTy,
    has_default: bool,
    default_init: Option<ExprId>,
}

#[derive(Debug, Clone)]
struct SchemaInfo {
    name: String,
    brand_param: Option<String>,
    type_params: Vec<String>,
    fields: Vec<SchemaFieldInfo>,
    field_map: BTreeMap<String, usize>,
    pick_base: Option<String>,
    invariants: Vec<ContractClause>,
    is_external_opaque: bool,
    is_bck_non_pick_schema: bool,
    origin_ns: Option<String>,
    span: Span,
}

#[derive(Debug, Clone)]
struct VariantArmInfo {
    name: String,
    fields: Vec<(String, BckQualTy)>,
}

#[derive(Debug, Clone)]
struct VariantInfo {
    type_params: Vec<String>,
    arms: Vec<VariantArmInfo>,
    arm_map: BTreeMap<String, usize>,
}

#[derive(Debug, Clone)]
struct ParamSigInfo {
    name: String,
    qly: BckQualTy,
    has_default: bool,
    default_init: Option<ExprId>,
}

#[derive(Debug, Clone)]
struct FnSigInfo {
    name: String,
    type_params: Vec<String>,
    const_params: BTreeSet<String>,
    brands: BTreeSet<String>,
    params: Vec<ParamSigInfo>,
    ret_ok: BckQualTy,
    ret_err: Option<BckTy>,
    using_caps: BTreeSet<String>,
    is_isr: bool,
    isr_max_stack: Option<u64>,
    max_scratch: Option<u64>,
    origin_ns: Option<String>,
    is_bck_fn: bool,
    span: Span,
}

#[derive(Debug, Default, Clone)]
struct ScopeGenerics {
    type_params: BTreeSet<String>,
    const_params: BTreeSet<String>,
    brands: BTreeSet<String>,
}

#[derive(Debug, Clone)]
struct LocalBinding {
    qly: BckQualTy,
    origin: SliceOrigin,
    is_mutable: bool,
    is_param: bool,
    is_affine_iso: bool,
    scope_depth: usize,
}

#[derive(Debug, Default, Clone)]
struct GenericSubst {
    types: BTreeMap<String, BckQualTy>,
    brands: BTreeMap<String, String>,
    consts: BTreeMap<String, String>,
}

impl GenericSubst {
    fn apply_ty(&self, ty: &BckTy) -> BckTy {
        match ty {
            BckTy::TypeParam(tp) => self
                .types
                .get(tp)
                .map(|q| q.ty.clone())
                .unwrap_or_else(|| ty.clone()),
            BckTy::Slice(elem) => BckTy::Slice(Box::new(self.apply_qual(elem))),
            BckTy::Columnar { elem, cap } => BckTy::Columnar {
                elem: Box::new(self.apply_qual(elem)),
                cap: cap
                    .as_ref()
                    .map(|c| self.consts.get(c).cloned().unwrap_or_else(|| c.clone())),
            },
            BckTy::SpscRing { elem, cap } => BckTy::SpscRing {
                elem: Box::new(self.apply_qual(elem)),
                cap: self.consts.get(cap).cloned().unwrap_or_else(|| cap.clone()),
            },
            BckTy::Topology { elem, cap, brand } => BckTy::Topology {
                elem: elem.clone(),
                cap: cap
                    .as_ref()
                    .map(|c| self.consts.get(c).cloned().unwrap_or_else(|| c.clone())),
                brand: brand
                    .as_ref()
                    .map(|b| self.brands.get(b).cloned().unwrap_or_else(|| b.clone())),
            },
            BckTy::Link { target, brand } => BckTy::Link {
                target: target.clone(),
                brand: brand
                    .as_ref()
                    .map(|b| self.brands.get(b).cloned().unwrap_or_else(|| b.clone())),
            },
            BckTy::Schema { name, brand, state } => BckTy::Schema {
                name: name.clone(),
                brand: brand
                    .as_ref()
                    .map(|b| self.brands.get(b).cloned().unwrap_or_else(|| b.clone())),
                state: state.clone(),
            },
            BckTy::Variant { name, type_args } => BckTy::Variant {
                name: name.clone(),
                type_args: type_args.iter().map(|t| self.apply_qual(t)).collect(),
            },
            BckTy::Optional(inner) => BckTy::Optional(Box::new(self.apply_qual(inner))),
            BckTy::Result { ok, err } => BckTy::Result {
                ok: Box::new(self.apply_qual(ok)),
                err: Box::new(self.apply_ty(err)),
            },
            other => other.clone(),
        }
    }

    fn apply_qual(&self, qly: &BckQualTy) -> BckQualTy {
        if let BckTy::TypeParam(ref tp) = qly.ty {
            if let Some(sub) = self.types.get(tp) {
                return BckQualTy {
                    ty: sub.ty.clone(),
                    cap: qly.cap.or(sub.cap),
                    is_secret: qly.is_secret || sub.is_secret,
                };
            }
        }
        BckQualTy {
            ty: self.apply_ty(&qly.ty),
            cap: qly.cap,
            is_secret: qly.is_secret,
        }
    }
}

struct FnCheckCtx {
    fn_name: String,
    origin_ns: Option<String>,
    ret_ok: BckQualTy,
    ret_err: Option<BckTy>,
    using_caps: BTreeSet<String>,
    sig_brands: BTreeSet<String>,
    /// Maps skolem local pool brand -> lexical `scopes.len()` depth at declaration.
    local_brands: BTreeMap<String, usize>,
    /// Lexical stack mapping user-written local `@Brand` -> unique skolem brand.
    brand_alias_scopes: Vec<BTreeMap<String, String>>,
    is_isr: bool,
    max_scratch: Option<u64>,
    used_scratch_bytes: u64,
    local_stack_bytes: u64,
    has_growable_alloc: bool,
    loop_depth: usize,
    loop_continues: u32,
    loop_breaks: u32,
    called_fns: BTreeSet<String>,
    scopes: Vec<BTreeMap<String, LocalBinding>>,
    moved_vars: BTreeSet<String>,
    in_contract: bool,
}

impl FnCheckCtx {
    #[allow(clippy::too_many_arguments)]
    fn new(
        fn_name: String,
        origin_ns: Option<String>,
        ret_ok: BckQualTy,
        ret_err: Option<BckTy>,
        using_caps: BTreeSet<String>,
        sig_brands: BTreeSet<String>,
        is_isr: bool,
        max_scratch: Option<u64>,
        local_stack_bytes: u64,
        scopes: Vec<BTreeMap<String, LocalBinding>>,
        in_contract: bool,
    ) -> Self {
        let alias_len = scopes.len().max(1);
        Self {
            fn_name,
            origin_ns,
            ret_ok,
            ret_err,
            using_caps,
            sig_brands,
            local_brands: BTreeMap::new(),
            brand_alias_scopes: vec![BTreeMap::new(); alias_len],
            is_isr,
            max_scratch,
            used_scratch_bytes: 0,
            local_stack_bytes,
            has_growable_alloc: false,
            loop_depth: 0,
            loop_continues: 0,
            loop_breaks: 0,
            called_fns: BTreeSet::new(),
            scopes,
            moved_vars: BTreeSet::new(),
            in_contract,
        }
    }

    fn push_scope(&mut self, scope: BTreeMap<String, LocalBinding>) {
        self.scopes.push(scope);
        self.brand_alias_scopes.push(BTreeMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        self.brand_alias_scopes.pop();
    }

    fn lookup(&self, name: &str) -> Option<&LocalBinding> {
        for scope in self.scopes.iter().rev() {
            if let Some(b) = scope.get(name) {
                return Some(b);
            }
        }
        None
    }

    fn lookup_mut(&mut self, name: &str) -> Option<&mut LocalBinding> {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(b) = scope.get_mut(name) {
                return Some(b);
            }
        }
        None
    }

    fn is_in_scope(&self, name: &str) -> bool {
        self.lookup(name).is_some()
    }

    fn all_known_brands(&self) -> BTreeSet<String> {
        let mut out = self.sig_brands.clone();
        for k in self.local_brands.keys() {
            out.insert(k.clone());
        }
        for aliases in &self.brand_alias_scopes {
            for (raw, skolem) in aliases {
                out.insert(raw.clone());
                out.insert(skolem.clone());
            }
        }
        out
    }

    fn remap_local_brands_in_ty(&self, ty: &BckTy) -> BckTy {
        let mut out = ty.clone();
        for aliases in &self.brand_alias_scopes {
            for (raw, skolem) in aliases {
                out = out.with_substituted_brand(raw, skolem);
            }
        }
        out
    }

    fn remap_local_brands_in_qual(&self, mut qly: BckQualTy) -> BckQualTy {
        qly.ty = self.remap_local_brands_in_ty(&qly.ty);
        qly
    }

    fn has_pool_for_brand(&self, brand: &str) -> Option<bool> {
        let mut found_immutable = false;
        for scope in self.scopes.iter().rev() {
            for binding in scope.values() {
                if let BckTy::Topology { brand: Some(b), .. } = &binding.qly.ty {
                    if b == brand {
                        if binding.is_mutable || binding.qly.cap == Some(OwnershipCap::Mut) {
                            return Some(true);
                        }
                        found_immutable = true;
                    }
                }
            }
        }
        if found_immutable {
            Some(false)
        } else {
            None
        }
    }

    fn pool_scope_depth_for_brand(&self, brand: &str) -> Option<usize> {
        for scope in self.scopes.iter().rev() {
            for binding in scope.values() {
                if let BckTy::Topology { brand: Some(b), .. } = &binding.qly.ty {
                    if b == brand {
                        return Some(binding.scope_depth);
                    }
                }
            }
        }
        self.local_brands.get(brand).copied()
    }

    fn snapshot_live_locals(&self) -> Vec<(String, String)> {
        let mut seen = BTreeMap::new();
        for scope in &self.scopes {
            for (k, v) in scope {
                if !self.moved_vars.contains(k) {
                    seen.insert(k.clone(), v.qly.display_bck());
                }
            }
        }
        seen.into_iter().collect()
    }
}

struct BckChecker<'a> {
    module: &'a Module,
    diags: &'a mut DiagnosticBag,
    profile: ExecProfile,
    declared_units: BTreeMap<String, Option<String>>,
    state_sets: BTreeMap<String, Vec<String>>,
    state_to_set: BTreeMap<String, String>,
    type_alias_raw: BTreeMap<String, TypeRef>,
    resolving_aliases: BTreeSet<String>,
    schemas: BTreeMap<String, SchemaInfo>,
    variants: BTreeMap<String, VariantInfo>,
    /// Maps unqualified variant arm name -> list of owning `variant` names.
    unqualified_arms: BTreeMap<String, Vec<String>>,
    effects: BTreeMap<String, BTreeMap<String, FnSigInfo>>,
    const_types: BTreeMap<String, BckQualTy>,
    const_values: BTreeMap<String, ConstValue>,
    functions: BTreeMap<String, FnSigInfo>,
    fn_frame_bytes: BTreeMap<String, u64>,
    fn_callees: BTreeMap<String, BTreeSet<String>>,
    fn_growable_allocs: BTreeSet<String>,
    holes: Vec<BckHoleInfo>,
    expr_types: BTreeMap<ExprId, TypeRef>,
    resolved_struct_lits: BTreeMap<ExprId, String>,
    next_local_brand_id: u32,
    allow_classic_dk_types: bool,
}

impl<'a> BckChecker<'a> {
    fn new(module: &'a Module, diags: &'a mut DiagnosticBag) -> Self {
        let profile = module.profile.unwrap_or(if module.namespace.is_empty() {
            ExecProfile::Script
        } else {
            ExecProfile::Systems
        });
        Self {
            module,
            diags,
            profile,
            declared_units: BTreeMap::new(),
            state_sets: BTreeMap::new(),
            state_to_set: BTreeMap::new(),
            type_alias_raw: BTreeMap::new(),
            resolving_aliases: BTreeSet::new(),
            schemas: BTreeMap::new(),
            variants: BTreeMap::new(),
            unqualified_arms: BTreeMap::new(),
            effects: BTreeMap::new(),
            const_types: BTreeMap::new(),
            const_values: BTreeMap::new(),
            functions: BTreeMap::new(),
            fn_frame_bytes: BTreeMap::new(),
            fn_callees: BTreeMap::new(),
            fn_growable_allocs: BTreeSet::new(),
            holes: Vec::new(),
            expr_types: BTreeMap::new(),
            resolved_struct_lits: BTreeMap::new(),
            next_local_brand_id: 0,
            allow_classic_dk_types: false,
        }
    }

    fn default_entry_ns(&self) -> Option<String> {
        (!self.module.namespace.is_empty()).then(|| self.module.namespace.clone())
    }

    fn is_bck_origin_fn(&self, func: &FnDecl) -> bool {
        if self.module.syntax_style == SyntaxStyle::Clean {
            !(self.module.visibility_resolved
                && !self.module.arena.bck_fn_meta.contains_key(&func.name)
                && !self.module.arena.bck_ret_meta.contains_key(&func.name)
                && extract_bck_origin_ns(&func.attrs).is_none())
        } else if !self.module.arena.bck_fn_meta.is_empty()
            || !self.module.arena.bck_ret_meta.is_empty()
        {
            self.module.arena.bck_fn_meta.contains_key(&func.name)
                || self.module.arena.bck_ret_meta.contains_key(&func.name)
        } else {
            extract_bck_origin_ns(&func.attrs).is_some()
        }
    }

    fn is_schema_opaque_in_ns(&self, sinfo: &SchemaInfo, current_ns: Option<&str>) -> bool {
        if sinfo.is_external_opaque {
            return true;
        }
        if sinfo.is_bck_non_pick_schema {
            if let (Some(s_ns), Some(c_ns)) = (sinfo.origin_ns.as_deref(), current_ns) {
                if s_ns != c_ns {
                    return true;
                }
            }
        }
        false
    }

    fn run(&mut self) {
        self.check_imports_and_exports();
        self.register_nominal_headers();
        self.resolve_type_aliases_upfront();
        self.resolve_schemas_and_picks();
        self.check_schema_cycles();
        self.resolve_variants_and_consts();
        self.resolve_effects();
        self.register_functions();
        self.check_const_initializers();
        self.check_schema_defaults_and_invariants();
        self.check_all_functions();
        self.check_transitive_isr_allocs();
        self.check_isr_stack_budgets();
        self.check_verify_blocks();
        self.check_top_stmts();
    }

    fn check_imports_and_exports(&mut self) {
        if !self.module.namespace.is_empty() {
            for (imp_path, _, span) in &self.module.usings {
                if imp_path == &self.module.namespace {
                    self.diags.error(
                        "DK-E231",
                        "module",
                        format!("module `{}` cannot import itself", self.module.namespace),
                        *span,
                    );
                }
            }
        }

        let mut declared = BTreeSet::new();
        for u in &self.module.units {
            declared.insert(u.name.as_str());
        }
        for ta in &self.module.type_aliases {
            declared.insert(ta.name.as_str());
        }
        for c in &self.module.consts {
            declared.insert(c.name.as_str());
        }
        for st in &self.module.states {
            declared.insert(st.name.as_str());
        }
        for sc in &self.module.structs {
            declared.insert(sc.name.as_str());
        }
        for v in &self.module.variants {
            declared.insert(v.name.as_str());
        }
        for en in &self.module.enums {
            declared.insert(en.name.as_str());
        }
        for eff in &self.module.effects {
            declared.insert(eff.name.as_str());
        }
        for iface in &self.module.interfaces {
            declared.insert(iface.name.as_str());
        }
        for f in &self.module.functions {
            declared.insert(f.name.as_str());
        }

        for (exp_name, exp_span) in &self.module.exports {
            if !declared.contains(exp_name.as_str()) {
                self.diags.error(
                    "DK-E332",
                    "module",
                    format!(
                        "exported symbol `{exp_name}` is not declared in module `{}`",
                        self.module.namespace
                    ),
                    *exp_span,
                );
            }
        }

        if let Some(mod_meta) = self.module.arena.bck_fn_meta.get("__module__") {
            let mod_span = self.module.namespace_span.unwrap_or_default();
            self.validate_declared_caps(&mod_meta.using_caps, false, mod_span);
        }
    }

    fn validate_declared_caps(&mut self, caps: &[String], is_isr: bool, span: Span) {
        for cap in caps {
            let clean_cap = cap.trim();
            if self.profile == ExecProfile::Script && matches!(clean_cap, "Fs" | "Net" | "Clock") {
                self.diags.error(
                    "DK-E715",
                    "capability",
                    format!(
                        "`@profile(script)` forbids ambient `{clean_cap}` authority in `using [...]`; pass attenuated capability handles (`ReadFile`, `WriteDir`) instead"
                    ),
                    span,
                );
            } else if is_isr
                && matches!(
                    clean_cap,
                    "Console" | "Fs" | "Net" | "Clock" | "Env" | "Store"
                )
            {
                self.diags.error(
                    "DK-E339",
                    "isr",
                    format!(
                        "`@isr` interrupt handler cannot use hosted OS capability `{clean_cap}`"
                    ),
                    span,
                );
            } else if self.profile == ExecProfile::Freestanding
                && matches!(
                    clean_cap,
                    "Console" | "Fs" | "Net" | "Clock" | "Env" | "Store"
                )
            {
                self.diags.error(
                    "DK-E338",
                    "profile",
                    format!("`@profile(freestanding)` forbids hosted OS capability `{clean_cap}`"),
                    span,
                );
            }
        }
    }

    fn register_nominal_headers(&mut self) {
        for u in &self.module.units {
            self.declared_units.insert(u.name.clone(), u.expr.clone());
        }
        for ta in &self.module.type_aliases {
            self.type_alias_raw
                .insert(ta.name.clone(), ta.base_ty.clone());
        }
        for st_set in &self.module.states {
            if self
                .state_sets
                .insert(st_set.name.clone(), st_set.states.clone())
                .is_some()
            {
                self.diags.error(
                    "DK-E211",
                    "type",
                    format!("duplicate `state` declaration `{}`", st_set.name),
                    st_set.span,
                );
            }
            for s in &st_set.states {
                self.state_to_set.insert(s.clone(), st_set.name.clone());
            }
        }
        for eff in &self.module.effects {
            self.effects.entry(eff.name.clone()).or_default();
        }

        // Pre-register placeholder schema and variant names so mutually referencing types resolve.
        let entry_ns = self.default_entry_ns();
        for sc in &self.module.structs {
            let (brand_param, type_params) = extract_struct_generics(sc);
            let is_external_opaque = has_attr_ci(&sc.attrs, "opaque");
            let is_bck_non_pick_schema = self
                .module
                .arena
                .bck_schema_meta
                .get(&sc.name)
                .is_some_and(|m| m.is_schema && m.pick_source.is_none());
            let origin_ns = extract_bck_origin_ns(&sc.attrs).or_else(|| entry_ns.clone());
            if self
                .schemas
                .insert(
                    sc.name.clone(),
                    SchemaInfo {
                        name: sc.name.clone(),
                        brand_param,
                        type_params,
                        fields: Vec::new(),
                        field_map: BTreeMap::new(),
                        pick_base: None,
                        invariants: Vec::new(),
                        is_external_opaque,
                        is_bck_non_pick_schema,
                        origin_ns,
                        span: sc.span,
                    },
                )
                .is_some()
            {
                self.diags.error(
                    "DK-E211",
                    "type",
                    format!("duplicate `schema` declaration `{}`", sc.name),
                    sc.span,
                );
            }
        }
        for v in &self.module.variants {
            let tps: Vec<String> = v
                .type_params
                .iter()
                .map(|s| normalize_brand_or_ident(s))
                .collect();
            if self
                .variants
                .insert(
                    v.name.clone(),
                    VariantInfo {
                        type_params: tps,
                        arms: Vec::new(),
                        arm_map: BTreeMap::new(),
                    },
                )
                .is_some()
            {
                self.diags.error(
                    "DK-E211",
                    "type",
                    format!("duplicate `variant` declaration `{}`", v.name),
                    v.span,
                );
            }
        }
        for en in &self.module.enums {
            let arms: Vec<VariantArmInfo> = en
                .variants
                .iter()
                .map(|ev| VariantArmInfo {
                    name: ev.name.clone(),
                    fields: Vec::new(),
                })
                .collect();
            let mut arm_map = BTreeMap::new();
            for (idx, a) in arms.iter().enumerate() {
                arm_map.insert(a.name.clone(), idx);
                self.unqualified_arms
                    .entry(a.name.clone())
                    .or_default()
                    .push(en.name.clone());
            }
            self.variants.entry(en.name.clone()).or_insert(VariantInfo {
                type_params: Vec::new(),
                arms,
                arm_map,
            });
        }
    }

    fn resolve_type_aliases_upfront(&mut self) {
        let empty = ScopeGenerics::default();
        let names: Vec<(String, Span)> = self
            .module
            .type_aliases
            .iter()
            .map(|ta| (ta.name.clone(), ta.span))
            .collect();
        let prev_dk = self.allow_classic_dk_types;
        if self.module.syntax_style == SyntaxStyle::Classic {
            self.allow_classic_dk_types = true;
        }
        for (name, span) in names {
            let _ = self.resolve_type_alias(&name, &empty, span);
        }
        self.allow_classic_dk_types = prev_dk;
    }

    fn resolve_type_alias(
        &mut self,
        name: &str,
        generics: &ScopeGenerics,
        span: Span,
    ) -> Option<BckQualTy> {
        let alias_target = self.type_alias_raw.get(name)?.clone();
        if !self.resolving_aliases.insert(name.to_string()) {
            self.diags.error(
                "DK-E329",
                "type",
                format!("cyclic `type` alias definition involving `{name}`"),
                span,
            );
            return Some(BckQualTy::plain(BckTy::Unknown));
        }
        let resolved = self.resolve_type_ref(&alias_target, None, None, generics);
        self.resolving_aliases.remove(name);
        Some(resolved)
    }

    fn resolve_schemas_and_picks(&mut self) {
        // Pass A: resolve ordinary (non-`pick`) schemas.
        let mut pick_queue: Vec<(String, String, Vec<String>, Span)> = Vec::new();
        for sc in &self.module.structs {
            let smeta = self.module.arena.bck_schema_meta.get(&sc.name).cloned();
            let is_classic_struct =
                self.module.syntax_style == SyntaxStyle::Classic && smeta.is_none();
            if let Some(ref m) = smeta {
                if let Some((ref base_name, ref picked)) = m.pick_source {
                    pick_queue.push((sc.name.clone(), base_name.clone(), picked.clone(), sc.span));
                    continue;
                }
            }

            let mut generics = ScopeGenerics::default();
            if let Some(info) = self.schemas.get(&sc.name) {
                if let Some(ref b) = info.brand_param {
                    generics.brands.insert(b.clone());
                }
                for tp in &info.type_params {
                    generics.type_params.insert(tp.clone());
                }
            }
            // Also auto-collect any `@G` brand mentioned on fields of this schema.
            for f in &sc.fields {
                let fmeta = smeta
                    .as_ref()
                    .and_then(|m| m.field_meta.get(&f.name))
                    .map(|fm| &fm.type_meta);
                collect_implicit_brands_from_type_ref(
                    &f.ty,
                    fmeta,
                    &self.module.arena.bck_type_meta_by_span,
                    &self.state_to_set,
                    &mut generics.brands,
                );
            }

            let prev_dk = self.allow_classic_dk_types;
            if is_classic_struct {
                self.allow_classic_dk_types = true;
            }
            let mut fields = Vec::with_capacity(sc.fields.len());
            let mut field_map = BTreeMap::new();
            for f in &sc.fields {
                let fmeta_entry = smeta.as_ref().and_then(|m| m.field_meta.get(&f.name));
                let tmeta = fmeta_entry.map(|fm| &fm.type_meta);
                let qly = self.resolve_type_ref(&f.ty, tmeta, None, &generics);
                if qly.cap == Some(OwnershipCap::Mut) {
                    self.diags.error(
                        "DK-E311",
                        "escape",
                        format!(
                            "second-class `mut` borrow cannot be stored in field `{}` of schema `{}`",
                            f.name, sc.name
                        ),
                        f.span,
                    );
                }
                let default_init = fmeta_entry.and_then(|fm| fm.default_init);
                let has_default = default_init.is_some()
                    || fmeta_entry.and_then(|fm| fm.since_version).is_some()
                    || has_attr_ci(&f.attrs, "since");
                if field_map.insert(f.name.clone(), fields.len()).is_some() {
                    self.diags.error(
                        "DK-E211",
                        "schema",
                        format!("duplicate field `{}` in schema `{}`", f.name, sc.name),
                        f.span,
                    );
                    continue;
                }
                fields.push(SchemaFieldInfo {
                    name: f.name.clone(),
                    qly,
                    has_default,
                    default_init,
                });
            }
            self.allow_classic_dk_types = prev_dk;
            let invariants = smeta.map(|m| m.invariants).unwrap_or_default();
            if let Some(info) = self.schemas.get_mut(&sc.name) {
                if info.brand_param.is_none() {
                    info.brand_param = generics.brands.iter().next().cloned();
                }
                info.fields = fields;
                info.field_map = field_map;
                info.invariants = invariants;
            }
        }

        // Pass B: resolve `schema View := Base pick [f1, f2]` (supports multi-hop pick chains).
        let mut resolved_picks = BTreeSet::new();
        for _ in 0..=pick_queue.len() {
            let mut progressed = false;
            for (view_name, base_name, picked_fields, span) in &pick_queue {
                if resolved_picks.contains(view_name) {
                    continue;
                }
                let is_pending_pick = pick_queue
                    .iter()
                    .any(|(vn, _, _, _)| vn == base_name && !resolved_picks.contains(vn));
                if is_pending_pick {
                    continue;
                }
                resolved_picks.insert(view_name.clone());
                progressed = true;

                let Some(base_info) = self.schemas.get(base_name).cloned() else {
                    self.diags.error(
                        "DK-E302",
                        "schema",
                        format!(
                            "unknown base schema `{base_name}` in `schema {view_name} := {base_name} pick [...]`"
                        ),
                        *span,
                    );
                    continue;
                };
                let mut fields = Vec::with_capacity(picked_fields.len());
                let mut field_map = BTreeMap::new();
                for pf in picked_fields {
                    let Some(&bidx) = base_info.field_map.get(pf) else {
                        self.diags.error(
                            "DK-E302",
                            "schema",
                            format!(
                                "picked field `{pf}` does not exist on base schema `{base_name}`"
                            ),
                            *span,
                        );
                        continue;
                    };
                    if field_map.insert(pf.clone(), fields.len()).is_some() {
                        self.diags.error(
                            "DK-E211",
                            "schema",
                            format!("duplicate picked field `{pf}` in schema `{view_name}`"),
                            *span,
                        );
                        continue;
                    }
                    fields.push(base_info.fields[bidx].clone());
                }
                let root_base = base_info.pick_base.unwrap_or(base_name.clone());
                if let Some(view_info) = self.schemas.get_mut(view_name) {
                    view_info.brand_param = base_info.brand_param;
                    view_info.fields = fields;
                    view_info.field_map = field_map;
                    view_info.pick_base = Some(root_base);
                }
            }
            if !progressed {
                break;
            }
        }
        // Any remaining unresolved `pick` schemas form a cycle!
        for (view_name, _, _, span) in &pick_queue {
            if !resolved_picks.contains(view_name) {
                self.diags.error(
                    "DK-E329",
                    "schema",
                    format!("cyclic `schema {view_name}` `pick` definition"),
                    *span,
                );
            }
        }
    }

    /// Detects direct or transitive value cycles among `schema` declarations (`DK-E329` / `E_CYCLE_SCHEMA`).
    /// Value edges traverse `T`, `T?`, and `Variant` payloads; indirection via `Link[T @G]`,
    /// `Slice[T]`, `Columnar[T]`, or `topology[T]` breaks value containment cycles.
    fn check_schema_cycles(&mut self) {
        // Pre-resolve variant field types lightly if needed or inspect schema fields + raw variant refs.
        let schema_names: Vec<String> = self.schemas.keys().cloned().collect();
        // 0 = unvisited, 1 = visiting (active recursion stack), 2 = done
        let mut color: BTreeMap<String, u8> = BTreeMap::new();
        let mut reported_cycle = BTreeSet::new();

        for start in &schema_names {
            if color.get(start).copied().unwrap_or(0) == 0 {
                self.dfs_schema_cycle(start, &mut color, &mut reported_cycle);
            }
        }
    }

    fn dfs_schema_cycle(
        &mut self,
        cur: &str,
        color: &mut BTreeMap<String, u8>,
        reported: &mut BTreeSet<String>,
    ) {
        color.insert(cur.to_string(), 1);
        let (span, neighbors) = if let Some(info) = self.schemas.get(cur) {
            let mut deps = Vec::new();
            for f in &info.fields {
                collect_value_schema_deps(&f.qly.ty, &mut deps);
            }
            (info.span, deps)
        } else {
            (Span::default(), Vec::new())
        };

        for next in neighbors {
            if !self.schemas.contains_key(&next) {
                continue;
            }
            match color.get(&next).copied().unwrap_or(0) {
                1 => {
                    if reported.insert(cur.to_string()) {
                        self.diags.error(
                            "DK-E329",
                            "schema",
                            format!(
                                "recursive value cycle in `schema {cur}` (reaching `{next}` without `Link[... @G]` indirection)"
                            ),
                            span,
                        );
                    }
                }
                0 => self.dfs_schema_cycle(&next, color, reported),
                _ => {}
            }
        }
        color.insert(cur.to_string(), 2);
    }

    fn resolve_variants_and_consts(&mut self) {
        for v in &self.module.variants {
            let mut generics = ScopeGenerics::default();
            for tp in &v.type_params {
                let clean = normalize_brand_or_ident(tp);
                if tp.trim().starts_with('@') {
                    generics.brands.insert(clean);
                } else {
                    generics.type_params.insert(clean);
                }
            }
            let mut arms = Vec::with_capacity(v.arms.len());
            let mut arm_map = BTreeMap::new();
            for arm in &v.arms {
                if arm_map.insert(arm.name.clone(), arms.len()).is_some() {
                    self.diags.error(
                        "DK-E211",
                        "variant",
                        format!("duplicate arm `{}` in variant `{}`", arm.name, v.name),
                        arm.span,
                    );
                    continue;
                }
                let mut fields = Vec::with_capacity(arm.fields.len());
                for (fname, fty) in &arm.fields {
                    let qly = self.resolve_type_ref(fty, None, None, &generics);
                    if qly.cap == Some(OwnershipCap::Mut) {
                        self.diags.error(
                            "DK-E311",
                            "escape",
                            format!(
                                "second-class `mut` borrow cannot be stored in variant arm `{}.{}`",
                                v.name, arm.name
                            ),
                            fty.span,
                        );
                    }
                    fields.push((fname.clone(), qly));
                }
                self.unqualified_arms
                    .entry(arm.name.clone())
                    .or_default()
                    .push(v.name.clone());
                arms.push(VariantArmInfo {
                    name: arm.name.clone(),
                    fields,
                });
            }
            if let Some(vinfo) = self.variants.get_mut(&v.name) {
                vinfo.arms = arms;
                vinfo.arm_map = arm_map;
            }
        }

        let empty_generics = ScopeGenerics::default();
        let prev_dk = self.allow_classic_dk_types;
        if self.module.syntax_style == SyntaxStyle::Classic {
            self.allow_classic_dk_types = true;
        }
        for c in &self.module.consts {
            let qly = self.resolve_type_ref(&c.ty, None, None, &empty_generics);
            if qly.cap == Some(OwnershipCap::Mut) {
                self.diags.error(
                    "DK-E311",
                    "escape",
                    format!(
                        "second-class `mut` borrow cannot be stored in `const {}`",
                        c.name
                    ),
                    c.ty.span,
                );
            }
            if self.const_types.insert(c.name.clone(), qly).is_some() {
                self.diags.error(
                    "DK-E211",
                    "const",
                    format!("duplicate `const` declaration `{}`", c.name),
                    c.span,
                );
            }
            if let Some(cv) = eval_simple_const_expr(&self.module.arena, c.init, &self.const_values)
            {
                self.const_values.insert(c.name.clone(), cv);
            }
        }
        self.allow_classic_dk_types = prev_dk;
    }

    fn resolve_effects(&mut self) {
        let entry_ns = self.default_entry_ns();
        for eff in &self.module.effects {
            let mut base_generics = ScopeGenerics::default();
            let mut ordered_tps = Vec::new();
            for raw_tp in &eff.type_params {
                let trimmed = raw_tp.trim();
                if let Some(b) = trimmed.strip_prefix('@') {
                    let clean = b.trim().to_string();
                    base_generics.brands.insert(clean);
                } else if let Some((lhs, _)) = trimmed.split_once(':') {
                    base_generics.const_params.insert(lhs.trim().to_string());
                } else {
                    let clean = normalize_brand_or_ident(trimmed);
                    if base_generics.type_params.insert(clean.clone()) {
                        ordered_tps.push(clean);
                    }
                }
            }

            let mut methods_map = BTreeMap::new();
            for meth in &eff.methods {
                let qkey = format!("{}.{}", eff.name, meth.name);
                let mut generics = base_generics.clone();
                for (idx, p) in meth.params.iter().enumerate() {
                    let pmeta = self
                        .module
                        .arena
                        .bck_param_meta
                        .get(&(qkey.clone(), idx))
                        .or_else(|| {
                            self.module
                                .arena
                                .bck_param_meta
                                .get(&(meth.name.clone(), idx))
                        })
                        .map(|pm| &pm.type_meta);
                    collect_implicit_brands_from_type_ref(
                        &p.ty,
                        pmeta,
                        &self.module.arena.bck_type_meta_by_span,
                        &self.state_to_set,
                        &mut generics.brands,
                    );
                }
                let rmeta = self
                    .module
                    .arena
                    .bck_ret_meta
                    .get(&qkey)
                    .or_else(|| self.module.arena.bck_ret_meta.get(&meth.name));
                collect_implicit_brands_from_type_ref(
                    &meth.ret_ty,
                    rmeta,
                    &self.module.arena.bck_type_meta_by_span,
                    &self.state_to_set,
                    &mut generics.brands,
                );

                let mut params = Vec::with_capacity(meth.params.len());
                for (idx, p) in meth.params.iter().enumerate() {
                    let pmeta_full = self
                        .module
                        .arena
                        .bck_param_meta
                        .get(&(qkey.clone(), idx))
                        .or_else(|| {
                            self.module
                                .arena
                                .bck_param_meta
                                .get(&(meth.name.clone(), idx))
                        });
                    let tmeta = pmeta_full.map(|pm| &pm.type_meta);
                    let mut qly = self.resolve_type_ref(&p.ty, tmeta, Some(p.mode), &generics);
                    if let BckTy::Topology {
                        elem,
                        cap,
                        brand: None,
                    } = qly.ty
                    {
                        let skolem = format!("__anon_eff_param_{}_{}_{}", eff.name, meth.name, idx);
                        generics.brands.insert(skolem.clone());
                        qly.ty = BckTy::Topology {
                            elem,
                            cap,
                            brand: Some(skolem),
                        };
                    }
                    let default_init = pmeta_full.and_then(|pm| pm.default_init);
                    params.push(ParamSigInfo {
                        name: p.name.clone(),
                        qly,
                        has_default: default_init.is_some(),
                        default_init,
                    });
                }

                let (ret_ok, ret_err) = self.resolve_fn_return_type(&meth.ret_ty, rmeta, &generics);
                if ret_ok.cap == Some(OwnershipCap::Mut) {
                    self.diags.error(
                        "DK-E311",
                        "escape",
                        format!(
                            "second-class `mut` borrow cannot escape in return type of `{qkey}`"
                        ),
                        meth.ret_ty.span,
                    );
                }

                let mut using_caps = BTreeSet::new();
                using_caps.insert(eff.name.clone());
                if methods_map
                    .insert(
                        meth.name.clone(),
                        FnSigInfo {
                            name: qkey,
                            type_params: ordered_tps.clone(),
                            const_params: generics.const_params,
                            brands: generics.brands,
                            params,
                            ret_ok,
                            ret_err,
                            using_caps,
                            is_isr: false,
                            isr_max_stack: None,
                            max_scratch: None,
                            origin_ns: entry_ns.clone(),
                            is_bck_fn: true,
                            span: meth.span,
                        },
                    )
                    .is_some()
                {
                    self.diags.error(
                        "DK-E211",
                        "effect",
                        format!(
                            "duplicate operation `{}` in effect `{}`",
                            meth.name, eff.name
                        ),
                        meth.span,
                    );
                }
            }
            self.effects.insert(eff.name.clone(), methods_map);
        }
    }

    fn register_functions(&mut self) {
        let mod_ceiling: Option<BTreeSet<String>> = self
            .module
            .arena
            .bck_fn_meta
            .get("__module__")
            .map(|m| m.using_caps.iter().map(|s| s.trim().to_string()).collect());

        let entry_ns = self.default_entry_ns();
        for func in &self.module.functions {
            let is_bck_fn = self.is_bck_origin_fn(func);
            let fn_origin_ns = extract_bck_origin_ns(&func.attrs).or_else(|| entry_ns.clone());
            let fmeta = self.module.arena.bck_fn_meta.get(&func.name).cloned();
            let mut generics = ScopeGenerics::default();
            let mut ordered_type_params = Vec::new();

            for tp in &func.type_params {
                let clean = normalize_brand_or_ident(tp);
                if tp.trim().starts_with('@') {
                    generics.brands.insert(clean);
                } else if !generics.type_params.contains(&clean)
                    && !generics.const_params.contains(&clean)
                {
                    generics.type_params.insert(clean.clone());
                    ordered_type_params.push(clean);
                }
            }
            for gp in &func.generic_params {
                match gp {
                    GenericParam::Type { name, .. } => {
                        let clean = normalize_brand_or_ident(name);
                        if name.trim().starts_with('@') {
                            generics.brands.insert(clean);
                        } else {
                            generics.type_params.insert(clean.clone());
                            if !ordered_type_params.contains(&clean) {
                                ordered_type_params.push(clean);
                            }
                        }
                    }
                    GenericParam::Const { name, .. } => {
                        let clean = normalize_brand_or_ident(name);
                        generics.type_params.remove(&clean);
                        ordered_type_params.retain(|x| x != &clean);
                        generics.const_params.insert(clean);
                    }
                }
            }
            if let Some(ref fm) = fmeta {
                for b in &fm.brands {
                    let clean = normalize_brand_or_ident(b);
                    generics.type_params.remove(&clean);
                    ordered_type_params.retain(|x| x != &clean);
                    generics.brands.insert(clean);
                }
                for raw_tp in &fm.type_params_raw {
                    let trimmed = raw_tp.trim();
                    if let Some(b) = trimmed.strip_prefix('@') {
                        let clean = b.trim().to_string();
                        generics.type_params.remove(&clean);
                        ordered_type_params.retain(|x| x != &clean);
                        generics.brands.insert(clean);
                    } else if let Some((lhs, _rhs)) = trimmed.split_once(':') {
                        let clean = lhs.trim().to_string();
                        generics.type_params.remove(&clean);
                        ordered_type_params.retain(|x| x != &clean);
                        generics.const_params.insert(clean);
                    }
                }
            }

            // Collect implicit signature brands (e.g. `fn bad(n : usize) -> Link[Node @G]`).
            for (idx, p) in func.params.iter().enumerate() {
                let pmeta = self
                    .module
                    .arena
                    .bck_param_meta
                    .get(&(func.name.clone(), idx))
                    .map(|pm| &pm.type_meta);
                collect_implicit_brands_from_type_ref(
                    &p.ty,
                    pmeta,
                    &self.module.arena.bck_type_meta_by_span,
                    &self.state_to_set,
                    &mut generics.brands,
                );
            }
            let rmeta = self.module.arena.bck_ret_meta.get(&func.name);
            collect_implicit_brands_from_type_ref(
                &func.ret_ty,
                rmeta,
                &self.module.arena.bck_type_meta_by_span,
                &self.state_to_set,
                &mut generics.brands,
            );

            let is_isr = fmeta
                .as_ref()
                .is_some_and(|m| m.isr_vector.is_some() || m.isr_max_stack.is_some())
                || has_attr_ci(&func.attrs, "isr");
            let isr_max_stack = fmeta
                .as_ref()
                .and_then(|m| m.isr_max_stack)
                .or_else(|| extract_attr_u64(&func.attrs, "isr", "max_stack"));
            let max_scratch = fmeta
                .as_ref()
                .and_then(|m| m.max_scratch)
                .or_else(|| extract_attr_first_u64(&func.attrs, "max_scratch"));

            if is_isr && isr_max_stack.is_none() {
                self.diags.error(
                    "DK-E340",
                    "isr",
                    format!(
                        "`@isr` handler `{}` must declare an explicit `@max_stack` byte budget",
                        func.name
                    ),
                    func.span,
                );
            }

            let raw_caps = fmeta
                .as_ref()
                .map(|m| m.using_caps.clone())
                .unwrap_or_default();
            self.validate_declared_caps(&raw_caps, is_isr, func.span);
            let using_caps: BTreeSet<String> =
                raw_caps.iter().map(|s| s.trim().to_string()).collect();

            if let Some(ref ceiling) = mod_ceiling {
                for cap in &using_caps {
                    if !ceiling.contains(cap) {
                        self.diags.error(
                            "DK-E708",
                            "capability",
                            format!(
                                "function `{}` declares capability `{cap}` outside module `using` ceiling",
                                func.name
                            ),
                            func.span,
                        );
                    }
                }
            }

            let prev_dk = self.allow_classic_dk_types;
            if !is_bck_fn {
                self.allow_classic_dk_types = true;
            }
            let mut params = Vec::with_capacity(func.params.len());
            let mut seen_params = BTreeSet::new();
            for (idx, p) in func.params.iter().enumerate() {
                if is_bck_fn && !seen_params.insert(p.name.clone()) {
                    self.diags.error(
                        "DK-E157",
                        "name",
                        format!(
                            "duplicate parameter `{}` in function `{}`",
                            p.name, func.name
                        ),
                        p.span,
                    );
                }
                let pmeta_full = self
                    .module
                    .arena
                    .bck_param_meta
                    .get(&(func.name.clone(), idx));
                let tmeta = pmeta_full.map(|pm| &pm.type_meta);
                let mut qly = self.resolve_type_ref(&p.ty, tmeta, Some(p.mode), &generics);
                // Skolemize unbranded `topology` / `SealedPool` parameters so distinct
                // unbranded pools can never cross-index links (`VA-C3` -> `DK-E330`).
                if let BckTy::Topology {
                    elem,
                    cap,
                    brand: None,
                } = qly.ty
                {
                    let skolem = format!("__anon_param_{}_{}", func.name, idx);
                    generics.brands.insert(skolem.clone());
                    qly.ty = BckTy::Topology {
                        elem,
                        cap,
                        brand: Some(skolem),
                    };
                }
                let default_init = pmeta_full.and_then(|pm| pm.default_init);
                params.push(ParamSigInfo {
                    name: p.name.clone(),
                    qly,
                    has_default: default_init.is_some(),
                    default_init,
                });
            }

            let (ret_ok, ret_err) = self.resolve_fn_return_type(&func.ret_ty, rmeta, &generics);
            self.allow_classic_dk_types = prev_dk;

            if ret_ok.cap == Some(OwnershipCap::Mut) {
                self.diags.error(
                    "DK-E311",
                    "escape",
                    format!(
                        "second-class `mut` borrow cannot escape in return type of `{}`",
                        func.name
                    ),
                    func.ret_ty.span,
                );
            }
            if is_isr && (!matches!(ret_ok.ty, BckTy::Unit) || ret_err.is_some()) {
                self.diags.error(
                    "DK-E338",
                    "isr",
                    format!(
                        "`@isr` interrupt handler `{}` must return `unit`",
                        func.name
                    ),
                    func.span,
                );
            }

            if self
                .functions
                .insert(
                    func.name.clone(),
                    FnSigInfo {
                        name: func.name.clone(),
                        type_params: ordered_type_params,
                        const_params: generics.const_params,
                        brands: generics.brands,
                        params,
                        ret_ok,
                        ret_err,
                        using_caps,
                        is_isr,
                        isr_max_stack,
                        max_scratch,
                        origin_ns: fn_origin_ns,
                        is_bck_fn,
                        span: func.span,
                    },
                )
                .is_some()
                && is_bck_fn
            {
                self.diags.error(
                    "DK-E211",
                    "fn",
                    format!("duplicate function declaration `{}`", func.name),
                    func.span,
                );
            }
        }
    }

    fn resolve_fn_return_type(
        &mut self,
        ret_ty: &TypeRef,
        rmeta: Option<&BckTypeMeta>,
        generics: &ScopeGenerics,
    ) -> (BckQualTy, Option<BckTy>) {
        if let Some(ref err_ref) = ret_ty.error_ty {
            let mut ok_ref = ret_ty.clone();
            ok_ref.error_ty = None;
            let ok_qly = self.resolve_type_ref(&ok_ref, rmeta, None, generics);
            let err_qly = self.resolve_type_ref(err_ref, None, None, generics);
            (ok_qly, Some(err_qly.ty))
        } else {
            let full = self.resolve_type_ref(ret_ty, rmeta, None, generics);
            if let BckTy::Result { ok, err } = full.ty {
                (
                    BckQualTy {
                        ty: ok.ty,
                        cap: full.cap.or(ok.cap),
                        is_secret: full.is_secret || ok.is_secret,
                    },
                    Some(*err),
                )
            } else {
                (full, None)
            }
        }
    }

    fn resolve_type_ref(
        &mut self,
        ty_ref: &TypeRef,
        explicit_meta: Option<&BckTypeMeta>,
        param_mode: Option<ParamMode>,
        generics: &ScopeGenerics,
    ) -> BckQualTy {
        let span = ty_ref.span;
        let span_meta = self
            .module
            .arena
            .bck_type_meta_by_span
            .get(&(span.start, span.end));
        let meta = explicit_meta.or(span_meta);

        let mut cap = meta.and_then(|m| m.cap);
        if cap.is_none() {
            cap = match param_mode {
                Some(ParamMode::Move) => Some(OwnershipCap::Iso),
                Some(ParamMode::Ref | ParamMode::Out) => Some(OwnershipCap::Mut),
                Some(ParamMode::In) => Some(OwnershipCap::Val),
                _ => None,
            };
        }
        let is_secret = meta.is_some_and(|m| m.is_secret);

        if let Some(ref err_ref) = ty_ref.error_ty {
            let mut ok_ref = ty_ref.clone();
            ok_ref.error_ty = None;
            let ok_qly = self.resolve_type_ref(&ok_ref, explicit_meta, None, generics);
            let err_qly = self.resolve_type_ref(err_ref, None, None, generics);
            let cap_out = ok_qly.cap;
            let sec_out = ok_qly.is_secret;
            return BckQualTy {
                ty: BckTy::Result {
                    ok: Box::new(ok_qly),
                    err: Box::new(err_qly.ty),
                },
                cap: cap_out,
                is_secret: sec_out,
            };
        }

        // Gather raw type arguments from `meta.type_args` or `ty_ref.unit`.
        let mut raw_args: Vec<String> = if let Some(m) = meta {
            if !m.type_args.is_empty() {
                m.type_args.clone()
            } else if let Some(ref u) = ty_ref.unit {
                split_top_level_commas(u)
            } else {
                Vec::new()
            }
        } else if let Some(ref u) = ty_ref.unit {
            split_top_level_commas(u)
        } else {
            Vec::new()
        };

        let at_tag = meta
            .and_then(|m| m.state_tag.as_deref().or(m.brand.as_deref()))
            .map(normalize_brand_or_ident);

        self.resolve_raw_type_components(
            &ty_ref.name,
            at_tag,
            &mut raw_args,
            cap,
            is_secret,
            ty_ref.optional,
            span,
            generics,
        )
    }

    fn parse_bck_type_str(&mut self, raw: &str, span: Span, generics: &ScopeGenerics) -> BckQualTy {
        let mut s = raw.trim();
        if let Some((ok_part, err_part)) = split_top_level_bang(s) {
            let ok_q = self.parse_bck_type_str(ok_part, span, generics);
            let err_q = self.parse_bck_type_str(err_part, span, generics);
            let cap_out = ok_q.cap;
            let sec_out = ok_q.is_secret;
            return BckQualTy {
                ty: BckTy::Result {
                    ok: Box::new(ok_q),
                    err: Box::new(err_q.ty),
                },
                cap: cap_out,
                is_secret: sec_out,
            };
        }

        let mut cap = None;
        let mut is_secret = false;
        loop {
            if let Some(rest) = strip_kw_prefix(s, "iso") {
                cap = Some(OwnershipCap::Iso);
                s = rest;
            } else if let Some(rest) = strip_kw_prefix(s, "mut") {
                cap = Some(OwnershipCap::Mut);
                s = rest;
            } else if let Some(rest) = strip_kw_prefix(s, "val") {
                cap = Some(OwnershipCap::Val);
                s = rest;
            } else if let Some(rest) = strip_kw_prefix(s, "secret") {
                is_secret = true;
                s = rest;
            } else {
                break;
            }
        }

        let mut optional = false;
        if let Some(stripped) = s.strip_suffix('?') {
            optional = true;
            s = stripped.trim();
        }

        // Check trailing `@Brand` after `]` (e.g. `topology[TaskNode] @G`).
        let mut outer_at: Option<String> = None;
        if let Some(rb_idx) = s.rfind(']') {
            let tail = s[rb_idx + 1..].trim();
            if let Some(tag) = tail.strip_prefix('@') {
                outer_at = Some(tag.trim().to_string());
                s = s[..=rb_idx].trim();
            }
        }

        let mut raw_args = Vec::new();
        let mut base = s.to_string();
        if let Some(lb_idx) = find_top_level_char(s, '[') {
            if s.ends_with(']') && lb_idx < s.len() - 1 {
                base = s[..lb_idx].trim().to_string();
                let inside = &s[lb_idx + 1..s.len() - 1];
                raw_args = split_top_level_commas(inside);
            }
        }

        if let Some((lhs, rhs)) = base.split_once('@') {
            let lhs_owned = lhs.trim().to_string();
            if outer_at.is_none() {
                outer_at = Some(rhs.trim().to_string());
            }
            base = lhs_owned;
        }

        self.resolve_raw_type_components(
            &base,
            outer_at,
            &mut raw_args,
            cap,
            is_secret,
            optional,
            span,
            generics,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_raw_type_components(
        &mut self,
        raw_name: &str,
        mut at_tag: Option<String>,
        raw_args: &mut Vec<String>,
        mut cap: Option<OwnershipCap>,
        mut is_secret: bool,
        mut optional: bool,
        span: Span,
        generics: &ScopeGenerics,
    ) -> BckQualTy {
        let mut base = raw_name.trim();
        // If `raw_name` itself carries qualifiers/brackets/suffixes, unpack them seamlessly.
        loop {
            if let Some(rest) = strip_kw_prefix(base, "iso") {
                if cap.is_none() {
                    cap = Some(OwnershipCap::Iso);
                }
                base = rest;
            } else if let Some(rest) = strip_kw_prefix(base, "mut") {
                if cap.is_none() {
                    cap = Some(OwnershipCap::Mut);
                }
                base = rest;
            } else if let Some(rest) = strip_kw_prefix(base, "val") {
                if cap.is_none() {
                    cap = Some(OwnershipCap::Val);
                }
                base = rest;
            } else if let Some(rest) = strip_kw_prefix(base, "secret") {
                is_secret = true;
                base = rest;
            } else {
                break;
            }
        }
        if let Some(stripped) = base.strip_suffix('?') {
            optional = true;
            base = stripped.trim();
        }
        let mut base_owned = base.to_string();
        if let Some(rb_idx) = base_owned.rfind(']') {
            let tail = base_owned[rb_idx + 1..].trim();
            if let Some(tag) = tail.strip_prefix('@') {
                if at_tag.is_none() {
                    at_tag = Some(tag.trim().to_string());
                }
                base_owned = base_owned[..=rb_idx].trim().to_string();
            }
        }
        if let Some(lb_idx) = find_top_level_char(&base_owned, '[') {
            if base_owned.ends_with(']') {
                let inside = &base_owned[lb_idx + 1..base_owned.len() - 1];
                if raw_args.is_empty() {
                    *raw_args = split_top_level_commas(inside);
                }
                base_owned = base_owned[..lb_idx].trim().to_string();
            }
        }
        if let Some((lhs, rhs)) = base_owned.split_once('@') {
            if at_tag.is_none() {
                at_tag = Some(rhs.trim().to_string());
            }
            base_owned = lhs.trim().to_string();
        }

        // Expand `type` aliases BEFORE `resolve_core_named_ty` so `secret`, `iso`, and `mut`
        // declared on the alias target (`type SecretWord := secret usize`,
        // `type UniqueTok := iso Tok@Live`, `type MutWord := mut usize`) are preserved (`VA-C1`).
        if let Some(aliased) = self.resolve_type_alias(&base_owned, generics, span) {
            if cap == Some(OwnershipCap::Val) && aliased.cap == Some(OwnershipCap::Iso) {
                self.diags.error(
                    "DK-E315",
                    "affine",
                    format!(
                        "cannot weaken affine `iso` type alias `{base_owned}` to `val` capability"
                    ),
                    span,
                );
            }
            let merged_cap = cap.or(aliased.cap);
            let merged_secret = is_secret || aliased.is_secret;
            let mut merged_ty = aliased.ty;
            if let Some(tag) = at_tag {
                match &mut merged_ty {
                    BckTy::Schema {
                        name, brand, state, ..
                    } => {
                        if generics.brands.contains(&tag) {
                            *brand = Some(tag);
                        } else if self.state_to_set.contains_key(&tag) {
                            *state = Some(tag);
                        } else {
                            self.diags.error(
                                "DK-E317",
                                "typestate",
                                format!("unknown typestate `@{tag}` on schema `{name}`"),
                                span,
                            );
                        }
                    }
                    BckTy::Topology { brand, .. } | BckTy::Link { brand, .. } => {
                        *brand = Some(tag);
                    }
                    _ => {}
                }
            }
            let out_ty = if optional && !matches!(merged_ty, BckTy::Unknown) {
                BckTy::Optional(Box::new(BckQualTy {
                    ty: merged_ty,
                    cap: merged_cap.filter(|c| *c != OwnershipCap::Mut),
                    is_secret: merged_secret,
                }))
            } else {
                merged_ty
            };
            return BckQualTy {
                ty: out_ty,
                cap: merged_cap,
                is_secret: merged_secret,
            };
        }

        let base_ty = self.resolve_core_named_ty(&base_owned, at_tag, raw_args, span, generics);
        let ty = if optional && !matches!(base_ty, BckTy::Unknown) {
            BckTy::Optional(Box::new(BckQualTy {
                ty: base_ty,
                cap: cap.filter(|c| *c != OwnershipCap::Mut),
                is_secret,
            }))
        } else {
            base_ty
        };
        BckQualTy { ty, cap, is_secret }
    }

    fn resolve_core_named_ty(
        &mut self,
        name: &str,
        at_tag: Option<String>,
        raw_args: &[String],
        span: Span,
        generics: &ScopeGenerics,
    ) -> BckTy {
        if name == "<unknown>" || name.is_empty() {
            return BckTy::Unknown;
        }
        let mapped_dk_prim = if self.allow_classic_dk_types {
            match name {
                "int" => Some("i32"),
                "uint" => Some("u32"),
                "long" => Some("i64"),
                "ulong" => Some("u64"),
                "short" => Some("i16"),
                "ushort" => Some("u16"),
                "sbyte" => Some("i8"),
                "float" => Some("f32"),
                "double" => Some("f64"),
                "string" => Some("Str"),
                _ => None,
            }
        } else {
            None
        };
        let name = mapped_dk_prim.unwrap_or(name);

        if let Some(kind) = IntKind::from_name(name) {
            if let Some(tag) = at_tag {
                self.diags.error(
                    "DK-E317",
                    "typestate",
                    format!("primitive integer type `{name}` cannot carry state `@{tag}`"),
                    span,
                );
            }
            let unit = if raw_args.is_empty() {
                BckUnitDim::dimensionless()
            } else if raw_args.len() == 1 {
                match parse_unit_dim(&raw_args[0], &self.declared_units) {
                    Ok(dim) => dim,
                    Err(()) => {
                        self.diags.error(
                            "DK-E312",
                            "unit",
                            format!(
                                "invalid physical unit expression `[{}]` on `{name}`",
                                raw_args[0]
                            ),
                            span,
                        );
                        BckUnitDim::dimensionless()
                    }
                }
            } else {
                self.diags.error(
                    "DK-E312",
                    "unit",
                    format!("integer type `{name}` accepts at most one unit dimension"),
                    span,
                );
                BckUnitDim::dimensionless()
            };
            return BckTy::Int { kind, unit };
        }

        if matches!(name, "f32" | "f64") {
            let bits = if name == "f32" { 32 } else { 64 };
            if let Some(tag) = at_tag {
                self.diags.error(
                    "DK-E317",
                    "typestate",
                    format!("primitive float type `{name}` cannot carry state `@{tag}`"),
                    span,
                );
            }
            let unit = if raw_args.is_empty() {
                BckUnitDim::dimensionless()
            } else if raw_args.len() == 1 {
                match parse_unit_dim(&raw_args[0], &self.declared_units) {
                    Ok(dim) => dim,
                    Err(()) => {
                        self.diags.error(
                            "DK-E312",
                            "unit",
                            format!(
                                "invalid physical unit expression `[{}]` on `{name}`",
                                raw_args[0]
                            ),
                            span,
                        );
                        BckUnitDim::dimensionless()
                    }
                }
            } else {
                self.diags.error(
                    "DK-E312",
                    "unit",
                    format!("float type `{name}` accepts at most one unit dimension"),
                    span,
                );
                BckUnitDim::dimensionless()
            };
            return BckTy::Float { bits, unit };
        }

        // Non-numeric types must NEVER contain top-level unit algebra `*` or `/` (`Slice[u8 / m]` -> DK-E312).
        for arg in raw_args {
            if has_top_level_unit_op(arg) {
                self.diags.error(
                    "DK-E312",
                    "unit",
                    format!(
                        "unit expression `{arg}` is only permitted on numeric primitive types, not `{name}`"
                    ),
                    span,
                );
                return BckTy::Unknown;
            }
        }

        match name {
            "unit" | "void" => BckTy::Unit,
            "bool" => BckTy::Bool,
            "Text" | "Str" | "str" => BckTy::Str,
            "ReadFile" => BckTy::ReadFile,
            "WriteDir" => BckTy::WriteDir,
            "Lines" => BckTy::Lines,
            "IoErr" | "Stale" => {
                if self.variants.contains_key(name) {
                    BckTy::Variant {
                        name: name.to_string(),
                        type_args: Vec::new(),
                    }
                } else {
                    BckTy::BuiltinErr(name.to_string())
                }
            }
            "Option" => {
                if raw_args.len() != 1 {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "`Option[T]` expects 1 type argument, found {}",
                            raw_args.len()
                        ),
                        span,
                    );
                    return BckTy::Optional(Box::new(BckQualTy::plain(BckTy::Unknown)));
                }
                let elem = self.parse_bck_type_str(&raw_args[0], span, generics);
                if elem.cap == Some(OwnershipCap::Mut) {
                    self.diags.error(
                        "DK-E311",
                        "escape",
                        "second-class `mut` borrow cannot be stored inside `Option[...]`",
                        span,
                    );
                }
                BckTy::Optional(Box::new(elem))
            }
            "Slice" | "Span" | "ReadOnlySpan" => {
                if raw_args.len() != 1 {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "`Slice[T]` expects 1 type argument, found {}",
                            raw_args.len()
                        ),
                        span,
                    );
                    return BckTy::Slice(Box::new(BckQualTy::plain(BckTy::Unknown)));
                }
                let elem = self.parse_bck_type_str(&raw_args[0], span, generics);
                if elem.cap == Some(OwnershipCap::Mut) {
                    self.diags.error(
                        "DK-E311",
                        "escape",
                        "second-class `mut` borrow cannot be stored inside `Slice[...]`",
                        span,
                    );
                }
                BckTy::Slice(Box::new(elem))
            }
            "Columnar" => {
                if raw_args.is_empty() || raw_args.len() > 2 {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "`Columnar[T]` / `Columnar[T, N]` expects 1 or 2 arguments, found {}",
                            raw_args.len()
                        ),
                        span,
                    );
                    return BckTy::Columnar {
                        elem: Box::new(BckQualTy::plain(BckTy::Unknown)),
                        cap: None,
                    };
                }
                let elem = self.parse_bck_type_str(&raw_args[0], span, generics);
                if elem.cap == Some(OwnershipCap::Mut) {
                    self.diags.error(
                        "DK-E311",
                        "escape",
                        "second-class `mut` borrow cannot be stored inside `Columnar[...]`",
                        span,
                    );
                }
                let cap = if raw_args.len() == 2 {
                    let cap_raw = raw_args[1].trim();
                    self.validate_capacity_arg(cap_raw, span, generics);
                    Some(cap_raw.to_string())
                } else {
                    None
                };
                BckTy::Columnar {
                    elem: Box::new(elem),
                    cap,
                }
            }
            "topology" | "Topology" | "SealedPool" => {
                if raw_args.is_empty() || raw_args.len() > 2 {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "`topology[T] @G` expects 1 or 2 arguments, found {}",
                            raw_args.len()
                        ),
                        span,
                    );
                    return BckTy::Unknown;
                }
                let (elem_name, inner_brand) = split_target_and_brand(&raw_args[0]);
                if !self.schemas.contains_key(&elem_name)
                    && !generics.type_params.contains(&elem_name)
                {
                    self.diags.error(
                        "DK-E302",
                        "type",
                        format!("unknown topology node schema `{elem_name}`"),
                        span,
                    );
                }
                let cap = if raw_args.len() == 2 {
                    let (cap_part, cap_brand) = split_target_and_brand(&raw_args[1]);
                    self.validate_capacity_arg(&cap_part, span, generics);
                    let _ = cap_brand;
                    Some(cap_part)
                } else {
                    None
                };
                let brand = at_tag
                    .or(inner_brand)
                    .or_else(|| raw_args.get(1).and_then(|s| split_target_and_brand(s).1));
                BckTy::Topology {
                    elem: elem_name,
                    cap,
                    brand,
                }
            }
            "Link" => {
                if raw_args.len() != 1 {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "`Link[T @G]` expects 1 target argument, found {}",
                            raw_args.len()
                        ),
                        span,
                    );
                    return BckTy::Link {
                        target: "<unknown>".to_string(),
                        brand: at_tag,
                    };
                }
                let (target, arg_brand) = split_target_and_brand(&raw_args[0]);
                if !self.schemas.contains_key(&target) && !generics.type_params.contains(&target) {
                    self.diags.error(
                        "DK-E302",
                        "type",
                        format!("unknown `Link` target schema `{target}`"),
                        span,
                    );
                }
                BckTy::Link {
                    target,
                    brand: at_tag.or(arg_brand),
                }
            }
            "Mmio" => {
                if raw_args.len() != 1 {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "`Mmio[Device]` expects 1 device argument, found {}",
                            raw_args.len()
                        ),
                        span,
                    );
                    return BckTy::Mmio("<unknown>".to_string());
                }
                BckTy::Mmio(raw_args[0].trim().to_string())
            }
            "SpscRing" => {
                if raw_args.len() != 2 {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "`SpscRing[T, N]` expects 2 arguments, found {}",
                            raw_args.len()
                        ),
                        span,
                    );
                    return BckTy::Unknown;
                }
                let elem = self.parse_bck_type_str(&raw_args[0], span, generics);
                if elem.cap == Some(OwnershipCap::Mut) {
                    self.diags.error(
                        "DK-E311",
                        "escape",
                        "second-class `mut` borrow cannot be stored inside `SpscRing[...]`",
                        span,
                    );
                }
                let cap_raw = raw_args[1].trim();
                self.validate_capacity_arg(cap_raw, span, generics);
                BckTy::SpscRing {
                    elem: Box::new(elem),
                    cap: cap_raw.to_string(),
                }
            }
            _ => {
                if self.schemas.contains_key(name) {
                    let mut brand = None;
                    let mut state = None;
                    for arg in raw_args {
                        let trimmed = arg.trim();
                        if let Some(b) = trimmed.strip_prefix('@') {
                            brand = Some(b.trim().to_string());
                        }
                    }
                    if let Some(tag) = at_tag {
                        if generics.brands.contains(&tag) {
                            brand = Some(tag);
                        } else if self.state_to_set.contains_key(&tag) {
                            state = Some(tag);
                        } else {
                            self.diags.error(
                                "DK-E317",
                                "typestate",
                                format!("unknown typestate `@{tag}` on schema `{name}`"),
                                span,
                            );
                        }
                    }
                    return BckTy::Schema {
                        name: name.to_string(),
                        brand,
                        state,
                    };
                }
                if self.variants.contains_key(name) {
                    if let Some(tag) = at_tag {
                        self.diags.error(
                            "DK-E317",
                            "typestate",
                            format!("variant `{name}` cannot carry typestate `@{tag}`"),
                            span,
                        );
                    }
                    let mut targs = Vec::with_capacity(raw_args.len());
                    for a in raw_args {
                        let targ = self.parse_bck_type_str(a, span, generics);
                        if targ.cap == Some(OwnershipCap::Mut) {
                            self.diags.error(
                                "DK-E311",
                                "escape",
                                format!(
                                    "second-class `mut` borrow cannot be stored inside `{name}[...]`"
                                ),
                                span,
                            );
                        }
                        targs.push(targ);
                    }
                    return BckTy::Variant {
                        name: name.to_string(),
                        type_args: targs,
                    };
                }
                if let Some(aliased) = self.resolve_type_alias(name, generics, span) {
                    return aliased.ty;
                }
                if self.state_sets.contains_key(name) {
                    self.diags.error(
                        "DK-E317",
                        "typestate",
                        format!(
                            "`state` set `{name}` is a typestate family, not a standalone value type (attach `@State` to a `schema`)"
                        ),
                        span,
                    );
                    return BckTy::Unknown;
                }
                if generics.type_params.contains(name) {
                    return BckTy::TypeParam(name.to_string());
                }
                if self.allow_classic_dk_types {
                    return BckTy::Unknown;
                }
                self.diags
                    .error("DK-E302", "type", format!("unknown type `{name}`"), span);
                BckTy::Unknown
            }
        }
    }

    fn validate_capacity_arg(&mut self, cap_raw: &str, span: Span, generics: &ScopeGenerics) {
        let clean = cap_raw.replace('_', "");
        if clean.parse::<u64>().is_ok() {
            return;
        }
        if generics.const_params.contains(cap_raw) || generics.type_params.contains(cap_raw) {
            return;
        }
        if let Some(c_qly) = self.const_types.get(cap_raw) {
            if matches!(c_qly.ty, BckTy::Int { .. } | BckTy::IntLit { .. }) {
                return;
            }
        }
        self.diags.error(
            "DK-E303",
            "type",
            format!("capacity argument `{cap_raw}` must be a `usize` integer constant or generic parameter"),
            span,
        );
    }

    fn check_const_initializers(&mut self) {
        if self.module.syntax_style == SyntaxStyle::Classic {
            return;
        }
        let entry_ns = self.default_entry_ns();
        for c in &self.module.consts {
            let Some(expected_qly) = self.const_types.get(&c.name).cloned() else {
                continue;
            };
            let mut ctx = FnCheckCtx::new(
                format!("<const:{}>", c.name),
                entry_ns.clone(),
                expected_qly.clone(),
                None,
                BTreeSet::new(),
                BTreeSet::new(),
                false,
                None,
                0,
                vec![BTreeMap::new()],
                false,
            );
            let val = self.check_expr(&mut ctx, c.init, Some(&expected_qly.ty));
            self.verify_assignable(&expected_qly, &val, self.module.arena.expr_span(c.init));
        }
    }

    fn check_schema_defaults_and_invariants(&mut self) {
        let schema_list: Vec<SchemaInfo> = self.schemas.values().cloned().collect();
        for sc in schema_list {
            if self.module.syntax_style == SyntaxStyle::Classic
                && !self.module.arena.bck_schema_meta.contains_key(&sc.name)
            {
                continue;
            }
            // 1. Default field initializers (`@since(2) tax_code : u16 := 10`).
            for field in &sc.fields {
                if let Some(init_eid) = field.default_init {
                    let mut ctx = FnCheckCtx::new(
                        format!("<schema:{}.{}>", sc.name, field.name),
                        sc.origin_ns.clone(),
                        field.qly.clone(),
                        None,
                        BTreeSet::new(),
                        sc.brand_param.iter().cloned().collect(),
                        false,
                        None,
                        0,
                        vec![BTreeMap::new()],
                        false,
                    );
                    let val = self.check_expr(&mut ctx, init_eid, Some(&field.qly.ty));
                    self.verify_assignable(&field.qly, &val, self.module.arena.expr_span(init_eid));
                }
            }

            // 2. Schema `invariant` predicates (`invariant balance >= 0[aud_cents] ...`).
            if sc.invariants.is_empty() {
                continue;
            }
            let mut field_scope = BTreeMap::new();
            for field in &sc.fields {
                field_scope.insert(
                    field.name.clone(),
                    LocalBinding {
                        qly: field.qly.clone(),
                        origin: SliceOrigin::Param,
                        is_mutable: false,
                        is_param: true,
                        is_affine_iso: false,
                        scope_depth: 0,
                    },
                );
            }
            let bool_qly = BckQualTy {
                ty: BckTy::Bool,
                cap: None,
                is_secret: false,
            };
            for inv in &sc.invariants {
                if let Some(inv_eid) = inv.expr {
                    let mut ctx = FnCheckCtx::new(
                        format!("<invariant:{}>", sc.name),
                        sc.origin_ns.clone(),
                        bool_qly.clone(),
                        None,
                        BTreeSet::new(),
                        sc.brand_param.iter().cloned().collect(),
                        false,
                        None,
                        0,
                        vec![field_scope.clone()],
                        true,
                    );
                    let val = self.check_expr(&mut ctx, inv_eid, Some(&BckTy::Bool));
                    self.verify_assignable(&bool_qly, &val, inv.span);
                }
            }
        }
    }

    fn check_all_functions(&mut self) {
        for func in &self.module.functions {
            let Some(sig) = self.functions.get(&func.name).cloned() else {
                continue;
            };
            if sig.is_bck_fn {
                self.check_one_function(func, &sig);
            } else {
                self.check_classic_dk_fn_bck_boundaries(func, &sig);
            }
        }
    }

    /// Scans Classic `.dk` functions in a mixed `.dk`+`.bck` package to ensure cross-module
    /// `.bck` `schema` opacity (`DK-E333`) cannot be bypassed from `.dk` callers.
    fn check_classic_dk_fn_bck_boundaries(&mut self, func: &FnDecl, sig: &FnSigInfo) {
        let FnBody::Block(ref stmts) = func.body else {
            return;
        };
        let fn_ns = sig.origin_ns.clone();
        let mut var_schemas: BTreeMap<String, String> = BTreeMap::new();
        for p in &func.params {
            if self.schemas.contains_key(&p.ty.name) {
                var_schemas.insert(p.name.clone(), p.ty.name.clone());
            }
        }
        self.scan_classic_stmts_for_opaque_bck_schemas(stmts, fn_ns.as_deref(), &mut var_schemas);
    }

    fn scan_classic_stmts_for_opaque_bck_schemas(
        &mut self,
        stmts: &[StmtId],
        fn_ns: Option<&str>,
        var_schemas: &mut BTreeMap<String, String>,
    ) {
        let arena = &self.module.arena;
        for &sid in stmts {
            match arena.stmt(sid).clone() {
                Stmt::VarDecl { ty, name, init, .. } => {
                    let vname = arena.text.resolve(name).to_string();
                    let inferred =
                        self.scan_classic_expr_for_opaque_bck_schemas(init, fn_ns, var_schemas);
                    if let Some(ref tr) = ty {
                        if self.schemas.contains_key(&tr.name) {
                            var_schemas.insert(vname, tr.name.clone());
                        }
                    } else if let Some(sname) = inferred {
                        var_schemas.insert(vname, sname);
                    }
                }
                Stmt::Assign { target, value, .. } => {
                    let _ =
                        self.scan_classic_expr_for_opaque_bck_schemas(target, fn_ns, var_schemas);
                    let _ =
                        self.scan_classic_expr_for_opaque_bck_schemas(value, fn_ns, var_schemas);
                }
                Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                    let _ = self.scan_classic_expr_for_opaque_bck_schemas(e, fn_ns, var_schemas);
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    let _ = self.scan_classic_expr_for_opaque_bck_schemas(cond, fn_ns, var_schemas);
                    let mut sc1 = var_schemas.clone();
                    self.scan_classic_stmts_for_opaque_bck_schemas(&then_body, fn_ns, &mut sc1);
                    let mut sc2 = var_schemas.clone();
                    self.scan_classic_stmts_for_opaque_bck_schemas(&else_body, fn_ns, &mut sc2);
                }
                Stmt::While { cond, body } => {
                    let _ = self.scan_classic_expr_for_opaque_bck_schemas(cond, fn_ns, var_schemas);
                    let mut sc = var_schemas.clone();
                    self.scan_classic_stmts_for_opaque_bck_schemas(&body, fn_ns, &mut sc);
                }
                Stmt::For {
                    init,
                    cond,
                    step,
                    body,
                } => {
                    let mut sc = var_schemas.clone();
                    if let Some(i) = init {
                        self.scan_classic_stmts_for_opaque_bck_schemas(&[i], fn_ns, &mut sc);
                    }
                    if let Some(c) = cond {
                        let _ = self.scan_classic_expr_for_opaque_bck_schemas(c, fn_ns, &sc);
                    }
                    if let Some(s) = step {
                        self.scan_classic_stmts_for_opaque_bck_schemas(&[s], fn_ns, &mut sc);
                    }
                    self.scan_classic_stmts_for_opaque_bck_schemas(&body, fn_ns, &mut sc);
                }
                Stmt::ForRange {
                    start, end, body, ..
                } => {
                    let _ =
                        self.scan_classic_expr_for_opaque_bck_schemas(start, fn_ns, var_schemas);
                    let _ = self.scan_classic_expr_for_opaque_bck_schemas(end, fn_ns, var_schemas);
                    let mut sc = var_schemas.clone();
                    self.scan_classic_stmts_for_opaque_bck_schemas(&body, fn_ns, &mut sc);
                }
                Stmt::Foreach {
                    region_expr, body, ..
                }
                | Stmt::Snapshot {
                    region_expr, body, ..
                } => {
                    let _ = self.scan_classic_expr_for_opaque_bck_schemas(
                        region_expr,
                        fn_ns,
                        var_schemas,
                    );
                    let mut sc = var_schemas.clone();
                    self.scan_classic_stmts_for_opaque_bck_schemas(&body, fn_ns, &mut sc);
                }
                Stmt::Switch { scrutinee, arms } => {
                    let _ = self.scan_classic_expr_for_opaque_bck_schemas(
                        scrutinee,
                        fn_ns,
                        var_schemas,
                    );
                    for arm in arms {
                        let mut sc = var_schemas.clone();
                        self.scan_classic_stmts_for_opaque_bck_schemas(&arm.body, fn_ns, &mut sc);
                    }
                }
                Stmt::GhostBlock(body) | Stmt::Defer { body } | Stmt::Parallel(body) => {
                    let mut sc = var_schemas.clone();
                    self.scan_classic_stmts_for_opaque_bck_schemas(&body, fn_ns, &mut sc);
                }
                Stmt::With {
                    init,
                    body,
                    else_body,
                    ..
                } => {
                    let _ = self.scan_classic_expr_for_opaque_bck_schemas(init, fn_ns, var_schemas);
                    let mut sc1 = var_schemas.clone();
                    self.scan_classic_stmts_for_opaque_bck_schemas(&body, fn_ns, &mut sc1);
                    let mut sc2 = var_schemas.clone();
                    self.scan_classic_stmts_for_opaque_bck_schemas(&else_body, fn_ns, &mut sc2);
                }
                Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
            }
        }
    }

    fn scan_classic_expr_for_opaque_bck_schemas(
        &mut self,
        eid: ExprId,
        fn_ns: Option<&str>,
        var_schemas: &BTreeMap<String, String>,
    ) -> Option<String> {
        let arena = &self.module.arena;
        let span = arena.expr_span(eid);
        match arena.expr(eid).clone() {
            Expr::Ident(sym) => var_schemas.get(arena.text.resolve(sym)).cloned(),
            Expr::Grouped(i) | Expr::Ref(i) | Expr::Move(i) | Expr::Try(i) => {
                self.scan_classic_expr_for_opaque_bck_schemas(i, fn_ns, var_schemas)
            }
            Expr::StructLit {
                ty_name, fields, ..
            } => {
                for (_, fe) in fields {
                    let _ = self.scan_classic_expr_for_opaque_bck_schemas(fe, fn_ns, var_schemas);
                }
                if let Some(tsym) = ty_name {
                    let sname = arena.text.resolve(tsym).to_string();
                    if let Some(sinfo) = self.schemas.get(&sname) {
                        if self.is_schema_opaque_in_ns(sinfo, fn_ns) {
                            self.diags.error(
                                "DK-E333",
                                "visibility",
                                format!(
                                    "cannot directly construct external opaque `.bck` schema `{sname}` outside its defining module"
                                ),
                                span,
                            );
                        }
                        return Some(sname);
                    }
                }
                None
            }
            Expr::Field { base, field } | Expr::OptionalField { base, field } => {
                let fname = arena.text.resolve(field).to_string();
                if let Some(sname) =
                    self.scan_classic_expr_for_opaque_bck_schemas(base, fn_ns, var_schemas)
                {
                    if let Some(sinfo) = self.schemas.get(&sname).cloned() {
                        if self.is_schema_opaque_in_ns(&sinfo, fn_ns) {
                            self.diags.error(
                                "DK-E333",
                                "visibility",
                                format!(
                                    "field `{fname}` of external `.bck` schema `{sname}` is opaque; project through an exported `pick` schema"
                                ),
                                span,
                            );
                        } else if let Some(&fidx) = sinfo.field_map.get(&fname) {
                            if let BckTy::Schema { name: sub, .. } = &sinfo.fields[fidx].qly.ty {
                                return Some(sub.clone());
                            }
                        } else if let Some(ref pbase) = sinfo.pick_base {
                            if self
                                .schemas
                                .get(pbase)
                                .is_some_and(|b| b.field_map.contains_key(&fname))
                            {
                                self.diags.error(
                                    "DK-E333",
                                    "visibility",
                                    format!(
                                        "field `{fname}` of `{pbase}` is opaque on `pick` projection `{sname}`"
                                    ),
                                    span,
                                );
                            }
                        }
                    }
                }
                None
            }
            Expr::Call { callee, args } => {
                for a in args {
                    let _ = self.scan_classic_expr_for_opaque_bck_schemas(a, fn_ns, var_schemas);
                }
                if let Expr::Ident(csym) = *arena.expr(callee) {
                    let cname = arena.text.resolve(csym);
                    if let Some(sinfo) = self.schemas.get(cname) {
                        if self.is_schema_opaque_in_ns(sinfo, fn_ns) {
                            self.diags.error(
                                "DK-E333",
                                "visibility",
                                format!(
                                    "cannot directly construct external opaque `.bck` schema `{cname}` outside its defining module"
                                ),
                                span,
                            );
                        }
                        return Some(cname.to_string());
                    }
                    if let Some(fsig) = self.functions.get(cname) {
                        if let BckTy::Schema { ref name, .. } = fsig.ret_ok.ty {
                            return Some(name.clone());
                        }
                    }
                } else {
                    let _ =
                        self.scan_classic_expr_for_opaque_bck_schemas(callee, fn_ns, var_schemas);
                }
                None
            }
            Expr::Binary { lhs, rhs, .. } => {
                let _ = self.scan_classic_expr_for_opaque_bck_schemas(lhs, fn_ns, var_schemas);
                let _ = self.scan_classic_expr_for_opaque_bck_schemas(rhs, fn_ns, var_schemas);
                None
            }
            Expr::Unary { rhs, .. }
            | Expr::NumericConversion { receiver: rhs, .. }
            | Expr::ErrVal(rhs)
            | Expr::OkVal(Some(rhs))
            | Expr::IsPattern { scrutinee: rhs, .. } => {
                let _ = self.scan_classic_expr_for_opaque_bck_schemas(rhs, fn_ns, var_schemas);
                None
            }
            Expr::BitIndex { base, bit } => {
                let _ = self.scan_classic_expr_for_opaque_bck_schemas(base, fn_ns, var_schemas);
                let _ = self.scan_classic_expr_for_opaque_bck_schemas(bit, fn_ns, var_schemas);
                None
            }
            Expr::BitSlice { base, hi, lo } => {
                let _ = self.scan_classic_expr_for_opaque_bck_schemas(base, fn_ns, var_schemas);
                let _ = self.scan_classic_expr_for_opaque_bck_schemas(hi, fn_ns, var_schemas);
                let _ = self.scan_classic_expr_for_opaque_bck_schemas(lo, fn_ns, var_schemas);
                None
            }
            _ => None,
        }
    }

    fn check_one_function(&mut self, func: &FnDecl, sig: &FnSigInfo) {
        let diag_count_before = self.diags.len();

        // Check parameter default initializers (`@min_bytes : usize := 4096`).
        for p in &sig.params {
            if let Some(def_eid) = p.default_init {
                let mut def_ctx = FnCheckCtx::new(
                    sig.name.clone(),
                    sig.origin_ns.clone(),
                    p.qly.clone(),
                    None,
                    BTreeSet::new(),
                    sig.brands.clone(),
                    sig.is_isr,
                    sig.max_scratch,
                    0,
                    vec![BTreeMap::new()],
                    false,
                );
                let val = self.check_expr(&mut def_ctx, def_eid, Some(&p.qly.ty));
                self.verify_assignable(&p.qly, &val, self.module.arena.expr_span(def_eid));
            }
        }

        let mut param_scope = BTreeMap::new();
        let mut param_stack_bytes = 16u64; // return address + frame pointer
        for p in &sig.params {
            let is_mutable = matches!(p.qly.cap, Some(OwnershipCap::Mut | OwnershipCap::Iso));
            let is_affine_iso = p.qly.cap == Some(OwnershipCap::Iso);
            let origin = if self.type_carries_slice(&p.qly.ty) {
                SliceOrigin::Param
            } else {
                SliceOrigin::None
            };
            param_stack_bytes =
                param_stack_bytes.saturating_add(self.estimate_param_stack_bytes(&p.qly));
            param_scope.insert(
                p.name.clone(),
                LocalBinding {
                    qly: p.qly.clone(),
                    origin,
                    is_mutable,
                    is_param: true,
                    is_affine_iso,
                    scope_depth: 0,
                },
            );
        }

        let bool_qly = BckQualTy {
            ty: BckTy::Bool,
            cap: None,
            is_secret: false,
        };

        // Check `require` and `ensure` contracts without consuming `iso` parameters for the body.
        for clause in &func.contracts {
            let Some(ceid) = clause.expr else {
                continue;
            };
            let mut contract_scope = param_scope.clone();
            for b in contract_scope.values_mut() {
                b.is_affine_iso = false;
            }
            if clause.kind == ContractKind::Ensures {
                contract_scope.insert(
                    "result".to_string(),
                    LocalBinding {
                        qly: sig.ret_ok.clone(),
                        origin: SliceOrigin::Param,
                        is_mutable: false,
                        is_param: true,
                        is_affine_iso: false,
                        scope_depth: 0,
                    },
                );
            }
            let mut c_ctx = FnCheckCtx::new(
                sig.name.clone(),
                sig.origin_ns.clone(),
                bool_qly.clone(),
                None,
                sig.using_caps.clone(),
                sig.brands.clone(),
                sig.is_isr,
                sig.max_scratch,
                0,
                vec![contract_scope],
                true,
            );
            let expected_contract_ty = if clause.kind == ContractKind::Decreases {
                None
            } else {
                Some(&BckTy::Bool)
            };
            let val = self.check_expr(&mut c_ctx, ceid, expected_contract_ty);
            if clause.kind != ContractKind::Decreases {
                if val.is_secret {
                    self.diags.error(
                        "DK-E920",
                        "secret",
                        "contract predicate cannot depend on `secret` data",
                        clause.span,
                    );
                }
                self.verify_assignable(&bool_qly, &val, clause.span);
            }
        }

        let FnBody::Block(ref stmts) = func.body else {
            self.fn_frame_bytes
                .insert(sig.name.clone(), param_stack_bytes);
            return;
        };

        let mut ctx = FnCheckCtx::new(
            sig.name.clone(),
            sig.origin_ns.clone(),
            sig.ret_ok.clone(),
            sig.ret_err.clone(),
            sig.using_caps.clone(),
            sig.brands.clone(),
            sig.is_isr,
            sig.max_scratch,
            param_stack_bytes,
            vec![param_scope, BTreeMap::new()],
            false,
        );

        let diverged = self.check_stmt_list(&mut ctx, stmts);

        if let Some(budget) = ctx.max_scratch {
            if ctx.used_scratch_bytes > budget {
                self.diags.error(
                    "DK-E341",
                    "budget",
                    format!(
                        "function `{}` uses {} B of scratch storage, exceeding `@max_scratch {}`",
                        sig.name, ctx.used_scratch_bytes, budget
                    ),
                    sig.span,
                );
            }
        }

        if !diverged
            && !matches!(sig.ret_ok.ty, BckTy::Unit | BckTy::Unknown)
            && self.diags.len() == diag_count_before
        {
            self.diags.error(
                "DK-E303",
                "return",
                format!(
                    "function `{}` must return a value of type `{}` on every execution path",
                    sig.name,
                    sig.ret_ok.display_bck()
                ),
                sig.span,
            );
        }

        if ctx.has_growable_alloc {
            self.fn_growable_allocs.insert(sig.name.clone());
        }
        self.fn_frame_bytes
            .insert(sig.name.clone(), ctx.local_stack_bytes);
        self.fn_callees.insert(sig.name.clone(), ctx.called_fns);
    }

    /// Propagates growable allocations (`columnar_new` / uncapacitated `Columnar[T]`)
    /// transitively across `fn_callees` so `@isr` handlers calling allocating helpers
    /// fail closed with `DK-E339` (`VA-C6a`).
    fn check_transitive_isr_allocs(&mut self) {
        let mut transitive_alloc = self.fn_growable_allocs.clone();
        loop {
            let mut changed = false;
            for (caller, callees) in &self.fn_callees {
                if !transitive_alloc.contains(caller)
                    && callees.iter().any(|c| transitive_alloc.contains(c))
                {
                    transitive_alloc.insert(caller.clone());
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        let isr_sigs: Vec<(String, Span)> = self
            .functions
            .values()
            .filter(|f| f.is_isr)
            .map(|f| (f.name.clone(), f.span))
            .collect();

        for (isr_name, span) in isr_sigs {
            // Direct growable allocations inside `@isr` already emitted `DK-E339` at the site;
            // emit `DK-E339` here whenever an `@isr` reaches one indirectly via a helper call.
            if !self.fn_growable_allocs.contains(&isr_name) && transitive_alloc.contains(&isr_name)
            {
                self.diags.error(
                    "DK-E339",
                    "isr",
                    format!(
                        "`@isr` handler `{isr_name}` transitively calls a helper that performs growable allocation"
                    ),
                    span,
                );
            }
        }
    }

    fn check_isr_stack_budgets(&mut self) {
        let isr_fns: Vec<(String, u64, Span)> = self
            .functions
            .values()
            .filter_map(|f| {
                if f.is_isr {
                    f.isr_max_stack.map(|b| (f.name.clone(), b, f.span))
                } else {
                    None
                }
            })
            .collect();

        for (isr_name, max_stack, span) in isr_fns {
            let mut visiting = BTreeSet::new();
            match self.compute_call_tree_stack(&isr_name, &mut visiting) {
                Some(peak_bytes) if peak_bytes > max_stack => {
                    self.diags.error(
                        "DK-E340",
                        "isr",
                        format!(
                            "`@isr` handler `{isr_name}` requires {peak_bytes} B of stack, exceeding `@max_stack {max_stack}`"
                        ),
                        span,
                    );
                }
                None => {
                    self.diags.error(
                        "DK-E340",
                        "isr",
                        format!(
                            "`@isr` handler `{isr_name}` contains a recursive call cycle with unbounded stack usage"
                        ),
                        span,
                    );
                }
                Some(_) => {}
            }
        }
    }

    fn compute_call_tree_stack(
        &self,
        fn_name: &str,
        visiting: &mut BTreeSet<String>,
    ) -> Option<u64> {
        if !visiting.insert(fn_name.to_string()) {
            return None;
        }
        let own = self.fn_frame_bytes.get(fn_name).copied().unwrap_or(16);
        let mut max_child = 0u64;
        if let Some(callees) = self.fn_callees.get(fn_name) {
            for callee in callees {
                if self.functions.contains_key(callee) {
                    let child = self.compute_call_tree_stack(callee, visiting)?;
                    max_child = max_child.max(child);
                } else {
                    max_child = max_child.max(16);
                }
            }
        }
        visiting.remove(fn_name);
        Some(own.saturating_add(max_child))
    }

    fn check_verify_blocks(&mut self) {
        let mod_caps: BTreeSet<String> = self
            .module
            .arena
            .bck_fn_meta
            .get("__module__")
            .map(|m| m.using_caps.iter().map(|s| s.trim().to_string()).collect())
            .unwrap_or_default();
        let unit_qly = BckQualTy {
            ty: BckTy::Unit,
            cap: None,
            is_secret: false,
        };
        let entry_ns = self.default_entry_ns();

        for ver in &self.module.verifies {
            let mut ctx = FnCheckCtx::new(
                format!("verify:{}", ver.name),
                entry_ns.clone(),
                unit_qly.clone(),
                None,
                mod_caps.clone(),
                BTreeSet::new(),
                false,
                None,
                16,
                vec![BTreeMap::new()],
                false,
            );
            let _ = self.check_stmt_list(&mut ctx, &ver.body);
        }
    }

    fn check_top_stmts(&mut self) {
        if self.module.top_stmts.is_empty() {
            return;
        }
        let mod_caps: BTreeSet<String> = self
            .module
            .arena
            .bck_fn_meta
            .get("__module__")
            .map(|m| m.using_caps.iter().map(|s| s.trim().to_string()).collect())
            .unwrap_or_default();
        let unit_qly = BckQualTy {
            ty: BckTy::Unit,
            cap: None,
            is_secret: false,
        };
        let entry_ns = self.default_entry_ns();
        let mut ctx = FnCheckCtx::new(
            "<top>".to_string(),
            entry_ns,
            unit_qly,
            None,
            mod_caps,
            BTreeSet::new(),
            false,
            None,
            16,
            vec![BTreeMap::new()],
            false,
        );
        let _ = self.check_stmt_list(&mut ctx, &self.module.top_stmts);
    }

    /// Typechecks a block statement list; returns `true` iff control flow diverges (`return`/`fail`/`break`/`continue`/`panic`).
    fn check_stmt_list(&mut self, ctx: &mut FnCheckCtx, stmts: &[StmtId]) -> bool {
        let mut diverged = false;
        for &sid in stmts {
            if self.check_stmt(ctx, sid) {
                diverged = true;
            }
        }
        diverged
    }

    fn check_stmt(&mut self, ctx: &mut FnCheckCtx, sid: StmtId) -> bool {
        let arena = &self.module.arena;
        let span = arena.stmt_span(sid);

        if let Some(&(handled_eid, ref _handler_name)) = arena.handle_stmts.get(&sid) {
            let _ = self.check_expr(ctx, handled_eid, None);
            if let Stmt::GhostBlock(ref body) | Stmt::Defer { ref body } = arena.stmt(sid) {
                ctx.push_scope(BTreeMap::new());
                let _ = self.check_stmt_list(ctx, body);
                ctx.pop_scope();
                return false;
            }
        }

        match arena.stmt(sid).clone() {
            Stmt::VarDecl { ty, name, init, .. } => {
                let var_name = arena.text.resolve(name).to_string();
                let local_meta = arena.bck_local_meta.get(&sid);
                let generics = ScopeGenerics {
                    type_params: BTreeSet::new(),
                    const_params: BTreeSet::new(),
                    brands: ctx.all_known_brands(),
                };
                let declared_qly = ty.as_ref().map(|tr| {
                    let q = self.resolve_type_ref(tr, local_meta, None, &generics);
                    ctx.remap_local_brands_in_qual(q)
                });
                if let Some(ref decl) = declared_qly {
                    if decl.cap == Some(OwnershipCap::Mut) {
                        self.diags.error(
                            "DK-E311",
                            "escape",
                            format!(
                                "second-class `mut` borrow cannot be stored in local binding `{var_name}`; use `var` for mutable local storage"
                            ),
                            span,
                        );
                    }
                }
                let init_val = self.check_expr(ctx, init, declared_qly.as_ref().map(|q| &q.ty));

                // Consume `init` if it is an `iso` or non-copy owned binding (or requested as `iso`).
                if declared_qly
                    .as_ref()
                    .is_some_and(|d| d.cap == Some(OwnershipCap::Iso))
                {
                    self.consume_for_iso(ctx, init, span);
                } else {
                    self.consume_if_affine(ctx, init);
                }

                if var_name != "_" && ctx.is_in_scope(&var_name) {
                    self.diags.error(
                        "DK-E157",
                        "name",
                        format!(
                            "local binding `{var_name}` shadows an outer local or parameter in `{}`",
                            ctx.fn_name
                        ),
                        span,
                    );
                }

                let is_explicit_mut = arena.explicit_mut_locals.contains(&sid);

                let mut final_qly =
                    if let Some(ref decl) = declared_qly {
                        // Reject weakening an `iso` value into `val` (`VA-C5`).
                        if init_val.cap == Some(OwnershipCap::Iso)
                            && decl.cap == Some(OwnershipCap::Val)
                        {
                            self.diags.error(
                                "DK-E315",
                                "affine",
                                format!(
                                "cannot strip affine `iso` ownership from `{var_name}` into `val`"
                            ),
                                span,
                            );
                        }
                        let mut adjusted_decl = decl.clone();
                        self.verify_assignable(&adjusted_decl, &init_val, arena.expr_span(init));
                        // Carry `iso` forward when annotation omitted explicit `cap` (`let stripped : Handle@Live := h`).
                        if adjusted_decl.cap.is_none()
                            && (init_val.cap == Some(OwnershipCap::Iso)
                                || self.is_type_affine_or_non_copy(&adjusted_decl.ty))
                        {
                            adjusted_decl.cap = Some(OwnershipCap::Iso);
                        }
                        adjusted_decl
                    } else {
                        let inferred_cap = local_meta.and_then(|m| m.cap).or(init_val.cap).or(
                            if is_explicit_mut {
                                None
                            } else if self.is_type_affine_or_non_copy(&init_val.ty) {
                                Some(OwnershipCap::Iso)
                            } else {
                                None
                            },
                        );
                        let materialized_ty = init_val.ty.materialize_default();
                        let inferred_secret =
                            local_meta.is_some_and(|m| m.is_secret) || init_val.is_secret;
                        BckQualTy {
                            ty: materialized_ty,
                            cap: inferred_cap,
                            is_secret: inferred_secret,
                        }
                    };

                let cur_depth = ctx.scopes.len();

                // Assign a unique scope-qualified skolem brand whenever a local `topology` pool
                // is created (`VA-C3`: two local `@L` pools in separate scopes or the same scope
                // never share a brand, and inner-scope pool links cannot escape to outer `var`s).
                if let BckTy::Topology {
                    elem,
                    cap: tcap,
                    ref brand,
                } = final_qly.ty.clone()
                {
                    let is_sig_brand_rebind =
                        brand.as_ref().is_some_and(|b| ctx.sig_brands.contains(b))
                            && init_val.local_owner_depth.is_none();
                    if !is_sig_brand_rebind {
                        let id = self.next_local_brand_id;
                        self.next_local_brand_id += 1;
                        let raw_label = brand.as_deref().unwrap_or("anon");
                        let skolem = format!("__local_{}_{raw_label}_{id}", ctx.fn_name);
                        ctx.local_brands.insert(skolem.clone(), cur_depth);
                        if let Some(raw_b) = brand {
                            // Retrieve original user brand label before any outer alias remap.
                            let user_label = ty
                                .as_ref()
                                .and_then(|tr| {
                                    local_meta
                                        .or_else(|| {
                                            arena
                                                .bck_type_meta_by_span
                                                .get(&(tr.span.start, tr.span.end))
                                        })
                                        .and_then(|m| m.brand.as_deref().or(m.state_tag.as_deref()))
                                        .map(normalize_brand_or_ident)
                                })
                                .unwrap_or_else(|| raw_b.clone());
                            if let Some(top_aliases) = ctx.brand_alias_scopes.last_mut() {
                                top_aliases.insert(user_label, skolem.clone());
                            }
                        }
                        final_qly.ty = BckTy::Topology {
                            elem,
                            cap: tcap,
                            brand: Some(skolem),
                        };
                    }
                }

                let is_mutable = is_explicit_mut || final_qly.cap == Some(OwnershipCap::Iso);
                let is_affine_iso = final_qly.cap == Some(OwnershipCap::Iso)
                    || self.is_type_affine_or_non_copy(&final_qly.ty);
                let est = self.estimate_local_stack_bytes(&final_qly.ty);
                ctx.local_stack_bytes = ctx.local_stack_bytes.saturating_add(est);
                if matches!(final_qly.ty, BckTy::Columnar { cap: None, .. }) {
                    ctx.used_scratch_bytes = ctx.used_scratch_bytes.saturating_add(64);
                    ctx.has_growable_alloc = true;
                }

                let local_origin = if matches!(
                    final_qly.ty,
                    BckTy::Columnar { .. } | BckTy::Topology { .. } | BckTy::SpscRing { .. }
                ) {
                    init_val.origin.combine(SliceOrigin::Local(cur_depth))
                } else {
                    init_val.origin
                };

                if var_name != "_" {
                    ctx.moved_vars.remove(&var_name);
                    if let Some(top_scope) = ctx.scopes.last_mut() {
                        top_scope.insert(
                            var_name,
                            LocalBinding {
                                qly: final_qly,
                                origin: local_origin,
                                is_mutable,
                                is_param: false,
                                is_affine_iso,
                                scope_depth: cur_depth,
                            },
                        );
                    }
                }
                false
            }
            Stmt::Assign { target, op, value } => {
                let target_val = self.check_place_target(ctx, target, span);
                let expected_rhs = match op {
                    AssignOp::Assign | AssignOp::AddAssign | AssignOp::SubAssign => {
                        Some(&target_val.ty)
                    }
                    AssignOp::MulAssign | AssignOp::DivAssign => None,
                };
                let rhs_val = self.check_expr(ctx, value, expected_rhs);

                // Determine lexical scope depth of the assignment destination (`0` for parameters /
                // parameter-backed pools) to enforce both local `Slice` escape (`VA-C4` -> `DK-E311`)
                // and inner-scope pool `@Brand` escape (`VA-C3` -> `DK-E330`).
                let target_depth = if arena.link_deref_exprs.contains(&target) {
                    if let Expr::Field { base, .. } = *arena.expr(target) {
                        let bval = self.check_expr(ctx, base, None);
                        if let BckTy::Link {
                            brand: Some(ref b), ..
                        } = bval.ty
                        {
                            ctx.pool_scope_depth_for_brand(b).unwrap_or(0)
                        } else {
                            0
                        }
                    } else {
                        0
                    }
                } else if let Some(root_var) = root_place_var(arena, target) {
                    ctx.lookup(&root_var)
                        .map(|b| if b.is_param { 0 } else { b.scope_depth })
                        .unwrap_or(0)
                } else {
                    0
                };

                // 1. Local `Slice` escape check on mutation (`VA-C4` Vectors 2 & 3 -> `DK-E311`).
                if let Some(src_depth) = rhs_val.origin.local_depth() {
                    if target_depth < src_depth {
                        self.diags.error(
                            "DK-E311",
                            "escape",
                            "local-backed `Slice` cannot escape to an outliving `mut` parameter or outer lexical variable",
                            span,
                        );
                    }
                }

                // 2. Inner-scope pool `@Brand` escape check on mutation (`VA-C3` -> `DK-E330`).
                for (lb, &pool_depth) in &ctx.local_brands {
                    if rhs_val.ty.mentions_brand(lb) && target_depth < pool_depth {
                        self.diags.error(
                            "DK-E330",
                            "brand",
                            "branded `Link` or node from inner `topology` pool cannot escape to outer lexical scope",
                            span,
                        );
                        break;
                    }
                }

                // 3. Propagate `SliceOrigin` onto the mutated variable binding (`var cur := outer; cur <- local.as_slice(); return cur`).
                if !arena.link_deref_exprs.contains(&target) {
                    if let Some(root_var) = root_place_var(arena, target) {
                        let is_direct_ident = matches!(arena.expr(target), Expr::Ident(_));
                        if let Some(binding) = ctx.lookup_mut(&root_var) {
                            if op == AssignOp::Assign && is_direct_ident {
                                binding.origin = rhs_val.origin;
                                ctx.moved_vars.remove(&root_var);
                            } else {
                                binding.origin = binding.origin.combine(rhs_val.origin);
                            }
                        }
                    }
                }

                if op == AssignOp::Assign {
                    if target_val.cap == Some(OwnershipCap::Iso) {
                        self.consume_for_iso(ctx, value, span);
                    } else {
                        self.consume_if_affine(ctx, value);
                    }
                    let target_qly = BckQualTy {
                        ty: target_val.ty.clone(),
                        cap: target_val.cap,
                        is_secret: target_val.is_secret,
                    };
                    self.verify_assignable(&target_qly, &rhs_val, arena.expr_span(value));
                } else {
                    if rhs_val.is_secret && !target_val.is_secret {
                        self.diags.error(
                            "DK-E922",
                            "secret",
                            "cannot mutate a non-`secret` place with `secret`-tainted data",
                            span,
                        );
                    }
                    let bin_op = match op {
                        AssignOp::AddAssign => BinaryOp::Add,
                        AssignOp::SubAssign => BinaryOp::Sub,
                        AssignOp::MulAssign => BinaryOp::Mul,
                        AssignOp::DivAssign => BinaryOp::Div,
                        AssignOp::Assign => unreachable!(),
                    };
                    let res_ty =
                        self.check_numeric_binary(bin_op, &target_val.ty, &rhs_val.ty, span);
                    let target_qly = BckQualTy {
                        ty: target_val.ty,
                        cap: target_val.cap,
                        is_secret: target_val.is_secret,
                    };
                    let res_val = BckVal {
                        ty: res_ty,
                        cap: None,
                        is_secret: target_val.is_secret || rhs_val.is_secret,
                        origin: SliceOrigin::None,
                        is_mutable_place: false,
                        local_owner_depth: None,
                        has_iso_ownership: true,
                    };
                    self.verify_assignable(&target_qly, &res_val, span);
                }
                false
            }
            Stmt::ExprStmt(eid) => {
                if arena.check_stmts.contains(&sid) {
                    let inner_eid = match arena.expr(eid) {
                        Expr::Call { callee, args }
                            if args.len() == 1
                                && matches!(
                                    arena.expr(*callee),
                                    Expr::Ident(sym) if arena.text.resolve(*sym) == "Assert"
                                ) =>
                        {
                            args[0]
                        }
                        _ => eid,
                    };
                    if ctx.fn_name.starts_with("verify:") {
                        if let Expr::Call { callee, args } = arena.expr(inner_eid) {
                            if matches!(
                                arena.expr(*callee),
                                Expr::Ident(sym) if arena.text.resolve(*sym) == "equivalence"
                            ) {
                                let eq_span = arena.expr_span(inner_eid);
                                if args.len() != 2 {
                                    self.diags.error(
                                        "DK-E303",
                                        "arity",
                                        format!(
                                            "`equivalence(ref_fn, opt_fn)` expects 2 function arguments, found {}",
                                            args.len()
                                        ),
                                        eq_span,
                                    );
                                } else {
                                    for &arg_eid in args {
                                        let arg_span = arena.expr_span(arg_eid);
                                        match arena.expr(arg_eid) {
                                            Expr::Ident(sym) => {
                                                let fname = arena.text.resolve(*sym);
                                                let known = self.functions.contains_key(fname)
                                                    || self
                                                        .module
                                                        .functions
                                                        .iter()
                                                        .any(|f| f.name == fname);
                                                if !known {
                                                    self.diags.error(
                                                        "DK-E302",
                                                        "name",
                                                        format!(
                                                            "unknown function `{fname}` in `equivalence(...)`"
                                                        ),
                                                        arg_span,
                                                    );
                                                }
                                            }
                                            _ => {
                                                self.diags.error(
                                                    "DK-E303",
                                                    "type",
                                                    "`equivalence(ref_fn, opt_fn)` arguments must be function identifiers",
                                                    arg_span,
                                                );
                                            }
                                        }
                                    }
                                }
                                self.expr_types
                                    .insert(inner_eid, BckTy::Bool.to_type_ref(eq_span));
                                return false;
                            }
                        }
                    }
                    let val = self.check_expr(ctx, inner_eid, Some(&BckTy::Bool));
                    let bool_qly = BckQualTy {
                        ty: BckTy::Bool,
                        cap: None,
                        is_secret: false,
                    };
                    self.verify_assignable(&bool_qly, &val, span);
                    return false;
                }
                let is_diverging_intrinsic = is_diverging_call_expr(arena, eid);
                let val = self.check_expr(ctx, eid, None);
                if is_diverging_intrinsic {
                    return true;
                }
                match val.ty {
                    BckTy::Result { .. } => {
                        self.diags.error(
                            "DK-E335",
                            "error_handling",
                            format!(
                                "unhandled fallible result `{}`; propagate with `?` / `?>` or bind and handle it",
                                val.ty.display_bck()
                            ),
                            span,
                        );
                    }
                    BckTy::Unit | BckTy::Unknown => {}
                    other => {
                        self.diags.error(
                            "DK-E336",
                            "unused",
                            format!(
                                "unused expression value of type `{}`; bind it with `let`",
                                other.display_bck()
                            ),
                            span,
                        );
                    }
                }
                false
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let is_must = arena.must_stmts.contains(&sid);
                let cond_val = self.check_expr(ctx, cond, Some(&BckTy::Bool));
                if cond_val.is_secret {
                    self.diags.error(
                        "DK-E920",
                        "secret",
                        "branch condition cannot depend on `secret` data",
                        arena.expr_span(cond),
                    );
                }
                if !matches!(cond_val.ty, BckTy::Bool | BckTy::Unknown) {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "condition must have type `bool`, found `{}`",
                            cond_val.ty.display_bck()
                        ),
                        arena.expr_span(cond),
                    );
                }

                let pre_moved = ctx.moved_vars.clone();

                ctx.push_scope(BTreeMap::new());
                let then_div = self.check_stmt_list(ctx, &then_body);
                ctx.pop_scope();
                let then_moved = ctx.moved_vars.clone();

                // `must cond else { ... }` lowers the `else` branch into `then_body` — it MUST diverge (`VA-M1` -> `DK-E155`).
                if is_must
                    && !then_div
                    && !self
                        .diags
                        .items()
                        .iter()
                        .any(|d| d.code == "DK-E155" && d.span == span)
                {
                    self.diags.error(
                        "DK-E155",
                        "control_flow",
                        "`must ... else` failure branch must diverge (`fail`, `return`, `break`, or `continue`)",
                        span,
                    );
                }

                ctx.moved_vars = pre_moved.clone();
                ctx.push_scope(BTreeMap::new());
                let else_div = if else_body.is_empty() {
                    false
                } else {
                    self.check_stmt_list(ctx, &else_body)
                };
                ctx.pop_scope();
                let else_moved = ctx.moved_vars.clone();

                match (then_div, else_div) {
                    (true, true) => {
                        ctx.moved_vars = then_moved.union(&else_moved).cloned().collect();
                        true
                    }
                    (true, false) => {
                        ctx.moved_vars = else_moved;
                        false
                    }
                    (false, true) => {
                        ctx.moved_vars = then_moved;
                        false
                    }
                    (false, false) => {
                        ctx.moved_vars = then_moved.union(&else_moved).cloned().collect();
                        false
                    }
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                self.check_match_stmt(ctx, sid, scrutinee, &arms, span)
            }
            Stmt::While { cond, body } => {
                let cond_val = self.check_expr(ctx, cond, Some(&BckTy::Bool));
                if cond_val.is_secret {
                    self.diags.error(
                        "DK-E920",
                        "secret",
                        "`while` loop condition cannot depend on `secret` data",
                        arena.expr_span(cond),
                    );
                }
                if !matches!(cond_val.ty, BckTy::Bool | BckTy::Unknown) {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "`while` condition must have type `bool`, found `{}`",
                            cond_val.ty.display_bck()
                        ),
                        arena.expr_span(cond),
                    );
                }
                let pre_moved = ctx.moved_vars.clone();
                let prev_cont = ctx.loop_continues;
                let prev_brk = ctx.loop_breaks;
                ctx.loop_continues = 0;
                ctx.loop_breaks = 0;
                ctx.loop_depth += 1;
                ctx.push_scope(BTreeMap::new());
                let body_div = self.check_stmt_list(ctx, &body);
                ctx.pop_scope();
                ctx.loop_depth -= 1;
                let had_continue = ctx.loop_continues > 0;
                let had_break = ctx.loop_breaks > 0;
                ctx.loop_continues = prev_cont;
                ctx.loop_breaks = prev_brk;

                if !body_div || had_continue {
                    for mv in ctx.moved_vars.difference(&pre_moved) {
                        self.diags.error(
                            "DK-E315",
                            "affine",
                            format!(
                                "affine `iso` value `{mv}` is moved inside `while` loop across iterations"
                            ),
                            span,
                        );
                    }
                } else if !had_break {
                    ctx.moved_vars = pre_moved;
                }
                false
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                let loop_var = arena.text.resolve(var).to_string();
                let coll_val = self.check_expr(ctx, region_expr, None);
                let (elem_qly, elem_mutable) = match &coll_val.ty {
                    BckTy::Columnar { elem, .. } => {
                        let is_mut =
                            coll_val.is_mutable_place || coll_val.cap == Some(OwnershipCap::Mut);
                        (elem.as_ref().clone(), is_mut)
                    }
                    BckTy::Slice(elem) | BckTy::SpscRing { elem, .. } => {
                        (elem.as_ref().clone(), false)
                    }
                    BckTy::Lines => (BckQualTy::plain(BckTy::Str), false),
                    BckTy::Unknown => (BckQualTy::plain(BckTy::Unknown), false),
                    other => {
                        self.diags.error(
                            "DK-E303",
                            "type",
                            format!(
                                "type `{}` is not iterable in `for` loop",
                                other.display_bck()
                            ),
                            arena.expr_span(region_expr),
                        );
                        (BckQualTy::plain(BckTy::Unknown), false)
                    }
                };
                if loop_var != "_" && ctx.is_in_scope(&loop_var) {
                    self.diags.error(
                        "DK-E157",
                        "name",
                        format!(
                            "`for` loop binding `{loop_var}` shadows an outer local or parameter in `{}`",
                            ctx.fn_name
                        ),
                        span,
                    );
                }
                let pre_moved = ctx.moved_vars.clone();
                let loop_depth_val = ctx.scopes.len() + 1;
                let mut loop_scope = BTreeMap::new();
                if loop_var != "_" {
                    let is_elem_affine = !elem_mutable
                        && (elem_qly.cap == Some(OwnershipCap::Iso)
                            || self.is_type_affine_or_non_copy(&elem_qly.ty));
                    loop_scope.insert(
                        loop_var,
                        LocalBinding {
                            qly: BckQualTy {
                                ty: elem_qly.ty,
                                cap: if elem_mutable {
                                    Some(OwnershipCap::Mut)
                                } else {
                                    elem_qly.cap
                                },
                                is_secret: coll_val.is_secret || elem_qly.is_secret,
                            },
                            origin: coll_val.origin.combine(SliceOrigin::Local(loop_depth_val)),
                            is_mutable: elem_mutable,
                            is_param: false,
                            is_affine_iso: is_elem_affine,
                            scope_depth: loop_depth_val,
                        },
                    );
                }
                let prev_cont = ctx.loop_continues;
                let prev_brk = ctx.loop_breaks;
                ctx.loop_continues = 0;
                ctx.loop_breaks = 0;
                ctx.loop_depth += 1;
                ctx.push_scope(loop_scope);
                let body_div = self.check_stmt_list(ctx, &body);
                ctx.pop_scope();
                ctx.loop_depth -= 1;
                let had_continue = ctx.loop_continues > 0;
                let had_break = ctx.loop_breaks > 0;
                ctx.loop_continues = prev_cont;
                ctx.loop_breaks = prev_brk;

                if !body_div || had_continue {
                    for mv in ctx.moved_vars.difference(&pre_moved) {
                        self.diags.error(
                            "DK-E315",
                            "affine",
                            format!(
                                "affine `iso` value `{mv}` is moved inside `for` loop across iterations"
                            ),
                            span,
                        );
                    }
                } else if !had_break {
                    ctx.moved_vars = pre_moved;
                }
                false
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                let loop_var = arena.text.resolve(var).to_string();
                let s_val = self.check_expr(ctx, start, None);
                let e_val = self.check_expr(ctx, end, None);
                let idx_ty = if matches!(s_val.ty, BckTy::Int { .. }) {
                    s_val.ty.clone()
                } else if matches!(e_val.ty, BckTy::Int { .. }) {
                    e_val.ty.clone()
                } else if matches!(s_val.ty, BckTy::IntLit { .. }) {
                    s_val.ty.materialize_default()
                } else if matches!(e_val.ty, BckTy::IntLit { .. }) {
                    e_val.ty.materialize_default()
                } else {
                    BckTy::Int {
                        kind: IntKind::I64,
                        unit: BckUnitDim::dimensionless(),
                    }
                };
                let idx_qly = BckQualTy {
                    ty: idx_ty.clone(),
                    cap: None,
                    is_secret: false,
                };
                self.verify_assignable(&idx_qly, &s_val, arena.expr_span(start));
                self.verify_assignable(&idx_qly, &e_val, arena.expr_span(end));
                if s_val.is_secret || e_val.is_secret {
                    self.diags.error(
                        "DK-E920",
                        "secret",
                        "loop bounds cannot depend on `secret` data",
                        span,
                    );
                }
                if loop_var != "_" && ctx.is_in_scope(&loop_var) {
                    self.diags.error(
                        "DK-E157",
                        "name",
                        format!("loop binding `{loop_var}` shadows an outer binding"),
                        span,
                    );
                }
                let pre_moved = ctx.moved_vars.clone();
                let loop_depth_val = ctx.scopes.len() + 1;
                let mut loop_scope = BTreeMap::new();
                if loop_var != "_" {
                    loop_scope.insert(
                        loop_var,
                        LocalBinding {
                            qly: BckQualTy {
                                ty: idx_ty,
                                cap: None,
                                is_secret: false,
                            },
                            origin: SliceOrigin::None,
                            is_mutable: false,
                            is_param: false,
                            is_affine_iso: false,
                            scope_depth: loop_depth_val,
                        },
                    );
                }
                let prev_cont = ctx.loop_continues;
                let prev_brk = ctx.loop_breaks;
                ctx.loop_continues = 0;
                ctx.loop_breaks = 0;
                ctx.loop_depth += 1;
                ctx.push_scope(loop_scope);
                let body_div = self.check_stmt_list(ctx, &body);
                ctx.pop_scope();
                ctx.loop_depth -= 1;
                let had_continue = ctx.loop_continues > 0;
                let had_break = ctx.loop_breaks > 0;
                ctx.loop_continues = prev_cont;
                ctx.loop_breaks = prev_brk;

                if !body_div || had_continue {
                    for mv in ctx.moved_vars.difference(&pre_moved) {
                        self.diags.error(
                            "DK-E315",
                            "affine",
                            format!(
                                "affine `iso` value `{mv}` is moved inside `for` loop across iterations"
                            ),
                            span,
                        );
                    }
                } else if !had_break {
                    ctx.moved_vars = pre_moved;
                }
                false
            }
            Stmt::Return(opt_eid) => {
                let is_fail = arena.fail_stmts.contains(&sid)
                    || opt_eid.is_some_and(|e| matches!(arena.expr(e), Expr::ErrVal(_)));
                if is_fail {
                    let inner_err_eid = match opt_eid {
                        Some(eid) => match arena.expr(eid) {
                            Expr::ErrVal(inner) => *inner,
                            _ => eid,
                        },
                        None => return true,
                    };
                    let Some(expected_err) = ctx.ret_err.clone() else {
                        let err_val = self.check_expr(ctx, inner_err_eid, None);
                        if err_val.origin.local_depth().is_some() {
                            self.diags.error(
                                "DK-E311",
                                "escape",
                                "cannot escape local-backed `Slice` through `fail` error payload",
                                span,
                            );
                        }
                        self.diags.error(
                            "DK-E337",
                            "error_handling",
                            format!(
                                "`fail` is not permitted in infallible function `{}` (add `! ErrType` to return signature)",
                                ctx.fn_name
                            ),
                            span,
                        );
                        return true;
                    };
                    let err_val = self.check_expr(ctx, inner_err_eid, Some(&expected_err));
                    self.consume_if_affine(ctx, inner_err_eid);
                    // `VA-C4` Vector 4: `fail Dangling(local.as_slice())` -> `DK-E311`.
                    if err_val.origin.local_depth().is_some() {
                        self.diags.error(
                            "DK-E311",
                            "escape",
                            format!(
                                "cannot escape local-backed `Slice` in `fail` error `{}` from `{}`",
                                err_val.ty.display_bck(),
                                ctx.fn_name
                            ),
                            span,
                        );
                    }
                    // `VA-C3`: local pool `@Brand` cannot escape via `fail`.
                    for lb in ctx.local_brands.keys() {
                        if err_val.ty.mentions_brand(lb) {
                            self.diags.error(
                                "DK-E330",
                                "brand",
                                format!(
                                    "branded `Link` from local `topology` pool cannot escape `{}` via `fail`",
                                    ctx.fn_name
                                ),
                                span,
                            );
                            break;
                        }
                    }
                    if err_val.is_secret || self.type_contains_secret(&err_val.ty) {
                        self.diags.error(
                            "DK-E922",
                            "secret",
                            "cannot leak `secret` data through `fail` error payload",
                            span,
                        );
                    }
                    if !self.types_compatible(&expected_err, &err_val.ty)
                        && !matches!(expected_err, BckTy::Unknown)
                        && !matches!(err_val.ty, BckTy::Unknown)
                    {
                        self.diags.error(
                            "DK-E337",
                            "error_handling",
                            format!(
                                "`fail` error type mismatch: function `{}` declares `! {}`, found `{}`",
                                ctx.fn_name,
                                expected_err.display_bck(),
                                err_val.ty.display_bck()
                            ),
                            arena.expr_span(inner_err_eid),
                        );
                    }
                    return true;
                }

                match opt_eid {
                    None => {
                        if !matches!(ctx.ret_ok.ty, BckTy::Unit | BckTy::Unknown) {
                            self.diags.error(
                                "DK-E303",
                                "return",
                                format!(
                                    "bare `return` in `{}` which expects `{}`",
                                    ctx.fn_name,
                                    ctx.ret_ok.display_bck()
                                ),
                                span,
                            );
                        }
                    }
                    Some(eid) => {
                        let ret_expected_ty = ctx.ret_ok.ty.clone();
                        let val = self.check_expr(ctx, eid, Some(&ret_expected_ty));
                        if ctx.ret_ok.cap == Some(OwnershipCap::Iso) {
                            self.consume_for_iso(ctx, eid, arena.expr_span(eid));
                        } else {
                            self.consume_if_affine(ctx, eid);
                        }
                        self.check_return_escape_and_compatibility(ctx, &val, arena.expr_span(eid));
                    }
                }
                true
            }
            Stmt::GhostBlock(body) | Stmt::Defer { body } | Stmt::Parallel(body) => {
                ctx.push_scope(BTreeMap::new());
                let div = self.check_stmt_list(ctx, &body);
                ctx.pop_scope();
                div
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                let v = self.check_expr(ctx, init, None);
                self.consume_if_affine(ctx, init);
                let inner_qly = match v.ty {
                    BckTy::Optional(inner) => BckQualTy {
                        ty: inner.ty,
                        cap: inner.cap.or(v.cap),
                        is_secret: v.is_secret || inner.is_secret,
                    },
                    other => BckQualTy {
                        ty: other,
                        cap: v.cap,
                        is_secret: v.is_secret,
                    },
                };
                let sc_depth = ctx.scopes.len() + 1;
                let is_aff = inner_qly.cap == Some(OwnershipCap::Iso)
                    || self.is_type_affine_or_non_copy(&inner_qly.ty);
                let mut sc = BTreeMap::new();
                sc.insert(
                    arena.text.resolve(var).to_string(),
                    LocalBinding {
                        qly: inner_qly,
                        origin: v.origin,
                        is_mutable: false,
                        is_param: false,
                        is_affine_iso: is_aff,
                        scope_depth: sc_depth,
                    },
                );
                ctx.push_scope(sc);
                let d1 = self.check_stmt_list(ctx, &body);
                ctx.pop_scope();
                ctx.push_scope(BTreeMap::new());
                let d2 = self.check_stmt_list(ctx, &else_body);
                ctx.pop_scope();
                d1 && d2
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                ctx.push_scope(BTreeMap::new());
                if let Some(i) = init {
                    let _ = self.check_stmt(ctx, i);
                }
                if let Some(c) = cond {
                    let cv = self.check_expr(ctx, c, Some(&BckTy::Bool));
                    if cv.is_secret {
                        self.diags.error(
                            "DK-E920",
                            "secret",
                            "loop condition cannot depend on `secret` data",
                            arena.expr_span(c),
                        );
                    }
                }
                let pre_moved = ctx.moved_vars.clone();
                let prev_cont = ctx.loop_continues;
                let prev_brk = ctx.loop_breaks;
                ctx.loop_continues = 0;
                ctx.loop_breaks = 0;
                ctx.loop_depth += 1;
                let body_div = self.check_stmt_list(ctx, &body);
                if let Some(s) = step {
                    let _ = self.check_stmt(ctx, s);
                }
                ctx.loop_depth -= 1;
                let had_continue = ctx.loop_continues > 0;
                let had_break = ctx.loop_breaks > 0;
                ctx.loop_continues = prev_cont;
                ctx.loop_breaks = prev_brk;
                ctx.pop_scope();

                if !body_div || had_continue {
                    for mv in ctx.moved_vars.difference(&pre_moved) {
                        self.diags.error(
                            "DK-E315",
                            "affine",
                            format!(
                                "affine `iso` value `{mv}` is moved inside `for` loop across iterations"
                            ),
                            span,
                        );
                    }
                } else if !had_break {
                    ctx.moved_vars = pre_moved;
                }
                false
            }
            Stmt::Snapshot { region_expr, body } => {
                let _ = self.check_expr(ctx, region_expr, None);
                ctx.push_scope(BTreeMap::new());
                let div = self.check_stmt_list(ctx, &body);
                ctx.pop_scope();
                div
            }
            Stmt::Break => {
                if ctx.loop_depth == 0 {
                    self.diags.error(
                        "DK-E309",
                        "control_flow",
                        "`break` cannot be used outside of a loop",
                        span,
                    );
                    false
                } else {
                    ctx.loop_breaks += 1;
                    true
                }
            }
            Stmt::Continue => {
                if ctx.loop_depth == 0 {
                    self.diags.error(
                        "DK-E309",
                        "control_flow",
                        "`continue` cannot be used outside of a loop",
                        span,
                    );
                    false
                } else {
                    ctx.loop_continues += 1;
                    true
                }
            }
        }
    }

    fn check_return_escape_and_compatibility(
        &mut self,
        ctx: &FnCheckCtx,
        val: &BckVal,
        span: Span,
    ) {
        // 1. Slice-origin escape (`DK-E311` / `E_REF_ESCAPE`).
        if val.origin.local_depth().is_some()
            && (self.type_carries_slice(&ctx.ret_ok.ty) || self.type_carries_slice(&val.ty))
        {
            self.diags.error(
                "DK-E311",
                "escape",
                format!(
                    "cannot return `{}` referencing local storage from `{}` (slice origin does not outlive function)",
                    val.ty.display_bck(),
                    ctx.fn_name
                ),
                span,
            );
            return;
        }

        // 2. Lexical pool brand escape (`DK-E330` / `E_BRAND`).
        for lb in ctx.local_brands.keys() {
            if val.ty.mentions_brand(lb) {
                self.diags.error(
                    "DK-E330",
                    "brand",
                    format!(
                        "branded `Link` from local `topology` pool cannot escape function `{}`",
                        ctx.fn_name
                    ),
                    span,
                );
                return;
            }
        }

        // 3. Allow returning `T ! E` directly from `-> T ! E`, checking error compatibility (`DK-E337`).
        if let BckTy::Result { ref ok, ref err } = val.ty {
            if let Some(ref expected_err) = ctx.ret_err {
                if !self.types_compatible(expected_err, err)
                    && !matches!(expected_err, BckTy::Unknown)
                    && !matches!(err.as_ref(), BckTy::Unknown)
                {
                    self.diags.error(
                        "DK-E337",
                        "error_handling",
                        format!(
                            "returned error type `{}` does not match declared `! {}`",
                            err.display_bck(),
                            expected_err.display_bck()
                        ),
                        span,
                    );
                }
                let unwrapped = BckVal {
                    ty: ok.ty.clone(),
                    cap: ok.cap.or(val.cap),
                    is_secret: val.is_secret || ok.is_secret,
                    origin: val.origin,
                    is_mutable_place: false,
                    local_owner_depth: None,
                    has_iso_ownership: val.has_iso_ownership,
                };
                self.verify_assignable(&ctx.ret_ok, &unwrapped, span);
                return;
            }
        }

        let expected_ret = ctx.ret_ok.clone();
        self.verify_assignable(&expected_ret, val, span);
    }

    fn check_match_stmt(
        &mut self,
        ctx: &mut FnCheckCtx,
        sid: StmtId,
        scrutinee: ExprId,
        arms: &[SwitchArm],
        span: Span,
    ) -> bool {
        let scrut_val = self.check_expr(ctx, scrutinee, None);
        if scrut_val.is_secret {
            self.diags.error(
                "DK-E920",
                "secret",
                "`match` scrutinee cannot depend on `secret` data",
                self.module.arena.expr_span(scrutinee),
            );
        }
        // Matching an affine / `iso` / non-copy value moves ownership into the matched arm (`VA-C5`).
        self.consume_if_affine(ctx, scrutinee);

        let mut has_wildcard = false;
        let mut covered_variants = BTreeSet::new();
        let mut covered_bools = BTreeSet::new();
        let mut covered_some = false;
        let mut covered_none = false;

        let pre_moved = ctx.moved_vars.clone();
        let mut all_arms_diverge = !arms.is_empty();
        let mut merged_moved = pre_moved.clone();
        let mut first_non_div = true;

        for (arm_idx, arm) in arms.iter().enumerate() {
            ctx.moved_vars = pre_moved.clone();
            let mut arm_scope = BTreeMap::new();

            if let Some((v_arm_name, bindings)) = self
                .module
                .arena
                .switch_variant_bindings
                .get(&(sid, arm_idx))
                .cloned()
            {
                let short_arm = v_arm_name
                    .rsplit_once('.')
                    .map_or(v_arm_name.as_str(), |(_, a)| a);
                if short_arm == "_" {
                    has_wildcard = true;
                } else if (short_arm == "some" || short_arm == "Some")
                    && matches!(scrut_val.ty, BckTy::Optional(_))
                {
                    covered_some = true;
                    if let BckTy::Optional(ref inner) = scrut_val.ty {
                        if let Some(bname) = bindings.first() {
                            self.bind_pattern_var(
                                ctx,
                                &mut arm_scope,
                                bname,
                                BckQualTy {
                                    ty: inner.ty.clone(),
                                    cap: inner.cap.or(scrut_val.cap),
                                    is_secret: scrut_val.is_secret || inner.is_secret,
                                },
                                scrut_val.origin,
                                arm.span,
                            );
                        }
                    }
                } else if short_arm == "none" || short_arm == "None" {
                    covered_none = true;
                } else {
                    covered_variants.insert(short_arm.to_string());
                    self.bind_variant_arm_payloads(
                        ctx,
                        &mut arm_scope,
                        &scrut_val,
                        short_arm,
                        &bindings,
                        arm.span,
                    );
                }
            } else {
                self.classify_and_bind_switch_pattern(
                    ctx,
                    &mut arm_scope,
                    &scrut_val,
                    &arm.pattern,
                    arm.span,
                    &mut has_wildcard,
                    &mut covered_variants,
                    &mut covered_bools,
                    &mut covered_some,
                    &mut covered_none,
                );
            }

            ctx.push_scope(arm_scope);
            let arm_div = self.check_stmt_list(ctx, &arm.body);
            ctx.pop_scope();

            if !arm_div {
                all_arms_diverge = false;
                if first_non_div {
                    merged_moved = ctx.moved_vars.clone();
                    first_non_div = false;
                } else {
                    merged_moved = merged_moved.union(&ctx.moved_vars).cloned().collect();
                }
            }
        }

        if !has_wildcard {
            match &scrut_val.ty {
                BckTy::Variant { name, .. } => {
                    if let Some(vinfo) = self.variants.get(name) {
                        let missing: Vec<String> = vinfo
                            .arms
                            .iter()
                            .filter(|a| !covered_variants.contains(&a.name))
                            .map(|a| a.name.clone())
                            .collect();
                        if !missing.is_empty() {
                            self.diags.error(
                                "DK-E320",
                                "exhaustiveness",
                                format!(
                                    "non-exhaustive `match` on `{name}`: missing arm(s) `{}`",
                                    missing.join("`, `")
                                ),
                                span,
                            );
                        }
                    }
                }
                BckTy::Bool => {
                    if covered_bools.len() < 2 {
                        self.diags.error(
                            "DK-E320",
                            "exhaustiveness",
                            "non-exhaustive `match` on `bool`: both `true` and `false` (or `_`) are required",
                            span,
                        );
                    }
                }
                BckTy::Optional(_) => {
                    if !(covered_some && covered_none) {
                        self.diags.error(
                            "DK-E320",
                            "exhaustiveness",
                            "non-exhaustive `match` on optional type: both `some(...)` and `none` (or `_`) are required",
                            span,
                        );
                    }
                }
                BckTy::Int { .. } | BckTy::IntLit { .. } | BckTy::Str => {
                    self.diags.error(
                        "DK-E320",
                        "exhaustiveness",
                        format!(
                            "non-exhaustive `match` on `{}` requires a `_` wildcard arm",
                            scrut_val.ty.display_bck()
                        ),
                        span,
                    );
                }
                _ => {
                    if arms.is_empty() {
                        self.diags.error(
                            "DK-E320",
                            "exhaustiveness",
                            "`match` statement must contain at least one exhaustive arm",
                            span,
                        );
                    }
                }
            }
        }

        ctx.moved_vars = merged_moved;
        all_arms_diverge && (has_wildcard || !self.diags.has_errors())
    }

    #[allow(clippy::too_many_arguments)]
    fn classify_and_bind_switch_pattern(
        &mut self,
        ctx: &FnCheckCtx,
        arm_scope: &mut BTreeMap<String, LocalBinding>,
        scrut_val: &BckVal,
        pattern: &SwitchPattern,
        span: Span,
        has_wildcard: &mut bool,
        covered_variants: &mut BTreeSet<String>,
        covered_bools: &mut BTreeSet<bool>,
        covered_some: &mut bool,
        covered_none: &mut bool,
    ) {
        let arena = &self.module.arena;
        match pattern {
            SwitchPattern::Default => *has_wildcard = true,
            SwitchPattern::None => *covered_none = true,
            SwitchPattern::Some(opt_sym) => {
                *covered_some = true;
                if let (Some(sym), BckTy::Optional(ref inner)) = (opt_sym, &scrut_val.ty) {
                    let bname = arena.text.resolve(*sym).to_string();
                    self.bind_pattern_var(
                        ctx,
                        arm_scope,
                        &bname,
                        BckQualTy {
                            ty: inner.ty.clone(),
                            cap: inner.cap.or(scrut_val.cap),
                            is_secret: scrut_val.is_secret || inner.is_secret,
                        },
                        scrut_val.origin,
                        span,
                    );
                }
            }
            SwitchPattern::Ok(opt_sym) => {
                if let (Some(sym), BckTy::Result { ref ok, .. }) = (opt_sym, &scrut_val.ty) {
                    let bname = arena.text.resolve(*sym).to_string();
                    self.bind_pattern_var(
                        ctx,
                        arm_scope,
                        &bname,
                        BckQualTy {
                            ty: ok.ty.clone(),
                            cap: ok.cap.or(scrut_val.cap),
                            is_secret: scrut_val.is_secret || ok.is_secret,
                        },
                        scrut_val.origin,
                        span,
                    );
                }
            }
            SwitchPattern::Err(opt_sym) => {
                if let (Some(sym), BckTy::Result { ref err, .. }) = (opt_sym, &scrut_val.ty) {
                    let bname = arena.text.resolve(*sym).to_string();
                    self.bind_pattern_var(
                        ctx,
                        arm_scope,
                        &bname,
                        BckQualTy {
                            ty: err.as_ref().clone(),
                            cap: None,
                            is_secret: scrut_val.is_secret,
                        },
                        SliceOrigin::None,
                        span,
                    );
                }
            }
            SwitchPattern::Expr(peid) => match arena.expr(*peid) {
                Expr::BoolLit(b) => {
                    covered_bools.insert(*b);
                }
                Expr::NoneLit => {
                    *covered_none = true;
                }
                Expr::Ident(sym) => {
                    let ident = arena.text.resolve(*sym);
                    if ident == "_" {
                        *has_wildcard = true;
                    } else if ident == "none" || ident == "None" {
                        *covered_none = true;
                    } else if let BckTy::Variant { ref name, .. } = scrut_val.ty {
                        if self
                            .variants
                            .get(name)
                            .is_some_and(|v| v.arm_map.contains_key(ident))
                        {
                            covered_variants.insert(ident.to_string());
                        } else {
                            *has_wildcard = true;
                            self.bind_pattern_var(
                                ctx,
                                arm_scope,
                                ident,
                                BckQualTy {
                                    ty: scrut_val.ty.clone(),
                                    cap: scrut_val.cap,
                                    is_secret: scrut_val.is_secret,
                                },
                                scrut_val.origin,
                                span,
                            );
                        }
                    }
                }
                Expr::Field { field, .. } => {
                    let fname = arena.text.resolve(*field);
                    covered_variants.insert(fname.to_string());
                }
                Expr::Call { callee, args } => {
                    let arm_name = match arena.expr(*callee) {
                        Expr::Ident(s) => Some(arena.text.resolve(*s).to_string()),
                        Expr::Field { field, .. } => Some(arena.text.resolve(*field).to_string()),
                        _ => None,
                    };
                    if let Some(aname) = arm_name {
                        let mut bnames = Vec::new();
                        for &aeid in args {
                            if let Expr::Ident(s) = arena.expr(aeid) {
                                bnames.push(arena.text.resolve(*s).to_string());
                            } else {
                                bnames.push("_".to_string());
                            }
                        }
                        if (aname == "some" || aname == "Some")
                            && matches!(scrut_val.ty, BckTy::Optional(_))
                        {
                            *covered_some = true;
                            if let (Some(first), BckTy::Optional(ref inner)) =
                                (bnames.first(), &scrut_val.ty)
                            {
                                self.bind_pattern_var(
                                    ctx,
                                    arm_scope,
                                    first,
                                    BckQualTy {
                                        ty: inner.ty.clone(),
                                        cap: inner.cap.or(scrut_val.cap),
                                        is_secret: scrut_val.is_secret || inner.is_secret,
                                    },
                                    scrut_val.origin,
                                    span,
                                );
                            }
                        } else {
                            covered_variants.insert(aname.clone());
                            self.bind_variant_arm_payloads(
                                ctx, arm_scope, scrut_val, &aname, &bnames, span,
                            );
                        }
                    }
                }
                _ => {}
            },
        }
    }

    fn bind_variant_arm_payloads(
        &mut self,
        ctx: &FnCheckCtx,
        arm_scope: &mut BTreeMap<String, LocalBinding>,
        scrut_val: &BckVal,
        arm_name: &str,
        bindings: &[String],
        span: Span,
    ) {
        let BckTy::Variant {
            ref name,
            ref type_args,
        } = scrut_val.ty
        else {
            return;
        };
        let Some(vinfo) = self.variants.get(name).cloned() else {
            return;
        };
        let Some(&aidx) = vinfo.arm_map.get(arm_name) else {
            self.diags.error(
                "DK-E302",
                "variant",
                format!("unknown arm `{arm_name}` on variant `{name}`"),
                span,
            );
            return;
        };
        let arm_info = &vinfo.arms[aidx];
        if !bindings.is_empty() && bindings.len() != arm_info.fields.len() {
            self.diags.error(
                "DK-E303",
                "variant",
                format!(
                    "pattern `{arm_name}` expects {} payload binding(s), found {}",
                    arm_info.fields.len(),
                    bindings.len()
                ),
                span,
            );
        }
        let mut subst = GenericSubst::default();
        for (tp, ta) in vinfo.type_params.iter().zip(type_args.iter()) {
            subst.types.insert(tp.clone(), ta.clone());
        }
        for (bname, (_, fqly)) in bindings.iter().zip(arm_info.fields.iter()) {
            let mut applied = subst.apply_qual(fqly);
            applied.is_secret |= scrut_val.is_secret;
            self.bind_pattern_var(ctx, arm_scope, bname, applied, scrut_val.origin, span);
        }
    }

    fn bind_pattern_var(
        &mut self,
        ctx: &FnCheckCtx,
        arm_scope: &mut BTreeMap<String, LocalBinding>,
        name: &str,
        mut qly: BckQualTy,
        origin: SliceOrigin,
        span: Span,
    ) {
        if name == "_" {
            return;
        }
        if ctx.is_in_scope(name) || arm_scope.contains_key(name) {
            self.diags.error(
                "DK-E157",
                "name",
                format!(
                    "pattern binding `{name}` shadows an outer local or parameter in `{}`",
                    ctx.fn_name
                ),
                span,
            );
        }
        let is_affine_iso =
            qly.cap == Some(OwnershipCap::Iso) || self.is_type_affine_or_non_copy(&qly.ty);
        if is_affine_iso && qly.cap.is_none() {
            qly.cap = Some(OwnershipCap::Iso);
        }
        arm_scope.insert(
            name.to_string(),
            LocalBinding {
                qly,
                origin,
                is_mutable: false,
                is_param: false,
                is_affine_iso,
                scope_depth: ctx.scopes.len() + 1,
            },
        );
    }

    /// Validates an assignment target place (`<-`, `+=`, `-=`, `*=`): checks mutability (`DK-E306`)
    /// and `link ~> field` branded pool permissions (`DK-E330`, `DK-E306`).
    fn check_place_target(
        &mut self,
        ctx: &mut FnCheckCtx,
        target: ExprId,
        stmt_span: Span,
    ) -> BckVal {
        let arena = &self.module.arena;
        let span = arena.expr_span(target);

        if arena.link_deref_exprs.contains(&target) {
            if let Expr::Field { base, field } = *arena.expr(target) {
                let field_name = arena.text.resolve(field).to_string();
                let mut val = self.check_link_deref(ctx, base, &field_name, true, span);
                val.is_mutable_place = true;
                self.record_expr_type(target, &val.ty, span);
                return val;
            }
        }

        let val = self.check_expr(ctx, target, None);
        if !val.is_mutable_place && !matches!(val.ty, BckTy::Unknown) {
            self.diags.error(
                "DK-E306",
                "ownership",
                "cannot mutate an immutable binding or shared-read place (declare with `mut`)",
                stmt_span,
            );
        }
        val
    }

    fn check_expr(
        &mut self,
        ctx: &mut FnCheckCtx,
        eid: ExprId,
        expected: Option<&BckTy>,
    ) -> BckVal {
        let val = self.check_expr_inner(ctx, eid, expected);
        let span = self.module.arena.expr_span(eid);
        let materialized = val.ty.materialize_default();
        self.record_expr_type(eid, &materialized, span);
        val
    }

    fn record_expr_type(&mut self, eid: ExprId, ty: &BckTy, span: Span) {
        if !matches!(ty, BckTy::Unknown) {
            self.expr_types.insert(eid, ty.to_type_ref(span));
        }
    }

    fn check_expr_inner(
        &mut self,
        ctx: &mut FnCheckCtx,
        eid: ExprId,
        expected: Option<&BckTy>,
    ) -> BckVal {
        let arena = &self.module.arena;
        let span = arena.expr_span(eid);

        // 1. Typed synthesis hole (`??` -> `DK-E334` / `E_HOLE`).
        if arena.hole_exprs.contains(&eid) {
            let exp_ty = expected.cloned().unwrap_or(BckTy::Unknown);
            let hole = BckHoleInfo {
                fn_name: ctx.fn_name.clone(),
                expected_ty: exp_ty.display_bck(),
                caps: ctx.using_caps.iter().cloned().collect(),
                locals: ctx.snapshot_live_locals(),
                span,
            };
            self.holes.push(hole);
            self.diags.error(
                "DK-E334",
                "hole",
                format!(
                    "typed synthesis hole `??` of expected type `{}` in `{}`",
                    exp_ty.display_bck(),
                    ctx.fn_name
                ),
                span,
            );
            return BckVal::rvalue(exp_ty);
        }

        // 2. Typestate morph expression (`e@TargetState(@field val, ...)`).
        if let Some((src_eid, target_state)) = arena.morph_exprs.get(&eid).cloned() {
            return self.check_morph_expr(ctx, eid, src_eid, &target_state, span);
        }

        // 3. Explicit `some(x)` wrapper lowered to `Expr::Grouped(x)` + `arena.some_exprs`.
        if arena.some_exprs.contains(&eid) {
            if let Expr::Grouped(inner) = *arena.expr(eid) {
                let inner_exp = match expected {
                    Some(BckTy::Optional(t)) => Some(&t.ty),
                    _ => None,
                };
                let inner_val = self.check_expr(ctx, inner, inner_exp);
                self.consume_if_affine(ctx, inner);
                let inner_qly = BckQualTy {
                    ty: inner_val.ty.materialize_default(),
                    cap: inner_val.cap,
                    is_secret: inner_val.is_secret,
                };
                return BckVal {
                    ty: BckTy::Optional(Box::new(inner_qly)),
                    cap: inner_val.cap,
                    is_secret: inner_val.is_secret,
                    origin: inner_val.origin,
                    is_mutable_place: false,
                    local_owner_depth: None,
                    has_iso_ownership: inner_val.has_iso_ownership,
                };
            }
        }

        // 4. Generational link dereference (`anchor ~> next`).
        if arena.link_deref_exprs.contains(&eid) {
            if let Expr::Field { base, field } = *arena.expr(eid) {
                let fname = arena.text.resolve(field).to_string();
                return self.check_link_deref(ctx, base, &fname, false, span);
            }
        }

        match arena.expr(eid).clone() {
            Expr::IntLit(_) => {
                let unit = if let Some(utag) = arena.expr_unit_tags.get(&eid) {
                    match parse_unit_dim(utag, &self.declared_units) {
                        Ok(d) => d,
                        Err(()) => {
                            self.diags.error(
                                "DK-E312",
                                "unit",
                                format!("invalid unit suffix `[{utag}]` on integer literal"),
                                span,
                            );
                            BckUnitDim::dimensionless()
                        }
                    }
                } else {
                    BckUnitDim::dimensionless()
                };
                let adapted = match expected {
                    Some(BckTy::Int {
                        kind,
                        unit: exp_unit,
                    }) if exp_unit == &unit => BckTy::Int { kind: *kind, unit },
                    _ => BckTy::IntLit {
                        signed_only: false,
                        unit,
                    },
                };
                BckVal::rvalue(adapted)
            }
            Expr::FloatLit(_) => {
                let unit = if let Some(utag) = arena.expr_unit_tags.get(&eid) {
                    match parse_unit_dim(utag, &self.declared_units) {
                        Ok(d) => d,
                        Err(()) => {
                            self.diags.error(
                                "DK-E312",
                                "unit",
                                format!("invalid unit suffix `[{utag}]` on float literal"),
                                span,
                            );
                            BckUnitDim::dimensionless()
                        }
                    }
                } else {
                    BckUnitDim::dimensionless()
                };
                let adapted = match expected {
                    Some(BckTy::Float {
                        bits,
                        unit: exp_unit,
                    }) if exp_unit == &unit => BckTy::Float { bits: *bits, unit },
                    _ => BckTy::FloatLit { unit },
                };
                BckVal::rvalue(adapted)
            }
            Expr::StrLit(_) => BckVal::rvalue(BckTy::Str),
            Expr::InterpStr(parts) => {
                let mut tainted = false;
                for p in parts {
                    if let InterpPart::Expr(pe) = p {
                        let pv = self.check_expr(ctx, pe, None);
                        tainted |= pv.is_secret;
                    }
                }
                let mut v = BckVal::rvalue(BckTy::Str);
                v.is_secret = tainted;
                v
            }
            Expr::CharLit(_, _) => BckVal::rvalue(BckTy::Int {
                kind: IntKind::U8,
                unit: BckUnitDim::dimensionless(),
            }),
            Expr::BoolLit(_) => BckVal::rvalue(BckTy::Bool),
            Expr::NoneLit => self.check_none_lit(expected, span),
            Expr::Ident(sym) => {
                let name = arena.text.resolve(sym).to_string();
                self.check_ident_expr(ctx, &name, expected, span)
            }
            Expr::GenericInst { name, type_args } => {
                let n = arena.text.resolve(name).to_string();
                if self.variants.contains_key(&n) || self.unqualified_arms.contains_key(&n) {
                    let _ = type_args;
                    return self.check_ident_expr(ctx, &n, expected, span);
                }
                BckVal::unknown()
            }
            Expr::Grouped(inner) => {
                let mut v = self.check_expr(ctx, inner, expected);
                v.is_mutable_place = false;
                v
            }
            Expr::Move(inner) => {
                let v = self.check_expr(ctx, inner, expected);
                self.consume_if_affine(ctx, inner);
                v
            }
            Expr::Ref(inner) => {
                let mut v = self.check_expr(ctx, inner, expected);
                if !v.is_mutable_place && !matches!(v.ty, BckTy::Unknown) {
                    self.diags.error(
                        "DK-E306",
                        "ownership",
                        "cannot take `mut` borrow of an immutable binding",
                        span,
                    );
                }
                v.cap = Some(OwnershipCap::Mut);
                v
            }
            Expr::Unary { op, rhs } => match op {
                UnaryOp::Not => {
                    let rv = self.check_expr(ctx, rhs, Some(&BckTy::Bool));
                    if !matches!(rv.ty, BckTy::Bool | BckTy::Unknown) {
                        self.diags.error(
                            "DK-E303",
                            "type",
                            format!(
                                "`not` requires `bool` operand, found `{}`",
                                rv.ty.display_bck()
                            ),
                            span,
                        );
                    }
                    let mut out = BckVal::rvalue(BckTy::Bool);
                    out.is_secret = rv.is_secret;
                    out
                }
                UnaryOp::Neg => {
                    let rv = self.check_expr(ctx, rhs, expected);
                    let ty = match rv.ty {
                        BckTy::Int { kind, unit } if kind.is_signed() => BckTy::Int { kind, unit },
                        BckTy::Int { kind, .. } => {
                            self.diags.error(
                                "DK-E303",
                                "type",
                                format!(
                                    "cannot apply unary `-` to unsigned integer `{}`",
                                    kind.as_str()
                                ),
                                span,
                            );
                            BckTy::Unknown
                        }
                        BckTy::IntLit { unit, .. } => BckTy::IntLit {
                            signed_only: true,
                            unit,
                        },
                        BckTy::Float { bits, unit } => BckTy::Float { bits, unit },
                        BckTy::FloatLit { unit } => BckTy::FloatLit { unit },
                        BckTy::Unknown => BckTy::Unknown,
                        other => {
                            self.diags.error(
                                "DK-E303",
                                "type",
                                format!("cannot apply unary `-` to `{}`", other.display_bck()),
                                span,
                            );
                            BckTy::Unknown
                        }
                    };
                    let mut out = BckVal::rvalue(ty);
                    out.is_secret = rv.is_secret;
                    out
                }
            },
            Expr::Binary { op, lhs, rhs } => {
                self.check_binary_expr(ctx, op, lhs, rhs, expected, span)
            }
            Expr::Field { base, field } => {
                let fname = arena.text.resolve(field).to_string();
                self.check_field_expr(ctx, base, &fname, span)
            }
            Expr::OptionalField { base, field } => {
                let fname = arena.text.resolve(field).to_string();
                let bval = self.check_expr(ctx, base, None);
                let BckTy::Optional(inner) = bval.ty else {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        "`?.` requires an optional `T?` receiver",
                        span,
                    );
                    return BckVal::unknown();
                };
                let cur_ns = ctx.origin_ns.clone();
                let fval = self.resolve_member_field(
                    &inner.ty,
                    &fname,
                    bval.is_secret || inner.is_secret,
                    bval.origin,
                    false,
                    cur_ns.as_deref(),
                    span,
                );
                let inner_out = BckQualTy {
                    ty: fval.ty,
                    cap: fval.cap,
                    is_secret: fval.is_secret,
                };
                BckVal {
                    ty: BckTy::Optional(Box::new(inner_out)),
                    cap: None,
                    is_secret: fval.is_secret,
                    origin: fval.origin,
                    is_mutable_place: false,
                    local_owner_depth: None,
                    has_iso_ownership: true,
                }
            }
            Expr::BitIndex { base, bit } => {
                let bval = self.check_expr(ctx, base, None);
                let usize_ty = BckTy::Int {
                    kind: IntKind::Usize,
                    unit: BckUnitDim::dimensionless(),
                };
                let ival = self.check_expr(ctx, bit, Some(&usize_ty));
                if ival.is_secret {
                    self.diags.error(
                        "DK-E921",
                        "secret",
                        "indexing memory or collection with `secret` index violates constant-time discipline",
                        arena.expr_span(bit),
                    );
                }
                self.verify_index_integer(&ival.ty, arena.expr_span(bit));
                match bval.ty {
                    BckTy::Slice(elem) => BckVal {
                        ty: elem.ty,
                        cap: elem.cap,
                        is_secret: bval.is_secret || elem.is_secret,
                        origin: bval.origin,
                        is_mutable_place: bval.cap == Some(OwnershipCap::Mut),
                        local_owner_depth: None,
                        has_iso_ownership: elem.cap == Some(OwnershipCap::Iso),
                    },
                    BckTy::Columnar { elem, .. } => BckVal {
                        ty: elem.ty,
                        cap: elem.cap,
                        is_secret: bval.is_secret || elem.is_secret,
                        origin: if let Some(d) = bval.local_owner_depth {
                            bval.origin.combine(SliceOrigin::Local(d))
                        } else {
                            bval.origin
                        },
                        is_mutable_place: bval.is_mutable_place
                            || bval.cap == Some(OwnershipCap::Mut),
                        local_owner_depth: None,
                        has_iso_ownership: elem.cap == Some(OwnershipCap::Iso),
                    },
                    BckTy::Unknown => BckVal::unknown(),
                    other => {
                        self.diags.error(
                            "DK-E303",
                            "type",
                            format!("cannot index value of type `{}`", other.display_bck()),
                            span,
                        );
                        BckVal::unknown()
                    }
                }
            }
            Expr::BitSlice { base, hi, lo } => {
                let bval = self.check_expr(ctx, base, None);
                let hval = self.check_expr(ctx, hi, None);
                let lval = self.check_expr(ctx, lo, None);
                if hval.is_secret || lval.is_secret {
                    self.diags.error(
                        "DK-E921",
                        "secret",
                        "slice bounds cannot depend on `secret` data",
                        span,
                    );
                }
                let mut out = BckVal::rvalue(bval.ty);
                out.is_secret = bval.is_secret;
                out.origin = if let Some(d) = bval.local_owner_depth {
                    bval.origin.combine(SliceOrigin::Local(d))
                } else {
                    bval.origin
                };
                out
            }
            Expr::NumericConversion {
                receiver, target, ..
            } => {
                let rval = self.check_expr(ctx, receiver, None);
                let tname = arena.text.resolve(target).to_string();
                let generics = ScopeGenerics {
                    type_params: BTreeSet::new(),
                    const_params: BTreeSet::new(),
                    brands: ctx.all_known_brands(),
                };
                let target_qly = ctx
                    .remap_local_brands_in_qual(self.parse_bck_type_str(&tname, span, &generics));
                if is_link_ty(&rval.ty) || is_link_ty(&target_qly.ty) {
                    self.diags.error(
                        "DK-E328",
                        "link",
                        "unforgeable `Link[T @G]` cannot be cast to or from integers",
                        span,
                    );
                    return BckVal::rvalue(target_qly.ty);
                }
                let mut out = BckVal::rvalue(target_qly.ty);
                out.cap = target_qly.cap;
                out.is_secret = rval.is_secret || target_qly.is_secret;
                out
            }
            Expr::Call { callee, args } => {
                self.check_call_expr(ctx, eid, callee, &args, expected, span)
            }
            Expr::StructLit {
                ty_name, fields, ..
            } => {
                let Some(tsym) = ty_name else {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        "anonymous schema literal requires an explicit schema name",
                        span,
                    );
                    return BckVal::unknown();
                };
                let sname = arena.text.resolve(tsym).to_string();
                let labels: Vec<Option<String>> = fields
                    .iter()
                    .map(|(fsym, _)| Some(arena.text.resolve(*fsym).to_string()))
                    .collect();
                let arg_eids: Vec<ExprId> = fields.iter().map(|(_, veid)| *veid).collect();
                self.check_schema_constructor(ctx, eid, &sname, &arg_eids, &labels, expected, span)
            }
            Expr::Try(inner) => {
                let ival = self.check_expr(ctx, inner, None);
                self.unwrap_try_result(ctx, ival, span)
            }
            Expr::OkVal(opt_e) => match opt_e {
                Some(inner) => self.check_expr(ctx, inner, expected),
                None => BckVal::rvalue(BckTy::Unit),
            },
            Expr::ErrVal(inner) => {
                let exp_err = ctx.ret_err.clone();
                let eval = self.check_expr(ctx, inner, exp_err.as_ref());
                BckVal {
                    ty: BckTy::Result {
                        ok: Box::new(ctx.ret_ok.clone()),
                        err: Box::new(eval.ty),
                    },
                    cap: None,
                    is_secret: eval.is_secret,
                    origin: eval.origin,
                    is_mutable_place: false,
                    local_owner_depth: None,
                    has_iso_ownership: true,
                }
            }
            Expr::Switch { scrutinee, arms } => {
                let sv = self.check_expr(ctx, scrutinee, None);
                if sv.is_secret {
                    self.diags.error(
                        "DK-E920",
                        "secret",
                        "`match` scrutinee cannot depend on `secret` data",
                        arena.expr_span(scrutinee),
                    );
                }
                self.consume_if_affine(ctx, scrutinee);
                let mut res_ty = expected.cloned().unwrap_or(BckTy::Unknown);
                let mut secret = false;
                let mut origin = SliceOrigin::None;
                for arm in arms {
                    let av = self.check_expr(ctx, arm.value, expected);
                    if matches!(res_ty, BckTy::Unknown) {
                        res_ty = av.ty;
                    }
                    secret |= av.is_secret;
                    origin = origin.combine(av.origin);
                }
                BckVal {
                    ty: res_ty,
                    cap: None,
                    is_secret: secret,
                    origin,
                    is_mutable_place: false,
                    local_owner_depth: None,
                    has_iso_ownership: true,
                }
            }
            Expr::IsPattern {
                scrutinee, kind, ..
            } => {
                let sv = self.check_expr(ctx, scrutinee, None);
                if sv.is_secret {
                    self.diags.error(
                        "DK-E920",
                        "secret",
                        "pattern test cannot inspect `secret` data",
                        span,
                    );
                }
                let _ = kind;
                BckVal::rvalue(BckTy::Bool)
            }
            Expr::OutVar(_) | Expr::Query { .. } | Expr::Lambda { .. } => BckVal::unknown(),
        }
    }

    fn check_none_lit(&mut self, expected: Option<&BckTy>, span: Span) -> BckVal {
        match expected {
            Some(BckTy::Optional(inner)) => BckVal::rvalue(BckTy::Optional(inner.clone())),
            Some(BckTy::Unknown) => {
                BckVal::rvalue(BckTy::Optional(Box::new(BckQualTy::plain(BckTy::Unknown))))
            }
            Some(other) => {
                self.diags.error(
                    "DK-E303",
                    "type",
                    format!(
                        "`none` has optional type `T?`, cannot be used where `{}` is expected",
                        other.display_bck()
                    ),
                    span,
                );
                BckVal::unknown()
            }
            None => {
                self.diags.error(
                    "DK-E303",
                    "type",
                    "`none` requires an explicit optional type annotation `T?`",
                    span,
                );
                BckVal::rvalue(BckTy::Optional(Box::new(BckQualTy::plain(BckTy::Unknown))))
            }
        }
    }

    fn check_ident_expr(
        &mut self,
        ctx: &mut FnCheckCtx,
        name: &str,
        expected: Option<&BckTy>,
        span: Span,
    ) -> BckVal {
        if name == "None" {
            return self.check_none_lit(expected, span);
        }

        // 1. Local or parameter binding.
        if let Some(binding) = ctx.lookup(name).cloned() {
            if ctx.moved_vars.contains(name) {
                self.diags.error(
                    "DK-E315",
                    "affine",
                    format!("use of moved affine `iso` value `{name}`"),
                    span,
                );
            }
            let local_owner_depth = if !binding.is_param
                && matches!(
                    binding.qly.ty,
                    BckTy::Columnar { .. } | BckTy::Topology { .. } | BckTy::SpscRing { .. }
                ) {
                Some(binding.scope_depth)
            } else {
                None
            };
            let has_iso_ownership = binding.qly.cap == Some(OwnershipCap::Iso)
                || (!binding.is_param
                    && !matches!(binding.qly.cap, Some(OwnershipCap::Mut | OwnershipCap::Val)));
            let is_secret = binding.qly.is_secret;
            return BckVal {
                ty: binding.qly.ty,
                cap: binding.qly.cap,
                is_secret,
                origin: binding.origin,
                is_mutable_place: binding.is_mutable,
                local_owner_depth,
                has_iso_ownership,
            };
        }

        // 2. Module constant.
        if let Some(cqly) = self.const_types.get(name).cloned() {
            let is_secret = cqly.is_secret;
            return BckVal {
                ty: cqly.ty,
                cap: cqly.cap,
                is_secret,
                origin: SliceOrigin::None,
                is_mutable_place: false,
                local_owner_depth: None,
                has_iso_ownership: true,
            };
        }

        // 3. Expected variant type nullary constructor (`fail Expired`, `let f : Flag := On`).
        if let Some(BckTy::Variant {
            name: exp_vname,
            type_args: exp_targs,
        }) = expected
        {
            if let Some(vinfo) = self.variants.get(exp_vname).cloned() {
                if let Some(&aidx) = vinfo.arm_map.get(name) {
                    let arm = &vinfo.arms[aidx];
                    if !arm.fields.is_empty() {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!(
                                "variant constructor `{exp_vname}.{name}` expects {} argument(s), found 0",
                                arm.fields.len()
                            ),
                            span,
                        );
                    }
                    let out_ty = BckTy::Variant {
                        name: exp_vname.clone(),
                        type_args: exp_targs.clone(),
                    };
                    return BckVal::rvalue(out_ty);
                }
            }
        }

        // 4. Unqualified nullary variant arm across module variants.
        if let Some(owners) = self.unqualified_arms.get(name).cloned() {
            if owners.len() == 1 {
                let vname = &owners[0];
                if let Some(vinfo) = self.variants.get(vname) {
                    if let Some(&aidx) = vinfo.arm_map.get(name) {
                        let arm = &vinfo.arms[aidx];
                        if !arm.fields.is_empty() {
                            self.diags.error(
                                "DK-E303",
                                "arity",
                                format!(
                                    "variant constructor `{vname}.{name}` expects {} argument(s), found 0",
                                    arm.fields.len()
                                ),
                                span,
                            );
                        }
                        let targs = vec![BckQualTy::plain(BckTy::Unknown); vinfo.type_params.len()];
                        let out_ty = BckTy::Variant {
                            name: vname.clone(),
                            type_args: targs,
                        };
                        return BckVal::rvalue(out_ty);
                    }
                }
            }
        }

        if name == "result" && !ctx.in_contract {
            self.diags.error(
                "DK-E302",
                "name",
                "`result` is only visible inside `ensure` postcondition clauses",
                span,
            );
            return BckVal::unknown();
        }

        self.diags.error(
            "DK-E302",
            "name",
            format!("unknown identifier `{name}`"),
            span,
        );
        BckVal::unknown()
    }

    fn check_morph_expr(
        &mut self,
        ctx: &mut FnCheckCtx,
        eid: ExprId,
        src_eid: ExprId,
        target_state: &str,
        span: Span,
    ) -> BckVal {
        let src_val = self.check_expr(ctx, src_eid, None);
        if matches!(src_val.ty, BckTy::Unknown) {
            return BckVal::unknown();
        }

        // Morph requires `iso` ownership of a `schema` value.
        if src_val.cap != Some(OwnershipCap::Iso) {
            self.diags.error(
                "DK-E317",
                "typestate",
                format!(
                    "typestate morph `@{target_state}` requires an `iso` schema binding, found `{}`",
                    src_val.ty.display_bck()
                ),
                span,
            );
        }

        let BckTy::Schema {
            ref name,
            ref brand,
            state: ref cur_state,
        } = src_val.ty
        else {
            self.diags.error(
                "DK-E317",
                "typestate",
                format!(
                    "typestate morph `@{target_state}` requires a `schema` value, found `{}`",
                    src_val.ty.display_bck()
                ),
                span,
            );
            return BckVal::unknown();
        };

        let Some(target_set) = self.state_to_set.get(target_state).cloned() else {
            self.diags.error(
                "DK-E317",
                "typestate",
                format!("unknown target typestate `@{target_state}`"),
                span,
            );
            return BckVal::unknown();
        };

        if let Some(cs) = cur_state {
            if let Some(cur_set) = self.state_to_set.get(cs) {
                if cur_set != &target_set {
                    self.diags.error(
                        "DK-E317",
                        "typestate",
                        format!(
                            "cannot morph `{name}@{cs}` (state set `{cur_set}`) into `@{target_state}` (state set `{target_set}`)"
                        ),
                        span,
                    );
                }
            }
        }

        let Some(sinfo) = self.schemas.get(name).cloned() else {
            return BckVal::unknown();
        };
        if self.is_schema_opaque_in_ns(&sinfo, ctx.origin_ns.as_deref()) {
            self.diags.error(
                "DK-E333",
                "visibility",
                format!("cannot morph external opaque schema `{name}` outside its defining module"),
                span,
            );
            return BckVal::unknown();
        }

        // Extract field updates from `Expr::StructLit` or `Expr::Call`.
        let updates: Vec<(String, ExprId)> = match self.module.arena.expr(eid).clone() {
            Expr::StructLit { fields, .. } => fields
                .into_iter()
                .map(|(fsym, veid)| (self.module.arena.text.resolve(fsym).to_string(), veid))
                .collect(),
            Expr::Call { args, .. } => {
                let labels = self
                    .module
                    .arena
                    .call_arg_labels
                    .get(&eid)
                    .cloned()
                    .unwrap_or_default();
                args.into_iter()
                    .enumerate()
                    .filter_map(|(idx, aeid)| {
                        let lbl = labels.get(idx).and_then(|l| l.clone())?;
                        Some((lbl, aeid))
                    })
                    .collect()
            }
            _ => Vec::new(),
        };

        let mut combined_origin = src_val.origin;
        let mut any_secret = src_val.is_secret;
        let mut seen_fields = BTreeSet::new();
        for (fname, veid) in updates {
            let vspan = self.module.arena.expr_span(veid);
            if !seen_fields.insert(fname.clone()) {
                self.diags.error(
                    "DK-E303",
                    "schema",
                    format!("duplicate field update `@{fname}` in morph `@{target_state}`"),
                    vspan,
                );
                continue;
            }
            let Some(&fidx) = sinfo.field_map.get(&fname) else {
                self.diags.error(
                    "DK-E302",
                    "schema",
                    format!("unknown field `{fname}` on schema `{name}`"),
                    vspan,
                );
                let _ = self.check_expr(ctx, veid, None);
                continue;
            };
            let finfo = &sinfo.fields[fidx];
            let fval = self.check_expr(ctx, veid, Some(&finfo.qly.ty));
            if finfo.qly.cap == Some(OwnershipCap::Iso) {
                self.consume_for_iso(ctx, veid, vspan);
            } else {
                self.consume_if_affine(ctx, veid);
            }
            self.verify_assignable(&finfo.qly, &fval, vspan);
            combined_origin = combined_origin.combine(fval.origin);
            any_secret |= fval.is_secret;
        }

        // Consuming `src_eid` marks the source `iso` variable moved.
        self.consume_if_affine_checked(ctx, src_eid, span);
        self.resolved_struct_lits.insert(eid, name.clone());

        let out_ty = BckTy::Schema {
            name: name.clone(),
            brand: brand.clone(),
            state: Some(target_state.to_string()),
        };
        let is_secret = any_secret || self.type_contains_secret(&out_ty);
        BckVal {
            ty: out_ty,
            cap: Some(OwnershipCap::Iso),
            is_secret,
            origin: combined_origin,
            is_mutable_place: false,
            local_owner_depth: None,
            has_iso_ownership: true,
        }
    }

    fn check_link_deref(
        &mut self,
        ctx: &mut FnCheckCtx,
        base: ExprId,
        field_name: &str,
        for_write: bool,
        span: Span,
    ) -> BckVal {
        let base_val = self.check_expr(ctx, base, None);
        if matches!(base_val.ty, BckTy::Unknown) {
            return BckVal::unknown();
        }
        if let BckTy::Optional(inner) = &base_val.ty {
            if matches!(inner.ty, BckTy::Link { .. }) {
                self.diags.error(
                    "DK-E303",
                    "link",
                    format!(
                        "cannot dereference optional `{}` with `~>`; unwrap with `match` first",
                        base_val.ty.display_bck()
                    ),
                    span,
                );
                return BckVal::unknown();
            }
        }
        let BckTy::Link {
            ref target,
            ref brand,
        } = base_val.ty
        else {
            self.diags.error(
                "DK-E303",
                "link",
                format!(
                    "`~>` link dereference requires `Link[T @G]`, found `{}`",
                    base_val.ty.display_bck()
                ),
                span,
            );
            return BckVal::unknown();
        };

        if let Some(b) = brand {
            match ctx.has_pool_for_brand(b) {
                None => {
                    self.diags.error(
                        "DK-E330",
                        "brand",
                        format!(
                            "no `topology[{target}] @{b}` pool with matching brand `@{b}` in scope for `~>` dereference"
                        ),
                        span,
                    );
                }
                Some(false) if for_write => {
                    self.diags.error(
                        "DK-E306",
                        "ownership",
                        format!(
                            "mutating `{target}.{field_name}` through `~>` requires `mut topology[{target}] @{b}` permission"
                        ),
                        span,
                    );
                }
                Some(_) => {}
            }
        } else {
            self.diags.error(
                "DK-E330",
                "brand",
                format!(
                    "unbranded `Link[{target}]` cannot be dereferenced without a pool brand `@G`"
                ),
                span,
            );
        }

        let Some(sinfo) = self.schemas.get(target).cloned() else {
            return BckVal::unknown();
        };
        if self.is_schema_opaque_in_ns(&sinfo, ctx.origin_ns.as_deref()) {
            self.diags.error(
                "DK-E333",
                "visibility",
                format!(
                    "field `{field_name}` of external schema `{target}` is opaque; project through an exported `pick` schema"
                ),
                span,
            );
            return BckVal::unknown();
        }
        let Some(&fidx) = sinfo.field_map.get(field_name) else {
            self.diags.error(
                "DK-E302",
                "schema",
                format!("unknown field `{field_name}` on schema `{target}`"),
                span,
            );
            return BckVal::unknown();
        };
        let finfo = &sinfo.fields[fidx];
        let mut fty = finfo.qly.ty.clone();
        if let Some(ref schema_b) = sinfo.brand_param {
            let sub_b = brand.as_deref().unwrap_or("__unbranded_schema");
            fty = fty.with_substituted_brand(schema_b, sub_b);
        }
        BckVal {
            ty: fty,
            cap: finfo.qly.cap,
            is_secret: base_val.is_secret || finfo.qly.is_secret,
            origin: SliceOrigin::None,
            is_mutable_place: for_write,
            local_owner_depth: None,
            has_iso_ownership: finfo.qly.cap == Some(OwnershipCap::Iso),
        }
    }

    fn check_field_expr(
        &mut self,
        ctx: &mut FnCheckCtx,
        base: ExprId,
        field_name: &str,
        span: Span,
    ) -> BckVal {
        // Qualified variant nullary constructor: `Flag.On`, `AppErr.Expired`.
        if let Expr::Ident(bsym) = *self.module.arena.expr(base) {
            let bname = self.module.arena.text.resolve(bsym);
            if ctx.lookup(bname).is_none() && !self.const_types.contains_key(bname) {
                if let Some(vinfo) = self.variants.get(bname).cloned() {
                    let Some(&aidx) = vinfo.arm_map.get(field_name) else {
                        self.diags.error(
                            "DK-E302",
                            "variant",
                            format!("unknown arm `{field_name}` on variant `{bname}`"),
                            span,
                        );
                        return BckVal::unknown();
                    };
                    let arm = &vinfo.arms[aidx];
                    if !arm.fields.is_empty() {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!(
                                "variant constructor `{bname}.{field_name}` expects {} argument(s), found 0",
                                arm.fields.len()
                            ),
                            span,
                        );
                    }
                    let targs = vec![BckQualTy::plain(BckTy::Unknown); vinfo.type_params.len()];
                    let out_ty = BckTy::Variant {
                        name: bname.to_string(),
                        type_args: targs,
                    };
                    return BckVal::rvalue(out_ty);
                }
            }
        }

        let bval = self.check_expr(ctx, base, None);
        let cur_ns = ctx.origin_ns.clone();
        self.resolve_member_field(
            &bval.ty,
            field_name,
            bval.is_secret,
            bval.origin,
            bval.is_mutable_place,
            cur_ns.as_deref(),
            span,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_member_field(
        &mut self,
        recv_ty: &BckTy,
        field_name: &str,
        recv_secret: bool,
        recv_origin: SliceOrigin,
        recv_mutable: bool,
        current_ns: Option<&str>,
        span: Span,
    ) -> BckVal {
        let usize_ty = BckTy::Int {
            kind: IntKind::Usize,
            unit: BckUnitDim::dimensionless(),
        };
        match recv_ty {
            BckTy::Unknown => BckVal::unknown(),
            BckTy::Slice(_)
            | BckTy::Columnar { .. }
            | BckTy::Topology { .. }
            | BckTy::SpscRing { .. }
            | BckTy::Lines
            | BckTy::Str => {
                if field_name == "len" {
                    let mut out = BckVal::rvalue(usize_ty);
                    out.is_secret = recv_secret;
                    return out;
                }
                if field_name == "is_empty" {
                    let mut out = BckVal::rvalue(BckTy::Bool);
                    out.is_secret = recv_secret;
                    return out;
                }
                self.diags.error(
                    "DK-E302",
                    "field",
                    format!(
                        "unknown field `{field_name}` on `{}`",
                        recv_ty.display_bck()
                    ),
                    span,
                );
                BckVal::unknown()
            }
            BckTy::Schema { name, brand, .. } => {
                let Some(sinfo) = self.schemas.get(name).cloned() else {
                    return BckVal::unknown();
                };
                if self.is_schema_opaque_in_ns(&sinfo, current_ns) {
                    self.diags.error(
                        "DK-E333",
                        "visibility",
                        format!(
                            "field `{field_name}` of external schema `{name}` is opaque; project through an exported `pick` schema"
                        ),
                        span,
                    );
                    return BckVal::unknown();
                }
                let Some(&fidx) = sinfo.field_map.get(field_name) else {
                    if let Some(ref base_name) = sinfo.pick_base {
                        if self
                            .schemas
                            .get(base_name)
                            .is_some_and(|b| b.field_map.contains_key(field_name))
                        {
                            self.diags.error(
                                "DK-E333",
                                "visibility",
                                format!(
                                    "field `{field_name}` of `{base_name}` is opaque on `pick` projection `{name}`"
                                ),
                                span,
                            );
                            return BckVal::unknown();
                        }
                    }
                    self.diags.error(
                        "DK-E302",
                        "schema",
                        format!("unknown field `{field_name}` on schema `{name}`"),
                        span,
                    );
                    return BckVal::unknown();
                };
                let finfo = &sinfo.fields[fidx];
                let mut fty = finfo.qly.ty.clone();
                if let Some(ref sb) = sinfo.brand_param {
                    let sub_b = brand.as_deref().unwrap_or("__unbranded_schema");
                    fty = fty.with_substituted_brand(sb, sub_b);
                }
                BckVal {
                    ty: fty,
                    cap: finfo.qly.cap,
                    is_secret: recv_secret || finfo.qly.is_secret,
                    origin: recv_origin,
                    is_mutable_place: recv_mutable,
                    local_owner_depth: None,
                    has_iso_ownership: finfo.qly.cap == Some(OwnershipCap::Iso),
                }
            }
            BckTy::Link { target, .. } => {
                self.diags.error(
                    "DK-E303",
                    "link",
                    format!(
                        "use `~>` instead of `.` to dereference field `{field_name}` through `Link[{target} ...]`"
                    ),
                    span,
                );
                BckVal::unknown()
            }
            other => {
                self.diags.error(
                    "DK-E302",
                    "field",
                    format!("type `{}` has no field `{field_name}`", other.display_bck()),
                    span,
                );
                BckVal::unknown()
            }
        }
    }

    fn check_binary_expr(
        &mut self,
        ctx: &mut FnCheckCtx,
        op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
        expected: Option<&BckTy>,
        span: Span,
    ) -> BckVal {
        match op {
            BinaryOp::And | BinaryOp::Or | BinaryOp::Implies => {
                let lv = self.check_expr(ctx, lhs, Some(&BckTy::Bool));
                let rv = self.check_expr(ctx, rhs, Some(&BckTy::Bool));
                if !matches!(lv.ty, BckTy::Bool | BckTy::Unknown) {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "logical operator requires `bool` operands, found `{}`",
                            lv.ty.display_bck()
                        ),
                        self.module.arena.expr_span(lhs),
                    );
                }
                if !matches!(rv.ty, BckTy::Bool | BckTy::Unknown) {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "logical operator requires `bool` operands, found `{}`",
                            rv.ty.display_bck()
                        ),
                        self.module.arena.expr_span(rhs),
                    );
                }
                let mut out = BckVal::rvalue(BckTy::Bool);
                out.is_secret = lv.is_secret || rv.is_secret;
                out
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let lv = self.check_expr(ctx, lhs, None);
                let rv = self.check_expr(ctx, rhs, Some(&lv.ty));
                let secret = lv.is_secret
                    || rv.is_secret
                    || self.type_contains_secret(&lv.ty)
                    || self.type_contains_secret(&rv.ty);
                if secret
                    && (is_short_circuit_aggregate(&lv.ty) || is_short_circuit_aggregate(&rv.ty))
                {
                    self.diags.error(
                        "DK-E920",
                        "secret",
                        "non-constant-time equality comparison on `secret` aggregate branches on secret data; use `secret_eq`",
                        span,
                    );
                }
                self.check_comparison_operands(op, &lv.ty, &rv.ty, span);
                let mut out = BckVal::rvalue(BckTy::Bool);
                out.is_secret = secret;
                out
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let lv = self.check_expr(ctx, lhs, None);
                let rv = self.check_expr(ctx, rhs, Some(&lv.ty));
                let secret = lv.is_secret
                    || rv.is_secret
                    || self.type_contains_secret(&lv.ty)
                    || self.type_contains_secret(&rv.ty);
                if secret
                    && (is_short_circuit_aggregate(&lv.ty) || is_short_circuit_aggregate(&rv.ty))
                {
                    self.diags.error(
                        "DK-E920",
                        "secret",
                        "relational ordering on `secret` aggregate violates constant-time discipline",
                        span,
                    );
                    let mut out = BckVal::rvalue(BckTy::Bool);
                    out.is_secret = true;
                    return out;
                }
                self.check_ordering_operands(&lv.ty, &rv.ty, span);
                let mut out = BckVal::rvalue(BckTy::Bool);
                out.is_secret = secret;
                out
            }
            BinaryOp::Coalesce => {
                let lv = self.check_expr(ctx, lhs, None);
                if lv.is_secret {
                    self.diags.error(
                        "DK-E920",
                        "secret",
                        "coalescing `secret` optional branches on secret presence tag",
                        span,
                    );
                }
                let (inner_ty, inner_sec) = match lv.ty {
                    BckTy::Optional(inner) => (inner.ty, inner.is_secret),
                    other => (other, false),
                };
                let rv = self.check_expr(ctx, rhs, Some(&inner_ty));
                let mut out = BckVal::rvalue(inner_ty);
                out.is_secret = lv.is_secret || inner_sec || rv.is_secret;
                out.origin = lv.origin.combine(rv.origin);
                out
            }
            _ => {
                let hint = match op {
                    BinaryOp::Add | BinaryOp::Sub => expected,
                    _ => None,
                };
                let lv = self.check_expr(ctx, lhs, hint);
                let rhs_hint = match op {
                    BinaryOp::Add | BinaryOp::Sub => Some(&lv.ty),
                    _ => None,
                };
                let rv = self.check_expr(ctx, rhs, rhs_hint);
                let ty = self.check_numeric_binary(op, &lv.ty, &rv.ty, span);
                let mut out = BckVal::rvalue(ty);
                out.is_secret = lv.is_secret || rv.is_secret;
                out
            }
        }
    }

    fn check_comparison_operands(&mut self, _op: BinaryOp, lt: &BckTy, rt: &BckTy, span: Span) {
        if matches!(lt, BckTy::Unknown) || matches!(rt, BckTy::Unknown) {
            return;
        }
        if (is_link_or_opt_link(lt) && is_int_like(rt))
            || (is_int_like(lt) && is_link_or_opt_link(rt))
        {
            self.diags.error(
                "DK-E328",
                "link",
                "unforgeable `Link[T @G]` cannot be compared with an integer",
                span,
            );
            return;
        }
        if let (Some(lu), Some(ru)) = (lt.unit_dim(), rt.unit_dim()) {
            if lu != ru {
                self.diags.error(
                    "DK-E312",
                    "unit",
                    format!(
                        "unit mismatch in comparison: `{}` vs `{}`",
                        lt.display_bck(),
                        rt.display_bck()
                    ),
                    span,
                );
                return;
            }
        }
        if is_brand_mismatch(lt, rt) {
            self.diags.error(
                "DK-E330",
                "brand",
                format!(
                    "cannot compare links/pools of distinct brands: `{}` vs `{}`",
                    lt.display_bck(),
                    rt.display_bck()
                ),
                span,
            );
            return;
        }
        if !self.types_comparable(lt, rt) {
            self.diags.error(
                "DK-E303",
                "type",
                format!(
                    "cannot compare incompatible types `{}` and `{}`",
                    lt.display_bck(),
                    rt.display_bck()
                ),
                span,
            );
        }
    }

    fn check_ordering_operands(&mut self, lt: &BckTy, rt: &BckTy, span: Span) {
        if matches!(lt, BckTy::Unknown) || matches!(rt, BckTy::Unknown) {
            return;
        }
        if is_link_or_opt_link(lt) || is_link_or_opt_link(rt) {
            self.diags.error(
                "DK-E328",
                "link",
                "unforgeable `Link[T @G]` does not support relational ordering",
                span,
            );
            return;
        }
        let (Some(lu), Some(ru)) = (lt.unit_dim(), rt.unit_dim()) else {
            self.diags.error(
                "DK-E303",
                "type",
                format!(
                    "ordering comparison requires numeric operands, found `{}` and `{}`",
                    lt.display_bck(),
                    rt.display_bck()
                ),
                span,
            );
            return;
        };
        if lu != ru {
            self.diags.error(
                "DK-E312",
                "unit",
                format!(
                    "unit mismatch in comparison: `{}` vs `{}`",
                    lt.display_bck(),
                    rt.display_bck()
                ),
                span,
            );
            return;
        }
        if self.common_numeric_base(lt, rt).is_none() {
            self.diags.error(
                "DK-E303",
                "type",
                format!(
                    "incompatible numeric types in comparison: `{}` and `{}`",
                    lt.display_bck(),
                    rt.display_bck()
                ),
                span,
            );
        }
    }

    fn check_numeric_binary(&mut self, op: BinaryOp, lt: &BckTy, rt: &BckTy, span: Span) -> BckTy {
        if matches!(lt, BckTy::Unknown) || matches!(rt, BckTy::Unknown) {
            return BckTy::Unknown;
        }
        if is_link_or_opt_link(lt) || is_link_or_opt_link(rt) {
            self.diags.error(
                "DK-E328",
                "link",
                "unforgeable `Link[T @G]` does not support pointer/integer arithmetic",
                span,
            );
            return BckTy::Unknown;
        }

        let (Some(lu), Some(ru)) = (lt.unit_dim(), rt.unit_dim()) else {
            self.diags.error(
                "DK-E303",
                "type",
                format!(
                    "arithmetic operator cannot be applied to `{}` and `{}`",
                    lt.display_bck(),
                    rt.display_bck()
                ),
                span,
            );
            return BckTy::Unknown;
        };

        let result_unit = match op {
            BinaryOp::Add
            | BinaryOp::Sub
            | BinaryOp::AddWrap
            | BinaryOp::SubWrap
            | BinaryOp::AddSat
            | BinaryOp::SubSat => {
                if lu != ru {
                    self.diags.error(
                        "DK-E312",
                        "unit",
                        format!(
                            "unit mismatch in `{}`: `{}` vs `{}`",
                            if matches!(op, BinaryOp::Add | BinaryOp::AddWrap | BinaryOp::AddSat) {
                                "+"
                            } else {
                                "-"
                            },
                            lt.display_bck(),
                            rt.display_bck()
                        ),
                        span,
                    );
                    return BckTy::Unknown;
                }
                lu.clone()
            }
            BinaryOp::Mul | BinaryOp::MulWrap | BinaryOp::MulSat => {
                lu.mul(ru).unwrap_or_else(BckUnitDim::dimensionless)
            }
            BinaryOp::Div => lu.div(ru).unwrap_or_else(BckUnitDim::dimensionless),
            BinaryOp::Rem => {
                if !ru.is_dimensionless() && lu != ru {
                    self.diags.error(
                        "DK-E312",
                        "unit",
                        format!(
                            "unit mismatch in `%`: `{}` vs `{}`",
                            lt.display_bck(),
                            rt.display_bck()
                        ),
                        span,
                    );
                    return BckTy::Unknown;
                }
                lu.clone()
            }
            _ => {
                if !lu.is_dimensionless() || !ru.is_dimensionless() {
                    self.diags.error(
                        "DK-E312",
                        "unit",
                        "bitwise operator requires dimensionless integers",
                        span,
                    );
                    return BckTy::Unknown;
                }
                BckUnitDim::dimensionless()
            }
        };

        match self.common_numeric_base(lt, rt) {
            Some(NumericBase::Int(kind)) => BckTy::Int {
                kind,
                unit: result_unit,
            },
            Some(NumericBase::IntLit(signed_only)) => BckTy::IntLit {
                signed_only,
                unit: result_unit,
            },
            Some(NumericBase::Float(bits)) => BckTy::Float {
                bits,
                unit: result_unit,
            },
            Some(NumericBase::FloatLit) => BckTy::FloatLit { unit: result_unit },
            None => {
                self.diags.error(
                    "DK-E303",
                    "type",
                    format!(
                        "incompatible numeric operand types `{}` and `{}`",
                        lt.display_bck(),
                        rt.display_bck()
                    ),
                    span,
                );
                BckTy::Unknown
            }
        }
    }

    fn common_numeric_base(&self, lt: &BckTy, rt: &BckTy) -> Option<NumericBase> {
        match (lt, rt) {
            (BckTy::Int { kind: ka, .. }, BckTy::Int { kind: kb, .. }) => {
                ka.common_with(*kb).map(NumericBase::Int)
            }
            (BckTy::Int { kind, .. }, BckTy::IntLit { signed_only, .. })
            | (BckTy::IntLit { signed_only, .. }, BckTy::Int { kind, .. }) => {
                if *signed_only && !kind.is_signed() {
                    None
                } else {
                    Some(NumericBase::Int(*kind))
                }
            }
            (
                BckTy::IntLit {
                    signed_only: sa, ..
                },
                BckTy::IntLit {
                    signed_only: sb, ..
                },
            ) => Some(NumericBase::IntLit(*sa || *sb)),
            (BckTy::Float { bits: ba, .. }, BckTy::Float { bits: bb, .. }) if ba == bb => {
                Some(NumericBase::Float(*ba))
            }
            (BckTy::Float { bits, .. }, BckTy::FloatLit { .. })
            | (BckTy::FloatLit { .. }, BckTy::Float { bits, .. }) => {
                Some(NumericBase::Float(*bits))
            }
            (BckTy::FloatLit { .. }, BckTy::FloatLit { .. }) => Some(NumericBase::FloatLit),
            _ => None,
        }
    }

    fn check_call_expr(
        &mut self,
        ctx: &mut FnCheckCtx,
        call_eid: ExprId,
        callee: ExprId,
        args: &[ExprId],
        expected: Option<&BckTy>,
        span: Span,
    ) -> BckVal {
        let arena = &self.module.arena;
        let is_pipe_try = arena.pipe_try_exprs.contains(&call_eid);
        let is_pipe = is_pipe_try || arena.pipe_exprs.contains(&call_eid);
        let labels = arena
            .call_arg_labels
            .get(&call_eid)
            .cloned()
            .unwrap_or_default();

        // Extract callee shape (`Ident`, `GenericInst`, or `Field`).
        match arena.expr(callee).clone() {
            Expr::Ident(sym) => {
                let cname = arena.text.resolve(sym).to_string();
                self.dispatch_named_call(
                    ctx,
                    call_eid,
                    &cname,
                    &[],
                    args,
                    &labels,
                    is_pipe,
                    is_pipe_try,
                    expected,
                    span,
                )
            }
            Expr::GenericInst { name, type_args } => {
                let cname = arena.text.resolve(name).to_string();
                self.dispatch_named_call(
                    ctx,
                    call_eid,
                    &cname,
                    &type_args,
                    args,
                    &labels,
                    is_pipe,
                    is_pipe_try,
                    expected,
                    span,
                )
            }
            Expr::Field { base, field } => {
                let mname = arena.text.resolve(field).to_string();
                // 1. Check ambient capability namespaces (`Console`, `Clock`, `Net`, `Store`, `Fs`, `Env`, `Mmio`)
                //    and qualified variant constructors (`ParseErr.Truncated(...)`).
                if let Expr::Ident(bsym) = *arena.expr(base) {
                    let bname = arena.text.resolve(bsym).to_string();
                    if ctx.lookup(&bname).is_none() && !self.const_types.contains_key(&bname) {
                        if matches!(
                            bname.as_str(),
                            "Console" | "Clock" | "Net" | "Store" | "Fs" | "Env"
                        ) || self.effects.contains_key(&bname)
                        {
                            return self.check_capability_namespace_call(
                                ctx,
                                &bname,
                                &mname,
                                args,
                                &labels,
                                is_pipe_try,
                                span,
                            );
                        }
                        if self.variants.contains_key(&bname) {
                            return self.check_variant_constructor_call(
                                ctx, &bname, &mname, args, &labels, expected, span,
                            );
                        }
                    }
                }
                // 2. Receiver method call (`buf.u32_le(0)`, `pool.mint(n)`, `local.as_slice()`, etc.).
                self.check_method_call(ctx, base, &mname, args, &labels, is_pipe_try, span)
            }
            _ => {
                let _ = self.check_expr(ctx, callee, None);
                for &a in args {
                    let _ = self.check_expr(ctx, a, None);
                }
                BckVal::unknown()
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_named_call(
        &mut self,
        ctx: &mut FnCheckCtx,
        call_eid: ExprId,
        cname: &str,
        explicit_type_args: &[String],
        args: &[ExprId],
        labels: &[Option<String>],
        is_pipe: bool,
        is_pipe_try: bool,
        expected: Option<&BckTy>,
        span: Span,
    ) -> BckVal {
        // 1. Built-in free constructors & intrinsics (`some`/`Some`, `secret_eq`, `columnar_new`,
        //    `pool`/`topology_new`, `panic`/`unreachable`).
        if matches!(cname, "panic" | "unreachable" | "abort") {
            for &a in args {
                let av = self.check_expr(ctx, a, None);
                if av.is_secret {
                    self.diags.error(
                        "DK-E922",
                        "secret",
                        format!("cannot pass `secret` message to `{cname}`"),
                        self.module.arena.expr_span(a),
                    );
                }
            }
            return BckVal::rvalue(BckTy::Unit);
        }

        if cname == "some" || cname == "Some" {
            if args.len() != 1 {
                self.diags.error(
                    "DK-E303",
                    "arity",
                    format!("`{cname}(expr)` expects 1 argument, found {}", args.len()),
                    span,
                );
                return BckVal::unknown();
            }
            let inner_exp = match expected {
                Some(BckTy::Optional(t)) => Some(&t.ty),
                _ => None,
            };
            let v = self.eval_pipe_first_arg(ctx, args[0], inner_exp, is_pipe_try);
            self.consume_if_affine(ctx, args[0]);
            let inner_qly = BckQualTy {
                ty: v.ty.materialize_default(),
                cap: v.cap,
                is_secret: v.is_secret,
            };
            return BckVal {
                ty: BckTy::Optional(Box::new(inner_qly)),
                cap: v.cap,
                is_secret: v.is_secret,
                origin: v.origin,
                is_mutable_place: false,
                local_owner_depth: None,
                has_iso_ownership: v.has_iso_ownership,
            };
        }

        if cname == "secret_eq" {
            if args.len() != 2 {
                self.diags.error(
                    "DK-E303",
                    "arity",
                    format!(
                        "`secret_eq(a, b)` expects 2 arguments, found {}",
                        args.len()
                    ),
                    span,
                );
                return BckVal::rvalue(BckTy::Bool);
            }
            let va = self.eval_pipe_first_arg(ctx, args[0], None, is_pipe_try);
            let vb = self.check_expr(ctx, args[1], Some(&va.ty));
            if !self.types_comparable_ignoring_secret(&va.ty, &vb.ty)
                && !matches!(va.ty, BckTy::Unknown)
                && !matches!(vb.ty, BckTy::Unknown)
            {
                self.diags.error(
                    "DK-E303",
                    "type",
                    format!(
                        "`secret_eq` requires operands of matching type, found `{}` and `{}`",
                        va.ty.display_bck(),
                        vb.ty.display_bck()
                    ),
                    span,
                );
            }
            return BckVal::rvalue(BckTy::Bool);
        }

        if cname == "Link" {
            for &a in args {
                let _ = self.check_expr(ctx, a, None);
            }
            self.diags.error(
                "DK-E328",
                "link",
                "unforgeable `Link[T @G]` cannot be constructed directly; mint from a `topology` pool",
                span,
            );
            return BckVal::unknown();
        }

        if matches!(cname, "pool" | "topology_new" | "sealed_pool") {
            if !args.is_empty() {
                self.diags.error(
                    "DK-E303",
                    "arity",
                    format!("`{cname}()` expects 0 arguments, found {}", args.len()),
                    span,
                );
            }
            let pool_ty = if let Some(BckTy::Topology { elem, cap, brand }) = expected {
                if cap.is_none() {
                    ctx.has_growable_alloc = true;
                }
                BckTy::Topology {
                    elem: elem.clone(),
                    cap: cap.clone(),
                    brand: brand.clone(),
                }
            } else if let Some(first_ta) = explicit_type_args.first() {
                let (elem_name, arg_brand) = split_target_and_brand(first_ta);
                let cap = explicit_type_args.get(1).map(|c| c.trim().to_string());
                if cap.is_none() {
                    ctx.has_growable_alloc = true;
                }
                BckTy::Topology {
                    elem: elem_name,
                    cap,
                    brand: arg_brand,
                }
            } else {
                BckTy::Unknown
            };
            let mut v = BckVal::rvalue(pool_ty);
            v.local_owner_depth = Some(ctx.scopes.len());
            v.origin = SliceOrigin::Local(ctx.scopes.len());
            return v;
        }

        if matches!(cname, "columnar_fixed" | "spsc_new" | "ring_new") {
            if !args.is_empty() {
                self.diags.error(
                    "DK-E303",
                    "arity",
                    format!("`{cname}()` expects 0 arguments, found {}", args.len()),
                    span,
                );
            }
            let out_ty = expected.cloned().unwrap_or(BckTy::Unknown);
            let mut v = BckVal::rvalue(out_ty);
            v.local_owner_depth = Some(ctx.scopes.len());
            v.origin = SliceOrigin::Local(ctx.scopes.len());
            return v;
        }

        if cname == "columnar_new" {
            ctx.has_growable_alloc = true;
            if ctx.is_isr {
                self.diags.error(
                    "DK-E339",
                    "isr",
                    "`@isr` interrupt handler cannot call `columnar_new` (growable allocation forbidden in ISR)",
                    span,
                );
            } else if self.profile == ExecProfile::Freestanding {
                self.diags.error(
                    "DK-E338",
                    "profile",
                    "`@profile(freestanding)` forbids growable `columnar_new` allocation",
                    span,
                );
            }
            if !args.is_empty() {
                self.diags.error(
                    "DK-E303",
                    "arity",
                    format!(
                        "`columnar_new[T]()` expects 0 arguments, found {}",
                        args.len()
                    ),
                    span,
                );
            }
            let generics = ScopeGenerics {
                type_params: BTreeSet::new(),
                const_params: BTreeSet::new(),
                brands: ctx.all_known_brands(),
            };
            let elem_qly = if let Some(first_ta) = explicit_type_args.first() {
                let q = self.parse_bck_type_str(first_ta, span, &generics);
                if q.cap == Some(OwnershipCap::Mut) {
                    self.diags.error(
                        "DK-E311",
                        "escape",
                        "second-class `mut` borrow cannot be stored inside `Columnar[...]`",
                        span,
                    );
                }
                ctx.remap_local_brands_in_qual(q)
            } else if let Some(BckTy::Columnar { elem, .. }) = expected {
                elem.as_ref().clone()
            } else {
                BckQualTy::plain(BckTy::Unknown)
            };
            let cap = explicit_type_args
                .get(1)
                .map(|c| c.trim().to_string())
                .or_else(|| match expected {
                    Some(BckTy::Columnar { cap, .. }) => cap.clone(),
                    _ => None,
                });
            let mut v = BckVal::rvalue(BckTy::Columnar {
                elem: Box::new(elem_qly),
                cap,
            });
            v.local_owner_depth = Some(ctx.scopes.len());
            v.origin = SliceOrigin::Local(ctx.scopes.len());
            return v;
        }

        // 1b. Functional primitive numeric conversions (`usize(x)`, `u64(x)`, `i64(x)`, `f32(x)`, `f64(x)`).
        if IntKind::from_name(cname).is_some() || matches!(cname, "f32" | "f64") {
            if args.len() != 1 {
                self.diags.error(
                    "DK-E303",
                    "arity",
                    format!("`{cname}(expr)` expects 1 argument, found {}", args.len()),
                    span,
                );
                return BckVal::unknown();
            }
            let rval = self.eval_pipe_first_arg(ctx, args[0], None, is_pipe_try);
            if is_link_ty(&rval.ty) {
                self.diags.error(
                    "DK-E328",
                    "link",
                    "unforgeable `Link[T @G]` cannot be converted to an integer",
                    span,
                );
            } else if !matches!(
                rval.ty,
                BckTy::Int { .. }
                    | BckTy::IntLit { .. }
                    | BckTy::Float { .. }
                    | BckTy::FloatLit { .. }
                    | BckTy::Bool
                    | BckTy::Unknown
            ) {
                self.diags.error(
                    "DK-E303",
                    "type",
                    format!("cannot convert `{}` to `{cname}`", rval.ty.display_bck()),
                    span,
                );
            }
            let out_ty = if let Some(kind) = IntKind::from_name(cname) {
                BckTy::Int {
                    kind,
                    unit: BckUnitDim::dimensionless(),
                }
            } else {
                BckTy::Float {
                    bits: if cname == "f32" { 32 } else { 64 },
                    unit: BckUnitDim::dimensionless(),
                }
            };
            let mut out = BckVal::rvalue(out_ty);
            out.is_secret = rval.is_secret;
            return out;
        }

        // 2. Declared user function in module.
        if let Some(sig) = self.functions.get(cname).cloned() {
            return self.check_user_fn_call(
                ctx,
                &sig,
                explicit_type_args,
                args,
                labels,
                is_pipe_try,
                false,
                span,
            );
        }

        // 3. Schema constructor (`PacketHeader(@version ..., ...)`).
        if self.schemas.contains_key(cname) {
            return self
                .check_schema_constructor(ctx, call_eid, cname, args, labels, expected, span);
        }

        // 4. Unqualified variant constructor (`Truncated(16, buf.len)`, `BadMagic(...)`).
        if let Some(BckTy::Variant { name: exp_v, .. }) = expected {
            if self
                .variants
                .get(exp_v)
                .is_some_and(|v| v.arm_map.contains_key(cname))
            {
                let vname = exp_v.clone();
                return self.check_variant_constructor_call(
                    ctx, &vname, cname, args, labels, expected, span,
                );
            }
        }
        if let Some(owners) = self.unqualified_arms.get(cname).cloned() {
            if owners.len() == 1 {
                return self.check_variant_constructor_call(
                    ctx, &owners[0], cname, args, labels, expected, span,
                );
            }
        }

        // 5. Subject-first pipeline (`x |> method(...)` / `x ?> filter_larger_than(min_bytes)`)
        //    or prelude pipeline helpers (`filter_larger_than`, `to_tsv`, `count_summary`).
        if !args.is_empty()
            && (is_pipe || matches!(cname, "filter_larger_than" | "to_tsv" | "count_summary"))
        {
            let rest_labels = if labels.is_empty() {
                &[][..]
            } else {
                &labels[1..]
            };
            return self.check_method_call(
                ctx,
                args[0],
                cname,
                &args[1..],
                rest_labels,
                is_pipe_try,
                span,
            );
        }

        for &a in args {
            let _ = self.check_expr(ctx, a, None);
        }
        self.diags.error(
            "DK-E302",
            "name",
            format!("unknown function or constructor `{cname}`"),
            span,
        );
        BckVal::unknown()
    }

    fn eval_pipe_first_arg(
        &mut self,
        ctx: &mut FnCheckCtx,
        arg_eid: ExprId,
        expected: Option<&BckTy>,
        is_pipe_try: bool,
    ) -> BckVal {
        let val = self.check_expr(ctx, arg_eid, if is_pipe_try { None } else { expected });
        if is_pipe_try && matches!(val.ty, BckTy::Result { .. }) {
            let span = self.module.arena.expr_span(arg_eid);
            self.unwrap_try_result(ctx, val, span)
        } else {
            val
        }
    }

    fn unwrap_try_result(&mut self, ctx: &FnCheckCtx, val: BckVal, span: Span) -> BckVal {
        // `?` and `?>` branch on whether an optional/result is `some`/`ok` vs `none`/`err` (`VA-C2` -> `DK-E920`).
        if val.is_secret {
            self.diags.error(
                "DK-E920",
                "secret",
                "`?` / `?>` control-flow propagation cannot branch on `secret` data",
                span,
            );
        }
        match val.ty {
            BckTy::Result { ok, err } => {
                let is_sec = val.is_secret || ok.is_secret;
                let Some(ref enclosing_err) = ctx.ret_err else {
                    self.diags.error(
                        "DK-E337",
                        "error_handling",
                        format!(
                            "cannot propagate `?` / `?>` of error `{}` inside infallible function `{}`",
                            err.display_bck(),
                            ctx.fn_name
                        ),
                        span,
                    );
                    return BckVal {
                        ty: ok.ty,
                        cap: ok.cap.or(val.cap),
                        is_secret: is_sec,
                        origin: val.origin,
                        is_mutable_place: false,
                        local_owner_depth: None,
                        has_iso_ownership: val.has_iso_ownership,
                    };
                };
                if !self.types_compatible(enclosing_err, &err)
                    && !matches!(enclosing_err, BckTy::Unknown)
                    && !matches!(err.as_ref(), BckTy::Unknown)
                {
                    self.diags.error(
                        "DK-E337",
                        "error_handling",
                        format!(
                            "propagated error `{}` does not match `{}` return error `! {}`",
                            err.display_bck(),
                            ctx.fn_name,
                            enclosing_err.display_bck()
                        ),
                        span,
                    );
                }
                BckVal {
                    ty: ok.ty,
                    cap: ok.cap.or(val.cap),
                    is_secret: is_sec,
                    origin: val.origin,
                    is_mutable_place: false,
                    local_owner_depth: None,
                    has_iso_ownership: val.has_iso_ownership,
                }
            }
            BckTy::Optional(ok) => {
                if !matches!(ctx.ret_ok.ty, BckTy::Optional(_)) {
                    self.diags.error(
                        "DK-E303",
                        "error_handling",
                        format!(
                            "cannot propagate `?` on optional `{}?` inside function returning `{}`",
                            ok.display_bck(),
                            ctx.ret_ok.display_bck()
                        ),
                        span,
                    );
                }
                let is_sec = val.is_secret || ok.is_secret;
                BckVal {
                    ty: ok.ty,
                    cap: ok.cap.or(val.cap),
                    is_secret: is_sec,
                    origin: val.origin,
                    is_mutable_place: false,
                    local_owner_depth: None,
                    has_iso_ownership: val.has_iso_ownership,
                }
            }
            BckTy::Unknown => BckVal::unknown(),
            other => {
                self.diags.error(
                    "DK-E303",
                    "error_handling",
                    format!(
                        "`?` / `?>` requires a fallible `T ! E` result, found `{}`",
                        other.display_bck()
                    ),
                    span,
                );
                BckVal::rvalue(other)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_user_fn_call(
        &mut self,
        ctx: &mut FnCheckCtx,
        sig: &FnSigInfo,
        explicit_type_args: &[String],
        args: &[ExprId],
        labels: &[Option<String>],
        is_pipe_try: bool,
        is_effect_op: bool,
        span: Span,
    ) -> BckVal {
        ctx.called_fns.insert(sig.name.clone());

        // 1. Capability propagation check (`DK-E708` / `DK-E339`).
        for req_cap in &sig.using_caps {
            self.require_capability(ctx, req_cap, span);
        }

        // 2. Match positional and `@label` arguments to `sig.params`.
        let mut bound_args: Vec<Option<ExprId>> = vec![None; sig.params.len()];
        let mut next_pos = 0usize;
        for (i, &aeid) in args.iter().enumerate() {
            let lbl = labels.get(i).and_then(|l| l.as_deref());
            if let Some(lname) = lbl {
                if let Some(pidx) = sig.params.iter().position(|p| p.name == lname) {
                    if bound_args[pidx].is_some() {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!("duplicate argument for parameter `@{lname}`"),
                            self.module.arena.expr_span(aeid),
                        );
                    }
                    bound_args[pidx] = Some(aeid);
                } else {
                    self.diags.error(
                        "DK-E302",
                        "arity",
                        format!("unknown parameter `@{lname}` on function `{}`", sig.name),
                        self.module.arena.expr_span(aeid),
                    );
                    let _ = self.check_expr(ctx, aeid, None);
                }
            } else {
                while next_pos < bound_args.len() && bound_args[next_pos].is_some() {
                    next_pos += 1;
                }
                if next_pos < bound_args.len() {
                    bound_args[next_pos] = Some(aeid);
                    next_pos += 1;
                } else {
                    self.diags.error(
                        "DK-E303",
                        "arity",
                        format!(
                            "function `{}` expects at most {} argument(s), found {}",
                            sig.name,
                            sig.params.len(),
                            args.len()
                        ),
                        span,
                    );
                    let _ = self.check_expr(ctx, aeid, None);
                }
            }
        }

        for (pidx, slot) in bound_args.iter().enumerate() {
            if slot.is_none() && !sig.params[pidx].has_default {
                self.diags.error(
                    "DK-E303",
                    "arity",
                    format!(
                        "missing required argument `{}` in call to `{}`",
                        sig.params[pidx].name, sig.name
                    ),
                    span,
                );
            }
        }

        // 3. Disjoint Access-Path Borrows (`DK-E502` / `E_MUT_ALIAS`, `VA-H1`):
        //    Both `mut` borrows and `iso` moves demand exclusive access and cannot overlap
        //    any other `mut`, `iso`, or shared `in`/`val` argument in the same call!
        let mut borrow_entries: Vec<(Vec<String>, bool, Span)> = Vec::new();
        for (pidx, opt_aeid) in bound_args.iter().enumerate() {
            let Some(aeid) = *opt_aeid else {
                continue;
            };
            let is_exclusive = matches!(
                sig.params[pidx].qly.cap,
                Some(OwnershipCap::Mut | OwnershipCap::Iso)
            );
            if let Some(path) = extract_access_path(&self.module.arena, aeid) {
                borrow_entries.push((path, is_exclusive, self.module.arena.expr_span(aeid)));
            }
        }
        self.check_disjoint_borrows(&borrow_entries);

        // 4. Generic / brand unification & per-argument type, ownership, and secret checking.
        let mut subst = GenericSubst::default();
        let generics = ScopeGenerics {
            type_params: BTreeSet::new(),
            const_params: BTreeSet::new(),
            brands: ctx.all_known_brands(),
        };
        for (tp, raw_ta) in sig.type_params.iter().zip(explicit_type_args.iter()) {
            let resolved =
                ctx.remap_local_brands_in_qual(self.parse_bck_type_str(raw_ta, span, &generics));
            if resolved.cap == Some(OwnershipCap::Mut) {
                self.diags.error(
                    "DK-E311",
                    "escape",
                    format!(
                        "second-class `mut` borrow cannot instantiate generic parameter `{tp}`"
                    ),
                    span,
                );
            }
            subst.types.insert(tp.clone(), resolved);
        }

        let mut combined_slice_origin = SliceOrigin::None;
        let mut mut_slice_carriers: Vec<(Option<String>, usize, Span)> = Vec::new();
        let mut max_local_slice_arg: Option<(usize, Span)> = None;

        for (pidx, opt_aeid) in bound_args.iter().enumerate() {
            let Some(aeid) = *opt_aeid else {
                continue;
            };
            let param = &sig.params[pidx];
            let expected_param_qly = subst.apply_qual(&param.qly);
            let hint_ty = if has_unbound_generics(&expected_param_qly.ty, sig) {
                None
            } else {
                Some(&expected_param_qly.ty)
            };
            let aval = if pidx == 0 && is_pipe_try {
                self.eval_pipe_first_arg(ctx, aeid, hint_ty, true)
            } else {
                self.check_expr(ctx, aeid, hint_ty)
            };
            let aspan = self.module.arena.expr_span(aeid);

            self.unify_generic_qual_arg(&param.qly, &aval, sig, &mut subst, aspan);
            let instantiated_param = subst.apply_qual(&param.qly);

            if instantiated_param.cap == Some(OwnershipCap::Mut)
                && !aval.is_mutable_place
                && !matches!(aval.ty, BckTy::Unknown)
            {
                self.diags.error(
                    "DK-E306",
                    "ownership",
                    format!(
                        "parameter `{}` of `{}` requires a `mut` place",
                        param.name, sig.name
                    ),
                    aspan,
                );
            }
            if instantiated_param.cap == Some(OwnershipCap::Iso) {
                self.consume_for_iso(ctx, aeid, aspan);
            }

            if is_effect_op
                && !param.qly.is_secret
                && (aval.is_secret || self.type_contains_secret(&aval.ty))
            {
                self.diags.error(
                    "DK-E922",
                    "secret",
                    format!(
                        "cannot leak `secret` value into non-`secret` effect operation `{}`",
                        sig.name
                    ),
                    aspan,
                );
            }

            self.verify_assignable(&instantiated_param, &aval, aspan);

            // `VA-C4` Vector 1: passing a local `Columnar`/`topology`/`SpscRing` owner or local slice
            // taints any `Slice` returned from this call with `SliceOrigin::Local(depth)`!
            let arg_slice_origin = if let Some(d) = aval.local_owner_depth {
                aval.origin.combine(SliceOrigin::Local(d))
            } else {
                aval.origin
            };
            combined_slice_origin = combined_slice_origin.combine(arg_slice_origin);

            if instantiated_param.cap == Some(OwnershipCap::Mut)
                && self.type_carries_slice(&instantiated_param.ty)
            {
                let rvar = root_place_var(&self.module.arena, aeid);
                let target_depth = rvar
                    .as_deref()
                    .and_then(|n| ctx.lookup(n))
                    .map(|b| if b.is_param { 0 } else { b.scope_depth })
                    .unwrap_or(0);
                mut_slice_carriers.push((rvar, target_depth, aspan));
            } else if let Some(src_d) = arg_slice_origin.local_depth() {
                if self.type_carries_slice(&aval.ty)
                    && max_local_slice_arg.is_none_or(|(prev_d, _)| src_d > prev_d)
                {
                    max_local_slice_arg = Some((src_d, aspan));
                }
            }
        }

        if let Some((src_depth, src_span)) = max_local_slice_arg {
            for (rvar_opt, target_depth, _) in mut_slice_carriers {
                if target_depth < src_depth {
                    self.diags.error(
                        "DK-E311",
                        "escape",
                        format!(
                            "local-backed `Slice` cannot escape into outliving `mut` parameter of `{}`",
                            sig.name
                        ),
                        src_span,
                    );
                } else if let Some(rvar) = rvar_opt {
                    if let Some(b) = ctx.lookup_mut(&rvar) {
                        b.origin = b.origin.combine(SliceOrigin::Local(src_depth));
                    }
                }
            }
        }

        let ret_ok = subst.apply_qual(&sig.ret_ok);
        let ret_ty = match &sig.ret_err {
            Some(err_ty) => BckTy::Result {
                ok: Box::new(ret_ok.clone()),
                err: Box::new(subst.apply_ty(err_ty)),
            },
            None => ret_ok.ty.clone(),
        };
        let out_origin = if self.type_carries_slice(&ret_ty) {
            combined_slice_origin
        } else {
            SliceOrigin::None
        };
        let is_secret = ret_ok.is_secret;
        BckVal {
            ty: ret_ty,
            cap: ret_ok.cap,
            is_secret,
            origin: out_origin,
            is_mutable_place: false,
            local_owner_depth: None,
            has_iso_ownership: true,
        }
    }

    fn unify_generic_qual_arg(
        &mut self,
        pattern: &BckQualTy,
        actual: &BckVal,
        sig: &FnSigInfo,
        subst: &mut GenericSubst,
        span: Span,
    ) {
        if let BckTy::TypeParam(ref tp) = pattern.ty {
            if !matches!(actual.ty, BckTy::Unknown) {
                let sec = actual.is_secret || self.type_contains_secret(&actual.ty);
                subst.types.entry(tp.clone()).or_insert_with(|| BckQualTy {
                    ty: actual.ty.materialize_default(),
                    cap: actual.cap.filter(|c| *c == OwnershipCap::Iso),
                    is_secret: sec,
                });
            }
            return;
        }
        self.unify_generic_arg(&pattern.ty, &actual.ty, sig, subst, span);
    }

    fn unify_generic_arg(
        &mut self,
        pattern: &BckTy,
        actual: &BckTy,
        sig: &FnSigInfo,
        subst: &mut GenericSubst,
        span: Span,
    ) {
        match (pattern, actual) {
            (BckTy::TypeParam(tp), act) if !matches!(act, BckTy::Unknown) => {
                subst
                    .types
                    .entry(tp.clone())
                    .or_insert_with(|| BckQualTy::plain(act.materialize_default()));
            }
            (BckTy::Slice(pe), BckTy::Slice(ae)) | (BckTy::Optional(pe), BckTy::Optional(ae)) => {
                if let BckTy::TypeParam(ref tp) = pe.ty {
                    if !matches!(ae.ty, BckTy::Unknown) {
                        subst
                            .types
                            .entry(tp.clone())
                            .or_insert_with(|| ae.materialize_default());
                    }
                } else {
                    self.unify_generic_arg(&pe.ty, &ae.ty, sig, subst, span);
                }
            }
            (
                BckTy::Columnar {
                    elem: pe,
                    cap: pcap,
                },
                BckTy::Columnar {
                    elem: ae,
                    cap: acap,
                },
            ) => {
                if let BckTy::TypeParam(ref tp) = pe.ty {
                    if !matches!(ae.ty, BckTy::Unknown) {
                        subst
                            .types
                            .entry(tp.clone())
                            .or_insert_with(|| ae.materialize_default());
                    }
                } else {
                    self.unify_generic_arg(&pe.ty, &ae.ty, sig, subst, span);
                }
                if let (Some(pc), Some(ac)) = (pcap, acap) {
                    if sig.const_params.contains(pc) {
                        subst.consts.entry(pc.clone()).or_insert_with(|| ac.clone());
                    }
                }
            }
            (
                BckTy::SpscRing {
                    elem: pe,
                    cap: pcap,
                },
                BckTy::SpscRing {
                    elem: ae,
                    cap: acap,
                },
            ) => {
                if let BckTy::TypeParam(ref tp) = pe.ty {
                    if !matches!(ae.ty, BckTy::Unknown) {
                        subst
                            .types
                            .entry(tp.clone())
                            .or_insert_with(|| ae.materialize_default());
                    }
                } else {
                    self.unify_generic_arg(&pe.ty, &ae.ty, sig, subst, span);
                }
                if sig.const_params.contains(pcap) {
                    subst
                        .consts
                        .entry(pcap.clone())
                        .or_insert_with(|| acap.clone());
                }
            }
            (
                BckTy::Topology {
                    cap: pcap,
                    brand: Some(pb),
                    ..
                },
                BckTy::Topology {
                    cap: acap,
                    brand: Some(ab),
                    ..
                },
            ) => {
                if let (Some(pc), Some(ac)) = (pcap, acap) {
                    if sig.const_params.contains(pc) {
                        subst.consts.entry(pc.clone()).or_insert_with(|| ac.clone());
                    }
                }
                if sig.brands.contains(pb) {
                    if let Some(prev) = subst.brands.get(pb) {
                        if prev != ab {
                            self.diags.error(
                                "DK-E330",
                                "brand",
                                format!(
                                    "conflicting brand instantiation for `@{pb}`: `@{prev}` vs `@{ab}`"
                                ),
                                span,
                            );
                        }
                    } else {
                        subst.brands.insert(pb.clone(), ab.clone());
                    }
                }
            }
            (
                BckTy::Link {
                    brand: Some(pb), ..
                },
                BckTy::Link {
                    brand: Some(ab), ..
                },
            ) => {
                if sig.brands.contains(pb) {
                    if let Some(prev) = subst.brands.get(pb) {
                        if prev != ab {
                            self.diags.error(
                                "DK-E330",
                                "brand",
                                format!(
                                    "conflicting `Link` brand for `@{pb}`: expected `@{prev}`, found `@{ab}`"
                                ),
                                span,
                            );
                        }
                    } else {
                        subst.brands.insert(pb.clone(), ab.clone());
                    }
                }
            }
            (
                BckTy::Schema {
                    brand: Some(pb), ..
                },
                BckTy::Schema {
                    brand: Some(ab), ..
                },
            ) => {
                if sig.brands.contains(pb) {
                    if let Some(prev) = subst.brands.get(pb) {
                        if prev != ab {
                            self.diags.error(
                                "DK-E330",
                                "brand",
                                format!(
                                    "conflicting schema brand for `@{pb}`: expected `@{prev}`, found `@{ab}`"
                                ),
                                span,
                            );
                        }
                    } else {
                        subst.brands.insert(pb.clone(), ab.clone());
                    }
                }
            }
            (
                BckTy::Variant {
                    name: pn,
                    type_args: pa,
                },
                BckTy::Variant {
                    name: an,
                    type_args: aa,
                },
            ) if pn == an => {
                for (p_arg, a_arg) in pa.iter().zip(aa.iter()) {
                    if let BckTy::TypeParam(ref tp) = p_arg.ty {
                        if !matches!(a_arg.ty, BckTy::Unknown) {
                            subst
                                .types
                                .entry(tp.clone())
                                .or_insert_with(|| a_arg.materialize_default());
                        }
                    } else {
                        self.unify_generic_arg(&p_arg.ty, &a_arg.ty, sig, subst, span);
                    }
                }
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_schema_constructor(
        &mut self,
        ctx: &mut FnCheckCtx,
        call_eid: ExprId,
        schema_name: &str,
        args: &[ExprId],
        labels: &[Option<String>],
        expected: Option<&BckTy>,
        span: Span,
    ) -> BckVal {
        let Some(sinfo) = self.schemas.get(schema_name).cloned() else {
            return BckVal::unknown();
        };
        if self.is_schema_opaque_in_ns(&sinfo, ctx.origin_ns.as_deref()) {
            self.diags.error(
                "DK-E333",
                "visibility",
                format!(
                    "cannot directly construct external opaque schema `{schema_name}` outside its defining module"
                ),
                span,
            );
            return BckVal::unknown();
        }
        self.resolved_struct_lits
            .insert(call_eid, schema_name.to_string());

        let expected_brand = match expected {
            Some(BckTy::Schema { name, brand, .. }) if name == schema_name => brand.clone(),
            _ => None,
        };

        let mut provided: Vec<Option<ExprId>> = vec![None; sinfo.fields.len()];
        let has_any_label = labels.iter().any(Option::is_some);
        if has_any_label {
            for (i, &aeid) in args.iter().enumerate() {
                let aspan = self.module.arena.expr_span(aeid);
                let Some(Some(ref fname)) = labels.get(i) else {
                    self.diags.error(
                        "DK-E303",
                        "schema",
                        format!(
                            "cannot mix unlabeled and `@field` arguments in `{schema_name}(...)`"
                        ),
                        aspan,
                    );
                    let _ = self.check_expr(ctx, aeid, None);
                    continue;
                };
                let Some(&fidx) = sinfo.field_map.get(fname) else {
                    self.diags.error(
                        "DK-E302",
                        "schema",
                        format!("unknown field `@{fname}` on schema `{schema_name}`"),
                        aspan,
                    );
                    let _ = self.check_expr(ctx, aeid, None);
                    continue;
                };
                if provided[fidx].is_some() {
                    self.diags.error(
                        "DK-E303",
                        "schema",
                        format!("duplicate field `@{fname}` in `{schema_name}(...)`"),
                        aspan,
                    );
                }
                provided[fidx] = Some(aeid);
            }
        } else {
            if args.len() > sinfo.fields.len() {
                self.diags.error(
                    "DK-E303",
                    "arity",
                    format!(
                        "schema `{schema_name}` has {} field(s), found {} arguments",
                        sinfo.fields.len(),
                        args.len()
                    ),
                    span,
                );
            }
            for (i, &aeid) in args.iter().enumerate() {
                if i < provided.len() {
                    provided[i] = Some(aeid);
                } else {
                    let _ = self.check_expr(ctx, aeid, None);
                }
            }
        }

        let mut inferred_brand = expected_brand;
        let mut combined_origin = SliceOrigin::None;
        let mut any_arg_secret = false;

        for (fidx, finfo) in sinfo.fields.iter().enumerate() {
            let Some(aeid) = provided[fidx] else {
                if !finfo.has_default {
                    self.diags.error(
                        "DK-E303",
                        "schema",
                        format!(
                            "missing required field `{}` in `{schema_name}(...)` constructor",
                            finfo.name
                        ),
                        span,
                    );
                }
                continue;
            };
            let mut expected_fqly = finfo.qly.clone();
            if let (Some(ref sb), Some(ref ab)) = (&sinfo.brand_param, &inferred_brand) {
                expected_fqly.ty = expected_fqly.ty.with_substituted_brand(sb, ab);
            }
            let fval = self.check_expr(ctx, aeid, Some(&expected_fqly.ty));
            let aspan = self.module.arena.expr_span(aeid);

            // Infer brand parameter `@G` of `TaskNode[@G]` from `Link[TaskNode @K]?` field values.
            if inferred_brand.is_none() {
                if let Some(ref sb) = sinfo.brand_param {
                    if let Some(found_b) = extract_brand_for_param(&finfo.qly.ty, &fval.ty, sb) {
                        inferred_brand = Some(found_b.clone());
                        expected_fqly.ty = expected_fqly.ty.with_substituted_brand(sb, &found_b);
                    }
                }
            }

            if expected_fqly.cap == Some(OwnershipCap::Iso) {
                self.consume_for_iso(ctx, aeid, aspan);
            } else {
                self.consume_if_affine(ctx, aeid);
            }
            self.verify_assignable(&expected_fqly, &fval, aspan);
            let field_origin = if let Some(d) = fval.local_owner_depth {
                fval.origin.combine(SliceOrigin::Local(d))
            } else {
                fval.origin
            };
            combined_origin = combined_origin.combine(field_origin);
            if fval.is_secret && !expected_fqly.is_secret {
                any_arg_secret = true;
            }
        }

        let out_ty = BckTy::Schema {
            name: schema_name.to_string(),
            brand: inferred_brand,
            state: None,
        };
        let is_secret = any_arg_secret;
        let out_cap = if self.is_type_affine_or_non_copy(&out_ty) {
            Some(OwnershipCap::Iso)
        } else {
            None
        };
        BckVal {
            ty: out_ty,
            cap: out_cap,
            is_secret,
            origin: combined_origin,
            is_mutable_place: false,
            local_owner_depth: None,
            has_iso_ownership: true,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_variant_constructor_call(
        &mut self,
        ctx: &mut FnCheckCtx,
        variant_name: &str,
        arm_name: &str,
        args: &[ExprId],
        labels: &[Option<String>],
        expected: Option<&BckTy>,
        span: Span,
    ) -> BckVal {
        let Some(vinfo) = self.variants.get(variant_name).cloned() else {
            return BckVal::unknown();
        };
        let Some(&aidx) = vinfo.arm_map.get(arm_name) else {
            self.diags.error(
                "DK-E302",
                "variant",
                format!("unknown arm `{arm_name}` on variant `{variant_name}`"),
                span,
            );
            for &a in args {
                let _ = self.check_expr(ctx, a, None);
            }
            return BckVal::unknown();
        };
        let arm = &vinfo.arms[aidx];
        if args.len() != arm.fields.len() {
            self.diags.error(
                "DK-E303",
                "arity",
                format!(
                    "variant constructor `{variant_name}.{arm_name}` expects {} argument(s), found {}",
                    arm.fields.len(),
                    args.len()
                ),
                span,
            );
        }

        let mut subst = GenericSubst::default();
        if let Some(BckTy::Variant {
            name: exp_n,
            type_args: exp_ta,
        }) = expected
        {
            if exp_n == variant_name {
                for (tp, ta) in vinfo.type_params.iter().zip(exp_ta.iter()) {
                    subst.types.insert(tp.clone(), ta.clone());
                }
            }
        }

        let mut combined_origin = SliceOrigin::None;
        let mut any_arg_secret = false;
        for (i, &aeid) in args.iter().enumerate() {
            let aspan = self.module.arena.expr_span(aeid);
            let target_field = if let Some(Some(ref lbl)) = labels.get(i) {
                arm.fields.iter().find(|(fnm, _)| fnm == lbl)
            } else {
                arm.fields.get(i)
            };
            let Some((_, fqly)) = target_field else {
                let av = self.check_expr(ctx, aeid, None);
                any_arg_secret |= av.is_secret;
                continue;
            };
            let exp_fqly = subst.apply_qual(fqly);
            let aval = self.check_expr(ctx, aeid, Some(&exp_fqly.ty));
            if let BckTy::TypeParam(ref tp) = fqly.ty {
                subst.types.entry(tp.clone()).or_insert_with(|| BckQualTy {
                    ty: aval.ty.materialize_default(),
                    cap: aval.cap.filter(|c| *c == OwnershipCap::Iso),
                    is_secret: aval.is_secret,
                });
            }
            let instantiated = subst.apply_qual(fqly);
            if instantiated.cap == Some(OwnershipCap::Iso) {
                self.consume_for_iso(ctx, aeid, aspan);
            } else {
                self.consume_if_affine(ctx, aeid);
            }
            self.verify_assignable(&instantiated, &aval, aspan);
            let arg_origin = if let Some(d) = aval.local_owner_depth {
                aval.origin.combine(SliceOrigin::Local(d))
            } else {
                aval.origin
            };
            combined_origin = combined_origin.combine(arg_origin);
            if aval.is_secret && !instantiated.is_secret {
                any_arg_secret = true;
            }
        }

        let out_targs: Vec<BckQualTy> = vinfo
            .type_params
            .iter()
            .map(|tp| {
                subst
                    .types
                    .get(tp)
                    .cloned()
                    .unwrap_or_else(|| BckQualTy::plain(BckTy::Unknown))
            })
            .collect();
        let out_ty = BckTy::Variant {
            name: variant_name.to_string(),
            type_args: out_targs,
        };
        let is_secret = any_arg_secret;
        let out_cap = if self.is_type_affine_or_non_copy(&out_ty) {
            Some(OwnershipCap::Iso)
        } else {
            None
        };
        BckVal {
            ty: out_ty,
            cap: out_cap,
            is_secret,
            origin: combined_origin,
            is_mutable_place: false,
            local_owner_depth: None,
            has_iso_ownership: true,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_capability_namespace_call(
        &mut self,
        ctx: &mut FnCheckCtx,
        ns: &str,
        method: &str,
        args: &[ExprId],
        labels: &[Option<String>],
        is_pipe_try: bool,
        span: Span,
    ) -> BckVal {
        let _ = labels;
        let _ = is_pipe_try;
        // Ambient IO rejection under `@profile(script)` (`DK-E715` / `E_AMBIENT_IO`).
        if self.profile == ExecProfile::Script && matches!(ns, "Fs" | "Net" | "Clock") {
            self.diags.error(
                "DK-E715",
                "capability",
                format!(
                    "`@profile(script)` forbids direct ambient `{ns}.{method}` access; accept attenuated entry handle parameters (`ReadFile`, `WriteDir`) instead"
                ),
                span,
            );
        } else {
            self.require_capability(ctx, ns, span);
        }

        let poly_err = ctx
            .ret_err
            .clone()
            .unwrap_or_else(|| self.default_io_err_ty());

        match (ns, method) {
            ("Console", "println" | "print" | "eprintln" | "eprint") => {
                if args.len() != 1 {
                    self.diags.error(
                        "DK-E303",
                        "arity",
                        format!(
                            "`Console.{method}` expects 1 argument, found {}",
                            args.len()
                        ),
                        span,
                    );
                }
                for &a in args {
                    let av = self.check_expr(ctx, a, Some(&BckTy::Str));
                    let qly = BckQualTy {
                        ty: BckTy::Str,
                        cap: None,
                        is_secret: false,
                    };
                    self.verify_assignable(&qly, &av, self.module.arena.expr_span(a));
                }
                BckVal::rvalue(BckTy::Unit)
            }
            ("Clock", "now_mono" | "now_ms" | "now") => {
                if !args.is_empty() {
                    self.diags.error(
                        "DK-E303",
                        "arity",
                        format!("`Clock.{method}()` expects 0 arguments"),
                        span,
                    );
                }
                BckVal::rvalue(BckTy::Int {
                    kind: IntKind::I64,
                    unit: BckUnitDim::base("ms"),
                })
            }
            ("Net", "recv_bounded") => {
                for (i, &a) in args.iter().enumerate() {
                    let lbl = labels.get(i).and_then(|l| l.as_deref());
                    let exp = match lbl {
                        Some("max_bytes") => Some(BckTy::Int {
                            kind: IntKind::Usize,
                            unit: BckUnitDim::dimensionless(),
                        }),
                        Some("timeout") => Some(BckTy::Int {
                            kind: IntKind::I64,
                            unit: BckUnitDim::base("ms"),
                        }),
                        None if i == 0 => Some(BckTy::Int {
                            kind: IntKind::Usize,
                            unit: BckUnitDim::dimensionless(),
                        }),
                        None if i == 1 => Some(BckTy::Int {
                            kind: IntKind::I64,
                            unit: BckUnitDim::base("ms"),
                        }),
                        _ => None,
                    };
                    let av = self.check_expr(ctx, a, exp.as_ref());
                    if let Some(et) = exp {
                        let qly = BckQualTy {
                            ty: et,
                            cap: None,
                            is_secret: false,
                        };
                        self.verify_assignable(&qly, &av, self.module.arena.expr_span(a));
                    } else if av.is_secret {
                        self.diags.error(
                            "DK-E922",
                            "secret",
                            "cannot pass `secret` data to public network sink",
                            self.module.arena.expr_span(a),
                        );
                    }
                }
                let u8_ty = BckTy::Int {
                    kind: IntKind::U8,
                    unit: BckUnitDim::dimensionless(),
                };
                let mut v = BckVal::rvalue(BckTy::Result {
                    ok: Box::new(BckQualTy::plain(BckTy::Slice(Box::new(BckQualTy::plain(
                        u8_ty,
                    ))))),
                    err: Box::new(poly_err),
                });
                v.origin = SliceOrigin::Local(ctx.scopes.len());
                v
            }
            ("Store", "append_batch") => {
                let u8_ty = BckTy::Int {
                    kind: IntKind::U8,
                    unit: BckUnitDim::dimensionless(),
                };
                for (i, &a) in args.iter().enumerate() {
                    let lbl = labels.get(i).and_then(|l| l.as_deref());
                    let exp = match lbl {
                        Some("key") => Some(BckTy::Str),
                        Some("payload") => {
                            Some(BckTy::Slice(Box::new(BckQualTy::plain(u8_ty.clone()))))
                        }
                        None if i == 0 => Some(BckTy::Str),
                        None if i == 1 => {
                            Some(BckTy::Slice(Box::new(BckQualTy::plain(u8_ty.clone()))))
                        }
                        _ => None,
                    };
                    let av = self.check_expr(ctx, a, exp.as_ref());
                    if let Some(et) = exp {
                        let qly = BckQualTy {
                            ty: et,
                            cap: None,
                            is_secret: false,
                        };
                        self.verify_assignable(&qly, &av, self.module.arena.expr_span(a));
                    } else if av.is_secret {
                        self.diags.error(
                            "DK-E922",
                            "secret",
                            "cannot write `secret` data to unencrypted store without declassification",
                            self.module.arena.expr_span(a),
                        );
                    }
                }
                BckVal::rvalue(BckTy::Result {
                    ok: Box::new(BckQualTy::plain(BckTy::Int {
                        kind: IntKind::U64,
                        unit: BckUnitDim::dimensionless(),
                    })),
                    err: Box::new(poly_err),
                })
            }
            ("Fs", _) | ("Env", _) | ("Net", _) | ("Store", _) => {
                for &a in args {
                    let av = self.check_expr(ctx, a, None);
                    if av.is_secret || self.type_contains_secret(&av.ty) {
                        self.diags.error(
                            "DK-E922",
                            "secret",
                            format!("cannot pass `secret` data to `{ns}.{method}`"),
                            self.module.arena.expr_span(a),
                        );
                    }
                }
                BckVal::rvalue(BckTy::Result {
                    ok: Box::new(BckQualTy::plain(BckTy::Str)),
                    err: Box::new(poly_err),
                })
            }
            _ if self.effects.contains_key(ns) => {
                let opt_msig = self.effects.get(ns).and_then(|m| m.get(method)).cloned();
                let Some(msig) = opt_msig else {
                    for &a in args {
                        let _ = self.check_expr(ctx, a, None);
                    }
                    self.diags.error(
                        "DK-E302",
                        "effect",
                        format!("unknown operation `{method}` on effect `{ns}`"),
                        span,
                    );
                    return BckVal::unknown();
                };
                self.check_user_fn_call(ctx, &msig, &[], args, labels, is_pipe_try, true, span)
            }
            _ => {
                for &a in args {
                    let _ = self.check_expr(ctx, a, None);
                }
                self.diags.error(
                    "DK-E302",
                    "method",
                    format!("unknown capability method `{ns}.{method}`"),
                    span,
                );
                BckVal::unknown()
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_method_call(
        &mut self,
        ctx: &mut FnCheckCtx,
        recv_eid: ExprId,
        method: &str,
        args: &[ExprId],
        labels: &[Option<String>],
        is_pipe_try: bool,
        span: Span,
    ) -> BckVal {
        let _ = labels;
        let recv_val = self.eval_pipe_first_arg(ctx, recv_eid, None, is_pipe_try);
        if matches!(recv_val.ty, BckTy::Unknown) {
            for &a in args {
                let _ = self.check_expr(ctx, a, None);
            }
            return BckVal::unknown();
        }

        let usize_ty = BckTy::Int {
            kind: IntKind::Usize,
            unit: BckUnitDim::dimensionless(),
        };

        if method == "as_link" {
            for &a in args {
                let _ = self.check_expr(ctx, a, None);
            }
            self.diags.error(
                "DK-E328",
                "link",
                "unforgeable `Link[T @G]` cannot be forged via `.as_link()`",
                span,
            );
            return BckVal::unknown();
        }

        match recv_val.ty.clone() {
            BckTy::Slice(elem) => match method {
                "u8" | "u16_le" | "u32_le" | "u64_le" | "u16_be" | "u32_be" | "u64_be" => {
                    if args.len() != 1 {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!(
                                "`Slice.{method}` expects 1 offset argument, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if let Some(&off_eid) = args.first() {
                        let oval = self.check_expr(ctx, off_eid, Some(&usize_ty));
                        let ospan = self.module.arena.expr_span(off_eid);
                        if oval.is_secret {
                            self.diags.error(
                                "DK-E921",
                                "secret",
                                format!(
                                    "`Slice.{method}` cannot index memory with `secret` offset"
                                ),
                                ospan,
                            );
                        }
                        self.verify_index_integer(&oval.ty, ospan);
                    }
                    let ret_kind = match method {
                        "u8" => IntKind::U8,
                        "u16_le" | "u16_be" => IntKind::U16,
                        "u32_le" | "u32_be" => IntKind::U32,
                        _ => IntKind::U64,
                    };
                    let mut out = BckVal::rvalue(BckTy::Int {
                        kind: ret_kind,
                        unit: BckUnitDim::dimensionless(),
                    });
                    out.is_secret = recv_val.is_secret || elem.is_secret;
                    out
                }
                "slice" | "subslice" => {
                    if args.len() != 2 {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!(
                                "`Slice.{method}(off, len)` expects 2 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    for &aeid in args {
                        let aval = self.check_expr(ctx, aeid, Some(&usize_ty));
                        let aspan = self.module.arena.expr_span(aeid);
                        if aval.is_secret {
                            self.diags.error(
                                "DK-E921",
                                "secret",
                                format!(
                                    "`Slice.{method}` offset/length cannot depend on `secret` data"
                                ),
                                aspan,
                            );
                        }
                        self.verify_index_integer(&aval.ty, aspan);
                    }
                    BckVal {
                        ty: BckTy::Slice(elem),
                        cap: None,
                        is_secret: recv_val.is_secret,
                        origin: recv_val.origin,
                        is_mutable_place: false,
                        local_owner_depth: None,
                        has_iso_ownership: true,
                    }
                }
                "get" => {
                    if args.len() != 1 {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!("`Slice.get(idx)` expects 1 argument, found {}", args.len()),
                            span,
                        );
                    }
                    if let Some(&ieid) = args.first() {
                        let ival = self.check_expr(ctx, ieid, Some(&usize_ty));
                        let ispan = self.module.arena.expr_span(ieid);
                        if ival.is_secret {
                            self.diags.error(
                                "DK-E921",
                                "secret",
                                "`Slice.get` cannot index memory with `secret` index",
                                ispan,
                            );
                        }
                        self.verify_index_integer(&ival.ty, ispan);
                    }
                    let is_sec = recv_val.is_secret || elem.is_secret;
                    BckVal {
                        ty: BckTy::Optional(elem),
                        cap: None,
                        is_secret: is_sec,
                        origin: recv_val.origin,
                        is_mutable_place: false,
                        local_owner_depth: None,
                        has_iso_ownership: true,
                    }
                }
                "is_empty" => {
                    let mut out = BckVal::rvalue(BckTy::Bool);
                    out.is_secret = recv_val.is_secret;
                    out
                }
                _ => self.report_unknown_method(&recv_val.ty, method, args, ctx, span),
            },
            BckTy::Columnar { elem, .. } => match method {
                "as_slice" => {
                    if !args.is_empty() {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            "`Columnar.as_slice()` expects 0 arguments",
                            span,
                        );
                    }
                    let slice_origin = if let Some(d) = recv_val.local_owner_depth {
                        recv_val.origin.combine(SliceOrigin::Local(d))
                    } else {
                        recv_val.origin.combine(SliceOrigin::Param)
                    };
                    BckVal {
                        ty: BckTy::Slice(elem),
                        cap: None,
                        is_secret: recv_val.is_secret,
                        origin: slice_origin,
                        is_mutable_place: false,
                        local_owner_depth: None,
                        has_iso_ownership: true,
                    }
                }
                "slice" | "subslice" => {
                    if args.len() != 2 {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!(
                                "`Columnar.{method}(off, len)` expects 2 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    for &aeid in args {
                        let aval = self.check_expr(ctx, aeid, Some(&usize_ty));
                        let aspan = self.module.arena.expr_span(aeid);
                        if aval.is_secret {
                            self.diags.error(
                                "DK-E921",
                                "secret",
                                format!(
                                    "`Columnar.{method}` offset/length cannot depend on `secret` data"
                                ),
                                aspan,
                            );
                        }
                        self.verify_index_integer(&aval.ty, aspan);
                    }
                    let slice_origin = if let Some(d) = recv_val.local_owner_depth {
                        recv_val.origin.combine(SliceOrigin::Local(d))
                    } else {
                        recv_val.origin.combine(SliceOrigin::Param)
                    };
                    BckVal {
                        ty: BckTy::Slice(elem),
                        cap: None,
                        is_secret: recv_val.is_secret,
                        origin: slice_origin,
                        is_mutable_place: false,
                        local_owner_depth: None,
                        has_iso_ownership: true,
                    }
                }
                "get" => {
                    if args.len() != 1 {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!(
                                "`Columnar.get(idx)` expects 1 argument, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if let Some(&ieid) = args.first() {
                        let ival = self.check_expr(ctx, ieid, Some(&usize_ty));
                        let ispan = self.module.arena.expr_span(ieid);
                        if ival.is_secret {
                            self.diags.error(
                                "DK-E921",
                                "secret",
                                "`Columnar.get` cannot index memory with `secret` index",
                                ispan,
                            );
                        }
                        self.verify_index_integer(&ival.ty, ispan);
                    }
                    let slice_origin = if let Some(d) = recv_val.local_owner_depth {
                        recv_val.origin.combine(SliceOrigin::Local(d))
                    } else {
                        recv_val.origin
                    };
                    let is_sec = recv_val.is_secret || elem.is_secret;
                    BckVal {
                        ty: BckTy::Optional(elem),
                        cap: None,
                        is_secret: is_sec,
                        origin: slice_origin,
                        is_mutable_place: false,
                        local_owner_depth: None,
                        has_iso_ownership: true,
                    }
                }
                "push" => {
                    self.require_mutable_receiver(&recv_val, "Columnar.push", recv_eid, args, span);
                    if args.len() != 1 {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!("`Columnar.push` expects 1 argument, found {}", args.len()),
                            span,
                        );
                    }
                    if let Some(&veid) = args.first() {
                        let vspan = self.module.arena.expr_span(veid);
                        let v = self.check_expr(ctx, veid, Some(&elem.ty));
                        if elem.cap == Some(OwnershipCap::Iso) {
                            self.consume_for_iso(ctx, veid, vspan);
                        } else {
                            self.consume_if_affine(ctx, veid);
                        }
                        // `VA-C4` Vector 3: pushing a local-backed `Slice` into a parameter or outer `Columnar`.
                        if let Some(src_depth) = v.origin.local_depth() {
                            let recv_depth = recv_val.local_owner_depth.unwrap_or(0);
                            if recv_depth < src_depth {
                                self.diags.error(
                                    "DK-E311",
                                    "escape",
                                    "cannot push local-backed `Slice` into an outliving `Columnar` container",
                                    vspan,
                                );
                            } else if let Some(rvar) = root_place_var(&self.module.arena, recv_eid)
                            {
                                if let Some(b) = ctx.lookup_mut(&rvar) {
                                    b.origin = b.origin.combine(v.origin);
                                }
                            }
                        }
                        let qly = BckQualTy {
                            ty: elem.ty,
                            cap: elem.cap,
                            is_secret: recv_val.is_secret || elem.is_secret,
                        };
                        self.verify_assignable(&qly, &v, vspan);
                    }
                    BckVal::rvalue(BckTy::Unit)
                }
                _ => self.report_unknown_method(&recv_val.ty, method, args, ctx, span),
            },
            BckTy::Topology {
                elem,
                brand: pool_brand,
                ..
            } => match method {
                "mint" => {
                    self.require_mutable_receiver(&recv_val, "topology.mint", recv_eid, args, span);
                    if args.len() != 1 {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!("`topology.mint` expects 1 argument, found {}", args.len()),
                            span,
                        );
                    }
                    let expected_node = BckTy::Schema {
                        name: elem.clone(),
                        brand: pool_brand.clone(),
                        state: None,
                    };
                    if let Some(&veid) = args.first() {
                        let vspan = self.module.arena.expr_span(veid);
                        let v = self.check_expr(ctx, veid, Some(&expected_node));
                        self.consume_if_affine(ctx, veid);
                        if let Some(src_depth) = v.origin.local_depth() {
                            let recv_depth = recv_val.local_owner_depth.unwrap_or(0);
                            if recv_depth < src_depth {
                                self.diags.error(
                                    "DK-E311",
                                    "escape",
                                    "cannot mint node carrying local-backed `Slice` into an outliving `topology` pool",
                                    vspan,
                                );
                            }
                        }
                        let allow_sec =
                            recv_val.is_secret || self.type_contains_secret(&expected_node);
                        let qly = BckQualTy {
                            ty: expected_node,
                            cap: None,
                            is_secret: allow_sec,
                        };
                        self.verify_assignable(&qly, &v, vspan);
                    }
                    BckVal::rvalue(BckTy::Link {
                        target: elem,
                        brand: pool_brand,
                    })
                }
                "destroy" | "remove" => {
                    self.require_mutable_receiver(
                        &recv_val,
                        "topology.destroy",
                        recv_eid,
                        args,
                        span,
                    );
                    if args.len() != 1 {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!(
                                "`topology.{method}` expects 1 link argument, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if let Some(&leid) = args.first() {
                        let exp_link = BckTy::Link {
                            target: elem,
                            brand: pool_brand,
                        };
                        let lv = self.check_expr(ctx, leid, Some(&exp_link));
                        let qly = BckQualTy {
                            ty: exp_link,
                            cap: None,
                            is_secret: false,
                        };
                        self.verify_assignable(&qly, &lv, self.module.arena.expr_span(leid));
                    }
                    BckVal::rvalue(BckTy::Unit)
                }
                "get" => {
                    if args.len() != 1 {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!(
                                "`topology.get` expects 1 link argument, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if let Some(&leid) = args.first() {
                        let exp_link = BckTy::Link {
                            target: elem.clone(),
                            brand: pool_brand.clone(),
                        };
                        let lv = self.check_expr(ctx, leid, Some(&exp_link));
                        let qly = BckQualTy {
                            ty: exp_link,
                            cap: None,
                            is_secret: false,
                        };
                        self.verify_assignable(&qly, &lv, self.module.arena.expr_span(leid));
                    }
                    let node_ty = BckTy::Schema {
                        name: elem,
                        brand: pool_brand,
                        state: None,
                    };
                    let node_sec = recv_val.is_secret;
                    let mut out = BckVal::rvalue(BckTy::Optional(Box::new(BckQualTy {
                        ty: node_ty,
                        cap: None,
                        is_secret: node_sec,
                    })));
                    out.is_secret = node_sec;
                    out
                }
                _ => self.report_unknown_method(&recv_val.ty, method, args, ctx, span),
            },
            BckTy::Mmio(_) => {
                self.require_capability(ctx, "UnsafeHw", span);
                match method {
                    "read_volatile" | "read_u8" | "read_u16" | "read_u32" | "read_u64" | "read" => {
                        if method != "read" && args.len() != 1 {
                            self.diags.error(
                                "DK-E303",
                                "arity",
                                format!(
                                    "`Mmio.{method}` expects 1 `@offset` argument, found {}",
                                    args.len()
                                ),
                                span,
                            );
                        }
                        if let Some(&off_eid) = args.first() {
                            let ov = self.check_expr(ctx, off_eid, Some(&usize_ty));
                            let ospan = self.module.arena.expr_span(off_eid);
                            if ov.is_secret {
                                self.diags.error(
                                    "DK-E921",
                                    "secret",
                                    "MMIO register offset cannot depend on `secret` data",
                                    ospan,
                                );
                            }
                            self.verify_index_integer(&ov.ty, ospan);
                        }
                        let kind = match method {
                            "read_u16" => IntKind::U16,
                            "read_u32" | "read" => IntKind::U32,
                            "read_u64" => IntKind::U64,
                            _ => IntKind::U8,
                        };
                        BckVal::rvalue(BckTy::Int {
                            kind,
                            unit: BckUnitDim::dimensionless(),
                        })
                    }
                    "write_volatile" | "write_u8" | "write_u16" | "write_u32" | "write_u64"
                    | "write" => {
                        self.require_mutable_receiver(
                            &recv_val,
                            "Mmio.write",
                            recv_eid,
                            args,
                            span,
                        );
                        let val_kind = match method {
                            "write_u16" => IntKind::U16,
                            "write_u32" | "write" => IntKind::U32,
                            "write_u64" => IntKind::U64,
                            _ => IntKind::U8,
                        };
                        let val_ty = BckTy::Int {
                            kind: val_kind,
                            unit: BckUnitDim::dimensionless(),
                        };
                        if method == "write" {
                            if let Some(&veid) = args.first() {
                                let vv = self.check_expr(ctx, veid, Some(&val_ty));
                                let qly = BckQualTy {
                                    ty: val_ty,
                                    cap: None,
                                    is_secret: false,
                                };
                                self.verify_assignable(
                                    &qly,
                                    &vv,
                                    self.module.arena.expr_span(veid),
                                );
                            }
                        } else {
                            if args.len() != 2 {
                                self.diags.error(
                                    "DK-E303",
                                    "arity",
                                    format!("`Mmio.{method}` expects 2 arguments (`@offset`, `val`), found {}", args.len()),
                                    span,
                                );
                            }
                            if let Some(&off_eid) = args.first() {
                                let ov = self.check_expr(ctx, off_eid, Some(&usize_ty));
                                let ospan = self.module.arena.expr_span(off_eid);
                                if ov.is_secret {
                                    self.diags.error(
                                        "DK-E921",
                                        "secret",
                                        "MMIO register offset cannot depend on `secret` data",
                                        ospan,
                                    );
                                }
                                self.verify_index_integer(&ov.ty, ospan);
                            }
                            if let Some(&veid) = args.get(1) {
                                let vv = self.check_expr(ctx, veid, Some(&val_ty));
                                let qly = BckQualTy {
                                    ty: val_ty,
                                    cap: None,
                                    is_secret: false,
                                };
                                self.verify_assignable(
                                    &qly,
                                    &vv,
                                    self.module.arena.expr_span(veid),
                                );
                            }
                        }
                        BckVal::rvalue(BckTy::Unit)
                    }
                    _ => self.report_unknown_method(&recv_val.ty, method, args, ctx, span),
                }
            }
            BckTy::SpscRing { elem, .. } => match method {
                "try_push" | "push_drop_oldest" => {
                    self.require_mutable_receiver(&recv_val, "SpscRing.push", recv_eid, args, span);
                    if args.len() != 1 {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!(
                                "`SpscRing.{method}` expects 1 argument, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if let Some(&veid) = args.first() {
                        let vspan = self.module.arena.expr_span(veid);
                        let vv = self.check_expr(ctx, veid, Some(&elem.ty));
                        if elem.cap == Some(OwnershipCap::Iso) {
                            self.consume_for_iso(ctx, veid, vspan);
                        } else {
                            self.consume_if_affine(ctx, veid);
                        }
                        // `VA-C4` Vector 3: pushing a local-backed `Slice` into an outliving `SpscRing`.
                        if let Some(src_depth) = vv.origin.local_depth() {
                            let recv_depth = recv_val.local_owner_depth.unwrap_or(0);
                            if recv_depth < src_depth {
                                self.diags.error(
                                    "DK-E311",
                                    "escape",
                                    "cannot push local-backed `Slice` into an outliving `SpscRing` queue",
                                    vspan,
                                );
                            } else if let Some(rvar) = root_place_var(&self.module.arena, recv_eid)
                            {
                                if let Some(b) = ctx.lookup_mut(&rvar) {
                                    b.origin = b.origin.combine(vv.origin);
                                }
                            }
                        }
                        let qly = BckQualTy {
                            ty: elem.ty,
                            cap: elem.cap,
                            is_secret: recv_val.is_secret || elem.is_secret,
                        };
                        self.verify_assignable(&qly, &vv, vspan);
                    }
                    if method == "try_push" {
                        BckVal::rvalue(BckTy::Bool)
                    } else {
                        BckVal::rvalue(BckTy::Unit)
                    }
                }
                "pop" => {
                    self.require_mutable_receiver(&recv_val, "SpscRing.pop", recv_eid, args, span);
                    if !args.is_empty() {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            "`SpscRing.pop()` expects 0 arguments",
                            span,
                        );
                    }
                    let is_sec = recv_val.is_secret || elem.is_secret;
                    let mut out = BckVal::rvalue(BckTy::Optional(elem));
                    out.is_secret = is_sec;
                    out.origin = recv_val.origin;
                    out
                }
                _ => self.report_unknown_method(&recv_val.ty, method, args, ctx, span),
            },
            BckTy::ReadFile => {
                let io_err = self.default_io_err_ty();
                match method {
                    "lines" => {
                        if !args.is_empty() {
                            self.diags.error(
                                "DK-E303",
                                "arity",
                                "`ReadFile.lines()` expects 0 arguments",
                                span,
                            );
                        }
                        BckVal::rvalue(BckTy::Result {
                            ok: Box::new(BckQualTy::plain(BckTy::Lines)),
                            err: Box::new(io_err),
                        })
                    }
                    "read_all" | "read_text" => {
                        if !args.is_empty() {
                            self.diags.error(
                                "DK-E303",
                                "arity",
                                format!("`ReadFile.{method}()` expects 0 arguments"),
                                span,
                            );
                        }
                        BckVal::rvalue(BckTy::Result {
                            ok: Box::new(BckQualTy::plain(BckTy::Str)),
                            err: Box::new(io_err),
                        })
                    }
                    _ => self.report_unknown_method(&recv_val.ty, method, args, ctx, span),
                }
            }
            BckTy::Lines => match method {
                "filter_larger_than" => {
                    if args.len() != 1 {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!(
                                "`Lines.filter_larger_than` expects 1 `usize` argument, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if let Some(&neid) = args.first() {
                        let nv = self.check_expr(ctx, neid, Some(&usize_ty));
                        let qly = BckQualTy {
                            ty: usize_ty,
                            cap: None,
                            is_secret: false,
                        };
                        self.verify_assignable(&qly, &nv, self.module.arena.expr_span(neid));
                    }
                    BckVal::rvalue(BckTy::Lines)
                }
                "to_tsv" | "count_summary" => {
                    if !args.is_empty() {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!("`Lines.{method}()` expects 0 arguments"),
                            span,
                        );
                    }
                    BckVal::rvalue(BckTy::Str)
                }
                _ => self.report_unknown_method(&recv_val.ty, method, args, ctx, span),
            },
            BckTy::WriteDir => {
                let io_err = self.default_io_err_ty();
                match method {
                    "write_atomic" | "write_text" | "append_line" => {
                        if args.len() != 2 {
                            self.diags.error(
                                "DK-E303",
                                "arity",
                                format!(
                                    "`WriteDir.{method}` expects 2 arguments, found {}",
                                    args.len()
                                ),
                                span,
                            );
                        }
                        for &aeid in args {
                            let av = self.check_expr(ctx, aeid, Some(&BckTy::Str));
                            let qly = BckQualTy {
                                ty: BckTy::Str,
                                cap: None,
                                is_secret: false,
                            };
                            self.verify_assignable(&qly, &av, self.module.arena.expr_span(aeid));
                        }
                        BckVal::rvalue(BckTy::Result {
                            ok: Box::new(BckQualTy::plain(BckTy::Unit)),
                            err: Box::new(io_err),
                        })
                    }
                    _ => self.report_unknown_method(&recv_val.ty, method, args, ctx, span),
                }
            }
            BckTy::Str => match method {
                "contains" | "starts_with" | "ends_with" => {
                    if args.len() != 1 {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            format!("`Text.{method}` expects 1 argument, found {}", args.len()),
                            span,
                        );
                    }
                    let mut secret = recv_val.is_secret;
                    if let Some(&aeid) = args.first() {
                        let av = self.check_expr(ctx, aeid, Some(&BckTy::Str));
                        secret |= av.is_secret;
                        let qly = BckQualTy {
                            ty: BckTy::Str,
                            cap: None,
                            is_secret: av.is_secret,
                        };
                        self.verify_assignable(&qly, &av, self.module.arena.expr_span(aeid));
                    }
                    let mut out = BckVal::rvalue(BckTy::Bool);
                    out.is_secret = secret;
                    out
                }
                "trim" => {
                    if !args.is_empty() {
                        self.diags.error(
                            "DK-E303",
                            "arity",
                            "`Text.trim()` expects 0 arguments",
                            span,
                        );
                    }
                    let mut out = BckVal::rvalue(BckTy::Str);
                    out.is_secret = recv_val.is_secret;
                    out
                }
                _ => self.report_unknown_method(&recv_val.ty, method, args, ctx, span),
            },
            other => self.report_unknown_method(&other, method, args, ctx, span),
        }
    }

    fn report_unknown_method(
        &mut self,
        recv_ty: &BckTy,
        method: &str,
        args: &[ExprId],
        ctx: &mut FnCheckCtx,
        span: Span,
    ) -> BckVal {
        for &a in args {
            let _ = self.check_expr(ctx, a, None);
        }
        self.diags.error(
            "DK-E302",
            "method",
            format!("unknown method `{method}` on `{}`", recv_ty.display_bck()),
            span,
        );
        BckVal::unknown()
    }

    fn require_mutable_receiver(
        &mut self,
        recv_val: &BckVal,
        op_label: &str,
        recv_eid: ExprId,
        args: &[ExprId],
        span: Span,
    ) {
        if !recv_val.is_mutable_place && recv_val.cap != Some(OwnershipCap::Mut) {
            self.diags.error(
                "DK-E306",
                "ownership",
                format!("`{op_label}` requires a `mut` receiver binding"),
                span,
            );
        }
        if let Some(recv_path) = extract_access_path(&self.module.arena, recv_eid) {
            let mut entries = vec![(recv_path, true, self.module.arena.expr_span(recv_eid))];
            for &aeid in args {
                if let Some(p) = extract_access_path(&self.module.arena, aeid) {
                    entries.push((p, false, self.module.arena.expr_span(aeid)));
                }
            }
            self.check_disjoint_borrows(&entries);
        }
    }

    fn check_disjoint_borrows(&mut self, entries: &[(Vec<String>, bool, Span)]) {
        for i in 0..entries.len() {
            for j in (i + 1)..entries.len() {
                let (ref pi, mut_i, _) = entries[i];
                let (ref pj, mut_j, span_j) = entries[j];
                if (mut_i || mut_j) && paths_overlap(pi, pj) {
                    self.diags.error(
                        "DK-E502",
                        "borrow",
                        format!(
                            "overlapping mutable borrow of `{}` and `{}` in single call",
                            pi.join("."),
                            pj.join(".")
                        ),
                        span_j,
                    );
                    return;
                }
            }
        }
    }

    fn require_capability(&mut self, ctx: &FnCheckCtx, cap: &str, span: Span) {
        if ctx.is_isr && matches!(cap, "Console" | "Fs" | "Net" | "Clock" | "Env" | "Store") {
            self.diags.error(
                "DK-E339",
                "isr",
                format!("`@isr` interrupt handler cannot invoke hosted capability `{cap}`"),
                span,
            );
            return;
        }
        if self.profile == ExecProfile::Freestanding
            && matches!(cap, "Console" | "Fs" | "Net" | "Clock" | "Env" | "Store")
        {
            self.diags.error(
                "DK-E338",
                "profile",
                format!("`@profile(freestanding)` forbids hosted capability `{cap}`"),
                span,
            );
            return;
        }
        if !ctx.using_caps.contains(cap) {
            self.diags.error(
                "DK-E708",
                "capability",
                format!(
                    "operation requires capability `{cap}`, which is not declared in `{}`'s `using [...]` clause",
                    ctx.fn_name
                ),
                span,
            );
        }
    }

    fn consume_if_affine(&mut self, ctx: &mut FnCheckCtx, eid: ExprId) {
        let span = self.module.arena.expr_span(eid);
        self.consume_if_affine_checked(ctx, eid, span);
    }

    fn consume_for_iso(&mut self, ctx: &mut FnCheckCtx, eid: ExprId, _span: Span) {
        if ctx.in_contract {
            return;
        }
        if let Some((var_name, _)) = root_move_candidate(&self.module.arena, eid) {
            if let Some(binding) = ctx.lookup(&var_name).cloned() {
                if binding.qly.cap != Some(OwnershipCap::Mut)
                    && (!binding.is_param || binding.qly.cap == Some(OwnershipCap::Iso))
                {
                    ctx.moved_vars.insert(var_name);
                }
            }
        }
    }

    fn consume_if_affine_checked(&mut self, ctx: &mut FnCheckCtx, eid: ExprId, _span: Span) {
        if ctx.in_contract {
            return;
        }
        if let Some((var_name, is_field_proj)) = root_move_candidate(&self.module.arena, eid) {
            if let Some(binding) = ctx.lookup(&var_name).cloned() {
                if !is_field_proj {
                    if binding.is_affine_iso || self.is_non_copy_owned(&binding) {
                        ctx.moved_vars.insert(var_name);
                    }
                } else {
                    // Field projection move: moves parent if projected field itself is non-copy / `iso`.
                    let fval_ty = self
                        .expr_types
                        .get(&eid)
                        .map(|tr| tr.name.clone())
                        .unwrap_or_default();
                    if (binding.is_affine_iso || self.is_non_copy_owned(&binding))
                        && self.is_named_type_non_copy(&fval_ty)
                    {
                        ctx.moved_vars.insert(var_name);
                    }
                }
            }
        }
    }

    fn is_non_copy_owned(&self, binding: &LocalBinding) -> bool {
        if binding.qly.cap == Some(OwnershipCap::Mut) {
            return false;
        }
        if binding.is_param && binding.qly.cap != Some(OwnershipCap::Iso) {
            // Unannotated / `val` parameter is a shared-read borrow, not an owned move source.
            return false;
        }
        self.is_type_affine_or_non_copy(&binding.qly.ty)
    }

    fn is_named_type_non_copy(&self, name: &str) -> bool {
        if matches!(
            name,
            "Columnar" | "topology" | "SealedPool" | "SpscRing" | "ReadFile" | "WriteDir"
        ) {
            return true;
        }
        if let Some(sinfo) = self.schemas.get(name) {
            let ty = BckTy::Schema {
                name: sinfo.name.clone(),
                brand: None,
                state: None,
            };
            if self.is_type_affine_or_non_copy(&ty) {
                return true;
            }
        }
        if self.variants.contains_key(name) {
            let ty = BckTy::Variant {
                name: name.to_string(),
                type_args: Vec::new(),
            };
            if self.is_type_affine_or_non_copy(&ty) {
                return true;
            }
        }
        false
    }

    fn is_type_affine_or_non_copy(&self, ty: &BckTy) -> bool {
        let mut visited = BTreeSet::new();
        self.is_type_affine_rec(ty, &mut visited)
    }

    fn is_type_affine_rec(&self, ty: &BckTy, visited: &mut BTreeSet<String>) -> bool {
        match ty {
            BckTy::Columnar { .. }
            | BckTy::Topology { .. }
            | BckTy::SpscRing { .. }
            | BckTy::ReadFile
            | BckTy::WriteDir => true,
            BckTy::Optional(inner) => {
                inner.cap == Some(OwnershipCap::Iso) || self.is_type_affine_rec(&inner.ty, visited)
            }
            BckTy::Result { ok, err } => {
                ok.cap == Some(OwnershipCap::Iso)
                    || self.is_type_affine_rec(&ok.ty, visited)
                    || self.is_type_affine_rec(err, visited)
            }
            BckTy::Schema { name, state, .. } => {
                if state.is_some() {
                    return true;
                }
                if !visited.insert(name.clone()) {
                    return false;
                }
                let res = self.schemas.get(name).is_some_and(|s| {
                    s.fields.iter().any(|f| {
                        f.qly.cap == Some(OwnershipCap::Iso)
                            || self.is_type_affine_rec(&f.qly.ty, visited)
                    })
                });
                visited.remove(name);
                res
            }
            BckTy::Variant { name, type_args } => {
                if type_args.iter().any(|ta| {
                    ta.cap == Some(OwnershipCap::Iso) || self.is_type_affine_rec(&ta.ty, visited)
                }) {
                    return true;
                }
                if !visited.insert(name.clone()) {
                    return false;
                }
                let res = self.variants.get(name).is_some_and(|v| {
                    v.arms.iter().any(|a| {
                        a.fields.iter().any(|(_, fq)| {
                            fq.cap == Some(OwnershipCap::Iso)
                                || self.is_type_affine_rec(&fq.ty, visited)
                        })
                    })
                });
                visited.remove(name);
                res
            }
            _ => false,
        }
    }

    fn type_contains_secret(&self, ty: &BckTy) -> bool {
        let mut visited = BTreeSet::new();
        self.type_contains_secret_rec(ty, &mut visited)
    }

    fn type_contains_secret_rec(&self, ty: &BckTy, visited: &mut BTreeSet<String>) -> bool {
        match ty {
            BckTy::Slice(e)
            | BckTy::Columnar { elem: e, .. }
            | BckTy::SpscRing { elem: e, .. }
            | BckTy::Optional(e) => e.is_secret || self.type_contains_secret_rec(&e.ty, visited),
            BckTy::Result { ok, .. } => {
                ok.is_secret || self.type_contains_secret_rec(&ok.ty, visited)
            }
            BckTy::Schema { name, .. } => {
                if !visited.insert(name.clone()) {
                    return false;
                }
                let res = self.schemas.get(name).is_some_and(|s| {
                    s.fields.iter().any(|f| {
                        f.qly.is_secret || self.type_contains_secret_rec(&f.qly.ty, visited)
                    })
                });
                visited.remove(name);
                res
            }
            BckTy::Variant { name, type_args } => {
                if type_args
                    .iter()
                    .any(|ta| ta.is_secret || self.type_contains_secret_rec(&ta.ty, visited))
                {
                    return true;
                }
                if !visited.insert(name.clone()) {
                    return false;
                }
                let res = self.variants.get(name).is_some_and(|v| {
                    v.arms.iter().any(|a| {
                        a.fields.iter().any(|(_, fq)| {
                            fq.is_secret || self.type_contains_secret_rec(&fq.ty, visited)
                        })
                    })
                });
                visited.remove(name);
                res
            }
            _ => false,
        }
    }

    fn verify_index_integer(&mut self, ty: &BckTy, span: Span) {
        match ty {
            BckTy::Unknown => {}
            BckTy::Int { kind, unit } => {
                if !unit.is_dimensionless() {
                    self.diags.error(
                        "DK-E312",
                        "unit",
                        format!(
                            "index offset must be dimensionless, found `{}`",
                            ty.display_bck()
                        ),
                        span,
                    );
                } else if kind.is_signed() {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "index offset must be unsigned `usize`, found `{}`",
                            kind.as_str()
                        ),
                        span,
                    );
                }
            }
            BckTy::IntLit { signed_only, unit } => {
                if !unit.is_dimensionless() {
                    self.diags.error(
                        "DK-E312",
                        "unit",
                        "index offset must be dimensionless",
                        span,
                    );
                } else if *signed_only {
                    self.diags
                        .error("DK-E303", "type", "index offset cannot be negative", span);
                }
            }
            other => {
                self.diags.error(
                    "DK-E303",
                    "type",
                    format!(
                        "index offset must be an integer, found `{}`",
                        other.display_bck()
                    ),
                    span,
                );
            }
        }
    }

    fn verify_assignable(&mut self, expected: &BckQualTy, found: &BckVal, span: Span) {
        if matches!(expected.ty, BckTy::Unknown) || matches!(found.ty, BckTy::Unknown) {
            return;
        }

        // 1. Constant-Time `secret` Taint Leak (`DK-E922` / `E_SECRET_LEAK`).
        //    An aggregate `Schema`/`Variant` whose own declaration carries a `secret` field
        //    (`self.type_contains_secret(&expected.ty)`) preserves field-level secrecy when bound
        //    or returned as that aggregate, whereas non-`secret` types without secret fields
        //    (and `fail`, `Effect` ops, `Console`/`Fs`/`Net`/`Store`, and `==`/`!=` branches) reject it!
        let expected_allows_secret = expected.is_secret || self.type_contains_secret(&expected.ty);
        if (found.is_secret || self.type_contains_secret(&found.ty)) && !expected_allows_secret {
            self.diags.error(
                "DK-E922",
                "secret",
                format!(
                    "cannot implicitly convert or leak `secret` value of type `{}` to non-`secret` `{}`",
                    found.ty.display_bck(),
                    expected.display_bck()
                ),
                span,
            );
            return;
        }

        // 2. Ownership capability check (`VA-C5` -> `DK-E315`): if expected requires unique `iso`,
        //    found must own the value (cannot upgrade a shared-read `in`/`val` or `mut` borrow to `iso`!).
        if expected.cap == Some(OwnershipCap::Iso)
            && (!found.has_iso_ownership
                || matches!(found.cap, Some(OwnershipCap::Mut | OwnershipCap::Val)))
        {
            self.diags.error(
                "DK-E315",
                "affine",
                format!(
                    "expected unique `iso` ownership for `{}`, found borrowed/shared binding",
                    expected.display_bck()
                ),
                span,
            );
            return;
        }

        if self.types_compatible(&expected.ty, &found.ty) {
            return;
        }

        // 3. Diagnostic priority ladder for specific Binchkn Freeze 0.1/0.2 error codes.
        if is_secret_drop_pair(&expected.ty, &found.ty) {
            self.diags.error(
                "DK-E922",
                "secret",
                format!(
                    "cannot drop `secret` element qualifier when converting `{}` to `{}`",
                    found.ty.display_bck(),
                    expected.ty.display_bck()
                ),
                span,
            );
        } else if is_link_forge_pair(&expected.ty, &found.ty) {
            self.diags.error(
                "DK-E328",
                "link",
                format!(
                    "cannot forge or convert `{}` into unforgeable `{}`",
                    found.ty.display_bck(),
                    expected.ty.display_bck()
                ),
                span,
            );
        } else if is_brand_mismatch(&expected.ty, &found.ty) {
            self.diags.error(
                "DK-E330",
                "brand",
                format!(
                    "pool/link brand mismatch: expected `{}`, found `{}`",
                    expected.ty.display_bck(),
                    found.ty.display_bck()
                ),
                span,
            );
        } else if is_typestate_mismatch(&expected.ty, &found.ty) {
            self.diags.error(
                "DK-E317",
                "typestate",
                format!(
                    "typestate mismatch: expected `{}`, found `{}`",
                    expected.ty.display_bck(),
                    found.ty.display_bck()
                ),
                span,
            );
        } else if is_unit_mismatch_pair(&expected.ty, &found.ty) {
            self.diags.error(
                "DK-E312",
                "unit",
                format!(
                    "physical unit mismatch: expected `{}`, found `{}`",
                    expected.ty.display_bck(),
                    found.ty.display_bck()
                ),
                span,
            );
        } else if is_result_err_mismatch(&expected.ty, &found.ty) {
            self.diags.error(
                "DK-E337",
                "error_handling",
                format!(
                    "error type mismatch: expected `{}`, found `{}`",
                    expected.ty.display_bck(),
                    found.ty.display_bck()
                ),
                span,
            );
        } else {
            self.diags.error(
                "DK-E303",
                "type",
                format!(
                    "type mismatch: expected `{}`, found `{}`",
                    expected.ty.display_bck(),
                    found.ty.display_bck()
                ),
                span,
            );
        }
    }

    fn qual_compatible(&self, expected: &BckQualTy, found: &BckQualTy) -> bool {
        if found.is_secret && !expected.is_secret {
            return false;
        }
        if expected.cap == Some(OwnershipCap::Iso)
            && matches!(found.cap, Some(OwnershipCap::Mut | OwnershipCap::Val))
        {
            return false;
        }
        self.types_compatible(&expected.ty, &found.ty)
    }

    fn qual_exact(&self, a: &BckQualTy, b: &BckQualTy) -> bool {
        if matches!(a.ty, BckTy::Unknown) || matches!(b.ty, BckTy::Unknown) {
            return true;
        }
        a.is_secret == b.is_secret && a.cap == b.cap && self.types_exact(&a.ty, &b.ty)
    }

    fn types_compatible(&self, expected: &BckTy, found: &BckTy) -> bool {
        self.types_compatible_inner(expected, found, false)
    }

    fn types_compatible_inner(&self, expected: &BckTy, found: &BckTy, ignore_secret: bool) -> bool {
        if matches!(expected, BckTy::Unknown) || matches!(found, BckTy::Unknown) {
            return true;
        }
        match (expected, found) {
            (BckTy::Unit, BckTy::Unit)
            | (BckTy::Bool, BckTy::Bool)
            | (BckTy::Str, BckTy::Str)
            | (BckTy::ReadFile, BckTy::ReadFile)
            | (BckTy::WriteDir, BckTy::WriteDir)
            | (BckTy::Lines, BckTy::Lines) => true,
            (BckTy::Int { kind: ek, unit: eu }, BckTy::Int { kind: fk, unit: fu }) => {
                eu == fu && fk.can_widen_to(*ek)
            }
            (
                BckTy::Int { kind: ek, unit: eu },
                BckTy::IntLit {
                    signed_only,
                    unit: fu,
                },
            ) => eu == fu && (!*signed_only || ek.is_signed()),
            (BckTy::Float { bits: eb, unit: eu }, BckTy::Float { bits: fb, unit: fu }) => {
                eb == fb && eu == fu
            }
            (BckTy::Float { unit: eu, .. }, BckTy::FloatLit { unit: fu }) => eu == fu,
            (BckTy::Slice(ea), BckTy::Slice(fa)) => {
                if ignore_secret {
                    self.types_exact_ignoring_secret(&ea.ty, &fa.ty)
                } else {
                    self.qual_exact(ea, fa)
                }
            }
            (
                BckTy::Columnar {
                    elem: ea,
                    cap: ecap,
                },
                BckTy::Columnar {
                    elem: fa,
                    cap: fcap,
                },
            ) => {
                let elem_ok = if ignore_secret {
                    self.types_exact_ignoring_secret(&ea.ty, &fa.ty)
                } else {
                    self.qual_exact(ea, fa)
                };
                elem_ok && ecap == fcap
            }
            (
                BckTy::Topology {
                    elem: ee,
                    cap: ec,
                    brand: eb,
                },
                BckTy::Topology {
                    elem: fe,
                    cap: fc,
                    brand: fb,
                },
            ) => ee == fe && (ec.is_none() || ec == fc) && eb == fb,
            (
                BckTy::Link {
                    target: et,
                    brand: eb,
                },
                BckTy::Link {
                    target: ft,
                    brand: fb,
                },
            ) => et == ft && eb == fb,
            (BckTy::Mmio(ed), BckTy::Mmio(fd)) => ed == fd,
            (BckTy::SpscRing { elem: ee, cap: ec }, BckTy::SpscRing { elem: fe, cap: fc }) => {
                let elem_ok = if ignore_secret {
                    self.types_exact_ignoring_secret(&ee.ty, &fe.ty)
                } else {
                    self.qual_exact(ee, fe)
                };
                elem_ok && ec == fc
            }
            (
                BckTy::Schema {
                    name: en,
                    brand: eb,
                    state: es,
                },
                BckTy::Schema {
                    name: fnm,
                    brand: fb,
                    state: fs,
                },
            ) => {
                if en != fnm || es != fs {
                    return false;
                }
                let has_brand_param = self
                    .schemas
                    .get(en)
                    .is_some_and(|s| s.brand_param.is_some());
                if has_brand_param {
                    // Never allow erasing a concrete brand `fb = Some(..)` into unbranded `eb = None` (`VA-C3` -> `DK-E330`)!
                    // Only an unconstrained fresh node (`fb.is_none()`) may instantiate into `eb`.
                    fb.is_none() || eb == fb
                } else {
                    eb == fb
                }
            }
            (
                BckTy::Variant {
                    name: en,
                    type_args: eta,
                },
                BckTy::Variant {
                    name: fnm,
                    type_args: fta,
                },
            ) => {
                en == fnm
                    && eta.len() == fta.len()
                    && eta.iter().zip(fta.iter()).all(|(a, b)| {
                        if ignore_secret {
                            self.types_compatible_inner(&a.ty, &b.ty, true)
                        } else {
                            self.qual_compatible(a, b)
                        }
                    })
            }
            (BckTy::BuiltinErr(en), BckTy::BuiltinErr(fnm)) => en == fnm,
            (BckTy::BuiltinErr(en), BckTy::Variant { name: fnm, .. })
            | (BckTy::Variant { name: en, .. }, BckTy::BuiltinErr(fnm)) => en == fnm,
            (BckTy::TypeParam(a), BckTy::TypeParam(b)) => a == b,
            (BckTy::Optional(ea), BckTy::Optional(fa)) => {
                if ignore_secret {
                    self.types_compatible_inner(&ea.ty, &fa.ty, true)
                } else {
                    self.qual_compatible(ea, fa)
                }
            }
            (BckTy::Result { ok: eok, err: eerr }, BckTy::Result { ok: fok, err: ferr }) => {
                let ok_compat = if ignore_secret {
                    self.types_compatible_inner(&eok.ty, &fok.ty, true)
                } else {
                    self.qual_compatible(eok, fok)
                };
                ok_compat && self.types_compatible_inner(eerr, ferr, ignore_secret)
            }
            _ => false,
        }
    }

    fn types_exact(&self, a: &BckTy, b: &BckTy) -> bool {
        if matches!(a, BckTy::Unknown) || matches!(b, BckTy::Unknown) {
            return true;
        }
        match (a, b) {
            (BckTy::Int { kind: ka, unit: ua }, BckTy::Int { kind: kb, unit: ub }) => {
                ka == kb && ua == ub
            }
            _ => self.types_compatible(a, b) && self.types_compatible(b, a),
        }
    }

    fn types_exact_ignoring_secret(&self, a: &BckTy, b: &BckTy) -> bool {
        if matches!(a, BckTy::Unknown) || matches!(b, BckTy::Unknown) {
            return true;
        }
        match (a, b) {
            (BckTy::Int { kind: ka, unit: ua }, BckTy::Int { kind: kb, unit: ub }) => {
                ka == kb && ua == ub
            }
            _ => self.types_compatible_inner(a, b, true) && self.types_compatible_inner(b, a, true),
        }
    }

    fn types_comparable(&self, a: &BckTy, b: &BckTy) -> bool {
        self.types_compatible(a, b) || self.types_compatible(b, a)
    }

    fn types_comparable_ignoring_secret(&self, a: &BckTy, b: &BckTy) -> bool {
        self.types_compatible_inner(a, b, true) || self.types_compatible_inner(b, a, true)
    }

    fn default_io_err_ty(&self) -> BckTy {
        if self.variants.contains_key("IoErr") {
            BckTy::Variant {
                name: "IoErr".to_string(),
                type_args: Vec::new(),
            }
        } else {
            BckTy::BuiltinErr("IoErr".to_string())
        }
    }

    fn type_carries_slice(&self, ty: &BckTy) -> bool {
        let mut visited = BTreeSet::new();
        self.type_carries_slice_rec(ty, &mut visited)
    }

    fn type_carries_slice_rec(&self, ty: &BckTy, visited: &mut BTreeSet<String>) -> bool {
        match ty {
            BckTy::Slice(_) => true,
            BckTy::Columnar { elem, .. } | BckTy::SpscRing { elem, .. } => {
                self.type_carries_slice_rec(&elem.ty, visited)
            }
            BckTy::Optional(inner) => self.type_carries_slice_rec(&inner.ty, visited),
            BckTy::Result { ok, err } => {
                self.type_carries_slice_rec(&ok.ty, visited)
                    || self.type_carries_slice_rec(err, visited)
            }
            BckTy::Schema { name, .. } => {
                if !visited.insert(name.clone()) {
                    return false;
                }
                let res = self.schemas.get(name).is_some_and(|s| {
                    s.fields
                        .iter()
                        .any(|f| self.type_carries_slice_rec(&f.qly.ty, visited))
                });
                visited.remove(name);
                res
            }
            BckTy::Variant { name, type_args } => {
                if type_args
                    .iter()
                    .any(|ta| self.type_carries_slice_rec(&ta.ty, visited))
                {
                    return true;
                }
                if !visited.insert(name.clone()) {
                    return false;
                }
                let res = self.variants.get(name).is_some_and(|v| {
                    v.arms.iter().any(|a| {
                        a.fields
                            .iter()
                            .any(|(_, fq)| self.type_carries_slice_rec(&fq.ty, visited))
                    })
                });
                visited.remove(name);
                res
            }
            _ => false,
        }
    }

    fn estimate_param_stack_bytes(&self, qly: &BckQualTy) -> u64 {
        if qly.cap == Some(OwnershipCap::Mut) {
            return 8;
        }
        match &qly.ty {
            BckTy::Columnar { .. }
            | BckTy::Topology { .. }
            | BckTy::SpscRing { .. }
            | BckTy::Mmio(_) => 8,
            other => self.estimate_local_stack_bytes(other),
        }
    }

    fn estimate_local_stack_bytes(&self, ty: &BckTy) -> u64 {
        let mut visited = BTreeSet::new();
        self.estimate_ty_bytes_rec(ty, &mut visited)
    }

    fn estimate_ty_bytes_rec(&self, ty: &BckTy, visited: &mut BTreeSet<String>) -> u64 {
        match ty {
            BckTy::Unit => 0,
            BckTy::Bool => 8,
            BckTy::Int { kind, .. } => kind.byte_size().max(8),
            BckTy::Float { bits, .. } => (u64::from(*bits) / 8).max(8),
            BckTy::IntLit { .. } | BckTy::FloatLit { .. } | BckTy::Link { .. } => 8,
            BckTy::Str | BckTy::Slice(_) => 16,
            BckTy::Mmio(_) | BckTy::ReadFile | BckTy::WriteDir | BckTy::Lines => 8,
            BckTy::Columnar { elem, cap: Some(c) } | BckTy::SpscRing { elem, cap: c } => {
                let n = c.replace('_', "").parse::<u64>().unwrap_or(1);
                let elem_sz = self.estimate_ty_bytes_rec(&elem.ty, visited).max(1);
                16u64.saturating_add(n.saturating_mul(elem_sz))
            }
            BckTy::Columnar { cap: None, .. } | BckTy::Topology { .. } => 24,
            BckTy::Schema { name, .. } => {
                if !visited.insert(name.clone()) {
                    return 8;
                }
                let sum = self
                    .schemas
                    .get(name)
                    .map(|s| {
                        s.fields
                            .iter()
                            .map(|f| self.estimate_ty_bytes_rec(&f.qly.ty, visited))
                            .fold(0u64, u64::saturating_add)
                    })
                    .unwrap_or(8);
                visited.remove(name);
                sum.max(8)
            }
            BckTy::Optional(inner) => {
                8u64.saturating_add(self.estimate_ty_bytes_rec(&inner.ty, visited))
            }
            BckTy::Result { ok, err } => 8u64.saturating_add(
                self.estimate_ty_bytes_rec(&ok.ty, visited)
                    .max(self.estimate_ty_bytes_rec(err, visited)),
            ),
            _ => 8,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum NumericBase {
    Int(IntKind),
    IntLit(bool),
    Float(u8),
    FloatLit,
}

fn normalize_brand_or_ident(raw: &str) -> String {
    raw.trim().trim_start_matches('@').trim().to_string()
}

fn extract_bck_origin_ns(attrs: &[Attr]) -> Option<String> {
    for a in attrs {
        if a.name == "__bck_origin_ns" {
            if let Some(arg) = a.args.first() {
                let v = arg.value.trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

fn is_diverging_call_expr(arena: &dekker_front::ast::AstArena, eid: ExprId) -> bool {
    if let Expr::Call { callee, .. } = arena.expr(eid) {
        if let Expr::Ident(sym) = arena.expr(*callee) {
            return matches!(arena.text.resolve(*sym), "panic" | "unreachable" | "abort");
        }
    }
    false
}

fn is_short_circuit_aggregate(ty: &BckTy) -> bool {
    matches!(
        ty,
        BckTy::Schema { .. }
            | BckTy::Variant { .. }
            | BckTy::Slice(_)
            | BckTy::Columnar { .. }
            | BckTy::SpscRing { .. }
            | BckTy::Str
            | BckTy::Optional(_)
            | BckTy::Result { .. }
    )
}

fn root_place_var(arena: &dekker_front::ast::AstArena, eid: ExprId) -> Option<String> {
    if arena.link_deref_exprs.contains(&eid) {
        return None;
    }
    match arena.expr(eid) {
        Expr::Ident(sym) => Some(arena.text.resolve(*sym).to_string()),
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            root_place_var(arena, *inner)
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::BitIndex { base, .. }
        | Expr::BitSlice { base, .. } => root_place_var(arena, *base),
        _ => None,
    }
}

fn has_attr_ci(attrs: &[Attr], target: &str) -> bool {
    attrs.iter().any(|a| a.name.eq_ignore_ascii_case(target))
}

fn extract_attr_u64(attrs: &[Attr], attr_name: &str, key_name: &str) -> Option<u64> {
    for a in attrs {
        if a.name.eq_ignore_ascii_case(attr_name) {
            for arg in &a.args {
                let k = arg.key.as_deref().map(|s| s.trim().trim_start_matches('@'));
                if k == Some(key_name) {
                    if let Ok(v) = arg.value.trim().replace('_', "").parse::<u64>() {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

fn extract_attr_first_u64(attrs: &[Attr], attr_name: &str) -> Option<u64> {
    for a in attrs {
        if a.name.eq_ignore_ascii_case(attr_name) {
            if let Some(first) = a.args.first() {
                if let Ok(v) = first.value.trim().replace('_', "").parse::<u64>() {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn extract_struct_generics(sc: &StructDecl) -> (Option<String>, Vec<String>) {
    let mut brand = None;
    let mut tps = Vec::new();
    for gp in &sc.generic_params {
        match gp {
            GenericParam::Type { name, .. } => {
                let trimmed = name.trim();
                if let Some(b) = trimmed.strip_prefix('@') {
                    brand = Some(b.trim().to_string());
                } else {
                    tps.push(trimmed.to_string());
                }
            }
            GenericParam::Const { name, .. } => {
                tps.push(name.trim().to_string());
            }
        }
    }
    (brand, tps)
}

fn collect_implicit_brands_from_type_ref(
    ty_ref: &TypeRef,
    explicit_meta: Option<&BckTypeMeta>,
    by_span: &BTreeMap<(u32, u32), BckTypeMeta>,
    declared_states: &BTreeMap<String, String>,
    out_brands: &mut BTreeSet<String>,
) {
    let meta = explicit_meta.or_else(|| by_span.get(&(ty_ref.span.start, ty_ref.span.end)));
    if let Some(m) = meta {
        if let Some(ref b) = m.brand {
            let clean = normalize_brand_or_ident(b);
            if !clean.is_empty() && !declared_states.contains_key(&clean) {
                out_brands.insert(clean);
            }
        }
        for ta in &m.type_args {
            collect_brands_from_str(ta, declared_states, out_brands);
        }
    }
    collect_brands_from_str(&ty_ref.name, declared_states, out_brands);
    if let Some(ref u) = ty_ref.unit {
        collect_brands_from_str(u, declared_states, out_brands);
    }
    if let Some(ref err) = ty_ref.error_ty {
        collect_implicit_brands_from_type_ref(err, None, by_span, declared_states, out_brands);
    }
}

fn collect_brands_from_str(
    s: &str,
    declared_states: &BTreeMap<String, String>,
    out_brands: &mut BTreeSet<String>,
) {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            i += 1;
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if i > start {
                let tag = &s[start..i];
                if !declared_states.contains_key(tag) {
                    out_brands.insert(tag.to_string());
                }
            }
        } else {
            i += 1;
        }
    }
}

fn collect_value_schema_deps(ty: &BckTy, out: &mut Vec<String>) {
    match ty {
        BckTy::Schema { name, .. } => out.push(name.clone()),
        BckTy::Optional(inner) => collect_value_schema_deps(&inner.ty, out),
        BckTy::Variant { type_args, .. } => {
            for ta in type_args {
                collect_value_schema_deps(&ta.ty, out);
            }
        }
        BckTy::Result { ok, err } => {
            collect_value_schema_deps(&ok.ty, out);
            collect_value_schema_deps(err, out);
        }
        // Indirection containers (`Link`, `Slice`, `Columnar`, `Topology`, `SpscRing`, `Mmio`) break direct value cycles!
        _ => {}
    }
}

fn strip_kw_prefix<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(kw)?;
    if rest.chars().next().is_some_and(char::is_whitespace) {
        Some(rest.trim_start())
    } else {
        None
    }
}

fn find_top_level_char(s: &str, target: char) -> Option<usize> {
    let mut depth = 0u32;
    for (i, ch) in s.char_indices() {
        if ch == target && depth == 0 {
            return Some(i);
        }
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

fn split_top_level_bang(s: &str) -> Option<(&str, &str)> {
    let mut depth = 0u32;
    for (i, ch) in s.char_indices() {
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            '!' if depth == 0 => {
                return Some((s[..i].trim(), s[i + 1..].trim()));
            }
            _ => {}
        }
    }
    None
}

fn split_top_level_commas(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0u32;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                let piece = s[start..i].trim();
                if !piece.is_empty() {
                    out.push(piece.to_string());
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = s[start..].trim();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    out
}

fn has_top_level_unit_op(s: &str) -> bool {
    let mut depth = 0u32;
    for ch in s.chars() {
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            '*' | '/' if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

fn split_target_and_brand(raw: &str) -> (String, Option<String>) {
    let s = raw.trim();
    if let Some((lhs, rhs)) = s.split_once('@') {
        let t = lhs.trim().to_string();
        let b = rhs.trim().trim_end_matches('?').trim().to_string();
        (t, (!b.is_empty()).then_some(b))
    } else {
        (s.to_string(), None)
    }
}

fn extract_brand_for_param(pattern: &BckTy, actual: &BckTy, param_brand: &str) -> Option<String> {
    match (pattern, actual) {
        (
            BckTy::Link {
                brand: Some(pb), ..
            },
            BckTy::Link {
                brand: Some(ab), ..
            },
        ) if pb == param_brand => Some(ab.clone()),
        (BckTy::Optional(p), BckTy::Optional(a)) => {
            extract_brand_for_param(&p.ty, &a.ty, param_brand)
        }
        _ => None,
    }
}

fn has_unbound_generics(ty: &BckTy, sig: &FnSigInfo) -> bool {
    match ty {
        BckTy::TypeParam(_) => true,
        BckTy::Link { brand: Some(b), .. }
        | BckTy::Topology { brand: Some(b), .. }
        | BckTy::Schema { brand: Some(b), .. }
            if sig.brands.contains(b) =>
        {
            true
        }
        BckTy::Columnar { elem, cap } => {
            has_unbound_generics(&elem.ty, sig)
                || cap.as_ref().is_some_and(|c| sig.const_params.contains(c))
        }
        BckTy::SpscRing { elem, cap } => {
            has_unbound_generics(&elem.ty, sig) || sig.const_params.contains(cap)
        }
        BckTy::Slice(inner) | BckTy::Optional(inner) => has_unbound_generics(&inner.ty, sig),
        BckTy::Variant { type_args, .. } => {
            type_args.iter().any(|t| has_unbound_generics(&t.ty, sig))
        }
        BckTy::Result { ok, err } => {
            has_unbound_generics(&ok.ty, sig) || has_unbound_generics(err, sig)
        }
        _ => false,
    }
}

fn extract_access_path(arena: &dekker_front::ast::AstArena, eid: ExprId) -> Option<Vec<String>> {
    if arena.link_deref_exprs.contains(&eid) {
        return None;
    }
    match arena.expr(eid) {
        Expr::Ident(sym) => Some(vec![arena.text.resolve(*sym).to_string()]),
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) | Expr::Try(inner) => {
            extract_access_path(arena, *inner)
        }
        Expr::Field { base, field } => {
            let mut p = extract_access_path(arena, *base)?;
            p.push(arena.text.resolve(*field).to_string());
            Some(p)
        }
        Expr::BitIndex { base, bit } => {
            let mut p = extract_access_path(arena, *base)?;
            if let Some(ConstValue::Int(idx_val)) =
                eval_simple_const_expr(arena, *bit, &BTreeMap::new())
            {
                p.push(format!("[{idx_val}]"));
            }
            Some(p)
        }
        Expr::BitSlice { base, .. } => extract_access_path(arena, *base),
        Expr::Call { callee, args } => {
            // Trace projection/view calls (`xs.as_slice()`, `xs.slice(...)`, `xs.subslice(...)`)
            // back to the underlying collection root so `alias_slice(mut xs, xs.as_slice())`
            // is rejected with `DK-E502` (`VA-H1`).
            if let Expr::Field { base, field } = arena.expr(*callee) {
                let mname = arena.text.resolve(*field);
                if matches!(
                    mname,
                    "as_slice"
                        | "slice"
                        | "subslice"
                        | "get"
                        | "u8"
                        | "u16_le"
                        | "u32_le"
                        | "u64_le"
                        | "u16_be"
                        | "u32_be"
                        | "u64_be"
                        | "trim"
                ) {
                    return extract_access_path(arena, *base);
                }
            }
            if (arena.pipe_exprs.contains(&eid) || arena.pipe_try_exprs.contains(&eid))
                && !args.is_empty()
            {
                if let Expr::Ident(sym) = arena.expr(*callee) {
                    if matches!(arena.text.resolve(*sym), "as_slice" | "slice" | "subslice") {
                        return extract_access_path(arena, args[0]);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn paths_overlap(a: &[String], b: &[String]) -> bool {
    !a.is_empty() && !b.is_empty() && (a.starts_with(b) || b.starts_with(a))
}

fn root_move_candidate(arena: &dekker_front::ast::AstArena, eid: ExprId) -> Option<(String, bool)> {
    if arena.link_deref_exprs.contains(&eid) || arena.morph_exprs.contains_key(&eid) {
        return None;
    }
    match arena.expr(eid) {
        Expr::Ident(sym) => Some((arena.text.resolve(*sym).to_string(), false)),
        Expr::Grouped(inner) | Expr::Move(inner) => root_move_candidate(arena, *inner),
        Expr::Field { base, .. } => {
            let (root, _) = root_move_candidate(arena, *base)?;
            Some((root, true))
        }
        _ => None,
    }
}

fn is_link_ty(ty: &BckTy) -> bool {
    matches!(ty, BckTy::Link { .. })
}

fn is_link_or_opt_link(ty: &BckTy) -> bool {
    match ty {
        BckTy::Link { .. } => true,
        BckTy::Optional(inner) => is_link_or_opt_link(&inner.ty),
        _ => false,
    }
}

fn is_int_like(ty: &BckTy) -> bool {
    matches!(ty, BckTy::Int { .. } | BckTy::IntLit { .. })
}

fn is_secret_drop_pair(expected: &BckTy, found: &BckTy) -> bool {
    match (expected, found) {
        (BckTy::Slice(e), BckTy::Slice(f))
        | (BckTy::Columnar { elem: e, .. }, BckTy::Columnar { elem: f, .. })
        | (BckTy::SpscRing { elem: e, .. }, BckTy::SpscRing { elem: f, .. })
        | (BckTy::Optional(e), BckTy::Optional(f)) => {
            (f.is_secret && !e.is_secret) || is_secret_drop_pair(&e.ty, &f.ty)
        }
        (
            BckTy::Variant {
                name: en,
                type_args: eta,
            },
            BckTy::Variant {
                name: fnm,
                type_args: fta,
            },
        ) if en == fnm && eta.len() == fta.len() => eta
            .iter()
            .zip(fta.iter())
            .any(|(e, f)| (f.is_secret && !e.is_secret) || is_secret_drop_pair(&e.ty, &f.ty)),
        (BckTy::Result { ok: eok, .. }, BckTy::Result { ok: fok, .. }) => {
            (fok.is_secret && !eok.is_secret) || is_secret_drop_pair(&eok.ty, &fok.ty)
        }
        _ => false,
    }
}

fn is_link_forge_pair(expected: &BckTy, found: &BckTy) -> bool {
    match (expected, found) {
        (BckTy::Link { .. }, BckTy::Link { .. }) => false,
        (BckTy::Link { .. }, _) | (_, BckTy::Link { .. }) => true,
        (BckTy::Optional(e), BckTy::Optional(f)) => is_link_forge_pair(&e.ty, &f.ty),
        (BckTy::Optional(e), f) if matches!(e.ty, BckTy::Link { .. }) => {
            !matches!(f, BckTy::Link { .. })
        }
        (BckTy::Result { ok: eok, err: eerr }, BckTy::Result { ok: fok, err: ferr }) => {
            is_link_forge_pair(&eok.ty, &fok.ty) || is_link_forge_pair(eerr, ferr)
        }
        _ => false,
    }
}

fn is_brand_mismatch(expected: &BckTy, found: &BckTy) -> bool {
    match (expected, found) {
        (
            BckTy::Link {
                target: et,
                brand: eb,
            },
            BckTy::Link {
                target: ft,
                brand: fb,
            },
        ) => et == ft && eb != fb,
        (
            BckTy::Topology {
                elem: ee,
                brand: eb,
                ..
            },
            BckTy::Topology {
                elem: fe,
                brand: fb,
                ..
            },
        ) => ee == fe && eb != fb,
        (
            BckTy::Schema {
                name: en,
                brand: eb,
                state: es,
            },
            BckTy::Schema {
                name: fnm,
                brand: fb,
                state: fs,
            },
        ) => en == fnm && es == fs && eb != fb,
        (BckTy::Optional(e), BckTy::Optional(f)) => is_brand_mismatch(&e.ty, &f.ty),
        (BckTy::Result { ok: eok, .. }, BckTy::Result { ok: fok, .. }) => {
            is_brand_mismatch(&eok.ty, &fok.ty)
        }
        _ => false,
    }
}

fn is_typestate_mismatch(expected: &BckTy, found: &BckTy) -> bool {
    match (expected, found) {
        (
            BckTy::Schema {
                name: en,
                state: es,
                ..
            },
            BckTy::Schema {
                name: fnm,
                state: fs,
                ..
            },
        ) => en == fnm && es != fs,
        (BckTy::Optional(e), BckTy::Optional(f)) => is_typestate_mismatch(&e.ty, &f.ty),
        (BckTy::Result { ok: eok, .. }, BckTy::Result { ok: fok, .. }) => {
            is_typestate_mismatch(&eok.ty, &fok.ty)
        }
        _ => false,
    }
}

fn is_unit_mismatch_pair(expected: &BckTy, found: &BckTy) -> bool {
    match (expected, found) {
        (BckTy::Optional(e), BckTy::Optional(f)) => is_unit_mismatch_pair(&e.ty, &f.ty),
        (BckTy::Result { ok: eok, .. }, BckTy::Result { ok: fok, .. }) => {
            is_unit_mismatch_pair(&eok.ty, &fok.ty)
        }
        _ => match (expected.unit_dim(), found.unit_dim()) {
            (Some(eu), Some(fu)) => eu != fu,
            _ => false,
        },
    }
}

fn is_result_err_mismatch(expected: &BckTy, found: &BckTy) -> bool {
    match (expected, found) {
        (BckTy::Result { ok: eok, err: eerr }, BckTy::Result { ok: fok, err: ferr }) => {
            eok.ty == fok.ty && eerr != ferr
        }
        _ => false,
    }
}

fn eval_simple_const_expr(
    arena: &dekker_front::ast::AstArena,
    eid: ExprId,
    known: &BTreeMap<String, ConstValue>,
) -> Option<ConstValue> {
    match arena.expr(eid) {
        Expr::BoolLit(b) => Some(ConstValue::Bool(*b)),
        Expr::IntLit(raw) => parse_bck_int_lit(raw).map(ConstValue::Int),
        Expr::Ident(sym) => known.get(arena.text.resolve(*sym)).copied(),
        Expr::Grouped(inner) => eval_simple_const_expr(arena, *inner, known),
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => match eval_simple_const_expr(arena, *rhs, known)? {
            ConstValue::Int(v) => v.checked_neg().map(ConstValue::Int),
            ConstValue::Bool(_) => None,
        },
        Expr::Unary {
            op: UnaryOp::Not,
            rhs,
        } => match eval_simple_const_expr(arena, *rhs, known)? {
            ConstValue::Bool(b) => Some(ConstValue::Bool(!b)),
            ConstValue::Int(_) => None,
        },
        _ => None,
    }
}

fn parse_bck_int_lit(raw: &str) -> Option<i128> {
    let clean = raw.trim().replace('_', "");
    if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        i128::from_str_radix(hex, 16).ok()
    } else if let Some(bin) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        i128::from_str_radix(bin, 2).ok()
    } else {
        clean.parse::<i128>().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lower_to_dir;
    use dekker_front::ast::{
        BckFieldMeta, BckFnMeta, BckParamMeta, BckSchemaMeta, ConstDecl, FieldDecl, ParamDecl,
        StateSetDecl, SyntaxStyle, ValueVariantArm, ValueVariantDecl, VerifyBlockDecl,
    };
    use dekker_front::diag::bck_alias_for_code;

    fn sp() -> Span {
        Span::new(0, 1, 1, 1)
    }

    fn tr(name: &str) -> TypeRef {
        TypeRef {
            name: name.to_string(),
            unit: None,
            optional: false,
            refinement: None,
            error_ty: None,
            span: sp(),
        }
    }

    fn tr_unit(name: &str, u: &str) -> TypeRef {
        TypeRef {
            name: name.to_string(),
            unit: Some(u.to_string()),
            optional: false,
            refinement: None,
            error_ty: None,
            span: sp(),
        }
    }

    fn tr_opt(mut base: TypeRef) -> TypeRef {
        base.optional = true;
        base
    }

    fn tr_res(mut ok: TypeRef, err: TypeRef) -> TypeRef {
        ok.error_ty = Some(Box::new(err));
        ok
    }

    fn new_clean_module(profile: Option<ExecProfile>, ns: &str, exports: &[&str]) -> Module {
        Module {
            syntax_style: SyntaxStyle::Clean,
            profile,
            namespace: ns.to_string(),
            exports: exports.iter().map(|e| (e.to_string(), sp())).collect(),
            ..Module::default()
        }
    }

    fn check_codes(m: &Module) -> (Vec<String>, Vec<BckHoleInfo>) {
        let mut diags = DiagnosticBag::new();
        let dir = lower_to_dir(m, &mut diags);
        let codes: Vec<String> = diags.items().iter().map(|d| d.code.clone()).collect();
        (codes, dir.bck_holes)
    }

    #[test]
    fn unit_algebra_handles_si_fraction_precedence_and_verlet_soa() {
        // Verifies `01_verlet_soa.bck` (`ax : f32[m / s * s]`, `half_dt2 := 0.5 * dt * dt`,
        // `p.px += p.vx * dt + p.ax * half_dt2`, `p.vx += p.ax * dt`) and rejects `f32[m] + f32[s]`.
        let mut m = new_clean_module(
            Some(ExecProfile::Systems),
            "physics.verlet",
            &["Particle", "integrate_verlet"],
        );
        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "Particle".to_string(),
            generic_params: Vec::new(),
            fields: vec![
                FieldDecl {
                    attrs: Vec::new(),
                    ty: tr_unit("f32", "m"),
                    name: "px".to_string(),
                    span: sp(),
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: tr_unit("f32", "m / s"),
                    name: "vx".to_string(),
                    span: sp(),
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: tr_unit("f32", "m / s * s"),
                    name: "ax".to_string(),
                    span: sp(),
                },
            ],
            span: sp(),
        });

        let sym_dt = m.arena.text.intern("dt");
        let sym_half = m.arena.text.intern("half_dt2");
        let sym_swarm = m.arena.text.intern("swarm");
        let sym_p = m.arena.text.intern("p");
        let sym_px = m.arena.text.intern("px");
        let sym_vx = m.arena.text.intern("vx");
        let sym_ax = m.arena.text.intern("ax");

        // require dt > 0.0[s]
        let e_dt_req = m.arena.alloc_expr(Expr::Ident(sym_dt), sp());
        let e_zero_s = m.arena.alloc_expr(Expr::FloatLit("0.0".into()), sp());
        m.arena.expr_unit_tags.insert(e_zero_s, "s".into());
        let req_cond = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Gt,
                lhs: e_dt_req,
                rhs: e_zero_s,
            },
            sp(),
        );

        // let half_dt2 := 0.5 * dt * dt
        let e_half = m.arena.alloc_expr(Expr::FloatLit("0.5".into()), sp());
        let e_dt1 = m.arena.alloc_expr(Expr::Ident(sym_dt), sp());
        let e_dt2 = m.arena.alloc_expr(Expr::Ident(sym_dt), sp());
        let mul1 = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Mul,
                lhs: e_half,
                rhs: e_dt1,
            },
            sp(),
        );
        let mul2 = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Mul,
                lhs: mul1,
                rhs: e_dt2,
            },
            sp(),
        );
        let s_let = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_half,
                init: mul2,
            },
            sp(),
        );

        // p.px += p.vx * dt + p.ax * half_dt2
        let p1 = m.arena.alloc_expr(Expr::Ident(sym_p), sp());
        let p_px = m.arena.alloc_expr(
            Expr::Field {
                base: p1,
                field: sym_px,
            },
            sp(),
        );
        let p2 = m.arena.alloc_expr(Expr::Ident(sym_p), sp());
        let p_vx = m.arena.alloc_expr(
            Expr::Field {
                base: p2,
                field: sym_vx,
            },
            sp(),
        );
        let e_dt3 = m.arena.alloc_expr(Expr::Ident(sym_dt), sp());
        let vx_dt = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Mul,
                lhs: p_vx,
                rhs: e_dt3,
            },
            sp(),
        );
        let p3 = m.arena.alloc_expr(Expr::Ident(sym_p), sp());
        let p_ax = m.arena.alloc_expr(
            Expr::Field {
                base: p3,
                field: sym_ax,
            },
            sp(),
        );
        let e_h = m.arena.alloc_expr(Expr::Ident(sym_half), sp());
        let ax_h = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Mul,
                lhs: p_ax,
                rhs: e_h,
            },
            sp(),
        );
        let sum_m = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Add,
                lhs: vx_dt,
                rhs: ax_h,
            },
            sp(),
        );
        let s_upd_px = m.arena.alloc_stmt(
            Stmt::Assign {
                target: p_px,
                op: AssignOp::AddAssign,
                value: sum_m,
            },
            sp(),
        );

        let e_swarm = m.arena.alloc_expr(Expr::Ident(sym_swarm), sp());
        let s_for = m.arena.alloc_stmt(
            Stmt::Foreach {
                parallel: false,
                var: sym_p,
                region_expr: e_swarm,
                reductions: Vec::new(),
                body: vec![s_upd_px],
            },
            sp(),
        );

        m.arena.bck_param_meta.insert(
            ("integrate_verlet".into(), 0),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    cap: Some(OwnershipCap::Mut),
                    type_args: vec!["Particle".into(), "N".into()],
                    ..BckTypeMeta::default()
                },
                ..BckParamMeta::default()
            },
        );
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr("unit"),
            name: "integrate_verlet".into(),
            type_params: Vec::new(),
            generic_params: vec![GenericParam::Const {
                name: "N".into(),
                ty: Some(tr("usize")),
                span: sp(),
            }],
            params: vec![
                ParamDecl {
                    mode: ParamMode::Ref,
                    ty: tr_unit("Columnar", "Particle, N"),
                    name: "swarm".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr_unit("f32", "s"),
                    name: "dt".into(),
                    span: sp(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: vec![ContractClause {
                kind: ContractKind::Requires,
                expr: Some(req_cond),
                extra_exprs: Vec::new(),
                expr_text: "dt > 0.0[s]".into(),
                span: sp(),
            }],
            body: FnBody::Block(vec![s_let, s_for]),
            span: sp(),
        });

        let (codes, _) = check_codes(&m);
        assert!(
            codes.is_empty(),
            "expected clean Verlet SoA check, got {codes:?}"
        );

        // Negative: `e_unit_mismatch.bck` (`f32[m] + f32[s]` -> `DK-E312` / `E_UNIT_MISMATCH`).
        let mut neg = new_clean_module(Some(ExecProfile::Systems), "neg.unit", &["bad"]);
        let sx = neg.arena.text.intern("x");
        let st = neg.arena.text.intern("t");
        let ex = neg.arena.alloc_expr(Expr::Ident(sx), sp());
        let et = neg.arena.alloc_expr(Expr::Ident(st), sp());
        let add = neg.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Add,
                lhs: ex,
                rhs: et,
            },
            sp(),
        );
        let sret = neg.arena.alloc_stmt(Stmt::Return(Some(add)), sp());
        neg.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr_unit("f32", "m"),
            name: "bad".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr_unit("f32", "m"),
                    name: "x".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr_unit("f32", "s"),
                    name: "t".into(),
                    span: sp(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![sret]),
            span: sp(),
        });
        let (neg_codes, _) = check_codes(&neg);
        assert_eq!(neg_codes, vec!["DK-E312"]);
        assert_eq!(bck_alias_for_code("DK-E312"), Some("E_UNIT_MISMATCH"));
    }

    #[test]
    fn typestate_morph_pick_opacity_and_affine_use_after_move() {
        // Positive `03_escrow_typestate.bck` + negative `DK-E317`, `DK-E315`, `DK-E333`.
        let mut m = new_clean_module(
            Some(ExecProfile::App),
            "escrow.ledger",
            &["EscrowState", "Escrow", "EscrowCard", "fund"],
        );
        m.states.push(StateSetDecl {
            name: "EscrowState".into(),
            states: vec!["Created".into(), "Funded".into(), "Released".into()],
            span: sp(),
        });
        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "Escrow".into(),
            generic_params: Vec::new(),
            fields: vec![
                FieldDecl {
                    attrs: Vec::new(),
                    ty: tr("u64"),
                    name: "id".into(),
                    span: sp(),
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: tr_unit("i64", "aud_cents"),
                    name: "balance".into(),
                    span: sp(),
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: tr("u16"),
                    name: "tax_code".into(),
                    span: sp(),
                },
            ],
            span: sp(),
        });
        let ten = m.arena.alloc_expr(Expr::IntLit("10".into()), sp());
        let mut fmeta = BTreeMap::new();
        fmeta.insert(
            "tax_code".into(),
            BckFieldMeta {
                type_meta: BckTypeMeta::default(),
                default_init: Some(ten),
                since_version: Some(2),
            },
        );
        m.arena.bck_schema_meta.insert(
            "Escrow".into(),
            BckSchemaMeta {
                is_schema: true,
                invariants: Vec::new(),
                pick_source: None,
                field_meta: fmeta,
            },
        );
        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "EscrowCard".into(),
            generic_params: Vec::new(),
            fields: Vec::new(),
            span: sp(),
        });
        m.arena.bck_schema_meta.insert(
            "EscrowCard".into(),
            BckSchemaMeta {
                is_schema: true,
                invariants: Vec::new(),
                pick_source: Some(("Escrow".into(), vec!["id".into(), "balance".into()])),
                field_meta: BTreeMap::new(),
            },
        );

        // fn fund(e : iso Escrow@Created, dep : i64[aud_cents]) -> iso Escrow@Funded { return e@Funded(@balance dep) }
        let sym_e = m.arena.text.intern("e");
        let sym_dep = m.arena.text.intern("dep");
        let sym_bal = m.arena.text.intern("balance");
        let e_src = m.arena.alloc_expr(Expr::Ident(sym_e), sp());
        let e_dep = m.arena.alloc_expr(Expr::Ident(sym_dep), sp());
        let e_morph = m.arena.alloc_expr(
            Expr::StructLit {
                ty_name: None,
                type_args: Vec::new(),
                fields: vec![(sym_bal, e_dep)],
                has_default_rest: false,
            },
            sp(),
        );
        m.arena
            .morph_exprs
            .insert(e_morph, (e_src, "Funded".into()));
        let s_ret = m.arena.alloc_stmt(Stmt::Return(Some(e_morph)), sp());

        m.arena.bck_param_meta.insert(
            ("fund".into(), 0),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    cap: Some(OwnershipCap::Iso),
                    state_tag: Some("Created".into()),
                    ..BckTypeMeta::default()
                },
                ..BckParamMeta::default()
            },
        );
        m.arena.bck_ret_meta.insert(
            "fund".into(),
            BckTypeMeta {
                cap: Some(OwnershipCap::Iso),
                state_tag: Some("Funded".into()),
                ..BckTypeMeta::default()
            },
        );
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr("Escrow"),
            name: "fund".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Move,
                    ty: tr("Escrow"),
                    name: "e".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr_unit("i64", "aud_cents"),
                    name: "dep".into(),
                    span: sp(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_ret]),
            span: sp(),
        });

        let (codes, _) = check_codes(&m);
        assert!(
            codes.is_empty(),
            "expected clean escrow morph, got {codes:?}"
        );

        // Negative 1: calling `fund(e)` with `e : iso Escrow@Funded` -> `DK-E317` (`E_TYPESTATE`)
        // plus use-after-move `e.id` -> `DK-E315` (`E_USE_AFTER_MOVE`) and `card.tax_code` -> `DK-E333` (`E_OPAQUE_FIELD`).
        let mut m2 = m.clone();
        m2.exports.push(("bad".into(), sp()));
        let sym_fund = m2.arena.text.intern("fund");
        let sym_id = m2.arena.text.intern("id");
        let sym_card = m2.arena.text.intern("card");
        let sym_tax = m2.arena.text.intern("tax_code");
        let sym_tmp = m2.arena.text.intern("tmp");

        let e_callee = m2.arena.alloc_expr(Expr::Ident(sym_fund), sp());
        let e_arg1 = m2.arena.alloc_expr(Expr::Ident(sym_e), sp());
        let e_z = m2.arena.alloc_expr(Expr::IntLit("100".into()), sp());
        m2.arena.expr_unit_tags.insert(e_z, "aud_cents".into());
        let e_call = m2.arena.alloc_expr(
            Expr::Call {
                callee: e_callee,
                args: vec![e_arg1, e_z],
            },
            sp(),
        );
        let s_let = m2.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_tmp,
                init: e_call,
            },
            sp(),
        );
        // Use-after-move: `e.id`
        let e_uam_base = m2.arena.alloc_expr(Expr::Ident(sym_e), sp());
        let e_uam_fld = m2.arena.alloc_expr(
            Expr::Field {
                base: e_uam_base,
                field: sym_id,
            },
            sp(),
        );
        // Opaque unpicked field on `EscrowCard`: `card.tax_code`
        let e_card = m2.arena.alloc_expr(Expr::Ident(sym_card), sp());
        let e_opaque = m2.arena.alloc_expr(
            Expr::Field {
                base: e_card,
                field: sym_tax,
            },
            sp(),
        );
        let sym_u = m2.arena.text.intern("_u");
        let s_opaque = m2.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_u,
                init: e_opaque,
            },
            sp(),
        );
        let s_ret_bad = m2.arena.alloc_stmt(Stmt::Return(Some(e_uam_fld)), sp());

        m2.arena.bck_param_meta.insert(
            ("bad".into(), 0),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    cap: Some(OwnershipCap::Iso),
                    state_tag: Some("Funded".into()),
                    ..BckTypeMeta::default()
                },
                ..BckParamMeta::default()
            },
        );
        m2.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr("u64"),
            name: "bad".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Move,
                    ty: tr("Escrow"),
                    name: "e".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr("EscrowCard"),
                    name: "card".into(),
                    span: sp(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_let, s_opaque, s_ret_bad]),
            span: sp(),
        });

        let (bad_codes, _) = check_codes(&m2);
        assert!(bad_codes.contains(&"DK-E317".to_string()), "{bad_codes:?}");
        assert!(bad_codes.contains(&"DK-E333".to_string()), "{bad_codes:?}");
        assert!(bad_codes.contains(&"DK-E315".to_string()), "{bad_codes:?}");
    }

    #[test]
    fn wire_parser_slice_origin_allows_param_and_rejects_local_escape() {
        // Positive `04_wire_parser.bck`: `u16 -> usize` lossless widening + `buf.slice(16, body_len)`
        // inside `PacketHeader` succeeds because `buf` is a parameter (`SliceOrigin::Param`).
        let mut m = new_clean_module(
            Some(ExecProfile::Systems),
            "wire.packet",
            &["PacketHeader", "ParseErr", "decode_packet"],
        );
        let magic_init = m.arena.alloc_expr(Expr::IntLit("0x4E4B_4342".into()), sp());
        m.consts.push(ConstDecl {
            is_pub: false,
            ty: tr("u32"),
            name: "MAGIC_V1".into(),
            init: magic_init,
            span: sp(),
        });
        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "PacketHeader".into(),
            generic_params: Vec::new(),
            fields: vec![
                FieldDecl {
                    attrs: Vec::new(),
                    ty: tr("u8"),
                    name: "version".into(),
                    span: sp(),
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: tr_unit("Slice", "u8"),
                    name: "body".into(),
                    span: sp(),
                },
            ],
            span: sp(),
        });
        m.variants.push(ValueVariantDecl {
            attrs: Vec::new(),
            is_pub: true,
            name: "ParseErr".into(),
            type_params: Vec::new(),
            arms: vec![ValueVariantArm {
                name: "Oversized".into(),
                fields: vec![("declared".into(), tr("usize"))],
                span: sp(),
            }],
            span: sp(),
        });

        // let body_len := buf.u16_le(6)
        // must body_len <= 16384 else fail Oversized(body_len)
        // return PacketHeader(@version buf.u8(4), @body buf.slice(16, body_len))
        let sym_buf = m.arena.text.intern("buf");
        let sym_u16_le = m.arena.text.intern("u16_le");
        let sym_u8 = m.arena.text.intern("u8");
        let sym_slice = m.arena.text.intern("slice");
        let sym_blen = m.arena.text.intern("body_len");
        let sym_over = m.arena.text.intern("Oversized");
        let sym_pkt = m.arena.text.intern("PacketHeader");

        let b1 = m.arena.alloc_expr(Expr::Ident(sym_buf), sp());
        let f_u16 = m.arena.alloc_expr(
            Expr::Field {
                base: b1,
                field: sym_u16_le,
            },
            sp(),
        );
        let six = m.arena.alloc_expr(Expr::IntLit("6".into()), sp());
        let call_u16 = m.arena.alloc_expr(
            Expr::Call {
                callee: f_u16,
                args: vec![six],
            },
            sp(),
        );
        let s_blen = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_blen,
                init: call_u16,
            },
            sp(),
        );

        let e_blen1 = m.arena.alloc_expr(Expr::Ident(sym_blen), sp());
        let e_max = m.arena.alloc_expr(Expr::IntLit("16384".into()), sp());
        let cmp_ok = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Le,
                lhs: e_blen1,
                rhs: e_max,
            },
            sp(),
        );
        let not_ok = m.arena.alloc_expr(
            Expr::Unary {
                op: UnaryOp::Not,
                rhs: cmp_ok,
            },
            sp(),
        );
        let c_over = m.arena.alloc_expr(Expr::Ident(sym_over), sp());
        let e_blen2 = m.arena.alloc_expr(Expr::Ident(sym_blen), sp());
        let call_over = m.arena.alloc_expr(
            Expr::Call {
                callee: c_over,
                args: vec![e_blen2],
            },
            sp(),
        );
        let err_wrap = m.arena.alloc_expr(Expr::ErrVal(call_over), sp());
        let s_fail = m.arena.alloc_stmt(Stmt::Return(Some(err_wrap)), sp());
        m.arena.fail_stmts.insert(s_fail);
        let s_must = m.arena.alloc_stmt(
            Stmt::If {
                cond: not_ok,
                then_body: vec![s_fail],
                else_body: Vec::new(),
            },
            sp(),
        );
        m.arena.must_stmts.insert(s_must);

        let b2 = m.arena.alloc_expr(Expr::Ident(sym_buf), sp());
        let f_u8 = m.arena.alloc_expr(
            Expr::Field {
                base: b2,
                field: sym_u8,
            },
            sp(),
        );
        let four = m.arena.alloc_expr(Expr::IntLit("4".into()), sp());
        let call_ver = m.arena.alloc_expr(
            Expr::Call {
                callee: f_u8,
                args: vec![four],
            },
            sp(),
        );

        let b3 = m.arena.alloc_expr(Expr::Ident(sym_buf), sp());
        let f_sl = m.arena.alloc_expr(
            Expr::Field {
                base: b3,
                field: sym_slice,
            },
            sp(),
        );
        let sixteen = m.arena.alloc_expr(Expr::IntLit("16".into()), sp());
        let e_blen3 = m.arena.alloc_expr(Expr::Ident(sym_blen), sp());
        let call_sl = m.arena.alloc_expr(
            Expr::Call {
                callee: f_sl,
                args: vec![sixteen, e_blen3],
            },
            sp(),
        );

        let c_pkt = m.arena.alloc_expr(Expr::Ident(sym_pkt), sp());
        let call_pkt = m.arena.alloc_expr(
            Expr::Call {
                callee: c_pkt,
                args: vec![call_ver, call_sl],
            },
            sp(),
        );
        m.arena
            .call_arg_labels
            .insert(call_pkt, vec![Some("version".into()), Some("body".into())]);
        let s_ret = m.arena.alloc_stmt(Stmt::Return(Some(call_pkt)), sp());

        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr_res(tr("PacketHeader"), tr("ParseErr")),
            name: "decode_packet".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![ParamDecl {
                mode: ParamMode::Default,
                ty: tr_unit("Slice", "u8"),
                name: "buf".into(),
                span: sp(),
            }],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_blen, s_must, s_ret]),
            span: sp(),
        });

        let (codes, _) = check_codes(&m);
        assert!(
            codes.is_empty(),
            "expected clean wire parser check, got {codes:?}"
        );

        // Negative `e_ref_escape.bck`: `let local := columnar_new[u8](); return local.as_slice()` -> `DK-E311`.
        let mut neg = new_clean_module(Some(ExecProfile::Systems), "neg.escape", &["bad"]);
        let sym_col_new = neg.arena.text.intern("columnar_new");
        let sym_local = neg.arena.text.intern("local");
        let sym_as_slice = neg.arena.text.intern("as_slice");
        let c_new = neg.arena.alloc_expr(
            Expr::GenericInst {
                name: sym_col_new,
                type_args: vec!["u8".into()],
            },
            sp(),
        );
        let call_new = neg.arena.alloc_expr(
            Expr::Call {
                callee: c_new,
                args: Vec::new(),
            },
            sp(),
        );
        let s_decl = neg.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_local,
                init: call_new,
            },
            sp(),
        );
        let e_loc = neg.arena.alloc_expr(Expr::Ident(sym_local), sp());
        let f_as = neg.arena.alloc_expr(
            Expr::Field {
                base: e_loc,
                field: sym_as_slice,
            },
            sp(),
        );
        let call_as = neg.arena.alloc_expr(
            Expr::Call {
                callee: f_as,
                args: Vec::new(),
            },
            sp(),
        );
        let s_ret_neg = neg.arena.alloc_stmt(Stmt::Return(Some(call_as)), sp());
        neg.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr_unit("Slice", "u8"),
            name: "bad".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: Vec::new(),
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_decl, s_ret_neg]),
            span: sp(),
        });
        let (neg_codes, _) = check_codes(&neg);
        assert_eq!(neg_codes, vec!["DK-E311"]);
    }

    #[test]
    fn topology_links_isr_mmio_and_cycle_forge_brand_traps() {
        // Positive `06_baremetal_isr.bck` (`TaskNode[@G]` with `Link[TaskNode @G]?`, `splice_after[@G]`, `@isr` MMIO).
        let mut m = new_clean_module(
            Some(ExecProfile::Freestanding),
            "kernel.runqueue",
            &["TaskNode", "splice_after", "uart_rx_isr"],
        );
        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "TaskNode".into(),
            generic_params: vec![GenericParam::Type {
                name: "@G".into(),
                span: sp(),
            }],
            fields: vec![
                FieldDecl {
                    attrs: Vec::new(),
                    ty: tr_unit("u64", "cyc"),
                    name: "deadline".into(),
                    span: sp(),
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: tr_opt(tr_unit("Link", "TaskNode @G")),
                    name: "next".into(),
                    span: sp(),
                },
            ],
            span: sp(),
        });

        // splice_after[@G]: let old_next := anchor ~> next; anchor ~> next <- some(node)
        let sym_anchor = m.arena.text.intern("anchor");
        let sym_node = m.arena.text.intern("node");
        let sym_next = m.arena.text.intern("next");
        let sym_old = m.arena.text.intern("old_next");

        let a1 = m.arena.alloc_expr(Expr::Ident(sym_anchor), sp());
        let deref_rd = m.arena.alloc_expr(
            Expr::Field {
                base: a1,
                field: sym_next,
            },
            sp(),
        );
        m.arena.link_deref_exprs.insert(deref_rd);
        let s_old = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_old,
                init: deref_rd,
            },
            sp(),
        );

        let a2 = m.arena.alloc_expr(Expr::Ident(sym_anchor), sp());
        let deref_wr = m.arena.alloc_expr(
            Expr::Field {
                base: a2,
                field: sym_next,
            },
            sp(),
        );
        m.arena.link_deref_exprs.insert(deref_wr);
        let n1 = m.arena.alloc_expr(Expr::Ident(sym_node), sp());
        let some_node = m.arena.alloc_expr(Expr::Grouped(n1), sp());
        m.arena.some_exprs.insert(some_node);
        let s_wr = m.arena.alloc_stmt(
            Stmt::Assign {
                target: deref_wr,
                op: AssignOp::Assign,
                value: some_node,
            },
            sp(),
        );

        m.arena.bck_fn_meta.insert(
            "splice_after".into(),
            BckFnMeta {
                brands: vec!["G".into()],
                ..BckFnMeta::default()
            },
        );
        m.arena.bck_param_meta.insert(
            ("splice_after".into(), 0),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    cap: Some(OwnershipCap::Mut),
                    brand: Some("G".into()),
                    type_args: vec!["TaskNode".into()],
                    ..BckTypeMeta::default()
                },
                ..BckParamMeta::default()
            },
        );
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr("unit"),
            name: "splice_after".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Ref,
                    ty: tr_unit("topology", "TaskNode"),
                    name: "pool".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr_unit("Link", "TaskNode @G"),
                    name: "anchor".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr_unit("Link", "TaskNode @G"),
                    name: "node".into(),
                    span: sp(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_old, s_wr]),
            span: sp(),
        });

        // uart_rx_isr: regs.read_volatile(@offset 0x14), rx_ring.try_push(...)
        let sym_regs = m.arena.text.intern("regs");
        let sym_rv = m.arena.text.intern("read_volatile");
        let sym_ring = m.arena.text.intern("rx_ring");
        let sym_tp = m.arena.text.intern("try_push");
        let r1 = m.arena.alloc_expr(Expr::Ident(sym_regs), sp());
        let f_rv = m.arena.alloc_expr(
            Expr::Field {
                base: r1,
                field: sym_rv,
            },
            sp(),
        );
        let off = m.arena.alloc_expr(Expr::IntLit("0x00".into()), sp());
        let call_rv = m.arena.alloc_expr(
            Expr::Call {
                callee: f_rv,
                args: vec![off],
            },
            sp(),
        );
        m.arena
            .call_arg_labels
            .insert(call_rv, vec![Some("offset".into())]);
        let rg = m.arena.alloc_expr(Expr::Ident(sym_ring), sp());
        let f_tp = m.arena.alloc_expr(
            Expr::Field {
                base: rg,
                field: sym_tp,
            },
            sp(),
        );
        let call_tp = m.arena.alloc_expr(
            Expr::Call {
                callee: f_tp,
                args: vec![call_rv],
            },
            sp(),
        );
        let not_tp = m.arena.alloc_expr(
            Expr::Unary {
                op: UnaryOp::Not,
                rhs: call_tp,
            },
            sp(),
        );
        let s_early = m.arena.alloc_stmt(Stmt::Return(None), sp());
        let s_must = m.arena.alloc_stmt(
            Stmt::If {
                cond: not_tp,
                then_body: vec![s_early],
                else_body: Vec::new(),
            },
            sp(),
        );
        m.arena.must_stmts.insert(s_must);

        m.arena.bck_fn_meta.insert(
            "uart_rx_isr".into(),
            BckFnMeta {
                using_caps: vec!["UnsafeHw".into()],
                isr_vector: Some(36),
                isr_max_stack: Some(256),
                ..BckFnMeta::default()
            },
        );
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr("unit"),
            name: "uart_rx_isr".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Ref,
                    ty: tr_unit("Mmio", "Uart16550"),
                    name: "regs".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Ref,
                    ty: tr_unit("SpscRing", "u8, 256"),
                    name: "rx_ring".into(),
                    span: sp(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_must]),
            span: sp(),
        });

        let (codes, _) = check_codes(&m);
        assert!(
            codes.is_empty(),
            "expected clean bare-metal ISR & topology check, got {codes:?}"
        );

        // Negative traps: `DK-E329` (value cycle), `DK-E328` (link forge), `DK-E330` (brand mismatch), `DK-E339` (ISR alloc).
        let mut trap = new_clean_module(
            Some(ExecProfile::Freestanding),
            "neg.traps",
            &["BadCycle", "Node", "forge", "brand_err", "irq"],
        );
        trap.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "BadCycle".into(),
            generic_params: Vec::new(),
            fields: vec![FieldDecl {
                attrs: Vec::new(),
                ty: tr_opt(tr("BadCycle")),
                name: "next".into(),
                span: sp(),
            }],
            span: sp(),
        });
        trap.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "Node".into(),
            generic_params: vec![GenericParam::Type {
                name: "@G".into(),
                span: sp(),
            }],
            fields: vec![FieldDecl {
                attrs: Vec::new(),
                ty: tr("u32"),
                name: "id".into(),
                span: sp(),
            }],
            span: sp(),
        });

        // forge(n : usize) -> Link[Node @G] { return n } -> DK-E328
        let sn = trap.arena.text.intern("n");
        let en = trap.arena.alloc_expr(Expr::Ident(sn), sp());
        let sret_forge = trap.arena.alloc_stmt(Stmt::Return(Some(en)), sp());
        trap.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr_unit("Link", "Node @G"),
            name: "forge".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![ParamDecl {
                mode: ParamMode::Default,
                ty: tr("usize"),
                name: "n".into(),
                span: sp(),
            }],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![sret_forge]),
            span: sp(),
        });

        // brand_err[@G, @H](l : Link[Node @H]) -> Link[Node @G] { return l } -> DK-E330
        let sl = trap.arena.text.intern("l");
        let el = trap.arena.alloc_expr(Expr::Ident(sl), sp());
        let sret_brand = trap.arena.alloc_stmt(Stmt::Return(Some(el)), sp());
        trap.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr_unit("Link", "Node @G"),
            name: "brand_err".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![ParamDecl {
                mode: ParamMode::Default,
                ty: tr_unit("Link", "Node @H"),
                name: "l".into(),
                span: sp(),
            }],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![sret_brand]),
            span: sp(),
        });

        // @isr irq() { let xs := columnar_new[u8]() } -> DK-E339
        let scnew = trap.arena.text.intern("columnar_new");
        let sxs = trap.arena.text.intern("xs");
        let gi = trap.arena.alloc_expr(
            Expr::GenericInst {
                name: scnew,
                type_args: vec!["u8".into()],
            },
            sp(),
        );
        let c_alloc = trap.arena.alloc_expr(
            Expr::Call {
                callee: gi,
                args: Vec::new(),
            },
            sp(),
        );
        let s_alloc = trap.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sxs,
                init: c_alloc,
            },
            sp(),
        );
        trap.arena.bck_fn_meta.insert(
            "irq".into(),
            BckFnMeta {
                isr_vector: Some(1),
                isr_max_stack: Some(128),
                ..BckFnMeta::default()
            },
        );
        trap.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr("unit"),
            name: "irq".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: Vec::new(),
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_alloc]),
            span: sp(),
        });

        let (tcodes, _) = check_codes(&trap);
        assert!(tcodes.contains(&"DK-E329".to_string()), "{tcodes:?}");
        assert!(tcodes.contains(&"DK-E328".to_string()), "{tcodes:?}");
        assert!(tcodes.contains(&"DK-E330".to_string()), "{tcodes:?}");
        assert!(tcodes.contains(&"DK-E339".to_string()), "{tcodes:?}");
    }

    #[test]
    fn secrets_capabilities_script_ambient_io_and_typed_holes() {
        // Verifies `DK-E920` (secret branch), `DK-E921` (secret index), `DK-E922` (secret leak),
        // `DK-E708` (missing cap), `DK-E715` (script ambient IO), `DK-E502` (mut alias),
        // `DK-E320` (nonexhaustive match), `DK-E335` (unused result), `DK-E332` (export missing),
        // `DK-E157` (shadowing), and `DK-E334` (`??` typed hole + `BckHoleInfo`).
        let mut m = new_clean_module(Some(ExecProfile::Script), "", &["nonexistent_export"]);
        m.variants.push(ValueVariantDecl {
            attrs: Vec::new(),
            is_pub: false,
            name: "Flag".into(),
            type_params: Vec::new(),
            arms: vec![
                ValueVariantArm {
                    name: "On".into(),
                    fields: Vec::new(),
                    span: sp(),
                },
                ValueVariantArm {
                    name: "Off".into(),
                    fields: Vec::new(),
                    span: sp(),
                },
            ],
            span: sp(),
        });

        // fn helper(a : mut Columnar[u8, 4], b : mut Columnar[u8, 4]) -> usize ! IoErr
        let one = m.arena.alloc_expr(Expr::IntLit("1".into()), sp());
        let s_ret_one = m.arena.alloc_stmt(Stmt::Return(Some(one)), sp());
        m.arena.bck_param_meta.insert(
            ("helper".into(), 0),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    cap: Some(OwnershipCap::Mut),
                    type_args: vec!["u8".into(), "4".into()],
                    ..BckTypeMeta::default()
                },
                ..BckParamMeta::default()
            },
        );
        m.arena.bck_param_meta.insert(
            ("helper".into(), 1),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    cap: Some(OwnershipCap::Mut),
                    type_args: vec!["u8".into(), "4".into()],
                    ..BckTypeMeta::default()
                },
                ..BckParamMeta::default()
            },
        );
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: false,
            is_ghost: false,
            ret_ty: tr_res(tr("usize"), tr("IoErr")),
            name: "helper".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Ref,
                    ty: tr_unit("Columnar", "u8, 4"),
                    name: "a".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Ref,
                    ty: tr_unit("Columnar", "u8, 4"),
                    name: "b".into(),
                    span: sp(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_ret_one]),
            span: sp(),
        });

        // main using [Fs] (DK-E715)
        let sym_flag = m.arena.text.intern("sflag");
        let sym_buf = m.arena.text.intern("buf");
        let sym_sidx = m.arena.text.intern("sidx");
        let sym_u8 = m.arena.text.intern("u8");
        let sym_console = m.arena.text.intern("Console");
        let sym_println = m.arena.text.intern("println");
        let sym_helper = m.arena.text.intern("helper");
        let sym_xs = m.arena.text.intern("xs");
        let sym_vflag = m.arena.text.intern("vflag");
        let sym_on = m.arena.text.intern("On");

        // 1. when sflag => ... (DK-E920)
        let e_sf = m.arena.alloc_expr(Expr::Ident(sym_flag), sp());
        let s_when = m.arena.alloc_stmt(
            Stmt::If {
                cond: e_sf,
                then_body: Vec::new(),
                else_body: Vec::new(),
            },
            sp(),
        );

        // 2. let b := buf.u8(sidx) (DK-E921)
        let e_buf = m.arena.alloc_expr(Expr::Ident(sym_buf), sp());
        let f_u8 = m.arena.alloc_expr(
            Expr::Field {
                base: e_buf,
                field: sym_u8,
            },
            sp(),
        );
        let e_sidx = m.arena.alloc_expr(Expr::Ident(sym_sidx), sp());
        let call_idx = m.arena.alloc_expr(
            Expr::Call {
                callee: f_u8,
                args: vec![e_sidx],
            },
            sp(),
        );
        let sym_b = m.arena.text.intern("b_byte");
        let s_idx = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_b,
                init: call_idx,
            },
            sp(),
        );

        // 3. Console.println("hi") without Console in using (DK-E708)
        let e_con = m.arena.alloc_expr(Expr::Ident(sym_console), sp());
        let f_pr = m.arena.alloc_expr(
            Expr::Field {
                base: e_con,
                field: sym_println,
            },
            sp(),
        );
        let e_hi = m.arena.alloc_expr(Expr::StrLit("hi".into()), sp());
        let call_pr = m.arena.alloc_expr(
            Expr::Call {
                callee: f_pr,
                args: vec![e_hi],
            },
            sp(),
        );
        let s_pr = m.arena.alloc_stmt(Stmt::ExprStmt(call_pr), sp());

        // 4. helper(xs, xs) as bare ExprStmt -> DK-E502 (mut alias) + DK-E335 (unused result)
        let c_hlp = m.arena.alloc_expr(Expr::Ident(sym_helper), sp());
        let e_xs1 = m.arena.alloc_expr(Expr::Ident(sym_xs), sp());
        let e_xs2 = m.arena.alloc_expr(Expr::Ident(sym_xs), sp());
        let call_hlp = m.arena.alloc_expr(
            Expr::Call {
                callee: c_hlp,
                args: vec![e_xs1, e_xs2],
            },
            sp(),
        );
        let s_hlp = m.arena.alloc_stmt(Stmt::ExprStmt(call_hlp), sp());

        // 5. match vflag { On => {} } -> DK-E320 (non-exhaustive)
        let e_vf = m.arena.alloc_expr(Expr::Ident(sym_vflag), sp());
        let pat_on = m.arena.alloc_expr(Expr::Ident(sym_on), sp());
        let s_match = m.arena.alloc_stmt(
            Stmt::Switch {
                scrutinee: e_vf,
                arms: vec![SwitchArm {
                    pattern: SwitchPattern::Expr(pat_on),
                    body: Vec::new(),
                    span: sp(),
                }],
            },
            sp(),
        );

        // 6. Shadowing `let buf := 1` -> DK-E157
        let e_shadow_val = m.arena.alloc_expr(Expr::IntLit("1".into()), sp());
        let s_shadow = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_buf,
                init: e_shadow_val,
            },
            sp(),
        );

        // 7. return ?? -> DK-E334 + BckHoleInfo
        let e_hole = m.arena.alloc_expr(Expr::NoneLit, sp());
        m.arena.hole_exprs.insert(e_hole);
        let s_ret_hole = m.arena.alloc_stmt(Stmt::Return(Some(e_hole)), sp());

        m.arena.bck_fn_meta.insert(
            "main".into(),
            BckFnMeta {
                using_caps: vec!["Fs".into()],
                ..BckFnMeta::default()
            },
        );
        m.arena.bck_param_meta.insert(
            ("main".into(), 0),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    is_secret: true,
                    ..BckTypeMeta::default()
                },
                ..BckParamMeta::default()
            },
        );
        m.arena.bck_param_meta.insert(
            ("main".into(), 2),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    is_secret: true,
                    ..BckTypeMeta::default()
                },
                ..BckParamMeta::default()
            },
        );
        m.arena.bck_param_meta.insert(
            ("main".into(), 3),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    cap: Some(OwnershipCap::Mut),
                    type_args: vec!["u8".into(), "4".into()],
                    ..BckTypeMeta::default()
                },
                ..BckParamMeta::default()
            },
        );
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr("usize"),
            name: "main".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr("bool"),
                    name: "sflag".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr_unit("Slice", "u8"),
                    name: "buf".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr("usize"),
                    name: "sidx".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Ref,
                    ty: tr_unit("Columnar", "u8, 4"),
                    name: "xs".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr("Flag"),
                    name: "vflag".into(),
                    span: sp(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![
                s_when, s_idx, s_pr, s_hlp, s_match, s_shadow, s_ret_hole,
            ]),
            span: sp(),
        });

        let (codes, holes) = check_codes(&m);
        for expected_code in [
            "DK-E332", "DK-E715", "DK-E920", "DK-E921", "DK-E708", "DK-E502", "DK-E335", "DK-E320",
            "DK-E157", "DK-E334",
        ] {
            assert!(
                codes.contains(&expected_code.to_string()),
                "missing expected code `{expected_code}` in {codes:?}"
            );
        }
        assert_eq!(holes.len(), 1);
        assert_eq!(holes[0].fn_name, "main");
        assert_eq!(holes[0].expected_ty, "usize");
    }

    #[test]
    fn script_pipeline_try_and_verify_blocks_typecheck_and_hash_deterministically() {
        // Positive `07_scavenge_logs.bck` + `05_specs_and_mocks.bck`:
        // `log_file.lines() ?> filter_larger_than(min_bytes)`, `out_dir.write_atomic(...)?`,
        // `Console.println(lines.count_summary())`, `verify smoke { check ok }`, and `ast_sha256` sensitivity.
        let mut m = new_clean_module(Some(ExecProfile::Script), "", &[]);
        let sym_log = m.arena.text.intern("log_file");
        let sym_lines_m = m.arena.text.intern("lines");
        let sym_flt = m.arena.text.intern("filter_larger_than");
        let sym_min = m.arena.text.intern("min_bytes");
        let sym_out = m.arena.text.intern("out_dir");
        let sym_wa = m.arena.text.intern("write_atomic");
        let sym_tsv = m.arena.text.intern("to_tsv");
        let sym_con = m.arena.text.intern("Console");
        let sym_pr = m.arena.text.intern("println");
        let sym_cs = m.arena.text.intern("count_summary");
        let sym_len = m.arena.text.intern("len");

        // log_file.lines() ?> filter_larger_than(min_bytes)
        let e_log = m.arena.alloc_expr(Expr::Ident(sym_log), sp());
        let f_lines = m.arena.alloc_expr(
            Expr::Field {
                base: e_log,
                field: sym_lines_m,
            },
            sp(),
        );
        let call_lines = m.arena.alloc_expr(
            Expr::Call {
                callee: f_lines,
                args: Vec::new(),
            },
            sp(),
        );
        let c_flt = m.arena.alloc_expr(Expr::Ident(sym_flt), sp());
        let e_min = m.arena.alloc_expr(Expr::Ident(sym_min), sp());
        let pipe_call = m.arena.alloc_expr(
            Expr::Call {
                callee: c_flt,
                args: vec![call_lines, e_min],
            },
            sp(),
        );
        m.arena.pipe_try_exprs.insert(pipe_call);
        let s_let_lines = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_lines_m,
                init: pipe_call,
            },
            sp(),
        );

        // out_dir.write_atomic("summary.tsv", lines.to_tsv())?
        let e_l1 = m.arena.alloc_expr(Expr::Ident(sym_lines_m), sp());
        let f_tsv = m.arena.alloc_expr(
            Expr::Field {
                base: e_l1,
                field: sym_tsv,
            },
            sp(),
        );
        let call_tsv = m.arena.alloc_expr(
            Expr::Call {
                callee: f_tsv,
                args: Vec::new(),
            },
            sp(),
        );
        let e_out = m.arena.alloc_expr(Expr::Ident(sym_out), sp());
        let f_wa = m.arena.alloc_expr(
            Expr::Field {
                base: e_out,
                field: sym_wa,
            },
            sp(),
        );
        let e_path = m.arena.alloc_expr(Expr::StrLit("summary.tsv".into()), sp());
        let call_wa = m.arena.alloc_expr(
            Expr::Call {
                callee: f_wa,
                args: vec![e_path, call_tsv],
            },
            sp(),
        );
        let try_wa = m.arena.alloc_expr(Expr::Try(call_wa), sp());
        let s_wa = m.arena.alloc_stmt(Stmt::ExprStmt(try_wa), sp());

        // Console.println(lines.count_summary())
        let e_l2 = m.arena.alloc_expr(Expr::Ident(sym_lines_m), sp());
        let f_cs = m.arena.alloc_expr(
            Expr::Field {
                base: e_l2,
                field: sym_cs,
            },
            sp(),
        );
        let call_cs = m.arena.alloc_expr(
            Expr::Call {
                callee: f_cs,
                args: Vec::new(),
            },
            sp(),
        );
        let e_con = m.arena.alloc_expr(Expr::Ident(sym_con), sp());
        let f_pr = m.arena.alloc_expr(
            Expr::Field {
                base: e_con,
                field: sym_pr,
            },
            sp(),
        );
        let call_pr = m.arena.alloc_expr(
            Expr::Call {
                callee: f_pr,
                args: vec![call_cs],
            },
            sp(),
        );
        let s_pr = m.arena.alloc_stmt(Stmt::ExprStmt(call_pr), sp());

        // return lines.len
        let e_l3 = m.arena.alloc_expr(Expr::Ident(sym_lines_m), sp());
        let e_len = m.arena.alloc_expr(
            Expr::Field {
                base: e_l3,
                field: sym_len,
            },
            sp(),
        );
        let s_ret = m.arena.alloc_stmt(Stmt::Return(Some(e_len)), sp());

        let def_4096 = m.arena.alloc_expr(Expr::IntLit("4096".into()), sp());
        m.arena.bck_fn_meta.insert(
            "main".into(),
            BckFnMeta {
                using_caps: vec!["Console".into()],
                ..BckFnMeta::default()
            },
        );
        m.arena.bck_param_meta.insert(
            ("main".into(), 2),
            BckParamMeta {
                type_meta: BckTypeMeta::default(),
                is_named_flag: true,
                default_init: Some(def_4096),
            },
        );
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr_res(tr("usize"), tr("IoErr")),
            name: "main".into(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr("ReadFile"),
                    name: "log_file".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr("WriteDir"),
                    name: "out_dir".into(),
                    span: sp(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: tr("usize"),
                    name: "min_bytes".into(),
                    span: sp(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_let_lines, s_wa, s_pr, s_ret]),
            span: sp(),
        });

        let e_true = m.arena.alloc_expr(Expr::BoolLit(true), sp());
        let s_chk = m.arena.alloc_stmt(Stmt::ExprStmt(e_true), sp());
        m.arena.check_stmts.insert(s_chk);
        m.verifies.push(VerifyBlockDecl {
            name: "codec_smoke".into(),
            body: vec![s_chk],
            span: sp(),
        });

        let mut d1 = DiagnosticBag::new();
        let dir1 = lower_to_dir(&m, &mut d1);
        assert!(!d1.has_errors(), "{}", d1.to_human("w4_cli.bck"));

        let mut m_diff = m.clone();
        m_diff.profile = Some(ExecProfile::App);
        let mut d2 = DiagnosticBag::new();
        let dir2 = lower_to_dir(&m_diff, &mut d2);
        assert_ne!(
            dir1.ast_sha256, dir2.ast_sha256,
            "changing `.bck` profile must alter canonical ast_sha256"
        );
    }

    #[test]
    fn wave2_adversarial_freeze02_soundness_regressions() {
        let check_bck_src = |src: &str| -> Vec<String> {
            let mut diags = DiagnosticBag::new();
            let module = dekker_front::bck_parser::parse_bck_module(src, &mut diags);
            let _ = lower_to_dir(&module, &mut diags);
            diags.items().iter().map(|d| d.code.clone()).collect()
        };

        // VA-C1: `type` aliases & container type arguments preserve `secret`, `iso`, and reject inner `mut`.
        let va_c1 = check_bck_src(
            r#"@profile(systems)
module exploit.alias_strip exports [leak_and_clone]

type SecretWord := secret usize
state St { Live }
schema Tok { id : u64 }
type UniqueTok := iso Tok@Live

fn consume_two(a : iso Tok@Live, b : iso Tok@Live) -> u64 {
    return a.id + b.id
}

fn leak_and_clone(k : SecretWord, buf : Slice[u8], t : UniqueTok, xs : Slice[secret u8], bad_mut : Slice[mut u32]) -> usize {
    when k == 7 => return usize(buf.u8(k))
    when xs.u8(0) == 1 => return 0
    let sum_tmp := consume_two(t, t)
    return sum_tmp
}
"#,
        );
        for code in ["DK-E920", "DK-E921", "DK-E315", "DK-E311"] {
            assert!(
                va_c1.contains(&code.to_string()),
                "VA-C1 missing `{code}` in {va_c1:?}"
            );
        }

        // VA-C2: `secret` taint preserved through `schema`/`variant` constructors and `?` try-branching.
        let va_c2 = check_bck_src(
            r#"@profile(systems)
module exploit.secret_launder exports [branch_secret_struct, branch_secret_try, leak_via_fail]

schema KeyBox { k : secret u64 }
variant SecretErr { Exposed(k : secret u64) }

fn branch_secret_struct(a : secret u64, b : secret u64) -> u64 {
    when KeyBox(@k a) == KeyBox(@k b) => return 1
    return 0
}

fn branch_secret_try(opt : secret u8?) -> u8? {
    let v := opt?
    return some(v)
}

fn leak_via_fail(s : secret u64) -> unit ! SecretErr {
    fail Exposed(s)
}
"#,
        );
        assert!(va_c2.contains(&"DK-E920".to_string()), "{va_c2:?}");
        assert!(va_c2.contains(&"DK-E922".to_string()), "{va_c2:?}");

        // VA-C3: Branded `Link[T @G]` rejects unbranded schema erasure, unbranded pool mixing, and inner-pool outer escape.
        for (label, src) in [
            (
                "erased_schema",
                r#"@profile(systems)
module exploit.b1 exports [TaskNode, cross_pool_forge]
schema TaskNode[@G] {
    id : u64
    next : Link[TaskNode @G]?
}
fn cross_pool_forge[@G1, @G2](p1 : mut topology[TaskNode] @G1, p2 : mut topology[TaskNode] @G2, h1 : Link[TaskNode @G1]) -> Link[TaskNode @G2] {
    let n_g1 := TaskNode(@id 1, @next some(h1))
    let erased : TaskNode := n_g1
    return p2.mint(erased)
}
"#,
            ),
            (
                "unbranded_pools",
                r#"@profile(systems)
module exploit.b2 exports [Plain, mix_unbranded]
schema Plain { id : u64 }
fn mix_unbranded(pa : mut topology[Plain, 8], pb : mut topology[Plain, 8]) {
    let ha := pa.mint(Plain(@id 1))
    pb.destroy(ha)
}
"#,
            ),
        ] {
            let codes = check_bck_src(src);
            assert!(
                codes.contains(&"DK-E330".to_string()),
                "VA-C3 ({label}) expected DK-E330, got {codes:?}"
            );
        }

        // VA-C4: All 4 local `Slice[u8]` escape vectors fail closed with `DK-E311`.
        for (label, src) in [
            (
                "via_helper",
                r#"@profile(systems)
module exploit.s1 exports [via_helper]
fn borrow_slice(xs : Columnar[u8]) -> Slice[u8] {
    return xs.as_slice()
}
fn via_helper() -> Slice[u8] {
    let local := columnar_new[u8]()
    return borrow_slice(local)
}
"#,
            ),
            (
                "via_var_reassign",
                r#"@profile(systems)
module exploit.s2 exports [via_var_reassign]
fn via_var_reassign(param_buf : Slice[u8]) -> Slice[u8] {
    var cur : Slice[u8] := param_buf
    let local := columnar_new[u8]()
    cur <- local.as_slice()
    return cur
}
"#,
            ),
            (
                "via_mut_param",
                r#"@profile(systems)
module exploit.s3 exports [Holder, via_mut_param]
schema Holder { view : Slice[u8] }
fn via_mut_param(out_h : mut Holder) {
    let local := columnar_new[u8]()
    out_h.view <- local.as_slice()
}
"#,
            ),
            (
                "via_fail",
                r#"@profile(systems)
module exploit.s4 exports [SliceErr, via_fail]
variant SliceErr { Dangling(view : Slice[u8]) }
fn via_fail() -> unit ! SliceErr {
    let local := columnar_new[u8]()
    fail Dangling(local.as_slice())
}
"#,
            ),
        ] {
            let codes = check_bck_src(src);
            assert!(
                codes.contains(&"DK-E311".to_string()),
                "VA-C4 ({label}) expected DK-E311, got {codes:?}"
            );
        }

        // VA-C5: Affine `iso` move in `for i in 0..4`, `match` scrutinee consumption, and unqualified `let` preservation.
        for (label, src) in [
            (
                "loop_uam",
                r#"@profile(app)
module exploit.i1 exports [St, Handle, loop_uam]
state St { Live | Closed }
schema Handle { fd : u64 }
fn close_h(h : iso Handle@Live) -> iso Handle@Closed {
    return h@Closed(@fd 0)
}
fn loop_uam(h : iso Handle@Live) {
    for i in 0..4 {
        let closed := close_h(h)
    }
}
"#,
            ),
            (
                "match_dup",
                r#"@profile(app)
module exploit.i2 exports [St, Handle, match_dup]
state St { Live }
schema Handle { fd : u64 }
fn two_iso(a : iso Handle@Live, b : iso Handle@Live) -> u64 {
    return a.fd + b.fd
}
fn match_dup(opt : iso Handle@Live?) -> u64 {
    match opt {
        some(h1) => {
            match opt {
                some(h2) => return two_iso(h1, h2)
                none => return 0
            }
        }
        none => return 0
    }
}
"#,
            ),
            (
                "annot_dup",
                r#"@profile(app)
module exploit.i3 exports [St, Handle, annot_dup]
state St { Live }
schema Handle { fd : u64 }
fn two_iso(a : iso Handle@Live, b : iso Handle@Live) -> u64 {
    return a.fd + b.fd
}
fn annot_dup(h : iso Handle@Live) -> u64 {
    let stripped : Handle@Live := h
    return two_iso(stripped, stripped)
}
"#,
            ),
        ] {
            let codes = check_bck_src(src);
            assert!(
                codes.contains(&"DK-E315".to_string()),
                "VA-C5 ({label}) expected DK-E315, got {codes:?}"
            );
        }

        // VA-C6: Transitive `@isr` growable slab allocation (`DK-E339`).
        let va_c6 = check_bck_src(
            r#"@profile(systems)
module exploit.isr_trans exports [uart_isr]
fn helper_alloc() -> usize {
    let xs := columnar_new[u8]()
    return xs.len
}
@isr(@vector 36, @max_stack 256)
fn uart_isr() {
    let n := helper_alloc()
}
"#,
        );
        assert!(va_c6.contains(&"DK-E339".to_string()), "{va_c6:?}");

        // VA-H1: Disjoint access-path borrow checks (`in` + `iso`, `.as_slice()`, and `0` vs `0_0` index normalization).
        for (label, src) in [
            (
                "in_plus_iso",
                r#"@profile(systems)
module exploit.a1 exports [St, Boxed, alias_iso]
state St { Created | Done }
schema Boxed { v : u64 }
fn read_and_consume(shared : Boxed@Created, unique : iso Boxed@Created) -> iso Boxed@Done {
    return unique@Done(@v shared.v)
}
fn alias_iso(b : iso Boxed@Created) -> iso Boxed@Done {
    return read_and_consume(b, b)
}
"#,
            ),
            (
                "mut_plus_as_slice",
                r#"@profile(systems)
module exploit.a2 exports [alias_slice]
fn push_while_reading(xs : mut Columnar[u8], view : Slice[u8]) {
    xs.push(1)
}
fn alias_slice() {
    var xs : Columnar[u8] := columnar_new[u8]()
    push_while_reading(mut xs, xs.as_slice())
}
"#,
            ),
            (
                "normalized_index",
                r#"@profile(systems)
module exploit.a3 exports [alias_idx]
fn swap_bytes(a : mut u8, b : mut u8) {}
fn alias_idx(xs : mut Slice[u8]) {
    swap_bytes(mut xs[0], mut xs[0_0])
}
"#,
            ),
        ] {
            let codes = check_bck_src(src);
            assert!(
                codes.contains(&"DK-E502".to_string()),
                "VA-H1 ({label}) expected DK-E502, got {codes:?}"
            );
        }

        // VA-H4: Classic `.dk` rejects `.bck`-only prelude type names with `DK-E301`.
        let mut dk_diags = DiagnosticBag::new();
        let dk_mod = dekker_front::parser::parse_module(
            "namespace ClassicIsolation;\nvoid Bad(ReadFile f, Columnar c, unit u) {}\n",
            &mut dk_diags,
        );
        let _ = lower_to_dir(&dk_mod, &mut dk_diags);
        assert!(
            dk_diags.items().iter().any(|d| d.code == "DK-E301"),
            "Classic `.dk` must reject `.bck` prelude types with DK-E301: {:?}",
            dk_diags.items()
        );

        // VA-M1: Effect signature checking, non-diverging `must ... else { ... }` (`DK-E155`), and top-level `break` (`DK-E309`).
        let va_m1 = check_bck_src(
            r#"@profile(systems)
module exploit.m1 exports [bad]
effect Rng {
    fn next(seed : u32) -> u64 ! IoErr
}
fn bad(x : i64) using [Rng] {
    Rng.nonexistent(1)
    must x > 0 else {
        let nop := 0
    }
    break
}
"#,
        );
        assert!(va_m1.contains(&"DK-E155".to_string()), "{va_m1:?}");
        assert!(va_m1.contains(&"DK-E309".to_string()), "{va_m1:?}");
        assert!(
            va_m1
                .iter()
                .any(|c| c == "DK-E308" || c == "DK-E302" || c == "DK-E335"),
            "expected unknown effect op diagnostic in {va_m1:?}"
        );

        // VA-M1 (signature arity/type/return check on declared effect operation) + VA-C2 (secret leak to effect op).
        let va_m1_sig = check_bck_src(
            r#"@profile(systems)
module exploit.m1_sig exports [bad_eff]
effect Audit {
    fn log_code(code : u32) -> u64 ! IoErr
}
fn bad_eff(sec : secret u32) -> u64 ! IoErr using [Audit] {
    let wrong_ty : bool := Audit.log_code("not_a_u32")?
    let leaked := Audit.log_code(sec)?
    return leaked
}
"#,
        );
        assert!(va_m1_sig.contains(&"DK-E303".to_string()), "{va_m1_sig:?}");
        assert!(va_m1_sig.contains(&"DK-E922".to_string()), "{va_m1_sig:?}");

        // VA-C3 (inner-scope local `@L` pool brand escaping via `<-` assignment to outer `var` + duplicate `@L` local pools).
        let va_c3_assign = check_bck_src(
            r#"@profile(systems)
module exploit.c3_assign exports [Plain, outer_escape, dup_local_brand]
schema Plain { id : u64 }
fn outer_escape(cond : bool) {
    var outer_p : topology[Plain, 4] @L := pool()
    var saved : Link[Plain @L]? := none
    if cond {
        var inner_p : topology[Plain, 4] @L := pool()
        let h := inner_p.mint(Plain(@id 9))
        saved <- some(h)
    }
}
fn dup_local_brand() {
    var p1 : topology[Plain, 4] @L := pool()
    var p2 : topology[Plain, 4] @L := pool()
    let h1 := p1.mint(Plain(@id 1))
    let _ := p2.get(h1)
}
"#,
        );
        assert!(
            va_c3_assign
                .iter()
                .filter(|c| c.as_str() == "DK-E330")
                .count()
                >= 2,
            "expected >=2 DK-E330 errors for lexical & duplicate @L pool brands, got {va_c3_assign:?}"
        );
    }

    #[test]
    fn va_m2_cross_module_schema_opacity_and_mixed_dk_bck_package_guard() {
        use dekker_front::ast::AttrArg;

        // 1. Cross-module `.bck` `schema` opacity (`__bck_origin_ns` mismatch -> `DK-E333`),
        //    while `pick` projection fields remain accessible across modules.
        let mut vault_diags = DiagnosticBag::new();
        let mut m = dekker_front::bck_parser::parse_bck_module(
            r#"@profile(app)
module pkg.app exports [read_public, break_opaque_field, break_opaque_ctor]

schema Vault {
    id : u64
    pin : u32
}

schema VaultPublic := Vault pick [id]

fn read_public(vp : VaultPublic) -> u64 {
    return vp.id
}

fn break_opaque_field(v : Vault) -> u32 {
    return v.pin
}

fn break_opaque_ctor() -> Vault {
    return Vault(@id 1, @pin 2)
}
"#,
            &mut vault_diags,
        );
        assert!(!vault_diags.has_errors(), "{:?}", vault_diags.items());

        for sc in &mut m.structs {
            sc.attrs.push(Attr {
                name: "__bck_origin_ns".to_string(),
                args: vec![AttrArg {
                    key: None,
                    value: "pkg.vault".to_string(),
                }],
                span: sp(),
            });
        }
        let (codes, _) = check_codes(&m);
        assert_eq!(
            codes.iter().filter(|c| c.as_str() == "DK-E333").count(),
            2,
            "expected 2 DK-E333 errors (field read + direct constructor) across module boundary, got {codes:?}"
        );

        // 2. Mixed `.dk`+`.bck` package guard (`SyntaxStyle::Classic` entry with `.bck`-origin declarations):
        //    Freeze 0.2 errors in `.bck` helper functions AND cross-module `.bck` `schema` opacity in `.dk`
        //    functions MUST NOT be bypassed!
        let mut bck_helper_diags = DiagnosticBag::new();
        let mut helper_mod = dekker_front::bck_parser::parse_bck_module(
            r#"@profile(systems)
module pkg.helper exports [Vault, leak_helper]

schema Vault {
    code : u64
}

fn leak_helper(flag : secret bool) -> u64 {
    when flag => return 1
    return 0
}
"#,
            &mut bck_helper_diags,
        );
        assert!(!bck_helper_diags.has_errors());
        for sc in &mut helper_mod.structs {
            sc.attrs.push(Attr {
                name: "__bck_origin_ns".to_string(),
                args: vec![AttrArg {
                    key: None,
                    value: "pkg.helper".to_string(),
                }],
                span: sp(),
            });
        }
        for f in &mut helper_mod.functions {
            f.attrs.push(Attr {
                name: "__bck_origin_ns".to_string(),
                args: vec![AttrArg {
                    key: None,
                    value: "pkg.helper".to_string(),
                }],
                span: sp(),
            });
        }

        helper_mod.syntax_style = SyntaxStyle::Classic;
        helper_mod.namespace = "pkg.entry".to_string();
        let sym_v = helper_mod.arena.text.intern("v");
        let sym_code = helper_mod.arena.text.intern("code");
        let ev = helper_mod.arena.alloc_expr(Expr::Ident(sym_v), sp());
        let ef = helper_mod.arena.alloc_expr(
            Expr::Field {
                base: ev,
                field: sym_code,
            },
            sp(),
        );
        let sret = helper_mod.arena.alloc_stmt(Stmt::Return(Some(ef)), sp());
        helper_mod.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: tr("u64"),
            name: "ClassicCaller".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![ParamDecl {
                mode: ParamMode::Default,
                ty: tr("Vault"),
                name: "v".to_string(),
                span: sp(),
            }],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![sret]),
            span: sp(),
        });

        let mut mixed_diags = DiagnosticBag::new();
        let _ = lower_to_dir(&helper_mod, &mut mixed_diags);
        let mixed_codes: Vec<String> = mixed_diags.items().iter().map(|d| d.code.clone()).collect();
        assert!(
            mixed_codes.contains(&"DK-E920".to_string()),
            "mixed `.dk`+`.bck` package must enforce Freeze 0.2 `DK-E920` on `.bck` helper: {mixed_codes:?}"
        );
        assert!(
            mixed_codes.contains(&"DK-E333".to_string()),
            "mixed `.dk`+`.bck` package must enforce cross-module `.bck` `schema` opacity `DK-E333` on `.dk` caller: {mixed_codes:?}"
        );
    }

    #[test]
    fn all_33_binchkn_conformance_corpus_files_pass_freeze02_checker() {
        use std::fs;
        use std::path::PathBuf;

        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .expect("repo root")
            .to_path_buf();
        let corpus = repo_root.join("tests").join("conformance").join("binchkn");

        for subdir in ["rosetta", "positive"] {
            let dir = corpus.join(subdir);
            let mut entries: Vec<PathBuf> = fs::read_dir(&dir)
                .expect("read corpus dir")
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("bck"))
                .collect();
            entries.sort();
            assert!(!entries.is_empty(), "empty {subdir} corpus");
            for path in entries {
                let src = fs::read_to_string(&path).expect("read .bck");
                let mut diags = DiagnosticBag::new();
                let m = dekker_front::bck_parser::parse_bck_module(&src, &mut diags);
                let _ = lower_to_dir(&m, &mut diags);
                assert!(
                    !diags.has_errors(),
                    "expected positive `{}` to pass cleanly, got:\n{}",
                    path.display(),
                    diags.to_human(&path.to_string_lossy())
                );
            }
        }

        let expected_negatives: &[(&str, &str)] = &[
            ("e_ambient_io.bck", "E_AMBIENT_IO"),
            ("e_angle_generic.bck", "E_ANGLE_GENERIC"),
            ("e_bare_eq.bck", "E_BARE_EQ"),
            ("e_chained_cmp.bck", "E_CHAINED_CMP"),
            ("e_cycle_schema.bck", "E_CYCLE_SCHEMA"),
            ("e_export_missing.bck", "E_EXPORT_MISSING"),
            ("e_isr_alloc.bck", "E_ISR_ALLOC"),
            ("e_link_forge.bck", "E_LINK_FORGE"),
            ("e_missing_cap.bck", "E_MISSING_CAP"),
            ("e_mixed_bool.bck", "E_MIXED_BOOL"),
            ("e_must_else.bck", "E_MUST_ELSE"),
            ("e_mut_alias.bck", "E_MUT_ALIAS"),
            ("e_nonexhaustive.bck", "E_NONEXHAUSTIVE"),
            ("e_ref_escape.bck", "E_REF_ESCAPE"),
            ("e_secret_branch.bck", "E_SECRET_BRANCH"),
            ("e_secret_index.bck", "E_SECRET_INDEX"),
            ("e_semicolon.bck", "E_SEMICOLON"),
            ("e_typestate.bck", "E_TYPESTATE"),
            ("e_unit_mismatch.bck", "E_UNIT_MISMATCH"),
            ("e_unused_result.bck", "E_UNUSED_RESULT"),
            ("e_use_after_move.bck", "E_USE_AFTER_MOVE"),
        ];

        for &(fname, expected_alias) in expected_negatives {
            let path = corpus.join("negative").join(fname);
            let src = fs::read_to_string(&path).expect("read negative .bck");
            let mut diags = DiagnosticBag::new();
            let m = dekker_front::bck_parser::parse_bck_module(&src, &mut diags);
            let _ = lower_to_dir(&m, &mut diags);
            let aliases: Vec<&str> = diags
                .items()
                .iter()
                .filter_map(|d| bck_alias_for_code(&d.code))
                .collect();
            assert!(
                aliases.contains(&expected_alias),
                "negative `{fname}` expected `{expected_alias}`, got codes {:?} (aliases {:?})",
                diags.items().iter().map(|d| &d.code).collect::<Vec<_>>(),
                aliases
            );
        }
    }
}
