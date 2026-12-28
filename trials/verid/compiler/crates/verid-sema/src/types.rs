//! Freeze 0.2 diagnostic codes, Abelian `UnitVec` algebra, syntactic `AccessPath`s,
//! and static `QualType` representations for `verid-sema`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use verid_front::{Diagnostic, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiagCode {
    LinkForgery,
    BrandEscape,
    BrandMismatch,
    SecondClassEscape,
    AliasOverlap,
    ImmutMutation,
    UseAfterMove,
    UnitMismatch,
    SecretBranch,
    UntrustedDeref,
    LoopCtrl,
    CapEscalation,
    TypestateMismatch,
}

impl DiagCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LinkForgery => "E_LINK_FORGERY",
            Self::BrandEscape => "E_BRAND_ESCAPE",
            Self::BrandMismatch => "E_BRAND_MISMATCH",
            Self::SecondClassEscape => "E_SECOND_CLASS_ESCAPE",
            Self::AliasOverlap => "E_ALIAS_OVERLAP",
            Self::ImmutMutation => "E_IMMUT_MUTATION",
            Self::UseAfterMove => "E_USE_AFTER_MOVE",
            Self::UnitMismatch => "E_UNIT_MISMATCH",
            Self::SecretBranch => "E_SECRET_BRANCH",
            Self::UntrustedDeref => "E_UNTRUSTED_DEREF",
            Self::LoopCtrl => "E_LOOP_CTRL",
            Self::CapEscalation => "E_CAP_ESCALATION",
            Self::TypestateMismatch => "E_TYPESTATE_MISMATCH",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemaError {
    pub code: DiagCode,
    pub span: Span,
    pub message: String,
    pub fix: String,
}

impl SemaError {
    #[must_use]
    pub fn new(
        code: DiagCode,
        span: Span,
        message: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            code,
            span,
            message: message.into(),
            fix: fix.into(),
        }
    }

    #[must_use]
    pub fn to_diagnostic(&self) -> Diagnostic {
        Diagnostic::new(
            self.code.as_str(),
            self.span.clone(),
            self.message.clone(),
            self.fix.clone(),
        )
    }

    #[must_use]
    pub fn to_agent_jsonl(&self) -> String {
        self.to_diagnostic().to_agent_jsonl()
    }
}

impl fmt::Display for SemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_diagnostic())
    }
}

/// Abelian group element over base physical/currency units (`BTreeMap<unit_name, exponent>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnitVec(pub BTreeMap<String, i32>);

impl UnitVec {
    #[must_use]
    pub fn dimensionless() -> Self {
        Self(BTreeMap::new())
    }

    #[must_use]
    pub fn is_dimensionless(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn single(unit: &str, exp: i32) -> Self {
        let mut m = BTreeMap::new();
        if exp != 0 {
            m.insert(unit.to_owned(), exp);
        }
        Self(m)
    }

    #[must_use]
    pub fn combine(&self, other: &Self, sign: i32) -> Self {
        let mut out = self.0.clone();
        for (k, v) in &other.0 {
            let next = out.get(k).copied().unwrap_or(0) + sign * (*v);
            if next == 0 {
                out.remove(k);
            } else {
                out.insert(k.clone(), next);
            }
        }
        Self(out)
    }

    #[must_use]
    pub fn scale(&self, factor: i32) -> Self {
        if factor == 0 {
            return Self::dimensionless();
        }
        let mut out = BTreeMap::new();
        for (k, v) in &self.0 {
            let next = (*v) * factor;
            if next != 0 {
                out.insert(k.clone(), next);
            }
        }
        Self(out)
    }

    #[must_use]
    pub fn display_canonical(&self) -> String {
        if self.0.is_empty() {
            return "1".to_owned();
        }
        let mut num = Vec::new();
        let mut den = Vec::new();
        for (u, &exp) in &self.0 {
            if exp > 0 {
                if exp == 1 {
                    num.push(u.clone());
                } else {
                    num.push(format!("{u}^{exp}"));
                }
            } else if exp < 0 {
                let pos = -exp;
                if pos == 1 {
                    den.push(u.clone());
                } else {
                    den.push(format!("{u}^{pos}"));
                }
            }
        }
        let num_s = if num.is_empty() {
            "1".to_owned()
        } else {
            num.join(" * ")
        };
        if den.is_empty() {
            num_s
        } else {
            format!("{num_s} / {}", den.join(" / "))
        }
    }
}

impl fmt::Display for UnitVec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.display_canonical())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathStep {
    Field(String),
    WildcardIndex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessPath {
    pub root: String,
    pub steps: Vec<PathStep>,
}

impl AccessPath {
    #[must_use]
    pub fn var(root: &str) -> Self {
        Self {
            root: root.to_owned(),
            steps: Vec::new(),
        }
    }

    #[must_use]
    pub fn push_field(&self, name: &str) -> Self {
        let mut next = self.clone();
        next.steps.push(PathStep::Field(name.to_owned()));
        next
    }

    #[must_use]
    pub fn push_index(&self) -> Self {
        let mut next = self.clone();
        next.steps.push(PathStep::WildcardIndex);
        next
    }

    #[must_use]
    pub fn overlaps(&self, other: &Self) -> bool {
        if self.root != other.root {
            return false;
        }
        for (a, b) in self.steps.iter().zip(other.steps.iter()) {
            match (a, b) {
                (PathStep::WildcardIndex, _) | (_, PathStep::WildcardIndex) => {}
                (PathStep::Field(fa), PathStep::Field(fb)) if fa == fb => {}
                _ => return false,
            }
        }
        true
    }

    #[must_use]
    pub fn display(&self) -> String {
        let mut out = self.root.clone();
        for st in &self.steps {
            match st {
                PathStep::Field(f) => {
                    out.push('.');
                    out.push_str(f);
                }
                PathStep::WildcardIndex => out.push_str("[*]"),
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeKind {
    Unit,
    Bool,
    Char,
    Str,
    /// `bits == 0` denotes an unsized integer literal.
    Int {
        bits: u16,
        signed: bool,
        units: UnitVec,
    },
    /// `bits == 0` denotes an unsized float literal.
    Float {
        bits: u16,
        units: UnitVec,
    },
    Slice(Box<QualType>),
    Id {
        table: String,
        state: Option<String>,
        brand: Option<String>,
    },
    Table {
        name: String,
        brand: Option<String>,
    },
    RowView {
        table: String,
        brand: Option<String>,
    },
    Record(String),
    Sum(String),
    Option(Box<QualType>),
    Result {
        ok: Box<QualType>,
        err: Box<QualType>,
    },
    Tuple(Vec<QualType>),
    Fn {
        params: Vec<QualType>,
        ret: Box<QualType>,
    },
    Stream(Box<QualType>),
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualType {
    pub kind: TypeKind,
    pub is_mut_borrow: bool,
    pub is_linear: bool,
    pub is_untrusted: bool,
    pub is_secret: bool,
}

impl QualType {
    #[must_use]
    pub fn plain(kind: TypeKind) -> Self {
        Self {
            kind,
            is_mut_borrow: false,
            is_linear: false,
            is_untrusted: false,
            is_secret: false,
        }
    }

    #[must_use]
    pub fn unknown() -> Self {
        Self::plain(TypeKind::Unknown)
    }

    #[must_use]
    pub fn unit() -> Self {
        Self::plain(TypeKind::Unit)
    }

    #[must_use]
    pub fn bool_ty() -> Self {
        Self::plain(TypeKind::Bool)
    }

    #[must_use]
    pub fn is_numeric(&self) -> bool {
        matches!(self.kind, TypeKind::Int { .. } | TypeKind::Float { .. })
    }

    #[must_use]
    pub fn units(&self) -> Option<&UnitVec> {
        match &self.kind {
            TypeKind::Int { units, .. } | TypeKind::Float { units, .. } => Some(units),
            _ => None,
        }
    }

    #[must_use]
    pub fn with_units(mut self, new_units: UnitVec) -> Self {
        match &mut self.kind {
            TypeKind::Int { units, .. } | TypeKind::Float { units, .. } => {
                *units = new_units;
            }
            _ => {}
        }
        self
    }

    #[must_use]
    pub fn with_secret(mut self, secret: bool) -> Self {
        self.is_secret |= secret;
        self
    }

    #[must_use]
    pub fn contains_id(&self) -> bool {
        match &self.kind {
            TypeKind::Id { .. } => true,
            TypeKind::Option(inner) => inner.contains_id(),
            TypeKind::Result { ok, .. } => ok.contains_id(),
            _ => false,
        }
    }

    pub fn collect_brands<'a>(&'a self, out: &mut BTreeSet<&'a str>) {
        match &self.kind {
            TypeKind::Id {
                brand: Some(b), ..
            }
            | TypeKind::Table {
                brand: Some(b), ..
            }
            | TypeKind::RowView {
                brand: Some(b), ..
            } => {
                out.insert(b.as_str());
            }
            TypeKind::Slice(inner) | TypeKind::Option(inner) | TypeKind::Stream(inner) => {
                inner.collect_brands(out);
            }
            TypeKind::Result { ok, err } => {
                ok.collect_brands(out);
                err.collect_brands(out);
            }
            TypeKind::Tuple(elems) => {
                for e in elems {
                    e.collect_brands(out);
                }
            }
            TypeKind::Fn { params, ret } => {
                for p in params {
                    p.collect_brands(out);
                }
                ret.collect_brands(out);
            }
            _ => {}
        }
    }

    /// Enforces Second-Class Borrow Storage Confinement (`E_SECOND_CLASS_ESCAPE`).
    pub fn check_storable(&self, span: &Span, where_desc: &str) -> Result<(), SemaError> {
        if self.is_mut_borrow {
            return Err(SemaError::new(
                DiagCode::SecondClassEscape,
                span.clone(),
                format!(
                    "second-class mutable borrow '{}' cannot escape or be stored in {where_desc}",
                    self.display_canonical()
                ),
                "pass mutable borrows only as top-level function parameters and return owned values or Id[...] handles",
            ));
        }
        self.check_nested_storable(span, where_desc)
    }

    /// Checks nested sub-types inside containers/tuples/options/results for second-class borrows.
    pub fn check_nested_storable(&self, span: &Span, where_desc: &str) -> Result<(), SemaError> {
        match &self.kind {
            TypeKind::Slice(inner) | TypeKind::Option(inner) | TypeKind::Stream(inner) => {
                inner.check_storable(span, where_desc)
            }
            TypeKind::Result { ok, err } => {
                ok.check_storable(span, where_desc)?;
                err.check_storable(span, where_desc)
            }
            TypeKind::Tuple(elems) => {
                for e in elems {
                    e.check_storable(span, where_desc)?;
                }
                Ok(())
            }
            TypeKind::Fn { params, ret } => {
                for p in params {
                    p.check_nested_storable(span, where_desc)?;
                }
                ret.check_storable(span, where_desc)
            }
            _ => Ok(()),
        }
    }

    #[must_use]
    pub fn display_canonical(&self) -> String {
        let mut prefix = Vec::new();
        if self.is_mut_borrow {
            prefix.push("mut");
        }
        if self.is_untrusted {
            prefix.push("untrusted");
        }
        if self.is_linear {
            prefix.push("linear");
        }
        if self.is_secret {
            prefix.push("secret");
        }
        let core = match &self.kind {
            TypeKind::Unit => "Unit".to_owned(),
            TypeKind::Bool => "bool".to_owned(),
            TypeKind::Char => "char".to_owned(),
            TypeKind::Str => "str".to_owned(),
            TypeKind::Int {
                bits,
                signed,
                units,
            } => {
                let base = match (*signed, *bits) {
                    (_, 0) => "int".to_owned(),
                    (true, 1) => "isize".to_owned(),
                    (false, 1) => "usize".to_owned(),
                    (true, b) => format!("i{b}"),
                    (false, b) => format!("u{b}"),
                };
                if units.is_dimensionless() {
                    base
                } else {
                    format!("{base}[{}]", units.display_canonical())
                }
            }
            TypeKind::Float { bits, units } => {
                let base = if *bits == 0 {
                    "float".to_owned()
                } else {
                    format!("f{bits}")
                };
                if units.is_dimensionless() {
                    base
                } else {
                    format!("{base}[{}]", units.display_canonical())
                }
            }
            TypeKind::Slice(inner) => format!("Slice[{}]", inner.display_canonical()),
            TypeKind::Id {
                table,
                state,
                brand,
            } => match (state, brand) {
                (Some(s), _) => format!("Id[{table} @ {s}]"),
                (None, Some(b)) if !b.starts_with('@') => format!("Id[{table} @ {b}]"),
                _ => format!("Id[{table}]"),
            },
            TypeKind::Table { name, brand } => match brand {
                Some(b) if !b.starts_with('@') => format!("{name}[{b}]"),
                _ => name.clone(),
            },
            TypeKind::RowView { table, .. } => format!("Row[{table}]"),
            TypeKind::Record(n) | TypeKind::Sum(n) => n.clone(),
            TypeKind::Option(inner) => format!("{}?", inner.display_canonical()),
            TypeKind::Result { ok, err } => {
                format!("{} ! {}", ok.display_canonical(), err.display_canonical())
            }
            TypeKind::Tuple(elems) => {
                let s: Vec<String> = elems.iter().map(Self::display_canonical).collect();
                format!("({})", s.join(", "))
            }
            TypeKind::Fn { params, ret } => {
                let ps: Vec<String> = params.iter().map(Self::display_canonical).collect();
                format!("fn({}) -> {}", ps.join(", "), ret.display_canonical())
            }
            TypeKind::Stream(inner) => format!("Stream[{}]", inner.display_canonical()),
            TypeKind::Unknown => "_".to_owned(),
        };
        if prefix.is_empty() {
            core
        } else {
            format!("{} {core}", prefix.join(" "))
        }
    }
}
