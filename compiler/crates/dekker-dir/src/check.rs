//! Stage 0 name resolution and type checking.
//!
//! `dekker0 check` must reject ill-typed programs before C23/SMT/codegen.
//! This pass is intentionally fail-closed: unknown names, types, arity,
//! returns, `in` writes, and non-conforming `implement` blocks are errors.

use std::collections::{BTreeMap, BTreeSet};

use crate::comptime::{
    evaluate_expr_scoped_typed, evaluate_module_constants, value_fits_type, ConstValue,
};
use crate::refinement::{
    resolve_type_aliases, unwrap_alias_type_ref, validate_all_refinements, ResolvedTypeAlias,
};
use dekker_front::ast::{
    AssignOp, BinaryOp, Expr, ExprId, FnBody, FnDecl, InterpPart, LambdaBody, LambdaParam, Module,
    ParamMode, PatternKind, Stmt, StmtId, SwitchPattern, TypeRef, UnaryOp,
};
use dekker_front::diag::{is_builtin_type_name, DiagnosticBag, Span};

pub const AGENT_BUILTINS: &[(&str, usize, &str)] = &[
    ("Print", 1, "void"),
    ("PrintStr", 1, "void"),
    ("PrintU64", 2, "void"),
    ("PrintI64", 2, "void"),
    ("PrintF32", 2, "void"),
    ("Assert", 1, "void"),
    ("StrLen", 1, "u32"),
    ("CliArgCount", 0, "u32"),
    ("StrByteAt", 2, "u8"),
    ("StrEq", 2, "bool"),
    ("FsReadFile", 2, "bool"),
    ("FsWriteFile", 2, "bool"),
    ("FsWriteArena", 2, "bool"),
    ("CliArgAt", 1, "str"),
];

/// Canonical physical dimension vector: maps base unit name -> non-zero integer exponent.
/// An empty map represents a dimensionless quantity (`1`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
struct UnitDim(BTreeMap<String, i32>);

impl UnitDim {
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

    fn single_atom_name(&self) -> Option<&str> {
        if self.0.len() == 1 {
            let (k, &v) = self.0.iter().next()?;
            if v == 1 {
                return Some(k.as_str());
            }
        }
        None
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

    fn display(&self) -> String {
        if self.0.is_empty() {
            return "1".to_string();
        }
        let mut num = Vec::new();
        let mut den = Vec::new();
        for (k, &v) in &self.0 {
            if v > 0 {
                if v == 1 {
                    num.push(k.clone());
                } else {
                    num.push(format!("{k}^{v}"));
                }
            } else if v < 0 {
                let p = v.unsigned_abs();
                if p == 1 {
                    den.push(k.clone());
                } else {
                    den.push(format!("{k}^{p}"));
                }
            }
        }
        let num_s = if num.is_empty() {
            "1".to_string()
        } else {
            num.join("*")
        };
        if den.is_empty() {
            num_s
        } else if den.len() == 1 {
            format!("{num_s}/{}", den[0])
        } else {
            format!("{num_s}/({})", den.join("*"))
        }
    }
}

type UnitDeclMap = BTreeMap<String, (Option<String>, Span)>;
type UnitResolveCtx<'b> = (&'b UnitDeclMap, &'b mut BTreeSet<String>);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ty {
    Void,
    Bool,
    Int { signed: bool, bits: u8, unit: UnitDim },
    Float { bits: u8, unit: UnitDim },
    Str,
    Text,
    Arena,
    TextId,
    Id { region: String },
    SliceRange { region: String },
    Enum(String),
    Struct(String),
    Region(String),
    Cursor { region: String },
    Optional(Box<Ty>),
    Result { ok: Box<Ty>, err: Box<Ty> },
    Fn { params: Vec<Ty>, ret: Box<Ty> },
    IntLit,
    IntUnitLit { unit: UnitDim, raw: String },
    FloatLit { unit: UnitDim },
    Unknown,
}

impl Ty {
    fn int(signed: bool, bits: u8) -> Self {
        Self::Int {
            signed,
            bits,
            unit: UnitDim::dimensionless(),
        }
    }

    fn display(&self) -> String {
        match self {
            Self::Void => "void".into(),
            Self::Bool => "bool".into(),
            Self::Int { signed, bits, unit } => {
                let base = format!("{}{}", if *signed { "i" } else { "u" }, bits);
                if unit.is_dimensionless() {
                    base
                } else {
                    format!("{base}<{}>", unit.display())
                }
            }
            Self::Float { bits, unit } => {
                if unit.is_dimensionless() {
                    format!("f{bits}")
                } else {
                    format!("f{bits}<{}>", unit.display())
                }
            }
            Self::Str => "str".into(),
            Self::Text => "Text".into(),
            Self::Arena => "Arena".into(),
            Self::TextId => "TextId".into(),
            Self::Id { region } => format!("Id<{region}>"),
            Self::SliceRange { region } => format!("SliceRange<{region}>"),
            Self::Enum(n) | Self::Struct(n) | Self::Region(n) => n.clone(),
            Self::Cursor { region } => format!("cursor<{region}>"),
            Self::Optional(t) => format!("{}?", t.display()),
            Self::Result { ok, err } => format!("{} ! {}", ok.display(), err.display()),
            Self::Fn { params, ret } => {
                let ps: Vec<String> = params.iter().map(Self::display).collect();
                format!("fn({}) -> {}", ps.join(", "), ret.display())
            }
            Self::IntLit => "integer literal".into(),
            Self::IntUnitLit { unit, .. } => {
                if unit.is_dimensionless() {
                    "integer literal".into()
                } else {
                    format!("integer literal<{}>", unit.display())
                }
            }
            Self::FloatLit { unit } => {
                if unit.is_dimensionless() {
                    "float literal".into()
                } else {
                    format!("float literal<{}>", unit.display())
                }
            }
            Self::Unknown => "<unknown>".into(),
        }
    }

    fn is_integerish(&self) -> bool {
        matches!(
            self,
            Self::Int { .. }
                | Self::IntLit
                | Self::IntUnitLit { .. }
                | Self::Enum(_)
                | Self::TextId
        ) || matches!(self, Self::Id { .. })
    }

    fn is_numeric(&self) -> bool {
        self.is_integerish() || matches!(self, Self::Float { .. } | Self::FloatLit { .. })
    }

    fn float_unit(&self) -> Option<&UnitDim> {
        match self {
            Self::Float { unit, .. } | Self::FloatLit { unit } => Some(unit),
            _ => None,
        }
    }

    fn numeric_unit(&self) -> Option<&UnitDim> {
        match self {
            Self::Int { unit, .. }
            | Self::IntUnitLit { unit, .. }
            | Self::Float { unit, .. }
            | Self::FloatLit { unit } => Some(unit),
            _ => None,
        }
    }
}

fn is_unit_mismatch(expected: &Ty, found: &Ty) -> bool {
    match (expected, found) {
        (Ty::Int { signed: sa, bits: ba, unit: ua }, Ty::Int { signed: sb, bits: bb, unit: ub }) => {
            sa == sb && ba == bb && ua != ub
        }
        (Ty::Int { unit: ua, .. }, Ty::IntUnitLit { unit: ub, .. })
        | (Ty::IntUnitLit { unit: ua, .. }, Ty::Int { unit: ub, .. })
        | (Ty::IntUnitLit { unit: ua, .. }, Ty::IntUnitLit { unit: ub, .. }) => ua != ub,
        (Ty::Float { bits: a, unit: ua }, Ty::Float { bits: b, unit: ub }) => a == b && ua != ub,
        (Ty::Float { unit: ua, .. }, Ty::FloatLit { unit: ub })
        | (Ty::FloatLit { unit: ua }, Ty::Float { unit: ub, .. })
        | (Ty::FloatLit { unit: ua }, Ty::FloatLit { unit: ub }) => ua != ub,
        (Ty::Float { unit, .. }, Ty::IntLit) | (Ty::IntLit, Ty::Float { unit, .. }) => {
            !unit.is_dimensionless()
        }
        (Ty::Optional(a), Ty::Optional(b)) => is_unit_mismatch(a, b),
        (Ty::Optional(a), b) => is_unit_mismatch(a, b),
        (a, Ty::Optional(b)) => is_unit_mismatch(a, b),
        (Ty::Result { ok: aok, err: aerr }, Ty::Result { ok: bok, err: berr }) => {
            is_unit_mismatch(aok, bok) || is_unit_mismatch(aerr, berr)
        }
        _ => false,
    }
}

fn mismatch_code(expected: &Ty, found: &Ty) -> &'static str {
    if is_unit_mismatch(expected, found) {
        "DK-E312"
    } else {
        "DK-E303"
    }
}

#[derive(Clone)]
struct FnSig {
    params: Vec<(String, Ty, ParamMode)>,
    ret: Ty,
    type_params: Vec<String>,
}

struct Checker<'a> {
    module: &'a Module,
    diags: &'a mut DiagnosticBag,
    units: BTreeMap<String, UnitDim>,
    type_aliases: BTreeMap<String, ResolvedTypeAlias>,
    enums: BTreeSet<String>,
    structs: BTreeMap<String, BTreeMap<String, Ty>>,
    wire_structs: BTreeSet<String>,
    regions: BTreeMap<String, RegionInfo>,
    functions: BTreeMap<String, FnSig>,
    pipelines: BTreeMap<String, FnSig>,
    schemas: BTreeMap<String, BTreeMap<String, Ty>>,
    interfaces: BTreeMap<String, Vec<(String, FnSig)>>,
    const_types: BTreeMap<String, Ty>,
    const_values: BTreeMap<String, ConstValue>,
    comptime_branches: BTreeMap<StmtId, bool>,
    local_const_values: BTreeMap<StmtId, (ConstValue, TypeRef)>,
    expr_types: BTreeMap<ExprId, TypeRef>,
    resolved_struct_lits: BTreeMap<ExprId, String>,
}

struct RegionInfo {
    columns: BTreeMap<String, Ty>,
    is_variant: bool,
}

#[derive(Clone)]
struct Local {
    ty: Ty,
    mode: ParamMode,
    mutable_region: bool,
    is_constant: bool,
    const_value: Option<ConstValue>,
}

struct FnCtx<'a> {
    ret: Ty,
    scopes: Vec<BTreeMap<String, Local>>,
    loop_depth: u32,
    defer_base_loop_depth: Option<u32>,
    allow_interp_expr: Option<ExprId>,
    in_parallel: bool,
    schema_bounds: BTreeMap<String, String>,
    _marker: std::marker::PhantomData<&'a ()>,
}

fn contains_fn_ty(ty: &Ty) -> bool {
    match ty {
        Ty::Fn { .. } => true,
        Ty::Optional(inner) => contains_fn_ty(inner),
        Ty::Result { ok, err } => contains_fn_ty(ok) || contains_fn_ty(err),
        _ => false,
    }
}

#[derive(Debug, Clone, Default)]
pub struct ComptimeInfo {
    pub const_values: BTreeMap<String, ConstValue>,
    pub branches: BTreeMap<StmtId, bool>,
    pub local_const_values: BTreeMap<StmtId, (ConstValue, TypeRef)>,
    pub expr_types: BTreeMap<ExprId, TypeRef>,
    pub resolved_struct_lits: BTreeMap<ExprId, String>,
}

pub fn typecheck_module(module: &Module, diags: &mut DiagnosticBag) -> ComptimeInfo {
    let mut cx = Checker {
        module,
        diags,
        units: BTreeMap::new(),
        type_aliases: BTreeMap::new(),
        enums: BTreeSet::new(),
        structs: BTreeMap::new(),
        wire_structs: BTreeSet::new(),
        regions: BTreeMap::new(),
        functions: BTreeMap::new(),
        pipelines: BTreeMap::new(),
        schemas: BTreeMap::new(),
        interfaces: BTreeMap::new(),
        const_types: BTreeMap::new(),
        const_values: BTreeMap::new(),
        comptime_branches: BTreeMap::new(),
        local_const_values: BTreeMap::new(),
        expr_types: BTreeMap::new(),
        resolved_struct_lits: BTreeMap::new(),
    };
    cx.collect_decls();
    cx.check_type_aliases();
    cx.check_module_constants();
    cx.check_implements();
    cx.check_functions();
    cx.check_pipelines();
    validate_all_refinements(cx.module, &cx.type_aliases, cx.diags);
    ComptimeInfo {
        const_values: cx.const_values,
        branches: cx.comptime_branches,
        local_const_values: cx.local_const_values,
        expr_types: cx.expr_types,
        resolved_struct_lits: cx.resolved_struct_lits,
    }
}

impl<'a> Checker<'a> {
    fn check_module_constants(&mut self) {
        let evaluated = evaluate_module_constants(self.module);
        self.const_values = evaluated.values;
        let mut first_decl = BTreeMap::new();
        for decl in &self.module.consts {
            if first_decl.insert(decl.name.clone(), decl).is_some() {
                self.err(
                    "DK-E211",
                    format!("duplicate constant declaration `{}`", decl.name),
                    decl.span,
                );
            }
            self.check_unknown_type(&decl.ty, &BTreeSet::new());
            let ty = self.resolve_type(&decl.ty);
            self.const_types.insert(decl.name.clone(), ty);
        }
        for (name, error) in evaluated.errors {
            if let Some(decl) = self.module.consts.iter().find(|decl| decl.name == name) {
                self.err(
                    "DK-E303",
                    format!("constant `{name}` cannot be evaluated: {error}"),
                    decl.span,
                );
            }
        }

        let decls = self.module.consts.clone();
        let mut ctx = FnCtx {
            ret: Ty::Void,
            scopes: vec![BTreeMap::new()],
            loop_depth: 0,
            defer_base_loop_depth: None,
            allow_interp_expr: None,
            in_parallel: false,
            schema_bounds: BTreeMap::new(),
            _marker: std::marker::PhantomData,
        };
        for decl in &decls {
            let found = self.check_expr(&mut ctx, decl.init);
            let expected = self.resolve_type(&decl.ty);
            if !self.compatible_expr(&expected, &found, decl.init) {
                self.err(
                    "DK-E303",
                    format!(
                        "constant `{}` has type `{}` but declares `{}`",
                        decl.name,
                        found.display(),
                        expected.display()
                    ),
                    self.module.arena.expr_span(decl.init),
                );
            }
            if let Some(value) = self.const_values.get(&decl.name).copied() {
                let unwrapped = unwrap_alias_type_ref(&decl.ty, &self.type_aliases);
                if !value_fits_type(value, &unwrapped) {
                    self.err(
                        "DK-E303",
                        format!(
                            "constant `{}` value does not fit declared type `{}`",
                            decl.name,
                            decl.ty.format_dekker()
                        ),
                        decl.span,
                    );
                }
            }
        }
    }

    fn collect_units(&mut self) {
        let mut decls: BTreeMap<String, (Option<String>, Span)> = BTreeMap::new();
        for u in &self.module.units {
            if decls.contains_key(&u.name) {
                self.err(
                    "DK-E211",
                    format!("duplicate `unit` declaration `{}`", u.name),
                    u.span,
                );
                continue;
            }
            decls.insert(u.name.clone(), (u.expr.clone(), u.span));
        }

        let mut visiting = BTreeSet::new();
        let names: Vec<String> = decls.keys().cloned().collect();
        for name in names {
            self.resolve_unit_decl(&name, &decls, &mut visiting);
        }
    }

    fn resolve_unit_decl(
        &mut self,
        name: &str,
        decls: &UnitDeclMap,
        visiting: &mut BTreeSet<String>,
    ) -> Option<UnitDim> {
        if let Some(dim) = self.units.get(name) {
            return Some(dim.clone());
        }
        let (expr_opt, span) = decls.get(name)?.clone();
        if !visiting.insert(name.to_string()) {
            self.err(
                "DK-E312",
                format!("cyclic physical unit definition involving `{name}`"),
                span,
            );
            return None;
        }
        let dim = match expr_opt {
            None => Some(UnitDim::base(name)),
            Some(expr_str) => {
                self.eval_unit_expr_with_decls(&expr_str, span, Some((decls, visiting)))
            }
        };
        visiting.remove(name);
        if let Some(ref d) = dim {
            self.units.insert(name.to_string(), d.clone());
        }
        dim
    }

    fn resolve_unit_expr(&mut self, raw: &str, span: Span) -> UnitDim {
        self.eval_unit_expr_with_decls(raw, span, None)
            .unwrap_or_else(UnitDim::dimensionless)
    }

    fn eval_unit_expr_with_decls(
        &mut self,
        raw: &str,
        span: Span,
        decls_ctx: Option<UnitResolveCtx<'_>>,
    ) -> Option<UnitDim> {
        let tokens = tokenize_unit_expr(raw);
        if tokens.is_empty() {
            self.err(
                "DK-E312",
                format!("invalid empty physical unit expression `{raw}`"),
                span,
            );
            return None;
        }
        let mut pos = 0usize;
        let mut decls_ctx = decls_ctx;
        let res = self.parse_unit_expr_tokens(&tokens, &mut pos, span, raw, &mut decls_ctx);
        if res.is_some() && pos != tokens.len() {
            self.err(
                "DK-E312",
                format!("malformed physical unit expression `{raw}`"),
                span,
            );
            return None;
        }
        res
    }

    fn parse_unit_expr_tokens(
        &mut self,
        tokens: &[UnitTok],
        pos: &mut usize,
        span: Span,
        raw: &str,
        decls_ctx: &mut Option<UnitResolveCtx<'_>>,
    ) -> Option<UnitDim> {
        let mut acc = self.parse_unit_term_tokens(tokens, pos, span, raw, decls_ctx)?;
        while let Some(tok) = tokens.get(*pos) {
            match tok {
                UnitTok::Star => {
                    *pos += 1;
                    let rhs = self.parse_unit_term_tokens(tokens, pos, span, raw, decls_ctx)?;
                    match acc.mul(&rhs) {
                        Some(next) => acc = next,
                        None => {
                            self.err(
                                "DK-E312",
                                format!("physical unit exponent overflow in `{raw}`"),
                                span,
                            );
                            return None;
                        }
                    }
                }
                UnitTok::Slash => {
                    *pos += 1;
                    let rhs = self.parse_unit_term_tokens(tokens, pos, span, raw, decls_ctx)?;
                    match acc.div(&rhs) {
                        Some(next) => acc = next,
                        None => {
                            self.err(
                                "DK-E312",
                                format!("physical unit exponent overflow in `{raw}`"),
                                span,
                            );
                            return None;
                        }
                    }
                }
                _ => break,
            }
        }
        Some(acc)
    }

    fn parse_unit_term_tokens(
        &mut self,
        tokens: &[UnitTok],
        pos: &mut usize,
        span: Span,
        raw: &str,
        decls_ctx: &mut Option<UnitResolveCtx<'_>>,
    ) -> Option<UnitDim> {
        let base = self.parse_unit_factor_tokens(tokens, pos, span, raw, decls_ctx)?;
        if matches!(tokens.get(*pos), Some(UnitTok::Caret)) {
            *pos += 1;
            let neg = if matches!(tokens.get(*pos), Some(UnitTok::Minus)) {
                *pos += 1;
                true
            } else {
                false
            };
            let Some(UnitTok::Int(n)) = tokens.get(*pos) else {
                self.err(
                    "DK-E312",
                    format!("expected integer exponent after `^` in physical unit `{raw}`"),
                    span,
                );
                return None;
            };
            *pos += 1;
            let exp = if neg { n.checked_neg() } else { Some(*n) };
            let Some(exp) = exp else {
                self.err(
                    "DK-E312",
                    format!("physical unit exponent overflow in `{raw}`"),
                    span,
                );
                return None;
            };
            match base.pow(exp) {
                Some(res) => Some(res),
                None => {
                    self.err(
                        "DK-E312",
                        format!("physical unit exponent overflow in `{raw}`"),
                        span,
                    );
                    None
                }
            }
        } else {
            Some(base)
        }
    }

    fn parse_unit_factor_tokens(
        &mut self,
        tokens: &[UnitTok],
        pos: &mut usize,
        span: Span,
        raw: &str,
        decls_ctx: &mut Option<UnitResolveCtx<'_>>,
    ) -> Option<UnitDim> {
        match tokens.get(*pos).cloned() {
            Some(UnitTok::LParen) => {
                *pos += 1;
                let inner = self.parse_unit_expr_tokens(tokens, pos, span, raw, decls_ctx)?;
                if !matches!(tokens.get(*pos), Some(UnitTok::RParen)) {
                    self.err(
                        "DK-E312",
                        format!("missing closing `)` in physical unit `{raw}`"),
                        span,
                    );
                    return None;
                }
                *pos += 1;
                Some(inner)
            }
            Some(UnitTok::Int(1)) => {
                *pos += 1;
                Some(UnitDim::dimensionless())
            }
            Some(UnitTok::Ident(ident)) => {
                *pos += 1;
                if let Some(dim) = self.units.get(&ident) {
                    return Some(dim.clone());
                }
                if let Some((decls, visiting)) = decls_ctx.as_mut() {
                    if decls.contains_key(&ident) {
                        return self.resolve_unit_decl(&ident, decls, visiting);
                    }
                }
                if dekker_front::units::lookup_builtin_unit(&ident).is_some() {
                    return Some(UnitDim::base(&ident));
                }
                self.err("DK-E312", format!("unknown physical unit `{ident}`"), span);
                None
            }
            _ => {
                self.err(
                    "DK-E312",
                    format!("malformed physical unit expression `{raw}`"),
                    span,
                );
                None
            }
        }
    }

    fn collect_decls(&mut self) {
        self.collect_units();
        self.type_aliases = resolve_type_aliases(self.module, self.diags);

        for en in &self.module.enums {
            if !self.enums.insert(en.name.clone()) {
                self.err(
                    "DK-E211",
                    format!("duplicate `enum` declaration `{}`", en.name),
                    en.span,
                );
            }
            let mut seen = BTreeSet::new();
            for v in &en.variants {
                if !seen.insert(v.name.clone()) {
                    self.err(
                        "DK-E211",
                        format!("duplicate variant `{}` in enum `{}`", v.name, en.name),
                        v.span,
                    );
                }
            }
        }

        for st in &self.module.structs {
            if st.is_wire {
                self.wire_structs.insert(st.name.clone());
            }
            if self.structs.contains_key(&st.name) {
                self.err(
                    "DK-E211",
                    format!("duplicate `struct` declaration `{}`", st.name),
                    st.span,
                );
            }
            let mut fields = BTreeMap::new();
            for f in &st.fields {
                let ty = self.resolve_type(&f.ty);
                if contains_fn_ty(&ty) {
                    self.err(
                        "DK-E303",
                        format!(
                            "non-escaping closure type `{}` cannot be stored in struct field `{}.{}`",
                            ty.display(),
                            st.name,
                            f.name
                        ),
                        f.span,
                    );
                }
                if fields.insert(f.name.clone(), ty).is_some() {
                    self.err(
                        "DK-E211",
                        format!("duplicate field `{}` in struct `{}`", f.name, st.name),
                        f.span,
                    );
                }
            }
            self.structs.insert(st.name.clone(), fields);
        }

        for schema in &self.module.columns {
            let mut cols = BTreeMap::new();
            for c in &schema.columns {
                let cty = self.resolve_type(&c.ty);
                if contains_fn_ty(&cty) {
                    self.err(
                        "DK-E303",
                        format!(
                            "non-escaping closure type `{}` cannot be stored in columns schema `{}.{}`",
                            cty.display(),
                            schema.name,
                            c.name
                        ),
                        c.span,
                    );
                }
                cols.insert(c.name.clone(), cty);
            }
            self.schemas.insert(schema.name.clone(), cols);
        }

        for region in &self.module.regions {
            if self.regions.contains_key(&region.name) {
                self.err(
                    "DK-E211",
                    format!("duplicate `region` declaration `{}`", region.name),
                    region.span,
                );
            }
            let mut columns = BTreeMap::new();
            if region.is_variant {
                columns.insert("Tag".into(), Ty::Enum(format!("{}Tag", region.name)));
                self.enums.insert(format!("{}Tag", region.name));
            }
            for member in &region.members {
                if let dekker_front::ast::RegionMember::Column(col) = member {
                    let cty = self.resolve_type(&col.ty);
                    if contains_fn_ty(&cty) {
                        self.err(
                            "DK-E303",
                            format!(
                                "non-escaping closure type `{}` cannot be stored in region column `{}.{}`",
                                cty.display(),
                                region.name,
                                col.name
                            ),
                            col.span,
                        );
                    }
                }
                self.collect_region_member(member, &mut columns, region.span);
            }
            for case in &region.cases {
                for member in &case.members {
                    if let dekker_front::ast::RegionMember::Column(col) = member {
                        let cty = self.resolve_type(&col.ty);
                        if contains_fn_ty(&cty) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "non-escaping closure type `{}` cannot be stored in variant region column `{}.{}`",
                                    cty.display(),
                                    region.name,
                                    col.name
                                ),
                                col.span,
                            );
                        }
                    }
                    self.collect_region_member(member, &mut columns, case.span);
                }
            }
            self.regions.insert(
                region.name.clone(),
                RegionInfo {
                    columns,
                    is_variant: region.is_variant,
                },
            );
        }

        for iface in &self.module.interfaces {
            let mut methods = Vec::new();
            for m in &iface.methods {
                methods.push((
                    m.name.clone(),
                    FnSig {
                        params: m
                            .params
                            .iter()
                            .map(|p| (p.name.clone(), self.resolve_type(&p.ty), p.mode))
                            .collect(),
                        ret: self.resolve_type(&m.ret_ty),
                        type_params: Vec::new(),
                    },
                ));
            }
            self.interfaces.insert(iface.name.clone(), methods);
        }

        for func in &self.module.functions {
            if self.functions.contains_key(&func.name) || self.pipelines.contains_key(&func.name) {
                self.err(
                    "DK-E211",
                    format!("duplicate function `{}`", func.name),
                    func.span,
                );
            }
            let sig = self.sig_of(func);
            self.functions.insert(func.name.clone(), sig);
        }

        for pipe in &self.module.pipelines {
            if self.functions.contains_key(&pipe.name) || self.pipelines.contains_key(&pipe.name) {
                self.err(
                    "DK-E211",
                    format!("duplicate pipeline `{}`", pipe.name),
                    pipe.span,
                );
            }
            let mut params = Vec::new();
            for p in &pipe.params {
                params.push((p.name.clone(), self.resolve_type(&p.ty), p.mode));
            }
            self.pipelines.insert(
                pipe.name.clone(),
                FnSig {
                    params,
                    ret: Ty::Void,
                    type_params: Vec::new(),
                },
            );
        }
    }

    fn collect_region_member(
        &mut self,
        member: &dekker_front::ast::RegionMember,
        columns: &mut BTreeMap<String, Ty>,
        span: Span,
    ) {
        match member {
            dekker_front::ast::RegionMember::Include { schema, span } => {
                if let Some(cols) = self.schemas.get(schema).cloned() {
                    for (n, t) in cols {
                        columns.insert(n, t);
                    }
                } else if !schema.contains('.') {
                    self.err(
                        "DK-E213",
                        format!("unknown columns schema `{schema}`"),
                        *span,
                    );
                }
            }
            dekker_front::ast::RegionMember::Column(col) => {
                columns.insert(col.name.clone(), self.resolve_type(&col.ty));
            }
        }
        let _ = span;
    }

    fn sig_of(&mut self, func: &FnDecl) -> FnSig {
        FnSig {
            params: func
                .params
                .iter()
                .map(|p| (p.name.clone(), self.resolve_type(&p.ty), p.mode))
                .collect(),
            ret: self.resolve_type(&func.ret_ty),
            type_params: func.type_params.clone(),
        }
    }

    fn check_type_aliases(&mut self) {
        let empty = BTreeSet::new();
        for decl in &self.module.type_aliases {
            self.check_unknown_type(&decl.base_ty, &empty);
        }
    }

    fn resolve_type(&mut self, ty: &TypeRef) -> Ty {
        let unwrapped = unwrap_alias_type_ref(ty, &self.type_aliases);
        let mut base = self.resolve_named_type(&unwrapped);
        if unwrapped.optional {
            base = Ty::Optional(Box::new(base));
        }
        if let Some(err) = &unwrapped.error_ty {
            let err_ty = self.resolve_type(err);
            base = Ty::Result {
                ok: Box::new(base),
                err: Box::new(err_ty),
            };
        }
        base
    }

    fn resolve_named_type(&mut self, ty: &TypeRef) -> Ty {
        let name = ty.name.as_str();
        if ty.unit.is_some()
            && matches!(name, "void" | "bool" | "str" | "Text" | "Arena" | "TextId")
        {
            self.err(
                "DK-E312",
                format!(
                    "physical units are only supported on numeric types, not `{}`",
                    ty.format_dekker()
                ),
                ty.span,
            );
        }
        let resolve_opt_unit = |this: &mut Self| match &ty.unit {
            Some(u) => this.resolve_unit_expr(u, ty.span),
            None => UnitDim::dimensionless(),
        };
        match name {
            "void" => Ty::Void,
            "bool" => Ty::Bool,
            "u8" | "byte" => Ty::Int {
                signed: false,
                bits: 8,
                unit: resolve_opt_unit(self),
            },
            "u16" => Ty::Int {
                signed: false,
                bits: 16,
                unit: resolve_opt_unit(self),
            },
            "u32" => Ty::Int {
                signed: false,
                bits: 32,
                unit: resolve_opt_unit(self),
            },
            "u64" => Ty::Int {
                signed: false,
                bits: 64,
                unit: resolve_opt_unit(self),
            },
            "i8" => Ty::Int {
                signed: true,
                bits: 8,
                unit: resolve_opt_unit(self),
            },
            "i16" => Ty::Int {
                signed: true,
                bits: 16,
                unit: resolve_opt_unit(self),
            },
            "i32" => Ty::Int {
                signed: true,
                bits: 32,
                unit: resolve_opt_unit(self),
            },
            "i64" => Ty::Int {
                signed: true,
                bits: 64,
                unit: resolve_opt_unit(self),
            },
            "f32" => {
                let unit = match &ty.unit {
                    Some(u) => self.resolve_unit_expr(u, ty.span),
                    None => UnitDim::dimensionless(),
                };
                Ty::Float { bits: 32, unit }
            }
            "f64" => {
                let unit = match &ty.unit {
                    Some(u) => self.resolve_unit_expr(u, ty.span),
                    None => UnitDim::dimensionless(),
                };
                Ty::Float { bits: 64, unit }
            }
            "str" => Ty::Str,
            "Text" => Ty::Text,
            "Arena" => Ty::Arena,
            "TextId" => Ty::TextId,
            "Id" | "OwnedId" => {
                let raw_r = ty.unit.as_deref().unwrap_or("").trim();
                let resolved_r = self
                    .type_aliases
                    .get(raw_r)
                    .map_or_else(|| raw_r.to_string(), |a| a.base_ty.name.clone());
                Ty::Id { region: resolved_r }
            }
            "SliceRange" => {
                let raw_r = ty.unit.as_deref().unwrap_or("").trim();
                let resolved_r = self
                    .type_aliases
                    .get(raw_r)
                    .map_or_else(|| raw_r.to_string(), |a| a.base_ty.name.clone());
                Ty::SliceRange { region: resolved_r }
            }
            "fn" => {
                if let Some((param_strs, ret_str)) = ty.split_fn_sig() {
                    let params = param_strs
                        .iter()
                        .map(|p| self.resolve_type(&parse_fn_type_piece(p, ty.span)))
                        .collect();
                    let ret = self.resolve_type(&parse_fn_type_piece(&ret_str, ty.span));
                    Ty::Fn {
                        params,
                        ret: Box::new(ret),
                    }
                } else {
                    Ty::Unknown
                }
            }
            other => {
                if self.enums.contains(other)
                    || self.regions.contains_key(other)
                    || self.structs.contains_key(other)
                    || other.ends_with("Tag")
                {
                    if self.structs.contains_key(other) {
                        Ty::Struct(other.to_string())
                    } else if self.regions.contains_key(other) {
                        Ty::Region(other.to_string())
                    } else {
                        Ty::Enum(other.to_string())
                    }
                } else {
                    // Generic schema parameter (`P` in `where P : has Schema`) or
                    // not-yet-declared name. Unknown concrete names are reported
                    // by the caller when resolving signatures.
                    Ty::Region(other.to_string())
                }
            }
        }
    }

    fn check_unknown_type(&mut self, ty: &TypeRef, type_params: &BTreeSet<String>) {
        let name = ty.name.as_str();
        if name == "fn" {
            if ty.optional || ty.error_ty.is_some() {
                self.err(
                    "DK-E303",
                    "non-escaping closure type `fn(...)` cannot be wrapped in `?` or `!`".into(),
                    ty.span,
                );
            }
            if let Some((param_strs, ret_str)) = ty.split_fn_sig() {
                for p in &param_strs {
                    self.check_unknown_type(&parse_fn_type_piece(p, ty.span), type_params);
                }
                let ret_tr = parse_fn_type_piece(&ret_str, ty.span);
                self.check_unknown_type(&ret_tr, type_params);
                if contains_fn_ty(&self.resolve_type(&ret_tr)) {
                    self.err(
                        "DK-E303",
                        "non-escaping closure type cannot return another closure".into(),
                        ty.span,
                    );
                }
                return;
            }
        }
        if let Some(err) = &ty.error_ty {
            if err.name == "fn" {
                self.err(
                    "DK-E303",
                    "non-escaping closure type `fn(...)` cannot be used as an error type in `T ! E`"
                        .into(),
                    err.span,
                );
            }
        }
        let known = is_builtin_type_name(name)
            || self.type_aliases.contains_key(name)
            || self.enums.contains(name)
            || self.structs.contains_key(name)
            || self.regions.contains_key(name)
            || type_params.contains(name)
            || name.ends_with("Tag");
        if !known {
            self.err_fix(
                "DK-E301",
                format!("unknown type `{name}`"),
                ty.span,
                "use a declared type, or import the module that defines it",
                format!("replace `{name}` with a declared type such as `u64`"),
            );
        }
        if matches!(name, "Id" | "OwnedId" | "SliceRange") {
            if let Some(region) = &ty.unit {
                let resolved = self
                    .type_aliases
                    .get(region.trim())
                    .map_or(region.trim(), |a| a.base_ty.name.as_str());
                if !self.regions.contains_key(resolved) && !type_params.contains(resolved) {
                    self.err_fix(
                        "DK-E301",
                        format!("unknown region `{region}` in `{name}<{region}>`"),
                        ty.span,
                        "declare the region, or pass a schema parameter that `has` the columns",
                        format!("region {region}[1] {{ }}"),
                    );
                }
            }
        }
        if let Some(err) = &ty.error_ty {
            self.check_unknown_type(err, type_params);
        }
    }

    fn check_implements(&mut self) {
        for imp in &self.module.implements {
            if !self.interfaces.contains_key(&imp.interface_name) {
                continue;
            }
            if !self.regions.contains_key(&imp.target_ty)
                && !self.structs.contains_key(&imp.target_ty)
                && !self.enums.contains(&imp.target_ty)
            {
                self.err_fix(
                    "DK-E307",
                    format!(
                        "`implement {}` target type `{}` is not declared",
                        imp.interface_name, imp.target_ty
                    ),
                    imp.span,
                    "declare the target `region`, `struct`, or `enum` before `implement`",
                    format!("region {}[1] {{ }}", imp.target_ty),
                );
            }
            let required = self.interfaces[&imp.interface_name].clone();
            for (method, sig) in &required {
                let Some(found) = imp.methods.iter().find(|m| m.name == *method) else {
                    self.err_fix(
                        "DK-E307",
                        format!(
                            "`implement {} for {}` is missing method `{method}`",
                            imp.interface_name, imp.target_ty
                        ),
                        imp.span,
                        format!(
                            "add `{method}` to `implement {} for {}` with the interface signature",
                            imp.interface_name, imp.target_ty
                        ),
                        format!("{} {}() {{ }}", sig.ret.display(), method),
                    );
                    continue;
                };
                let found_sig = self.sig_of(found);
                if found_sig.params.len() != sig.params.len()
                    || found_sig.ret != sig.ret
                    || found_sig
                        .params
                        .iter()
                        .zip(sig.params.iter())
                        .any(|(a, b)| a.1 != b.1)
                {
                    self.err_fix(
                        "DK-E307",
                        format!(
                            "method `{method}` does not match interface `{}`: expected `{}` returning `{}`, found `{}` returning `{}`",
                            imp.interface_name,
                            format_params(&sig.params),
                            sig.ret.display(),
                            format_params(&found_sig.params),
                            found_sig.ret.display()
                        ),
                        found.span,
                        "change the method signature so it matches the interface exactly",
                        format!(
                            "{} {}({})",
                            sig.ret.display(),
                            method,
                            format_params(&sig.params)
                        ),
                    );
                }
            }
            for method in &imp.methods {
                self.check_fn(method, Some(imp.target_ty.clone()));
            }
        }
    }

    fn check_functions(&mut self) {
        let funcs = self.module.functions.clone();
        for func in &funcs {
            for p in &func.params {
                let mut params = BTreeSet::new();
                for tp in &func.type_params {
                    params.insert(tp.clone());
                }
                self.check_unknown_type(&p.ty, &params);
            }
            let mut params = BTreeSet::new();
            for tp in &func.type_params {
                params.insert(tp.clone());
            }
            self.check_unknown_type(&func.ret_ty, &params);
            for pred in &func.where_preds {
                if pred.is_has && !self.schemas.contains_key(&pred.target) {
                    self.err(
                        "DK-E301",
                        format!("unknown columns schema `{}` in `where` bound", pred.target),
                        pred.span,
                    );
                }
            }
            self.check_fn(func, None);
        }
    }

    fn check_pipelines(&mut self) {
        let pipes = self.module.pipelines.clone();
        for pipe in &pipes {
            let mut ctx = FnCtx {
                ret: Ty::Void,
                scopes: vec![BTreeMap::new()],
                loop_depth: 0,
                defer_base_loop_depth: None,
                allow_interp_expr: None,
                in_parallel: false,
                schema_bounds: BTreeMap::new(),
                _marker: std::marker::PhantomData,
            };
            for p in &pipe.params {
                self.bind_param(&mut ctx, p);
            }
            self.check_stmts(&mut ctx, &pipe.steps);
        }
    }

    fn check_fn(&mut self, func: &FnDecl, implement_self: Option<String>) {
        let ret_ty = self.resolve_type(&func.ret_ty);
        if contains_fn_ty(&ret_ty) {
            self.err(
                "DK-E303",
                format!(
                    "non-escaping closure type `{}` cannot be returned from function `{}`",
                    ret_ty.display(),
                    func.name
                ),
                func.ret_ty.span,
            );
        }
        let mut ctx = FnCtx {
            ret: ret_ty,
            scopes: vec![BTreeMap::new()],
            loop_depth: 0,
            defer_base_loop_depth: None,
            allow_interp_expr: None,
            in_parallel: false,
            schema_bounds: func
                .where_preds
                .iter()
                .filter(|p| p.is_has)
                .map(|p| (p.param.clone(), p.target.clone()))
                .collect(),
            _marker: std::marker::PhantomData,
        };
        if let Some(target) = implement_self {
            ctx.scopes[0].insert(
                "self".into(),
                Local {
                    ty: Ty::Region(target),
                    mode: ParamMode::Default,
                    mutable_region: true,
                    is_constant: false,
                    const_value: None,
                },
            );
        }
        for p in &func.params {
            self.bind_param(&mut ctx, p);
        }
        if let FnBody::Block(stmts) = &func.body {
            self.check_stmts(&mut ctx, stmts);
            let allows_implicit_return = matches!(ctx.ret, Ty::Void)
                || matches!(&ctx.ret, Ty::Result { ok, .. } if matches!(ok.as_ref(), Ty::Void));
            if !allows_implicit_return
                && !block_returns(stmts, self.module, &self.comptime_branches)
            {
                self.err_fix(
                    "DK-E305",
                    format!(
                        "function `{}` must return a value of type `{}`",
                        func.name,
                        ctx.ret.display()
                    ),
                    func.span,
                    format!(
                        "return a `{}` on every path of `{}`",
                        ctx.ret.display(),
                        func.name
                    ),
                    format!("return {};", default_literal(&ctx.ret)),
                );
            }
        }
    }

    fn bind_param(&mut self, ctx: &mut FnCtx<'_>, p: &dekker_front::ast::ParamDecl) {
        let ty = self.resolve_type(&p.ty);
        let mutable_region = !matches!(p.mode, ParamMode::In);
        ctx.scopes[0].insert(
            p.name.clone(),
            Local {
                ty,
                mode: p.mode,
                mutable_region,
                is_constant: false,
                const_value: None,
            },
        );
    }

    fn check_stmts(&mut self, ctx: &mut FnCtx<'_>, stmts: &[StmtId]) {
        ctx.scopes.push(BTreeMap::new());
        for &sid in stmts {
            self.check_stmt(ctx, sid);
        }
        ctx.scopes.pop();
    }

    fn check_stmt(&mut self, ctx: &mut FnCtx<'_>, sid: StmtId) {
        let span = self.module.arena.stmt_span(sid);
        match self.module.arena.stmt(sid).clone() {
            Stmt::VarDecl { ty, name, init, .. } => {
                if self.module.arena.const_stmts.contains(&sid) {
                    if let Some(ty) = ty {
                        self.check_local_const(ctx, sid, ty, name, init);
                    } else {
                        self.err(
                            "DK-E303",
                            "local constant requires a declared type".into(),
                            span,
                        );
                    }
                    return;
                }
                let declared = ty.as_ref().map(|t| self.resolve_type(t));
                let init_ty = self.check_expr_expected(ctx, init, declared.as_ref());
                let vname = self.module.arena.text.resolve(name).to_string();
                let init_span = self.module.arena.expr_span(init);
                if declared.is_none() {
                    if matches!(&init_ty, Ty::Optional(inner) if matches!(inner.as_ref(), Ty::Unknown))
                    {
                        self.err_fix(
                            "DK-E303",
                            format!("cannot initialize `{vname}` with `none`: `none` needs an optional type annotation such as `i32?`"),
                            init_span,
                            "annotate the local with an optional type",
                            format!("i32? {vname} = none;"),
                        );
                    } else if matches!(
                        &init_ty,
                        Ty::Result { ok, err }
                            if matches!(ok.as_ref(), Ty::Unknown)
                                || matches!(err.as_ref(), Ty::Unknown)
                    ) {
                        self.err_fix(
                            "DK-E303",
                            format!("cannot infer full `T ! E` type for `{vname}`: add a type annotation such as `u32 ! MyErr`"),
                            init_span,
                            "annotate the local with an explicit `T ! E` result type",
                            format!("u32 ! MyErr {vname} = ...;"),
                        );
                    }
                }
                if let Some(decl) = &declared {
                    if !self.compatible_expr(decl, &init_ty, init) {
                        self.err_fix(
                            mismatch_code(decl, &init_ty),
                            format!(
                                "cannot initialize `{vname}` of type `{}` with value of type `{}`",
                                decl.display(),
                                init_ty.display()
                            ),
                            init_span,
                            format!(
                                "change the initializer to a `{}`, or change the declared type; {}",
                                decl.display(),
                                conversion_guidance(decl)
                            ),
                            format!("{} {vname} = {};", decl.display(), default_literal(decl)),
                        );
                    }
                }
                let bind_ty = declared.unwrap_or(init_ty);
                if !matches!(bind_ty, Ty::Fn { .. }) && contains_fn_ty(&bind_ty) {
                    self.err(
                        "DK-E303",
                        format!(
                            "non-escaping closure type `{}` cannot be wrapped in `?` or `!`",
                            bind_ty.display()
                        ),
                        span,
                    );
                }
                ctx.scopes.last_mut().unwrap().insert(
                    vname,
                    Local {
                        ty: bind_ty,
                        mode: ParamMode::Default,
                        mutable_region: true,
                        is_constant: false,
                        const_value: None,
                    },
                );
            }
            Stmt::Assign { target, op, value } => {
                let lty = self.check_expr(ctx, target);
                let rty = if matches!(op, AssignOp::Assign) {
                    self.check_expr_expected(ctx, value, Some(&lty))
                } else {
                    self.check_expr(ctx, value)
                };
                if contains_fn_ty(&lty) || contains_fn_ty(&rty) {
                    self.err(
                        "DK-E303",
                        "non-escaping closure bindings cannot be reassigned (prevents inner-scope capture escape)".into(),
                        span,
                    );
                }
                self.check_writable(ctx, target, span);
                let value_span = self.module.arena.expr_span(value);
                let target_name = expr_label(self.module, target);
                if !matches!(op, AssignOp::Assign) && !lty.is_numeric() {
                    self.err_fix(
                        "DK-E303",
                        format!(
                            "compound assignment to `{target_name}` requires a numeric target, found `{}`",
                            lty.display()
                        ),
                        span,
                        "use a numeric local or column as the assignment target",
                        format!("{target_name} = {};", default_literal(&lty)),
                    );
                }
                if matches!(op, AssignOp::Assign) && !self.compatible_expr(&lty, &rty, value) {
                    self.err_fix(
                        mismatch_code(&lty, &rty),
                        format!(
                            "cannot assign `{target_name}` of type `{}` with value of type `{}`",
                            lty.display(),
                            rty.display()
                        ),
                        value_span,
                        format!(
                            "assign a `{}` to `{target_name}`, or change the declared type; {}",
                            lty.display(),
                            conversion_guidance(&lty)
                        ),
                        format!("{target_name} = {};", default_literal(&lty)),
                    );
                }
                if !matches!(op, AssignOp::Assign) {
                    if matches!(op, AssignOp::MulAssign | AssignOp::DivAssign)
                        && matches!(lty, Ty::Float { .. })
                    {
                        let lbits = match &lty {
                            Ty::Float { bits, .. } => *bits,
                            _ => 32,
                        };
                        let width_ok = match &rty {
                            Ty::Float { bits, .. } => *bits == lbits,
                            Ty::FloatLit { .. } | Ty::IntLit | Ty::Unknown => true,
                            _ => false,
                        };
                        let rhs_dimless = rty.float_unit().is_none_or(UnitDim::is_dimensionless);
                        if !width_ok {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "compound assignment to `{target_name}` has incompatible operand types `{}` and `{}`",
                                    lty.display(),
                                    rty.display()
                                ),
                                value_span,
                                "use matching numeric types for compound assignment",
                                format!("convert the value with `.ProvenTo<T>()`, `.ClampTo<T>()`, or `.TryTo<T>()` before assigning to `{target_name}`"),
                            );
                        } else if !rhs_dimless {
                            self.err(
                                "DK-E312",
                                format!(
                                    "compound `*=`/`/=` on `{target_name}` of type `{}` requires a dimensionless scalar, found `{}`",
                                    lty.display(),
                                    rty.display()
                                ),
                                value_span,
                            );
                        }
                    } else if !self.compatible_operands(&lty, &rty, target, value) {
                        self.err_fix(
                            mismatch_code(&lty, &rty),
                            format!(
                                "compound assignment to `{target_name}` has incompatible operand types `{}` and `{}`",
                                lty.display(),
                                rty.display()
                            ),
                            value_span,
                            "use matching numeric types for compound assignment",
                            format!("convert the value with `.ProvenTo<T>()`, `.ClampTo<T>()`, or `.TryTo<T>()` before assigning to `{target_name}`"),
                        );
                    }
                }
            }
            Stmt::ExprStmt(e) => {
                self.check_expr(ctx, e);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if self.module.arena.comptime_if_stmts.contains(&sid) {
                    let cond_ty = self.check_expr(ctx, cond);
                    if !matches!(cond_ty, Ty::Bool | Ty::Unknown) {
                        self.err(
                            "DK-E303",
                            format!(
                                "`comptime if` condition must be `bool`, found `{}`",
                                cond_ty.display()
                            ),
                            self.module.arena.expr_span(cond),
                        );
                    }
                    let env = self.constant_env(ctx);
                    let shadowed = self.shadowed_names(ctx);
                    let types = self.constant_type_env(ctx);
                    let selected = match evaluate_expr_scoped_typed(
                        self.module,
                        cond,
                        &env,
                        &types,
                        &shadowed,
                        None,
                    ) {
                        Ok(ConstValue::Bool(value)) => value,
                        Ok(_) => {
                            self.err(
                                "DK-E303",
                                "`comptime if` condition must evaluate to a boolean constant"
                                    .into(),
                                self.module.arena.expr_span(cond),
                            );
                            false
                        }
                        Err(error) => {
                            self.err(
                                "DK-E303",
                                format!("`comptime if` condition is not constant: {error}"),
                                self.module.arena.expr_span(cond),
                            );
                            false
                        }
                    };
                    self.comptime_branches.insert(sid, selected);
                    self.check_stmts(ctx, if selected { &then_body } else { &else_body });
                    return;
                }
                let has_wire_decode =
                    expr_contains_wire_try_decode(self.module, &self.wire_structs, cond);
                let neg_wire_decode =
                    extract_negated_wire_try_decode(self.module, &self.wire_structs, cond);
                if let Some((wire_ty, out_var)) = neg_wire_decode {
                    ctx.scopes.push(BTreeMap::new());
                    let cty = self.check_expr(ctx, cond);
                    ctx.scopes.pop();
                    if !matches!(cty, Ty::Bool | Ty::Unknown) {
                        self.err_fix(
                            "DK-E303",
                            format!("`if` condition must be `bool`, found `{}`", cty.display()),
                            self.module.arena.expr_span(cond),
                            "compare the value so the condition has type `bool`",
                            "if (value != 0) { ... }",
                        );
                    }
                    ctx.scopes.push(BTreeMap::new());
                    for &sid in &then_body {
                        self.check_stmt(ctx, sid);
                    }
                    ctx.scopes.pop();
                    let wire_local = Local {
                        ty: Ty::Struct(wire_ty),
                        mode: ParamMode::Default,
                        mutable_region: true,
                        is_constant: false,
                        const_value: None,
                    };
                    if block_returns(&then_body, self.module, &self.comptime_branches) {
                        ctx.scopes
                            .last_mut()
                            .unwrap()
                            .insert(out_var.clone(), wire_local.clone());
                    }
                    ctx.scopes.push(BTreeMap::new());
                    ctx.scopes.last_mut().unwrap().insert(out_var, wire_local);
                    for &sid in &else_body {
                        self.check_stmt(ctx, sid);
                    }
                    ctx.scopes.pop();
                } else if has_wire_decode {
                    ctx.scopes.push(BTreeMap::new());
                    let cty = self.check_expr(ctx, cond);
                    if !matches!(cty, Ty::Bool | Ty::Unknown) {
                        self.err_fix(
                            "DK-E303",
                            format!("`if` condition must be `bool`, found `{}`", cty.display()),
                            self.module.arena.expr_span(cond),
                            "compare the value so the condition has type `bool`",
                            "if (value != 0) { ... }",
                        );
                    }
                    self.bind_try_get_cursors(ctx, cond, true);
                    for &sid in &then_body {
                        self.check_stmt(ctx, sid);
                    }
                    ctx.scopes.pop();
                    ctx.scopes.push(BTreeMap::new());
                    self.bind_try_get_cursors(ctx, cond, false);
                    for &sid in &else_body {
                        self.check_stmt(ctx, sid);
                    }
                    ctx.scopes.pop();
                } else {
                    let cty = self.check_expr(ctx, cond);
                    if !matches!(cty, Ty::Bool | Ty::Unknown) {
                        self.err_fix(
                            "DK-E303",
                            format!("`if` condition must be `bool`, found `{}`", cty.display()),
                            self.module.arena.expr_span(cond),
                            "compare the value so the condition has type `bool`",
                            "if (value != 0) { ... }",
                        );
                    }
                    ctx.scopes.push(BTreeMap::new());
                    self.bind_try_get_cursors(ctx, cond, true);
                    for &sid in &then_body {
                        self.check_stmt(ctx, sid);
                    }
                    ctx.scopes.pop();
                    if let Some((region_var, out_var, true)) = extract_try_get(self.module, cond) {
                        if block_returns(&then_body, self.module, &self.comptime_branches) {
                            if let Some(local) = self.lookup(ctx, &region_var) {
                                if let Ty::Region(region) = local.ty {
                                    ctx.scopes.last_mut().unwrap().insert(
                                        out_var,
                                        Local {
                                            ty: Ty::Cursor { region },
                                            mode: ParamMode::Default,
                                            mutable_region: local.mutable_region,
                                            is_constant: false,
                                            const_value: None,
                                        },
                                    );
                                }
                            }
                        }
                    }
                    ctx.scopes.push(BTreeMap::new());
                    self.bind_try_get_cursors(ctx, cond, false);
                    for &sid in &else_body {
                        self.check_stmt(ctx, sid);
                    }
                    ctx.scopes.pop();
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                let sty = self.check_expr(ctx, scrutinee);
                let patterns: Vec<&SwitchPattern> = arms.iter().map(|a| &a.pattern).collect();
                self.check_switch_exhaustiveness_typed(&sty, &patterns, false, span);
                for arm in arms {
                    ctx.scopes.push(BTreeMap::new());
                    self.check_switch_pattern(ctx, &sty, &arm.pattern, arm.span);
                    for &s in &arm.body {
                        self.check_stmt(ctx, s);
                    }
                    ctx.scopes.pop();
                }
            }
            Stmt::While { cond, body } => {
                ctx.scopes.push(BTreeMap::new());
                let cty = self.check_expr(ctx, cond);
                if !matches!(cty, Ty::Bool | Ty::Unknown) {
                    self.err_fix(
                        "DK-E303",
                        format!(
                            "`while` condition must be `bool`, found `{}`",
                            cty.display()
                        ),
                        self.module.arena.expr_span(cond),
                        "compare the value so the condition has type `bool`",
                        "while (value != 0) { ... }",
                    );
                }
                ctx.loop_depth += 1;
                self.check_stmts(ctx, &body);
                ctx.loop_depth -= 1;
                ctx.scopes.pop();
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                ctx.loop_depth += 1;
                ctx.scopes.push(BTreeMap::new());
                if let Some(i) = init {
                    self.check_stmt(ctx, i);
                }
                if let Some(c) = cond {
                    self.check_expr(ctx, c);
                }
                if let Some(s) = step {
                    self.check_stmt(ctx, s);
                }
                self.check_stmts(ctx, &body);
                ctx.scopes.pop();
                ctx.loop_depth -= 1;
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                let sty = self.check_expr(ctx, start);
                let ety = self.check_expr(ctx, end);
                let elem_ty = self.resolve_range_for_type(&sty, start, &ety, end, span);
                ctx.loop_depth += 1;
                ctx.scopes.push(BTreeMap::new());
                let vname = self.module.arena.text.resolve(var).to_string();
                ctx.scopes.last_mut().unwrap().insert(
                    vname,
                    Local {
                        ty: elem_ty,
                        mode: ParamMode::Default,
                        mutable_region: false,
                        is_constant: false,
                        const_value: None,
                    },
                );
                self.check_stmts(ctx, &body);
                ctx.scopes.pop();
                ctx.loop_depth -= 1;
            }
            Stmt::Defer { body } => {
                let prev_defer = ctx.defer_base_loop_depth;
                ctx.defer_base_loop_depth = Some(ctx.loop_depth);
                ctx.scopes.push(BTreeMap::new());
                self.check_stmts(ctx, &body);
                ctx.scopes.pop();
                ctx.defer_base_loop_depth = prev_defer;
            }
            Stmt::Wrapping(body) | Stmt::Saturating(body) => {
                self.check_stmts(ctx, &body);
            }
            Stmt::Break | Stmt::Continue => {
                if ctx.loop_depth == 0 {
                    self.err_fix(
                        "DK-E309",
                        "`break`/`continue` used outside of a loop".into(),
                        span,
                        "move `break` or `continue` inside a loop",
                        "while (cond) { break; }",
                    );
                } else if ctx
                    .defer_base_loop_depth
                    .is_some_and(|base| ctx.loop_depth <= base)
                {
                    self.err(
                        "DK-E309",
                        "`break`/`continue` cannot escape a `defer` block".into(),
                        span,
                    );
                }
            }
            Stmt::Parallel(body) => {
                let prev_par = ctx.in_parallel;
                ctx.in_parallel = true;
                self.check_stmts(ctx, &body);
                ctx.in_parallel = prev_par;
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                let rty = self.check_expr(ctx, region_expr);
                let region = match rty {
                    Ty::Region(n) => n,
                    _ => {
                        self.err_fix(
                            "DK-E303",
                            format!("`foreach` requires a region, found `{}`", rty.display()),
                            self.module.arena.expr_span(region_expr),
                            "iterate a `region` value, not a scalar or optional",
                            "foreach (var item in region) { ... }",
                        );
                        String::new()
                    }
                };
                ctx.loop_depth += 1;
                ctx.scopes.push(BTreeMap::new());
                let vname = self.module.arena.text.resolve(var).to_string();
                let mutable_region = self.region_expr_mutable(ctx, region_expr);
                ctx.scopes.last_mut().unwrap().insert(
                    vname,
                    Local {
                        ty: Ty::Cursor {
                            region: region.clone(),
                        },
                        mode: ParamMode::Default,
                        mutable_region,
                        is_constant: false,
                        const_value: None,
                    },
                );
                self.check_stmts(ctx, &body);
                ctx.scopes.pop();
                ctx.loop_depth -= 1;
            }
            Stmt::Return(None) => {
                if ctx.defer_base_loop_depth.is_some() {
                    self.err(
                        "DK-E309",
                        "`return` cannot escape a `defer` block".into(),
                        span,
                    );
                    return;
                }
                if !matches!(ctx.ret, Ty::Void | Ty::Result { .. }) {
                    self.err_fix(
                        "DK-E303",
                        format!(
                            "`return;` is invalid in a function returning `{}`",
                            ctx.ret.display()
                        ),
                        span,
                        format!("return a value of type `{}`", ctx.ret.display()),
                        format!("return {};", default_literal(&ctx.ret)),
                    );
                }
            }
            Stmt::Return(Some(e)) => {
                let expected_ret = ctx.ret.clone();
                let ety = self.check_expr_expected(ctx, e, Some(&expected_ret));
                if contains_fn_ty(&ety) {
                    self.err(
                        "DK-E303",
                        "non-escaping closure cannot escape via `return`".into(),
                        self.module.arena.expr_span(e),
                    );
                    return;
                }
                if ctx.defer_base_loop_depth.is_some() {
                    self.err(
                        "DK-E309",
                        "`return` cannot escape a `defer` block".into(),
                        span,
                    );
                    return;
                }
                if !self.compatible_expr(&ctx.ret, &ety, e) && !self.return_ok_err_ok(ctx, e, &ety)
                {
                    self.err_fix(
                        mismatch_code(&ctx.ret, &ety),
                        format!(
                            "return type `{}` does not match function type `{}`",
                            ety.display(),
                            ctx.ret.display()
                        ),
                        self.module.arena.expr_span(e),
                        format!(
                            "return a `{}`, or change the function return type; {}",
                            ctx.ret.display(),
                            conversion_guidance(&ctx.ret)
                        ),
                        format!("return {};", default_literal(&ctx.ret)),
                    );
                }
            }
        }
    }

    fn check_local_const(
        &mut self,
        ctx: &mut FnCtx<'_>,
        sid: StmtId,
        ty: TypeRef,
        symbol: dekker_front::ast::SymId,
        init: ExprId,
    ) {
        let name = self.module.arena.text.resolve(symbol).to_string();
        let init_ty = self.check_expr(ctx, init);
        let declared = self.resolve_type(&ty);
        if !self.compatible_expr(&declared, &init_ty, init) {
            self.err_fix(
                "DK-E303",
                format!(
                    "constant `{name}` has type `{}` but declares `{}`",
                    init_ty.display(),
                    declared.display()
                ),
                self.module.arena.expr_span(init),
                conversion_guidance(&declared),
                format!(
                    "const {} {name} = {};",
                    declared.display(),
                    default_literal(&declared)
                ),
            );
        }
        let env = self.constant_env(ctx);
        let mut shadowed = self.shadowed_names(ctx);
        shadowed.insert(name.clone());
        let types = self.constant_type_env(ctx);
        let evaluated =
            evaluate_expr_scoped_typed(self.module, init, &env, &types, &shadowed, Some(&ty));
        let unwrapped_ty = unwrap_alias_type_ref(&ty, &self.type_aliases);
        let value = match evaluated {
            Ok(value) if value_fits_type(value, &unwrapped_ty) => {
                self.local_const_values.insert(sid, (value, unwrapped_ty));
                Some(value)
            }
            Ok(_) => {
                self.err(
                    "DK-E303",
                    format!(
                        "constant `{name}` value does not fit declared type `{}`",
                        ty.format_dekker()
                    ),
                    self.module.arena.expr_span(init),
                );
                None
            }
            Err(error) => {
                self.err(
                    "DK-E303",
                    format!("constant `{name}` cannot be evaluated: {error}"),
                    self.module.arena.expr_span(init),
                );
                None
            }
        };
        ctx.scopes.last_mut().unwrap().insert(
            name,
            Local {
                ty: declared,
                mode: ParamMode::Default,
                mutable_region: false,
                is_constant: true,
                const_value: value,
            },
        );
    }

    fn return_ok_err_ok(&self, ctx: &FnCtx<'_>, expr: ExprId, ety: &Ty) -> bool {
        match (&ctx.ret, self.module.arena.expr(expr), ety) {
            (Ty::Result { ok, .. }, Expr::OkVal(None), _) => matches!(ok.as_ref(), Ty::Void),
            (Ty::Result { ok, .. }, Expr::OkVal(Some(_)), Ty::Result { ok: got, .. }) => {
                self.compatible(ok, got)
            }
            (Ty::Result { err, .. }, Expr::ErrVal(_), Ty::Result { err: got, .. }) => {
                self.compatible(err, got)
            }
            (Ty::Result { ok, err }, _, Ty::Result { ok: gok, err: gerr }) => {
                self.compatible(ok, gok) && self.compatible(err, gerr)
            }
            _ => false,
        }
    }

    fn bind_try_get_cursors(&mut self, ctx: &mut FnCtx<'_>, cond: ExprId, in_then: bool) {
        if let Some((region_var, out_var, negated)) = extract_try_get(self.module, cond) {
            let bind = if in_then { !negated } else { negated };
            if bind {
                if let Some(local) = self.lookup(ctx, &region_var) {
                    if let Ty::Region(region) = local.ty {
                        ctx.scopes.last_mut().unwrap().insert(
                            out_var,
                            Local {
                                ty: Ty::Cursor { region },
                                mode: ParamMode::Default,
                                mutable_region: local.mutable_region,
                                is_constant: false,
                                const_value: None,
                            },
                        );
                    }
                }
            }
        }
    }

    fn check_expr(&mut self, ctx: &mut FnCtx<'_>, eid: ExprId) -> Ty {
        self.check_expr_expected(ctx, eid, None)
    }

    fn record_expr_type(&mut self, eid: ExprId, ty: &Ty) {
        if let Some(tr) = type_ref_from_concrete_ty(ty, eid, self.module) {
            self.expr_types.insert(eid, tr);
        }
    }

    fn check_expr_expected(
        &mut self,
        ctx: &mut FnCtx<'_>,
        eid: ExprId,
        expected: Option<&Ty>,
    ) -> Ty {
        let ty = self.check_expr_expected_inner(ctx, eid, expected);
        self.record_expr_type(eid, &ty);
        ty
    }

    fn check_numeric_unit_literal(
        &mut self,
        raw: &str,
        is_float_tok: bool,
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        let Some(parsed) = dekker_front::units::parse_unit_literal(raw) else {
            return if is_float_tok {
                Ty::FloatLit {
                    unit: UnitDim::dimensionless(),
                }
            } else {
                Ty::IntLit
            };
        };

        let Some(suffix) = parsed.unit_suffix.as_deref() else {
            if !is_float_tok && !parsed.has_decimal_or_exp {
                return Ty::IntLit;
            }
            if !parsed.is_legacy_f32 {
                if let Some(Ty::Int { unit, .. }) = expected {
                    if unit.is_dimensionless()
                        && dekker_front::units::eval_exact_uint_in_unit(&parsed, None).is_some()
                    {
                        return Ty::IntLit;
                    }
                }
            }
            return Ty::FloatLit {
                unit: UnitDim::dimensionless(),
            };
        };

        // Resolve the literal's unit dimension (either built-in SI/binary or user-declared unit).
        let lit_unit = self.resolve_unit_expr(suffix, span);
        let builtin = dekker_front::units::lookup_builtin_unit(suffix);
        let canonical_unit = match builtin {
            Some(info)
                if matches!(
                    info.family,
                    dekker_front::units::UnitFamily::Bytes | dekker_front::units::UnitFamily::Freq
                ) =>
            {
                UnitDim::base(info.base_unit)
            }
            _ => lit_unit.clone(),
        };

        if let Some(exp) = expected {
            match exp {
                Ty::Int {
                    unit: exp_unit, ..
                } => {
                    if let Some(exp_atom) = exp_unit.single_atom_name() {
                        if dekker_front::units::units_are_scalable(suffix, exp_atom) {
                            if dekker_front::units::eval_exact_uint_in_unit(&parsed, Some(exp_atom))
                                .is_some()
                            {
                                return Ty::IntUnitLit {
                                    unit: exp_unit.clone(),
                                    raw: raw.to_string(),
                                };
                            }
                            self.err_fix(
                                "DK-E312",
                                format!(
                                    "unit literal `{raw}` is not an exact integer in `{exp_atom}`"
                                ),
                                span,
                                format!(
                                    "use `f64<{exp_atom}>` for fractional values or choose a finer integer unit"
                                ),
                                format!("f64<{exp_atom}>"),
                            );
                            return Ty::Unknown;
                        }
                    }
                    if *exp_unit == lit_unit || *exp_unit == canonical_unit {
                        let target_atom = exp_unit.single_atom_name();
                        if dekker_front::units::eval_exact_uint_in_unit(&parsed, target_atom)
                            .is_some()
                        {
                            return Ty::IntUnitLit {
                                unit: exp_unit.clone(),
                                raw: raw.to_string(),
                            };
                        }
                        self.err_fix(
                            "DK-E312",
                            format!(
                                "unit literal `{raw}` is not an exact integer for `{}`",
                                exp.display()
                            ),
                            span,
                            "use a floating-point unit type or an exact integer unit literal",
                            format!("f64<{}>", exp_unit.display()),
                        );
                        return Ty::Unknown;
                    }
                    return Ty::IntUnitLit {
                        unit: canonical_unit,
                        raw: raw.to_string(),
                    };
                }
                Ty::Float { unit: exp_unit, .. } => {
                    if let Some(exp_atom) = exp_unit.single_atom_name() {
                        if dekker_front::units::units_are_scalable(suffix, exp_atom) {
                            return Ty::FloatLit {
                                unit: exp_unit.clone(),
                            };
                        }
                    }
                    if *exp_unit == canonical_unit {
                        return Ty::FloatLit {
                            unit: exp_unit.clone(),
                        };
                    }
                    return Ty::FloatLit { unit: lit_unit };
                }
                _ => {}
            }
        }

        // Unannotated or non-numeric context (`var t = 1.5ns;`, `var f = 2.4GHz;`, `Arena.Scratch(16KB)`).
        if parsed.is_legacy_f32 || (parsed.is_angle_unit && is_float_tok) {
            return Ty::FloatLit { unit: lit_unit };
        }
        if dekker_front::units::eval_exact_uint_in_unit(&parsed, None).is_some() {
            Ty::IntUnitLit {
                unit: canonical_unit,
                raw: raw.to_string(),
            }
        } else {
            // Non-exact fractional unit literal without an integer target infers `f64<unit>`.
            Ty::Float {
                bits: 64,
                unit: lit_unit,
            }
        }
    }

    fn check_expr_expected_inner(
        &mut self,
        ctx: &mut FnCtx<'_>,
        eid: ExprId,
        expected: Option<&Ty>,
    ) -> Ty {
        let span = self.module.arena.expr_span(eid);
        match self.module.arena.expr(eid).clone() {
            Expr::IntLit(raw) => self.check_numeric_unit_literal(&raw, false, expected, span),
            Expr::FloatLit(raw) => self.check_numeric_unit_literal(&raw, true, expected, span),
            Expr::StrLit(_) => Ty::Str,
            Expr::InterpStr(parts) => {
                let allowed = ctx.allow_interp_expr == Some(eid);
                let prev = ctx.allow_interp_expr.take();
                let mut has_runtime_expr = false;
                for part in parts {
                    if let InterpPart::Expr(expr_id) = part {
                        has_runtime_expr = true;
                        let ety = self.check_expr(ctx, expr_id);
                        if !is_printable_ty(&ety) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "interpolated expression expects `str`, `bool`, integer, or float, found `{}`",
                                    ety.display()
                                ),
                                self.module.arena.expr_span(expr_id),
                            );
                        }
                    }
                }
                ctx.allow_interp_expr = prev;
                if has_runtime_expr && !allowed {
                    self.err_fix(
                        "DK-E303",
                        "interpolated string `$\"...\"` with runtime values requires `Print($\"...\")`, `arena.Append($\"...\")`, or `arena.Format($\"...\")` (zero hidden heap allocation)".into(),
                        span,
                        "pass `$\"...\"` to `Print(...)` or format it into a lexical `Arena.Scratch`",
                        "scratch.Format($\"...\")",
                    );
                }
                Ty::Str
            }
            Expr::CharLit(_, _) => Ty::int(false, 8),
            Expr::BoolLit(_) => Ty::Bool,
            Expr::NoneLit => {
                if let Some(Ty::Optional(inner)) = expected {
                    Ty::Optional(inner.clone())
                } else {
                    Ty::Optional(Box::new(Ty::Unknown))
                }
            }
            Expr::GenericInst { name, .. } => {
                let gname = self.module.arena.text.resolve(name).to_string();
                self.err(
                    "DK-E301",
                    format!("unresolved generic instantiation `{gname}`"),
                    span,
                );
                Ty::Unknown
            }
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(sym).to_string();
                if let Some(local) = self.lookup(ctx, &name) {
                    return local.ty;
                }
                if let Some(ty) = self.const_types.get(&name) {
                    return ty.clone();
                }
                if name == "Text" {
                    return Ty::Text;
                }
                if name == "Arena" {
                    return Ty::Arena;
                }
                if name == "SliceRange" {
                    return Ty::Unknown;
                }
                if self.functions.contains_key(&name) || self.pipelines.contains_key(&name) {
                    return Ty::Unknown;
                }
                if matches!(
                    name.as_str(),
                    "Print"
                        | "PrintStr"
                        | "PrintU64"
                        | "PrintI64"
                        | "PrintF32"
                        | "Assert"
                        | "StrLen"
                        | "StrByteAt"
                        | "StrEq"
                        | "CliArgCount"
                        | "CliArgAt"
                        | "FsReadFile"
                        | "FsWriteFile"
                        | "FsWriteArena"
                ) {
                    return Ty::Unknown;
                }
                if matches!(
                    name.as_str(),
                    "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64"
                ) {
                    return Ty::Unknown;
                }
                if let Some(suggest) = self.similar_name(ctx, &name) {
                    self.err_fix(
                        "DK-E302",
                        format!("unknown name `{name}`; did you mean `{suggest}`?"),
                        span,
                        format!(
                            "`{name}` is not in scope; `{suggest}` is the closest declared name"
                        ),
                        suggest,
                    );
                } else {
                    self.err_fix(
                        "DK-E302",
                        format!("unknown name `{name}`"),
                        span,
                        "declare the name before use, or check the spelling",
                        format!("u64 {name} = 0;"),
                    );
                }
                Ty::Unknown
            }
            Expr::Field { base, field } => {
                let fname = self.module.arena.text.resolve(field).to_string();
                if let Expr::Ident(sym) = self.module.arena.expr(base) {
                    let bname = self.module.arena.text.resolve(*sym);
                    if self.enums.contains(bname) {
                        return Ty::Enum(bname.to_string());
                    }
                    if fname == "MaxValue" {
                        return Ty::IntLit;
                    }
                    if bname == "Text" || bname == "Arena" || bname == "SliceRange" {
                        return Ty::Unknown;
                    }
                    if self.structs.contains_key(bname) && fname == "WireSize" {
                        if !self.wire_structs.contains(bname) {
                            self.err(
                                "DK-E314",
                                format!(
                                    "`{bname}.WireSize` is only available on `wire struct` types"
                                ),
                                span,
                            );
                        }
                        return Ty::int(false, 32);
                    }
                }
                let bty = self.check_expr(ctx, base);
                match &bty {
                    Ty::Cursor { region } => {
                        if fname == "Tag" {
                            return Ty::Enum(format!("{region}Tag"));
                        }
                        if fname == "Slot" {
                            return Ty::int(false, 32);
                        }
                        if let Some(col) = self.column_ty(ctx, region, &fname) {
                            return col;
                        }
                        self.err_fix(
                            "DK-E308",
                            format!("region `{region}` has no column `{fname}`"),
                            span,
                            format!("use a column declared on `{region}`"),
                            format!("replace `{fname}` with a column that exists on `{region}`"),
                        );
                        Ty::Unknown
                    }
                    Ty::Struct(s) => {
                        if let Some(fields) = self.structs.get(s) {
                            if let Some(t) = fields.get(&fname) {
                                return t.clone();
                            }
                        }
                        self.err(
                            "DK-E308",
                            format!("struct `{s}` has no field `{fname}`"),
                            span,
                        );
                        Ty::Unknown
                    }
                    Ty::Region(_) if fname == "LiveCount" => Ty::int(false, 32),
                    Ty::Text if fname == "Count" => Ty::int(false, 32),
                    Ty::Arena if fname == "UsedBytes" || fname == "CapacityBytes" => {
                        Ty::int(false, 32)
                    }
                    Ty::Id { .. } | Ty::Int { .. } | Ty::IntLit | Ty::IntUnitLit { .. }
                        if fname == "Slot" =>
                    {
                        Ty::int(false, 32)
                    }
                    Ty::IntLit | Ty::FloatLit { .. }
                        if dekker_front::units::lookup_builtin_unit(&fname).is_some() =>
                    {
                        self.err_fix(
                            "DK-E312",
                            format!(
                                "dot-suffix unit syntax `.{fname}` has been replaced by direct unit suffixes"
                            ),
                            span,
                            format!("attach `{fname}` directly to the numeric literal without a dot"),
                            format!("16{fname}"),
                        );
                        Ty::Unknown
                    }
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        // Allow method names to be typed later at the call site.
                        let _ = other;
                        Ty::Unknown
                    }
                }
            }
            Expr::NumericConversion {
                receiver,
                method,
                target,
            } => {
                let source_ty = self.check_expr(ctx, receiver);
                let method_name = self.module.arena.text.resolve(method).to_string();
                let target_name = self.module.arena.text.resolve(target).to_string();
                let target_ty = self.resolve_named_type(&TypeRef {
                    name: target_name.clone(),
                    unit: None,
                    optional: false,
                    refinement: None,
                    error_ty: None,
                    span,
                });
                if !Self::is_numeric_conversion_type(&source_ty) {
                    self.err(
                        "DK-E303",
                        format!(
                            "`{method_name}` requires an integer, float, enum, or `TextId` receiver, found `{}`",
                            source_ty.display()
                        ),
                        span,
                    );
                    Ty::Unknown
                } else if !Self::is_numeric_conversion_target_type(&target_ty) {
                    self.err(
                        "DK-E303",
                        format!("`{target_name}` is not a numeric conversion target"),
                        span,
                    );
                    Ty::Unknown
                } else {
                    match method_name.as_str() {
                        "ClampTo" | "ProvenTo" => target_ty,
                        "TryTo" => Ty::Optional(Box::new(target_ty)),
                        _ => {
                            self.err(
                                "DK-E303",
                                format!("unknown numeric conversion `{method_name}`"),
                                span,
                            );
                            Ty::Unknown
                        }
                    }
                }
            }
            Expr::BitIndex { base, bit } => {
                self.check_expr(ctx, base);
                self.check_expr(ctx, bit);
                Ty::Bool
            }
            Expr::BitSlice { base, hi, lo } => {
                self.check_expr(ctx, base);
                self.check_expr(ctx, hi);
                self.check_expr(ctx, lo);
                Ty::int(false, 32)
            }
            Expr::Grouped(inner) => self.check_expr_expected(ctx, inner, expected),
            Expr::Unary { op, rhs } => {
                let t = self.check_expr(ctx, rhs);
                match op {
                    UnaryOp::Not => {
                        if !matches!(t, Ty::Bool | Ty::Unknown) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "logical negation requires `bool`, found `{}`",
                                    t.display()
                                ),
                                span,
                            );
                        }
                        Ty::Bool
                    }
                    UnaryOp::Neg => {
                        if !is_arithmetic_numeric(&t) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "numeric negation requires a numeric value, found `{}`",
                                    t.display()
                                ),
                                span,
                            );
                        }
                        t
                    }
                }
            }
            Expr::Binary { op, lhs, rhs } => {
                if matches!(op, BinaryOp::Coalesce) {
                    let lhs_expected = expected.map(|t| match t {
                        Ty::Optional(_) => t.clone(),
                        other => Ty::Optional(Box::new(other.clone())),
                    });
                    let lt = self.check_expr_expected(ctx, lhs, lhs_expected.as_ref());
                    let rhs_expected = match &lt {
                        Ty::Optional(inner) if !matches!(inner.as_ref(), Ty::Unknown) => {
                            Some(inner.as_ref())
                        }
                        _ => expected,
                    };
                    let rt = self.check_expr_expected(ctx, rhs, rhs_expected);
                    return if let Ty::Optional(inner) = lt {
                        if matches!(inner.as_ref(), Ty::Unknown) {
                            rt
                        } else {
                            if !self.compatible_expr(&inner, &rt, rhs)
                                && !matches!(rt, Ty::Optional(_))
                            {
                                self.err(
                                    mismatch_code(&inner, &rt),
                                    format!(
                                        "`??` fallback type `{}` does not match `{}`",
                                        rt.display(),
                                        inner.display()
                                    ),
                                    span,
                                );
                            }
                            *inner
                        }
                    } else if matches!(lt, Ty::Unknown) {
                        rt
                    } else {
                        self.err(
                            "DK-E303",
                            format!(
                                "`??` requires an optional left-hand side, found `{}`",
                                lt.display()
                            ),
                            span,
                        );
                        lt
                    };
                }
                let lt = self.check_expr(ctx, lhs);
                let rt = self.check_expr(ctx, rhs);
                match op {
                    BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge => {
                        if !self.compatible_operands(&lt, &rt, lhs, rhs) {
                            self.err_fix(
                                mismatch_code(&lt, &rt),
                                format!(
                                    "comparison operands have incompatible types `{}` and `{}`",
                                    lt.display(),
                                    rt.display()
                                ),
                                span,
                                "compare values with matching types; use an explicit numeric conversion when appropriate",
                                "convert one operand with `.ProvenTo<T>()`, `.ClampTo<T>()`, or `.TryTo<T>()`",
                            );
                        } else {
                            if matches!(&lt, Ty::Int { .. } | Ty::Float { .. })
                                && matches!(&rt, Ty::IntUnitLit { .. } | Ty::FloatLit { .. })
                            {
                                self.record_expr_type(rhs, &lt);
                            } else if matches!(&rt, Ty::Int { .. } | Ty::Float { .. })
                                && matches!(&lt, Ty::IntUnitLit { .. } | Ty::FloatLit { .. })
                            {
                                self.record_expr_type(lhs, &rt);
                            }
                        }
                        Ty::Bool
                    }
                    BinaryOp::And | BinaryOp::Or => {
                        if !matches!(lt, Ty::Bool | Ty::Unknown)
                            || !matches!(rt, Ty::Bool | Ty::Unknown)
                        {
                            self.err(
                                "DK-E303",
                                format!(
                                    "logical operands must be `bool`, found `{}` and `{}`",
                                    lt.display(),
                                    rt.display()
                                ),
                                span,
                            );
                        }
                        Ty::Bool
                    }
                    BinaryOp::Coalesce => unreachable!(),
                    _ => {
                        let bitwise = matches!(
                            op,
                            BinaryOp::BitAnd
                                | BinaryOp::BitOr
                                | BinaryOp::BitXor
                                | BinaryOp::Shl
                                | BinaryOp::Shr
                        );
                        let valid_operands = if bitwise {
                            is_integer_operand(&lt) && is_integer_operand(&rt)
                        } else {
                            is_arithmetic_numeric(&lt) && is_arithmetic_numeric(&rt)
                        };
                        if !valid_operands {
                            self.err(
                                "DK-E303",
                                format!(
                                    "operator requires {} operands, found `{}` and `{}`",
                                    if bitwise { "integer" } else { "numeric" },
                                    lt.display(),
                                    rt.display()
                                ),
                                span,
                            );
                        } else if matches!(op, BinaryOp::Mul | BinaryOp::Div)
                            && (matches!(lt, Ty::Float { .. } | Ty::FloatLit { .. })
                                || matches!(rt, Ty::Float { .. } | Ty::FloatLit { .. }))
                        {
                            let bits_opt = match (&lt, &rt) {
                                (Ty::Float { bits: a, .. }, Ty::Float { bits: b, .. }) => {
                                    if a != b {
                                        self.err_fix(
                                            "DK-E303",
                                            format!(
                                                "numeric operands have incompatible types `{}` and `{}`",
                                                lt.display(),
                                                rt.display()
                                            ),
                                            span,
                                            "use operands with matching numeric types",
                                            "convert one operand with `.ProvenTo<T>()`, `.ClampTo<T>()`, or `.TryTo<T>()`",
                                        );
                                    }
                                    Some(*a)
                                }
                                (
                                    Ty::Float { bits, .. },
                                    Ty::FloatLit { .. } | Ty::IntLit | Ty::Unknown,
                                )
                                | (
                                    Ty::FloatLit { .. } | Ty::IntLit | Ty::Unknown,
                                    Ty::Float { bits, .. },
                                ) => Some(*bits),
                                (
                                    Ty::FloatLit { .. },
                                    Ty::FloatLit { .. } | Ty::IntLit | Ty::Unknown,
                                )
                                | (Ty::IntLit | Ty::Unknown, Ty::FloatLit { .. }) => None,
                                _ => {
                                    self.err_fix(
                                        "DK-E303",
                                        format!(
                                            "numeric operands have incompatible types `{}` and `{}`",
                                            lt.display(),
                                            rt.display()
                                        ),
                                        span,
                                        "use operands with matching numeric types",
                                        "convert one operand with `.ProvenTo<T>()`, `.ClampTo<T>()`, or `.TryTo<T>()`",
                                    );
                                    None
                                }
                            };
                            let lu = lt
                                .float_unit()
                                .cloned()
                                .unwrap_or_else(UnitDim::dimensionless);
                            let ru = rt
                                .float_unit()
                                .cloned()
                                .unwrap_or_else(UnitDim::dimensionless);
                            let res_unit = if matches!(op, BinaryOp::Mul) {
                                lu.mul(&ru)
                            } else {
                                lu.div(&ru)
                            };
                            let unit = match res_unit {
                                Some(u) => u,
                                None => {
                                    self.err(
                                        "DK-E312",
                                        format!(
                                            "physical unit exponent overflow combining `{}` and `{}`",
                                            lt.display(),
                                            rt.display()
                                        ),
                                        span,
                                    );
                                    UnitDim::dimensionless()
                                }
                            };
                            return match bits_opt {
                                Some(bits) => Ty::Float { bits, unit },
                                None => Ty::FloatLit { unit },
                            };
                        } else if matches!(op, BinaryOp::Mul | BinaryOp::Div)
                            && (lt.numeric_unit().is_some_and(|u| !u.is_dimensionless())
                                || rt.numeric_unit().is_some_and(|u| !u.is_dimensionless()))
                            && !matches!(lt, Ty::Float { .. } | Ty::FloatLit { .. })
                            && !matches!(rt, Ty::Float { .. } | Ty::FloatLit { .. })
                        {
                            let int_shape = match (&lt, &rt) {
                                (
                                    Ty::Int { signed: sa, bits: ba, .. },
                                    Ty::Int { signed: sb, bits: bb, .. },
                                ) => {
                                    if sa != sb || ba != bb {
                                        self.err_fix(
                                            "DK-E303",
                                            format!(
                                                "numeric operands have incompatible types `{}` and `{}`",
                                                lt.display(),
                                                rt.display()
                                            ),
                                            span,
                                            "use operands with matching numeric types",
                                            "convert one operand with `.ProvenTo<T>()`, `.ClampTo<T>()`, or `.TryTo<T>()`",
                                        );
                                    }
                                    Some((*sa, *ba))
                                }
                                (
                                    Ty::Int { signed, bits, .. },
                                    Ty::IntLit | Ty::IntUnitLit { .. } | Ty::Unknown,
                                )
                                | (
                                    Ty::IntLit | Ty::IntUnitLit { .. } | Ty::Unknown,
                                    Ty::Int { signed, bits, .. },
                                ) => Some((*signed, *bits)),
                                _ => None,
                            };
                            let lu = lt
                                .numeric_unit()
                                .cloned()
                                .unwrap_or_else(UnitDim::dimensionless);
                            let ru = rt
                                .numeric_unit()
                                .cloned()
                                .unwrap_or_else(UnitDim::dimensionless);
                            let res_unit = if matches!(op, BinaryOp::Mul) {
                                lu.mul(&ru)
                            } else {
                                lu.div(&ru)
                            };
                            let unit = match res_unit {
                                Some(u) => u,
                                None => {
                                    self.err(
                                        "DK-E312",
                                        format!(
                                            "physical unit exponent overflow combining `{}` and `{}`",
                                            lt.display(),
                                            rt.display()
                                        ),
                                        span,
                                    );
                                    UnitDim::dimensionless()
                                }
                            };
                            return match int_shape {
                                Some((signed, bits)) => Ty::Int { signed, bits, unit },
                                None => {
                                    if unit.is_dimensionless() {
                                        Ty::IntLit
                                    } else {
                                        Ty::IntUnitLit {
                                            unit,
                                            raw: String::new(),
                                        }
                                    }
                                }
                            };
                        } else if !self.compatible_operands(&lt, &rt, lhs, rhs) {
                            self.err_fix(
                                mismatch_code(&lt, &rt),
                                format!(
                                    "numeric operands have incompatible types `{}` and `{}`",
                                    lt.display(),
                                    rt.display()
                                ),
                                span,
                                "use operands with matching numeric types",
                                "convert one operand with `.ProvenTo<T>()`, `.ClampTo<T>()`, or `.TryTo<T>()`",
                            );
                        } else {
                            if matches!(&lt, Ty::Int { .. } | Ty::Float { .. })
                                && matches!(&rt, Ty::IntUnitLit { .. } | Ty::FloatLit { .. })
                            {
                                self.record_expr_type(rhs, &lt);
                            } else if matches!(&rt, Ty::Int { .. } | Ty::Float { .. })
                                && matches!(&lt, Ty::IntUnitLit { .. } | Ty::FloatLit { .. })
                            {
                                self.record_expr_type(lhs, &rt);
                            }
                        }
                        if let Ty::Float { .. } = lt {
                            lt
                        } else if let Ty::Float { .. } = rt {
                            rt
                        } else if let Ty::FloatLit { .. } = lt {
                            rt
                        } else if let Ty::FloatLit { .. } = rt {
                            lt
                        } else if let Ty::Int { .. } = lt {
                            lt
                        } else if let Ty::Int { .. } = rt {
                            rt
                        } else {
                            Ty::IntLit
                        }
                    }
                }
            }
            Expr::Call { callee, args } => self.check_call(ctx, callee, &args, span),
            Expr::StructLit {
                ty_name, fields, ..
            } => self.check_struct_lit(ctx, eid, ty_name, &fields, expected, span),
            Expr::Switch { scrutinee, arms } => {
                self.check_switch_expr(ctx, scrutinee, &arms, expected, span)
            }
            Expr::Try(inner) => {
                if ctx.defer_base_loop_depth.is_some() {
                    self.err(
                        "DK-E309",
                        "`?` error propagation cannot escape a `defer` block".into(),
                        span,
                    );
                }
                let t = self.check_expr(ctx, inner);
                match t {
                    Ty::Result { ok, .. } => *ok,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.err(
                            "DK-E303",
                            format!("`?` requires a `T ! E` value, found `{}`", other.display()),
                            span,
                        );
                        Ty::Unknown
                    }
                }
            }
            Expr::OutVar(sym) => {
                let name = self.module.arena.text.resolve(sym).to_string();
                // Bound by the enclosing TryGet if/pattern; type is filled when the
                // cursor is used. Accept as unknown here.
                let _ = name;
                Ty::Unknown
            }
            Expr::IsPattern {
                scrutinee,
                kind,
                binding,
            } => {
                let sty = self.check_expr(ctx, scrutinee);
                if matches!(kind, PatternKind::Some)
                    && !matches!(sty, Ty::Optional(_) | Ty::Unknown)
                {
                    self.err(
                        "DK-E303",
                        format!("`is some` requires an optional, found `{}`", sty.display()),
                        span,
                    );
                }
                if let Some(b) = binding {
                    let bname = self.module.arena.text.resolve(b).to_string();
                    let bty = match (kind, sty) {
                        (PatternKind::Ok, Ty::Result { ok, .. }) => *ok,
                        (PatternKind::Err, Ty::Result { err, .. }) => *err,
                        (PatternKind::Some, Ty::Optional(inner)) => *inner,
                        (_, other) => other,
                    };
                    ctx.scopes.last_mut().unwrap().insert(
                        bname,
                        Local {
                            ty: bty,
                            mode: ParamMode::Default,
                            mutable_region: true,
                            is_constant: false,
                            const_value: None,
                        },
                    );
                }
                Ty::Bool
            }
            Expr::Query { source, stages } => {
                let sty = self.check_expr(ctx, source);
                let region = match sty {
                    Ty::Region(n) => n,
                    _ => String::new(),
                };
                let mut last = Ty::Unknown;
                for stage in stages {
                    ctx.scopes.push(BTreeMap::new());
                    let pname = self
                        .module
                        .arena
                        .text
                        .resolve(stage.lambda_param)
                        .to_string();
                    ctx.scopes.last_mut().unwrap().insert(
                        pname,
                        Local {
                            ty: Ty::Cursor {
                                region: region.clone(),
                            },
                            mode: ParamMode::Default,
                            mutable_region: false,
                            is_constant: false,
                            const_value: None,
                        },
                    );
                    last = self.check_expr(ctx, stage.lambda_body);
                    ctx.scopes.pop();
                }
                match last {
                    Ty::Unknown => Ty::Optional(Box::new(Ty::IntLit)),
                    other => Ty::Optional(Box::new(other)),
                }
            }
            Expr::Lambda { params, body } => {
                self.check_lambda_expr(ctx, &params, &body, expected, span)
            }
            Expr::OkVal(inner) => {
                let target_res = match expected {
                    Some(Ty::Result { ok, err }) => {
                        Some((ok.as_ref().clone(), err.as_ref().clone()))
                    }
                    None => match &ctx.ret {
                        Ty::Result { ok, err } => Some((ok.as_ref().clone(), err.as_ref().clone())),
                        _ => None,
                    },
                    _ => None,
                };
                let ok = match inner {
                    Some(e) => self.check_expr_expected(
                        ctx,
                        e,
                        target_res.as_ref().map(|(ok_ty, _)| ok_ty),
                    ),
                    None => Ty::Void,
                };
                let resolved_ok = match (&target_res, &ok) {
                    (Some((expected_ok, _)), Ty::IntLit)
                        if matches!(expected_ok, Ty::Int { .. }) =>
                    {
                        if let Some(e) = inner {
                            if self.compatible_expr(expected_ok, &ok, e) {
                                expected_ok.clone()
                            } else {
                                ok
                            }
                        } else {
                            ok
                        }
                    }
                    _ => ok,
                };
                let err = target_res.map(|(_, err_ty)| err_ty).unwrap_or(Ty::Unknown);
                Ty::Result {
                    ok: Box::new(resolved_ok),
                    err: Box::new(err),
                }
            }
            Expr::ErrVal(inner) => {
                let target_res = match expected {
                    Some(Ty::Result { ok, err }) => {
                        Some((ok.as_ref().clone(), err.as_ref().clone()))
                    }
                    None => match &ctx.ret {
                        Ty::Result { ok, err } => Some((ok.as_ref().clone(), err.as_ref().clone())),
                        _ => None,
                    },
                    _ => None,
                };
                let err = self.check_expr_expected(
                    ctx,
                    inner,
                    target_res.as_ref().map(|(_, err_ty)| err_ty),
                );
                let ok = target_res.map(|(ok_ty, _)| ok_ty).unwrap_or(Ty::Unknown);
                Ty::Result {
                    ok: Box::new(ok),
                    err: Box::new(err),
                }
            }
        }
    }

    fn check_lambda_expr(
        &mut self,
        ctx: &mut FnCtx<'_>,
        params: &[LambdaParam],
        body: &LambdaBody,
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        let (exp_params, exp_ret) = match expected {
            Some(Ty::Fn { params, ret }) => (Some(params.as_slice()), Some(ret.as_ref())),
            _ => (None, None),
        };
        if let Some(ep) = exp_params {
            if ep.len() != params.len() {
                self.err(
                    "DK-E304",
                    format!(
                        "closure expects {} parameter(s), found {}",
                        ep.len(),
                        params.len()
                    ),
                    span,
                );
            }
        }

        if ctx.in_parallel {
            self.err(
                "DK-E501",
                "non-escaping closures cannot be created inside `parallel` blocks".into(),
                span,
            );
        }
        let mut resolved_params = Vec::with_capacity(params.len());
        let mut seen_params = BTreeSet::new();
        ctx.scopes.push(BTreeMap::new());
        for (i, lp) in params.iter().enumerate() {
            let pname = self.module.arena.text.resolve(lp.name).to_string();
            if pname != "_" && !seen_params.insert(pname.clone()) {
                self.err(
                    "DK-E211",
                    format!("duplicate closure parameter `{pname}`"),
                    lp.span,
                );
            }
            let pty = match (&lp.ty, exp_params.and_then(|ep| ep.get(i))) {
                (Some(ann), Some(exp)) => {
                    let ann_ty = self.resolve_type(ann);
                    if !self.compatible(exp, &ann_ty) {
                        self.err(
                            mismatch_code(exp, &ann_ty),
                            format!(
                                "closure parameter `{pname}` declares `{}` but expected `{}`",
                                ann_ty.display(),
                                exp.display()
                            ),
                            lp.span,
                        );
                    }
                    ann_ty
                }
                (Some(ann), None) => self.resolve_type(ann),
                (None, Some(exp)) => exp.clone(),
                (None, None) => {
                    self.err(
                        "DK-E303",
                        format!(
                            "closure parameter `{pname}` requires a type annotation when no `fn(...)` target type is known"
                        ),
                        lp.span,
                    );
                    Ty::Unknown
                }
            };
            if pname != "_" {
                ctx.scopes.last_mut().unwrap().insert(
                    pname,
                    Local {
                        ty: pty.clone(),
                        mode: ParamMode::Default,
                        mutable_region: true,
                        is_constant: false,
                        const_value: None,
                    },
                );
            }
            resolved_params.push(pty);
        }

        let prev_ret = ctx.ret.clone();
        let prev_loop = ctx.loop_depth;
        let prev_defer = ctx.defer_base_loop_depth;
        ctx.loop_depth = 0;
        ctx.defer_base_loop_depth = None;

        let ret_ty = match body {
            LambdaBody::Expr(expr_id) => {
                let bty = self.check_expr_expected(ctx, *expr_id, exp_ret);
                if contains_fn_ty(&bty) {
                    self.err(
                        "DK-E303",
                        "non-escaping closure cannot return another closure".into(),
                        self.module.arena.expr_span(*expr_id),
                    );
                }
                if let Some(er) = exp_ret {
                    if !self.compatible_expr(er, &bty, *expr_id) {
                        self.err(
                            mismatch_code(er, &bty),
                            format!(
                                "closure body has type `{}`, expected `{}`",
                                bty.display(),
                                er.display()
                            ),
                            self.module.arena.expr_span(*expr_id),
                        );
                    }
                    er.clone()
                } else if matches!(bty, Ty::IntLit) {
                    let is_neg =
                        integer_literal_value(self.module, *expr_id).is_some_and(|v| v < 0);
                    Ty::int(is_neg, 64)
                } else {
                    bty
                }
            }
            LambdaBody::Block(stmts) => {
                let target_ret = exp_ret.cloned().unwrap_or(Ty::Unknown);
                ctx.ret = target_ret.clone();
                let mut inferred_ret = exp_ret.cloned();
                for &sid in stmts {
                    self.check_stmt(ctx, sid);
                    if inferred_ret.is_none() {
                        if let Stmt::Return(Some(e)) = self.module.arena.stmt(sid) {
                            let rty = self.check_expr(ctx, *e);
                            if !matches!(rty, Ty::Unknown) {
                                inferred_ret = Some(rty);
                            }
                        }
                    }
                }
                let final_ret = inferred_ret.unwrap_or(Ty::Void);
                if !matches!(final_ret, Ty::Void | Ty::Unknown)
                    && !block_returns(stmts, self.module, &self.comptime_branches)
                {
                    self.err(
                        "DK-E305",
                        format!(
                            "closure block must return a value of type `{}` on every path",
                            final_ret.display()
                        ),
                        span,
                    );
                }
                final_ret
            }
        };

        ctx.ret = prev_ret;
        ctx.loop_depth = prev_loop;
        ctx.defer_base_loop_depth = prev_defer;
        ctx.scopes.pop();

        Ty::Fn {
            params: resolved_params,
            ret: Box::new(ret_ty),
        }
    }

    fn check_struct_lit(
        &mut self,
        ctx: &mut FnCtx<'_>,
        eid: ExprId,
        ty_name: Option<dekker_front::ast::SymId>,
        fields: &[(dekker_front::ast::SymId, ExprId)],
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        let name = match ty_name {
            Some(sym) => {
                let raw = self.module.arena.text.resolve(sym);
                self.type_aliases
                    .get(raw)
                    .map_or_else(|| raw.to_string(), |a| a.base_ty.name.clone())
            }
            None => match expected {
                Some(Ty::Struct(sname)) => sname.clone(),
                Some(Ty::Optional(inner)) => match inner.as_ref() {
                    Ty::Struct(sname) => sname.clone(),
                    _ => {
                        self.err(
                            "DK-E303",
                            "anonymous struct literal `{ ... }` requires an expected struct type"
                                .into(),
                            span,
                        );
                        for &(_, val) in fields {
                            self.check_expr(ctx, val);
                        }
                        return Ty::Unknown;
                    }
                },
                _ => {
                    self.err(
                        "DK-E303",
                        "anonymous struct literal `{ ... }` requires an expected struct type"
                            .into(),
                        span,
                    );
                    for &(_, val) in fields {
                        self.check_expr(ctx, val);
                    }
                    return Ty::Unknown;
                }
            },
        };
        if let Some(decl) = self.structs.get(&name).cloned() {
            self.resolved_struct_lits.insert(eid, name.clone());
            for &(fsym, val) in fields {
                let fname = self.module.arena.text.resolve(fsym).to_string();
                let expected_field = decl.get(&fname);
                let vty = self.check_expr_expected(ctx, val, expected_field);
                if let Some(fty) = expected_field {
                    if !self.compatible_expr(fty, &vty, val) {
                        self.err_fix(
                            mismatch_code(fty, &vty),
                            format!(
                                "field `{fname}` of `{name}` expects `{}`, found `{}`",
                                fty.display(),
                                vty.display()
                            ),
                            self.module.arena.expr_span(val),
                            format!(
                                "initialize `{fname}` with a `{}`; {}",
                                fty.display(),
                                conversion_guidance(fty)
                            ),
                            format!("{fname} = {}", default_literal(fty)),
                        );
                    }
                } else {
                    self.err(
                        "DK-E308",
                        format!("struct `{name}` has no field `{fname}`"),
                        span,
                    );
                }
            }
            Ty::Struct(name)
        } else {
            self.err("DK-E301", format!("unknown struct `{name}`"), span);
            for &(_, val) in fields {
                self.check_expr(ctx, val);
            }
            Ty::Unknown
        }
    }

    fn check_switch_pattern(
        &mut self,
        ctx: &mut FnCtx<'_>,
        sty: &Ty,
        pattern: &SwitchPattern,
        span: Span,
    ) {
        match pattern {
            SwitchPattern::Default => {}
            SwitchPattern::None => {
                if !matches!(sty, Ty::Optional(_) | Ty::Unknown) {
                    self.err(
                        "DK-E303",
                        format!(
                            "`case none` requires an optional scrutinee, found `{}`",
                            sty.display()
                        ),
                        span,
                    );
                }
            }
            SwitchPattern::Some(binding) => {
                let inner_ty = match sty {
                    Ty::Optional(inner) => inner.as_ref().clone(),
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.err(
                            "DK-E303",
                            format!(
                                "`case some` requires an optional scrutinee, found `{}`",
                                other.display()
                            ),
                            span,
                        );
                        Ty::Unknown
                    }
                };
                if let Some(sym) = binding {
                    let bname = self.module.arena.text.resolve(*sym).to_string();
                    ctx.scopes.last_mut().unwrap().insert(
                        bname,
                        Local {
                            ty: inner_ty,
                            mode: ParamMode::Default,
                            mutable_region: true,
                            is_constant: false,
                            const_value: None,
                        },
                    );
                }
            }
            SwitchPattern::Ok(binding) => {
                let ok_ty = match sty {
                    Ty::Result { ok, .. } => ok.as_ref().clone(),
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.err(
                            "DK-E303",
                            format!(
                                "`case ok` requires a `T ! E` scrutinee, found `{}`",
                                other.display()
                            ),
                            span,
                        );
                        Ty::Unknown
                    }
                };
                if let Some(sym) = binding {
                    if matches!(ok_ty, Ty::Void) {
                        self.err(
                            "DK-E303",
                            "cannot bind a value in `case ok var ...` when ok type is `void`"
                                .into(),
                            span,
                        );
                    }
                    let bname = self.module.arena.text.resolve(*sym).to_string();
                    ctx.scopes.last_mut().unwrap().insert(
                        bname,
                        Local {
                            ty: ok_ty,
                            mode: ParamMode::Default,
                            mutable_region: true,
                            is_constant: false,
                            const_value: None,
                        },
                    );
                }
            }
            SwitchPattern::Err(binding) => {
                let err_ty = match sty {
                    Ty::Result { err, .. } => err.as_ref().clone(),
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.err(
                            "DK-E303",
                            format!(
                                "`case err` requires a `T ! E` scrutinee, found `{}`",
                                other.display()
                            ),
                            span,
                        );
                        Ty::Unknown
                    }
                };
                if let Some(sym) = binding {
                    let bname = self.module.arena.text.resolve(*sym).to_string();
                    ctx.scopes.last_mut().unwrap().insert(
                        bname,
                        Local {
                            ty: err_ty,
                            mode: ParamMode::Default,
                            mutable_region: true,
                            is_constant: false,
                            const_value: None,
                        },
                    );
                }
            }
            SwitchPattern::Expr(pat) => {
                if matches!(sty, Ty::Optional(_) | Ty::Result { .. }) {
                    self.err(
                        "DK-E303",
                        format!(
                            "cannot match `{}` with a value pattern; use `case some`/`case none` or `case ok`/`case err`",
                            sty.display()
                        ),
                        self.module.arena.expr_span(*pat),
                    );
                    self.check_expr(ctx, *pat);
                } else {
                    let pty = self.check_expr_expected(ctx, *pat, Some(sty));
                    if !self.compatible_expr(sty, &pty, *pat) {
                        self.err(
                            "DK-E303",
                            format!(
                                "`switch` case type `{}` does not match scrutinee type `{}`",
                                pty.display(),
                                sty.display()
                            ),
                            self.module.arena.expr_span(*pat),
                        );
                    }
                }
            }
        }
    }

    fn check_switch_exhaustiveness_typed(
        &mut self,
        sty: &Ty,
        patterns: &[&SwitchPattern],
        is_expr: bool,
        span: Span,
    ) {
        if is_expr && patterns.is_empty() {
            self.diags.error(
                "DK-E320",
                "exhaustiveness",
                "non-exhaustive `switch` expression: must contain at least one arm".to_string(),
                span,
            );
            return;
        }
        let has_default = patterns.iter().any(|p| matches!(p, SwitchPattern::Default));
        if has_default {
            return;
        }
        match sty {
            Ty::Optional(_) => {
                let has_some = patterns.iter().any(|p| matches!(p, SwitchPattern::Some(_)));
                let has_none = patterns.iter().any(|p| matches!(p, SwitchPattern::None));
                let mut missing = Vec::new();
                if !has_some {
                    missing.push("some");
                }
                if !has_none {
                    missing.push("none");
                }
                if !missing.is_empty() {
                    self.diags.error(
                        "DK-E320",
                        "exhaustiveness",
                        format!(
                            "non-exhaustive `switch` over `{}`: missing case(s): {}",
                            sty.display(),
                            missing.join(", ")
                        ),
                        span,
                    );
                }
            }
            Ty::Result { .. } => {
                let has_ok = patterns.iter().any(|p| matches!(p, SwitchPattern::Ok(_)));
                let has_err = patterns.iter().any(|p| matches!(p, SwitchPattern::Err(_)));
                let mut missing = Vec::new();
                if !has_ok {
                    missing.push("ok");
                }
                if !has_err {
                    missing.push("err");
                }
                if !missing.is_empty() {
                    self.diags.error(
                        "DK-E320",
                        "exhaustiveness",
                        format!(
                            "non-exhaustive `switch` over `{}`: missing case(s): {}",
                            sty.display(),
                            missing.join(", ")
                        ),
                        span,
                    );
                }
            }
            Ty::Bool if is_expr => {
                let mut has_true = false;
                let mut has_false = false;
                for pat in patterns {
                    if let SwitchPattern::Expr(e) = pat {
                        match self.module.arena.expr(*e) {
                            Expr::BoolLit(true) => has_true = true,
                            Expr::BoolLit(false) => has_false = true,
                            _ => {}
                        }
                    }
                }
                let mut missing = Vec::new();
                if !has_true {
                    missing.push("true");
                }
                if !has_false {
                    missing.push("false");
                }
                if !missing.is_empty() {
                    self.diags.error(
                        "DK-E320",
                        "exhaustiveness",
                        format!(
                            "non-exhaustive `switch` over `bool`: missing case(s): {}",
                            missing.join(", ")
                        ),
                        span,
                    );
                }
            }
            Ty::Enum(_) | Ty::Unknown => {}
            other if is_expr => {
                self.diags.error(
                    "DK-E320",
                    "exhaustiveness",
                    format!(
                        "non-exhaustive `switch` expression over `{}`: missing `default` arm",
                        other.display()
                    ),
                    span,
                );
            }
            _ => {}
        }
    }

    fn unify_arm_types(&self, acc: &Ty, arm_ty: &Ty, arm_expr: ExprId) -> Option<Ty> {
        if matches!(acc, Ty::Unknown) {
            return Some(arm_ty.clone());
        }
        if matches!(arm_ty, Ty::Unknown) {
            return Some(acc.clone());
        }
        if acc == arm_ty {
            return Some(acc.clone());
        }
        match (acc, arm_ty) {
            (Ty::Int { .. }, Ty::IntLit) if self.compatible_expr(acc, arm_ty, arm_expr) => {
                Some(acc.clone())
            }
            (Ty::IntLit, Ty::Int { .. }) => Some(arm_ty.clone()),
            (Ty::Float { bits, unit: ua }, Ty::FloatLit { unit: ub }) if ua == ub => {
                Some(Ty::Float {
                    bits: *bits,
                    unit: ua.clone(),
                })
            }
            (Ty::Float { bits, unit }, Ty::IntLit) if unit.is_dimensionless() => Some(Ty::Float {
                bits: *bits,
                unit: unit.clone(),
            }),
            (Ty::FloatLit { unit: ua }, Ty::Float { bits, unit: ub }) if ua == ub => {
                Some(Ty::Float {
                    bits: *bits,
                    unit: ub.clone(),
                })
            }
            (Ty::Optional(a), Ty::Optional(b)) => {
                let inner = self.unify_arm_types(a, b, arm_expr)?;
                Some(Ty::Optional(Box::new(inner)))
            }
            (Ty::Optional(a), b) => {
                let inner = self.unify_arm_types(a, b, arm_expr)?;
                Some(Ty::Optional(Box::new(inner)))
            }
            (a, Ty::Optional(b)) => {
                let inner = self.unify_arm_types(a, b, arm_expr)?;
                Some(Ty::Optional(Box::new(inner)))
            }
            (Ty::Result { ok: aok, err: aerr }, Ty::Result { ok: bok, err: berr }) => {
                let ok = self.unify_arm_types(aok, bok, arm_expr)?;
                let err = self.unify_arm_types(aerr, berr, arm_expr)?;
                Some(Ty::Result {
                    ok: Box::new(ok),
                    err: Box::new(err),
                })
            }
            _ => None,
        }
    }

    fn check_switch_expr(
        &mut self,
        ctx: &mut FnCtx<'_>,
        scrutinee: ExprId,
        arms: &[dekker_front::ast::SwitchExprArm],
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        let sty = self.check_expr(ctx, scrutinee);
        let patterns: Vec<&SwitchPattern> = arms.iter().map(|a| &a.pattern).collect();
        self.check_switch_exhaustiveness_typed(&sty, &patterns, true, span);

        let mut unified = expected.cloned().unwrap_or(Ty::Unknown);
        let mut arm_results: Vec<(ExprId, Ty)> = Vec::with_capacity(arms.len());
        for arm in arms {
            ctx.scopes.push(BTreeMap::new());
            self.check_switch_pattern(ctx, &sty, &arm.pattern, arm.span);
            let hint = if matches!(unified, Ty::Unknown | Ty::IntLit | Ty::FloatLit { .. }) {
                expected
            } else {
                Some(&unified)
            };
            let vty = self.check_expr_expected(ctx, arm.value, hint);
            ctx.scopes.pop();
            if let Some(next) = self.unify_arm_types(&unified, &vty, arm.value) {
                unified = next;
            } else {
                self.err(
                    mismatch_code(&unified, &vty),
                    format!(
                        "`switch` arm type `{}` does not match expected type `{}`",
                        vty.display(),
                        unified.display()
                    ),
                    self.module.arena.expr_span(arm.value),
                );
            }
            arm_results.push((arm.value, vty));
        }

        if expected.is_none()
            && matches!(unified, Ty::IntLit)
            && arms
                .iter()
                .any(|a| integer_literal_value(self.module, a.value).is_some_and(|v| v < 0))
        {
            unified = Ty::int(true, 64);
        }

        // Re-check earlier literal arms against final concrete unified type (e.g. `case true: 300; case false: u8_val;`).
        if !matches!(unified, Ty::Unknown | Ty::IntLit | Ty::FloatLit { .. }) {
            for (expr, ty) in &arm_results {
                if !self.compatible_expr(&unified, ty, *expr) {
                    self.err(
                        mismatch_code(&unified, ty),
                        format!(
                            "`switch` arm value of type `{}` is incompatible with unified type `{}`",
                            ty.display(),
                            unified.display()
                        ),
                        self.module.arena.expr_span(*expr),
                    );
                }
            }
        }
        if contains_fn_ty(&unified) {
            self.err(
                "DK-E303",
                "non-escaping closure cannot be produced by a `switch` expression arm".into(),
                span,
            );
        }
        unified
    }

    fn is_numeric_conversion_type(ty: &Ty) -> bool {
        matches!(
            ty,
            Ty::Int { .. }
                | Ty::Float { .. }
                | Ty::Enum(_)
                | Ty::TextId
                | Ty::IntLit
                | Ty::FloatLit { .. }
        )
    }

    fn is_numeric_conversion_target_type(ty: &Ty) -> bool {
        matches!(ty, Ty::Int { .. } | Ty::Float { .. })
    }

    fn check_call(
        &mut self,
        ctx: &mut FnCtx<'_>,
        callee: ExprId,
        args: &[ExprId],
        span: Span,
    ) -> Ty {
        // Region / Text / Arena / SliceRange / type methods
        if let Expr::Field { base, field } = self.module.arena.expr(callee).clone() {
            let method = self.module.arena.text.resolve(field).to_string();
            if let Expr::Ident(sym) = self.module.arena.expr(base) {
                let bname = self.module.arena.text.resolve(*sym).to_string();
                if bname == "SliceRange" && method == "New" {
                    for &a in args {
                        self.check_expr(ctx, a);
                    }
                    return Ty::SliceRange {
                        region: String::new(),
                    };
                }
                if bname == "Text" && method == "Init" {
                    for &a in args {
                        self.check_expr(ctx, a);
                    }
                    return Ty::Text;
                }
                if bname == "Arena" && method == "Scratch" {
                    for &a in args {
                        self.check_expr(ctx, a);
                    }
                    return Ty::Arena;
                }
                if self.regions.contains_key(&bname) && method == "Init" {
                    return Ty::Region(bname);
                }
                if self.structs.contains_key(&bname)
                    && matches!(method.as_str(), "TryDecode" | "Encode")
                {
                    if !self.wire_structs.contains(&bname) {
                        self.err(
                            "DK-E314",
                            format!("`{bname}.{method}` is only available on `wire struct` types"),
                            span,
                        );
                    }
                    if method == "TryDecode" {
                        if args.len() != 2 && args.len() != 3 {
                            self.err(
                                "DK-E304",
                                format!(
                                    "`{bname}.TryDecode` expects 2 or 3 arguments `(buf, [offset,] out var val)`, found {}",
                                    args.len()
                                ),
                                span,
                            );
                            return Ty::Bool;
                        }
                        let buf_ty = self.check_expr(ctx, args[0]);
                        if !matches!(buf_ty, Ty::Arena | Ty::Unknown) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "`{bname}.TryDecode` first argument must be `Arena`, found `{}`",
                                    buf_ty.display()
                                ),
                                self.module.arena.expr_span(args[0]),
                            );
                        }
                        if args.len() == 3 {
                            let u32_ty = Ty::int(false, 32);
                            let off_ty = self.check_expr_expected(ctx, args[1], Some(&u32_ty));
                            if !self.compatible_expr(&u32_ty, &off_ty, args[1]) {
                                self.err(
                                    "DK-E303",
                                    format!(
                                        "`{bname}.TryDecode` offset argument must be `u32`, found `{}`",
                                        off_ty.display()
                                    ),
                                    self.module.arena.expr_span(args[1]),
                                );
                            }
                        }
                        let out_arg = *args.last().unwrap();
                        if let Expr::OutVar(out_sym) = self.module.arena.expr(out_arg) {
                            let out_name = self.module.arena.text.resolve(*out_sym).to_string();
                            ctx.scopes.last_mut().unwrap().insert(
                                out_name,
                                Local {
                                    ty: Ty::Struct(bname),
                                    mode: ParamMode::Default,
                                    mutable_region: true,
                                    is_constant: false,
                                    const_value: None,
                                },
                            );
                        } else {
                            self.err(
                                "DK-E303",
                                format!(
                                    "final argument of `{bname}.TryDecode` must be `out var <name>`"
                                ),
                                self.module.arena.expr_span(out_arg),
                            );
                        }
                        return Ty::Bool;
                    }
                    // `WireType.Encode(buf, val) -> bool`
                    if args.len() != 2 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{bname}.Encode` expects 2 arguments `(buf, val)`, found {}",
                                args.len()
                            ),
                            span,
                        );
                        return Ty::Bool;
                    }
                    let buf_ty = self.check_expr(ctx, args[0]);
                    if !matches!(buf_ty, Ty::Arena | Ty::Unknown) {
                        self.err(
                            "DK-E303",
                            format!(
                                "`{bname}.Encode` first argument must be `Arena`, found `{}`",
                                buf_ty.display()
                            ),
                            self.module.arena.expr_span(args[0]),
                        );
                    } else {
                        let mut arena_arg = args[0];
                        while let Expr::Grouped(inner) = self.module.arena.expr(arena_arg) {
                            arena_arg = *inner;
                        }
                        if let Expr::Ident(buf_sym) = self.module.arena.expr(arena_arg) {
                            let buf_name = self.module.arena.text.resolve(*buf_sym);
                            if let Some(local) = self.lookup(ctx, buf_name) {
                                if matches!(local.mode, ParamMode::In) {
                                    self.err(
                                        "DK-E306",
                                        format!(
                                            "cannot call `{bname}.Encode` on read-only `in Arena` parameter `{buf_name}`"
                                        ),
                                        self.module.arena.expr_span(args[0]),
                                    );
                                }
                            }
                        }
                    }
                    let expected_val = Ty::Struct(bname.clone());
                    let val_ty = self.check_expr_expected(ctx, args[1], Some(&expected_val));
                    if !self.compatible_expr(&expected_val, &val_ty, args[1]) {
                        self.err(
                            "DK-E303",
                            format!(
                                "`{bname}.Encode` second argument expects `{bname}`, found `{}`",
                                val_ty.display()
                            ),
                            self.module.arena.expr_span(args[1]),
                        );
                    }
                    return Ty::Bool;
                }
            }
            let bty = self.check_expr(ctx, base);
            let allow_interp_arg0 = matches!(bty, Ty::Arena)
                && matches!(method.as_str(), "Append" | "AppendStr" | "Format")
                && args.len() == 1;
            let checked_args: Vec<(ExprId, Ty)> = args
                .iter()
                .enumerate()
                .map(|(idx, &a)| {
                    // out var is not a value
                    let ty = if !matches!(self.module.arena.expr(a), Expr::OutVar(_)) {
                        let prev = ctx.allow_interp_expr;
                        if allow_interp_arg0 && idx == 0 {
                            ctx.allow_interp_expr = Some(a);
                        }
                        let t = self.check_expr(ctx, a);
                        ctx.allow_interp_expr = prev;
                        t
                    } else {
                        Ty::Unknown
                    };
                    (a, ty)
                })
                .collect();
            return self.method_return(ctx, &bty, &method, &checked_args, span, base);
        }

        if let Expr::Ident(sym) = self.module.arena.expr(callee) {
            let name = self.module.arena.text.resolve(*sym).to_string();
            if let Some(local) = self.lookup(ctx, &name) {
                if let Ty::Fn { params, ret } = local.ty {
                    if ctx.in_parallel {
                        self.err(
                            "DK-E501",
                            format!(
                                "non-escaping closure `{name}` cannot be invoked inside a `parallel` block"
                            ),
                            span,
                        );
                    }
                    if args.len() != params.len() {
                        self.err(
                            "DK-E304",
                            format!(
                                "closure `{name}` expects {} argument(s), found {}",
                                params.len(),
                                args.len()
                            ),
                            span,
                        );
                    }
                    for (i, &a) in args.iter().enumerate() {
                        let expected_arg = params.get(i);
                        let at = self.check_expr_expected(ctx, a, expected_arg);
                        if let Some(exp) = expected_arg {
                            if matches!(exp, Ty::Region(_)) {
                                self.require_mutable_region(ctx, a, self.module.arena.expr_span(a));
                            }
                            if !self.compatible_expr(exp, &at, a) {
                                self.err(
                                    mismatch_code(exp, &at),
                                    format!(
                                        "argument {} of closure `{name}` expects `{}`, found `{}`",
                                        i + 1,
                                        exp.display(),
                                        at.display()
                                    ),
                                    self.module.arena.expr_span(a),
                                );
                            }
                        }
                    }
                    return *ret;
                }
            }
            if let Some(sig) = self
                .functions
                .get(&name)
                .cloned()
                .or_else(|| self.pipelines.get(&name).cloned())
            {
                let arg_tys: Vec<Ty> = args
                    .iter()
                    .enumerate()
                    .map(|(i, &a)| {
                        let expected_arg = if sig.type_params.is_empty() {
                            sig.params.get(i).map(|(_, pty, _)| pty)
                        } else {
                            None
                        };
                        self.check_expr_expected(ctx, a, expected_arg)
                    })
                    .collect();
                if sig.type_params.is_empty() && args.len() != sig.params.len() {
                    let expected_args = sig
                        .params
                        .iter()
                        .map(|(pname, pty, _)| format!("{} {}", pty.display(), pname))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let repair_args = sig
                        .params
                        .iter()
                        .map(|(_, pty, _)| default_literal(pty))
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.err_fix(
                        "DK-E304",
                        format!(
                            "function `{name}` expects {} argument(s), found {}",
                            sig.params.len(),
                            args.len()
                        ),
                        span,
                        format!("`{name}` is declared as `{name}({expected_args})`"),
                        format!("{name}({repair_args})"),
                    );
                } else if sig.type_params.is_empty() {
                    for (i, &a) in args.iter().enumerate() {
                        let at = &arg_tys[i];
                        if matches!(sig.params[i].2, ParamMode::Ref | ParamMode::Out) {
                            self.check_writable(ctx, a, self.module.arena.expr_span(a));
                        }
                        if !self.compatible_expr(&sig.params[i].1, at, a) {
                            self.err_fix(
                                mismatch_code(&sig.params[i].1, at),
                                format!(
                                    "argument {} (`{}`) of `{name}` expects `{}`, found `{}`",
                                    i + 1,
                                    sig.params[i].0,
                                    sig.params[i].1.display(),
                                    at.display()
                                ),
                                self.module.arena.expr_span(a),
                                format!(
                                    "pass a `{}` for parameter `{}`; {}",
                                    sig.params[i].1.display(),
                                    sig.params[i].0,
                                    conversion_guidance(&sig.params[i].1)
                                ),
                                default_literal(&sig.params[i].1),
                            );
                        }
                    }
                }
                return sig.ret;
            }
            let arg_tys: Vec<Ty> = args
                .iter()
                .enumerate()
                .map(|(idx, &a)| {
                    let prev = ctx.allow_interp_expr;
                    if name == "Print" && args.len() == 1 && idx == 0 {
                        ctx.allow_interp_expr = Some(a);
                    }
                    let t = self.check_expr(ctx, a);
                    ctx.allow_interp_expr = prev;
                    t
                })
                .collect();
            if name == "Print" {
                if args.len() != 1 {
                    self.err_fix(
                        "DK-E304",
                        format!("builtin `Print` expects 1 argument, found {}", args.len()),
                        span,
                        "`Print(value)` accepts a single `str`, `bool`, integer, or float value",
                        "Print(value)",
                    );
                    return Ty::Void;
                }
                let at = &arg_tys[0];
                if !is_printable_ty(at) {
                    self.err(
                        "DK-E303",
                        format!(
                            "argument 1 of `Print` expects `str`, `bool`, integer, or float, found `{}`",
                            at.display()
                        ),
                        self.module.arena.expr_span(args[0]),
                    );
                }
                return Ty::Void;
            }
            if let Some(ret) = builtin_return(&name, args.len()) {
                return ret;
            }
            if let Some(suggest) = self.similar_name(ctx, &name) {
                self.err_fix(
                    "DK-E302",
                    format!("unknown function `{name}`; did you mean `{suggest}`?"),
                    span,
                    format!("`{name}` is not declared; `{suggest}` is the closest function name"),
                    format!("{suggest}(...)"),
                );
            } else {
                self.err_fix(
                    "DK-E302",
                    format!("unknown function `{name}`"),
                    span,
                    "declare the function before use, or check the spelling",
                    format!("void {name}() {{ }}"),
                );
            }
            return Ty::Unknown;
        }

        self.check_expr(ctx, callee);
        for &a in args {
            self.check_expr(ctx, a);
        }
        Ty::Unknown
    }

    fn resolve_range_for_type(
        &mut self,
        sty: &Ty,
        start: ExprId,
        ety: &Ty,
        end: ExprId,
        span: Span,
    ) -> Ty {
        let is_neg_lit = |expr_id: ExprId| {
            matches!(
                self.module.arena.expr(expr_id),
                Expr::Unary {
                    op: UnaryOp::Neg,
                    ..
                }
            )
        };
        match (sty, ety) {
            (Ty::Unknown, Ty::Int { .. }) => ety.clone(),
            (Ty::Int { .. }, Ty::Unknown) => sty.clone(),
            (Ty::Unknown, _) | (_, Ty::Unknown) => Ty::Unknown,
            (Ty::IntLit, Ty::IntLit) => {
                let target = if is_neg_lit(start) || is_neg_lit(end) {
                    Ty::int(true, 64)
                } else {
                    Ty::int(false, 64)
                };
                if !self.compatible_expr(&target, sty, start) {
                    self.err(
                        "DK-E303",
                        format!(
                            "range-for start literal does not fit `{}`",
                            target.display()
                        ),
                        self.module.arena.expr_span(start),
                    );
                }
                if !self.compatible_expr(&target, ety, end) {
                    self.err(
                        "DK-E303",
                        format!("range-for end literal does not fit `{}`", target.display()),
                        self.module.arena.expr_span(end),
                    );
                }
                target
            }
            (Ty::Int { .. }, Ty::IntLit) => {
                if !self.compatible_expr(sty, ety, end) {
                    self.err(
                        "DK-E303",
                        format!("range-for end literal does not fit `{}`", sty.display()),
                        self.module.arena.expr_span(end),
                    );
                }
                sty.clone()
            }
            (Ty::IntLit, Ty::Int { .. }) => {
                if !self.compatible_expr(ety, sty, start) {
                    self.err(
                        "DK-E303",
                        format!("range-for start literal does not fit `{}`", ety.display()),
                        self.module.arena.expr_span(start),
                    );
                }
                ety.clone()
            }
            (Ty::Int { .. }, Ty::Int { .. }) if sty == ety => sty.clone(),
            _ => {
                self.err(
                    "DK-E303",
                    format!(
                        "range-for bounds must share the same integer type, found `{}` and `{}`",
                        sty.display(),
                        ety.display()
                    ),
                    span,
                );
                Ty::Unknown
            }
        }
    }

    fn method_return(
        &mut self,
        ctx: &mut FnCtx<'_>,
        recv: &Ty,
        method: &str,
        args: &[(ExprId, Ty)],
        span: Span,
        base: ExprId,
    ) -> Ty {
        match recv {
            Ty::Region(region) => match method {
                "Init" => Ty::Region(region.clone()),
                "Spawn" => Ty::Id {
                    region: region.clone(),
                },
                "SpawnDefault" => {
                    self.require_mutable_region(ctx, base, span);
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.SpawnDefault` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if self.regions.get(region).is_some_and(|info| info.is_variant) {
                        self.err(
                            "DK-E308",
                            format!(
                                "variant region `{region}` does not support `SpawnDefault()`; use `Spawn(Case)`"
                            ),
                            span,
                        );
                    }
                    Ty::Id {
                        region: region.clone(),
                    }
                }
                "Destroy" => {
                    self.require_mutable_region(ctx, base, span);
                    Ty::Void
                }
                "TryGet" | "TryGetAt" => Ty::Bool,
                other => {
                    if let Some(ret) = self.implement_method_ret(region, other) {
                        ret
                    } else {
                        self.err(
                            "DK-E308",
                            format!("region `{region}` has no method `{other}`"),
                            span,
                        );
                        Ty::Unknown
                    }
                }
            },
            Ty::Text => match method {
                "Intern" | "InternSlice" => Ty::TextId,
                "Get" => Ty::Str,
                "Len" => Ty::int(false, 32),
                other => {
                    self.err("DK-E308", format!("Text has no method `{other}`"), span);
                    Ty::Unknown
                }
            },
            Ty::Arena => match method {
                "PushU64" | "AllocBytes" => Ty::int(false, 32),
                "Mark" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!("`Arena.Mark` expects 0 arguments, found {}", args.len()),
                            span,
                        );
                    }
                    Ty::int(false, 32)
                }
                "Restore" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!("`Arena.Restore` expects 1 argument, found {}", args.len()),
                            span,
                        );
                    } else {
                        let expected = Ty::int(false, 32);
                        let (arg_expr, arg_ty) = &args[0];
                        if !self.compatible_expr(&expected, arg_ty, *arg_expr) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 1 of `Arena.Restore` expects `u32`, found `{}`",
                                    arg_ty.display()
                                ),
                                self.module.arena.expr_span(*arg_expr),
                            );
                        }
                    }
                    Ty::Void
                }
                "GetU64" => Ty::int(false, 64),
                "ByteAt" => Ty::int(false, 8),
                "AsStr" => Ty::Str,
                "Append" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!("`Arena.Append` expects 1 argument, found {}", args.len()),
                            span,
                        );
                    } else if !self.compatible_expr(&Ty::Str, &args[0].1, args[0].0) {
                        self.err(
                            "DK-E303",
                            format!(
                                "argument 1 of `Arena.Append` expects `str`, found `{}`",
                                args[0].1.display()
                            ),
                            self.module.arena.expr_span(args[0].0),
                        );
                    }
                    Ty::Void
                }
                "Format" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!("`Arena.Format` expects 1 argument, found {}", args.len()),
                            span,
                        );
                    } else if !self.compatible_expr(&Ty::Str, &args[0].1, args[0].0) {
                        self.err(
                            "DK-E303",
                            format!(
                                "argument 1 of `Arena.Format` expects `str`, found `{}`",
                                args[0].1.display()
                            ),
                            self.module.arena.expr_span(args[0].0),
                        );
                    }
                    Ty::Str
                }
                "AppendByte" | "SetByte" | "AppendStr" | "AppendU64" | "Reset" => Ty::Void,
                other => {
                    self.err("DK-E308", format!("Arena has no method `{other}`"), span);
                    Ty::Unknown
                }
            },
            Ty::Int { .. } | Ty::IntLit | Ty::IntUnitLit { .. } => match method {
                "Xor" | "WrapAdd" | "WrapSub" | "WrapMul" | "SatAdd" | "SatSub" | "SatMul" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!("`{method}` expects 1 argument, found {}", args.len()),
                            span,
                        );
                    } else if !self.compatible_expr(recv, &args[0].1, args[0].0) {
                        self.err(
                            "DK-E303",
                            format!(
                                "argument 1 of `{method}` expects `{}`, found `{}`",
                                recv.display(),
                                args[0].1.display()
                            ),
                            self.module.arena.expr_span(args[0].0),
                        );
                    }
                    recv.clone()
                }
                "WrapShl" | "RotLeft" | "RotRight" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!("`{method}` expects 1 argument, found {}", args.len()),
                            span,
                        );
                    } else if !is_integer_operand(&args[0].1) {
                        self.err(
                            "DK-E303",
                            format!(
                                "argument 1 of `{method}` expects an integer shift count, found `{}`",
                                args[0].1.display()
                            ),
                            self.module.arena.expr_span(args[0].0),
                        );
                    }
                    recv.clone()
                }
                "LeadingZeros" | "TrailingZeros" | "PopCount" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!("`{method}` expects 0 arguments, found {}", args.len()),
                            span,
                        );
                    }
                    Ty::int(false, 32)
                }
                "Raw" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!("`Raw` expects 0 arguments, found {}", args.len()),
                            span,
                        );
                    }
                    match recv {
                        Ty::Int { signed, bits, .. } => Ty::int(*signed, *bits),
                        Ty::IntUnitLit { .. } | Ty::IntLit => Ty::IntLit,
                        _ => Ty::Unknown,
                    }
                }
                other => {
                    self.err(
                        "DK-E308",
                        format!("type `{}` has no method `{other}`", recv.display()),
                        span,
                    );
                    Ty::Unknown
                }
            },
            Ty::Float { bits, .. } if method == "Raw" => {
                if !args.is_empty() {
                    self.err(
                        "DK-E304",
                        format!("`Raw` expects 0 arguments, found {}", args.len()),
                        span,
                    );
                }
                Ty::Float {
                    bits: *bits,
                    unit: UnitDim::dimensionless(),
                }
            }
            Ty::Unknown => Ty::Unknown,
            other => {
                let _ = (args, ctx);
                self.err(
                    "DK-E308",
                    format!("type `{}` has no method `{method}`", other.display()),
                    span,
                );
                Ty::Unknown
            }
        }
    }

    fn implement_method_ret(&mut self, region: &str, method: &str) -> Option<Ty> {
        let ret_ty = self
            .module
            .implements
            .iter()
            .filter(|imp| imp.target_ty == region)
            .find_map(|imp| imp.methods.iter().find(|m| m.name == method))
            .map(|m| m.ret_ty.clone())?;
        Some(self.resolve_type(&ret_ty))
    }

    fn compatible(&self, expected: &Ty, found: &Ty) -> bool {
        if matches!(expected, Ty::Unknown) || matches!(found, Ty::Unknown) {
            return true;
        }
        if expected == found {
            return true;
        }
        match (expected, found) {
            (Ty::Int { unit, .. }, Ty::IntLit) => unit.is_dimensionless(),
            (Ty::Enum(_), Ty::IntLit)
            | (Ty::TextId, Ty::IntLit)
            | (Ty::Id { .. }, Ty::IntLit) => true,
            (Ty::Int { unit: eu, .. }, Ty::IntUnitLit { unit: fu, .. }) => {
                if eu == fu {
                    return true;
                }
                if eu.is_dimensionless() {
                    return fu.single_atom_name().is_some_and(|n| {
                        matches!(
                            dekker_front::units::lookup_builtin_unit(n).map(|i| i.family),
                            Some(
                                dekker_front::units::UnitFamily::Bytes
                                    | dekker_front::units::UnitFamily::Freq
                            )
                        )
                    });
                }
                match (eu.single_atom_name(), fu.single_atom_name()) {
                    (Some(a), Some(b)) => dekker_front::units::units_are_scalable(a, b),
                    _ => false,
                }
            }
            (Ty::IntUnitLit { unit: eu, .. }, Ty::Int { unit: fu, .. }) => {
                if eu == fu {
                    return true;
                }
                if fu.is_dimensionless() {
                    return eu.single_atom_name().is_some_and(|n| {
                        matches!(
                            dekker_front::units::lookup_builtin_unit(n).map(|i| i.family),
                            Some(
                                dekker_front::units::UnitFamily::Bytes
                                    | dekker_front::units::UnitFamily::Freq
                            )
                        )
                    });
                }
                match (eu.single_atom_name(), fu.single_atom_name()) {
                    (Some(a), Some(b)) => dekker_front::units::units_are_scalable(a, b),
                    _ => false,
                }
            }
            (Ty::Float { unit: eu, .. }, Ty::FloatLit { unit: fu })
            | (Ty::Float { unit: eu, .. }, Ty::IntUnitLit { unit: fu, .. }) => {
                if eu == fu {
                    return true;
                }
                match (eu.single_atom_name(), fu.single_atom_name()) {
                    (Some(a), Some(b)) => dekker_front::units::units_are_scalable(a, b),
                    _ => false,
                }
            }
            (Ty::Float { unit, .. }, Ty::IntLit) => unit.is_dimensionless(),
            (Ty::Optional(e), Ty::Optional(f)) => self.compatible(e, f),
            (Ty::Optional(e), f) => self.compatible(e, f),
            (Ty::Result { ok: eok, err: eerr }, Ty::Result { ok: fok, err: ferr }) => {
                self.compatible(eok, fok) && self.compatible(eerr, ferr)
            }
            (
                Ty::Fn {
                    params: ep,
                    ret: er,
                },
                Ty::Fn {
                    params: fp,
                    ret: fr,
                },
            ) => {
                ep.len() == fp.len()
                    && ep.iter().zip(fp.iter()).all(|(a, b)| self.compatible(a, b))
                    && self.compatible(er, fr)
            }
            (Ty::Id { region: a }, Ty::Id { region: b }) => a.is_empty() || b.is_empty() || a == b,
            (Ty::SliceRange { region: a }, Ty::SliceRange { region: b }) => {
                a.is_empty() || b.is_empty() || a == b
            }
            (Ty::Region(a), Ty::Region(b)) => a == b || self.schemas.contains_key(a),
            (Ty::Cursor { region: a }, Ty::Cursor { region: b }) => a == b,
            _ => false,
        }
    }

    fn compatible_expr(&self, expected: &Ty, found: &Ty, expr: ExprId) -> bool {
        if !self.compatible(expected, found) {
            return false;
        }
        let Ty::Int { signed, bits, .. } = expected else {
            return true;
        };
        if !matches!(found, Ty::IntLit | Ty::IntUnitLit { .. }) {
            return true;
        }
        let Some(value) = integer_literal_value(self.module, expr) else {
            return true;
        };
        if *signed {
            let bound = 1_i128 << (bits - 1);
            (-bound..bound).contains(&value)
        } else {
            value >= 0 && (value as u128) <= ((1_u128 << bits) - 1)
        }
    }

    fn compatible_operands(
        &self,
        left: &Ty,
        right: &Ty,
        left_expr: ExprId,
        right_expr: ExprId,
    ) -> bool {
        self.compatible_expr(left, right, right_expr)
            || self.compatible_expr(right, left, left_expr)
    }

    fn column_ty(&self, ctx: &FnCtx<'_>, region: &str, col: &str) -> Option<Ty> {
        if let Some(info) = self.regions.get(region) {
            return info.columns.get(col).cloned();
        }
        if let Some(schema) = ctx.schema_bounds.get(region) {
            return self.schemas.get(schema).and_then(|c| c.get(col).cloned());
        }
        None
    }

    fn lookup(&self, ctx: &FnCtx<'_>, name: &str) -> Option<Local> {
        for scope in ctx.scopes.iter().rev() {
            if let Some(local) = scope.get(name) {
                return Some(local.clone());
            }
        }
        None
    }

    fn constant_env(&self, ctx: &FnCtx<'_>) -> BTreeMap<String, ConstValue> {
        let mut env = self.const_values.clone();
        for scope in &ctx.scopes {
            for (name, local) in scope {
                if let Some(value) = local.const_value {
                    env.insert(name.clone(), value);
                } else {
                    env.remove(name);
                }
            }
        }
        env
    }

    fn constant_type_env(&self, ctx: &FnCtx<'_>) -> BTreeMap<String, TypeRef> {
        let mut types: BTreeMap<String, TypeRef> = self
            .module
            .consts
            .iter()
            .map(|decl| (decl.name.clone(), decl.ty.clone()))
            .collect();
        for scope in &ctx.scopes {
            for (name, local) in scope {
                if local.is_constant && local.const_value.is_some() {
                    if let Some(ty) = type_ref_from_ty(&local.ty) {
                        types.insert(name.clone(), ty);
                    }
                } else {
                    types.remove(name);
                }
            }
        }
        types
    }

    fn shadowed_names(&self, ctx: &FnCtx<'_>) -> BTreeSet<String> {
        ctx.scopes
            .iter()
            .flat_map(|scope| scope.keys().cloned())
            .collect()
    }

    fn check_writable(&mut self, ctx: &mut FnCtx<'_>, target: ExprId, span: Span) {
        match self.module.arena.expr(target) {
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(*sym);
                if let Some(local) = self.lookup(ctx, name) {
                    if local.is_constant {
                        self.err_fix(
                            "DK-E306",
                            format!("cannot assign to immutable constant `{name}`"),
                            span,
                            "constants cannot be reassigned",
                            format!("declare a mutable local instead of `const {name}`"),
                        );
                    } else if matches!(local.mode, ParamMode::In) || !local.mutable_region {
                        self.err_fix(
                            "DK-E306",
                            format!("cannot assign through read-only binding `{name}`"),
                            span,
                            format!(
                                "remove the write to `{name}`, or take the region without `in`"
                            ),
                            format!("drop `in` from parameter `{name}`"),
                        );
                    }
                } else if self.const_types.contains_key(name) {
                    self.err_fix(
                        "DK-E306",
                        format!("cannot assign to immutable constant `{name}`"),
                        span,
                        "module constants cannot be reassigned",
                        format!("declare a mutable local instead of assigning to `{name}`"),
                    );
                }
            }
            Expr::Field { base, .. } => {
                self.check_writable(ctx, *base, span);
            }
            _ => {}
        }
    }

    fn require_mutable_region(&mut self, ctx: &FnCtx<'_>, base: ExprId, span: Span) {
        if let Expr::Ident(sym) = self.module.arena.expr(base) {
            let name = self.module.arena.text.resolve(*sym);
            if let Some(local) = self.lookup(ctx, name) {
                if !local.mutable_region || matches!(local.mode, ParamMode::In) {
                    self.err_fix(
                        "DK-E306",
                        format!("cannot mutate `in` region `{name}`"),
                        span,
                        format!(
                            "`{name}` is borrowed `in`; writes require a mutable region parameter"
                        ),
                        format!("remove `in` from `{name}`"),
                    );
                }
            }
        }
    }

    fn region_expr_mutable(&self, ctx: &FnCtx<'_>, expr: ExprId) -> bool {
        if let Expr::Ident(sym) = self.module.arena.expr(expr) {
            let name = self.module.arena.text.resolve(*sym);
            if let Some(local) = self.lookup(ctx, name) {
                return local.mutable_region && !matches!(local.mode, ParamMode::In);
            }
        }
        true
    }

    fn err(&mut self, code: &str, message: String, span: Span) {
        let hint = type_help(code);
        let repair = type_repair(code, &message);
        self.diags
            .error_with_repair(code, "type", message, span, hint, repair);
    }

    fn err_fix(
        &mut self,
        code: &str,
        message: String,
        span: Span,
        hint: impl Into<String>,
        repair: impl Into<String>,
    ) {
        self.diags
            .error_with_repair(code, "type", message, span, hint, repair);
    }

    fn similar_name(&self, ctx: &FnCtx<'_>, name: &str) -> Option<String> {
        let mut candidates: Vec<String> = Vec::new();
        for scope in &ctx.scopes {
            candidates.extend(scope.keys().cloned());
        }
        candidates.extend(self.functions.keys().cloned());
        candidates.extend(self.pipelines.keys().cloned());
        closest_name(name, &candidates)
    }
}

fn type_ref_from_concrete_ty(ty: &Ty, expr: ExprId, module: &Module) -> Option<TypeRef> {
    let span = module.arena.expr_span(expr);
    let simple = |name: String| TypeRef {
        name,
        unit: None,
        optional: false,
        refinement: None,
        error_ty: None,
        span,
    };
    match ty {
        Ty::Void => Some(simple("void".into())),
        Ty::Bool => Some(simple("bool".into())),
        Ty::Int { signed, bits, unit } => Some(TypeRef {
            name: format!("{}{}", if *signed { "i" } else { "u" }, bits),
            unit: (!unit.is_dimensionless()).then(|| unit.display()),
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        }),
        Ty::Float { bits, unit } => Some(TypeRef {
            name: format!("f{bits}"),
            unit: (!unit.is_dimensionless()).then(|| unit.display()),
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        }),
        Ty::Str => Some(simple("str".into())),
        Ty::TextId => Some(simple("TextId".into())),
        Ty::Id { .. } => Some(simple("Id".into())),
        Ty::SliceRange { .. } => Some(simple("SliceRange".into())),
        Ty::Enum(n) | Ty::Struct(n) => Some(simple(n.clone())),
        Ty::IntLit => {
            let is_neg = integer_literal_value(module, expr).is_some_and(|v| v < 0);
            Some(simple(if is_neg { "i64" } else { "u64" }.into()))
        }
        Ty::IntUnitLit { unit, .. } => Some(TypeRef {
            name: "u64".into(),
            unit: (!unit.is_dimensionless()).then(|| unit.display()),
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        }),
        Ty::FloatLit { unit } => Some(TypeRef {
            name: "f32".into(),
            unit: (!unit.is_dimensionless()).then(|| unit.display()),
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        }),
        Ty::Optional(inner) => {
            if matches!(inner.as_ref(), Ty::Unknown) {
                return None;
            }
            let mut tr = type_ref_from_concrete_ty(inner, expr, module)?;
            tr.optional = true;
            Some(tr)
        }
        Ty::Result { ok, err } => {
            if matches!(ok.as_ref(), Ty::Unknown) || matches!(err.as_ref(), Ty::Unknown) {
                return None;
            }
            let mut ok_tr = type_ref_from_concrete_ty(ok, expr, module)?;
            let err_tr = type_ref_from_concrete_ty(err, expr, module)?;
            ok_tr.error_ty = Some(Box::new(err_tr));
            Some(ok_tr)
        }
        Ty::Fn { params, ret } => {
            let mut p_strs = Vec::with_capacity(params.len());
            for p in params {
                p_strs.push(type_ref_from_concrete_ty(p, expr, module)?.format_dekker());
            }
            let r_str = type_ref_from_concrete_ty(ret, expr, module)?.format_dekker();
            Some(TypeRef {
                name: "fn".to_string(),
                unit: Some(format!("({}) -> {}", p_strs.join(", "), r_str)),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            })
        }
        _ => None,
    }
}

fn parse_fn_type_piece(raw: &str, span: Span) -> TypeRef {
    if let Some(parsed) = dekker_front::parser::parse_standalone_type(raw, span) {
        return parsed;
    }
    let s = raw.trim();
    TypeRef {
        name: s.to_string(),
        unit: None,
        optional: false,
        refinement: None,
        error_ty: None,
        span,
    }
}

fn type_ref_from_ty(ty: &Ty) -> Option<TypeRef> {
    let name = match ty {
        Ty::Bool => "bool".to_string(),
        Ty::Int { signed, bits, .. } => format!("{}{}", if *signed { "i" } else { "u" }, bits),
        _ => return None,
    };
    Some(TypeRef {
        name,
        unit: None,
        optional: false,
        refinement: None,
        error_ty: None,
        span: Span::default(),
    })
}

fn type_help(code: &str) -> &'static str {
    match code {
        "DK-E211" => "rename or remove the duplicate declaration",
        "DK-E213" => "declare the `columns` schema or import the module that defines it",
        "DK-E301" => "use a declared type, or import the module that defines it",
        "DK-E302" => "declare the name before use, or check the spelling",
        "DK-E303" => "make the value type match the expected type, or unwrap `T?` / `T ! E` first",
        "DK-E304" => "pass the number of arguments declared by the function",
        "DK-E305" => "return a value of the function's declared type on every path",
        "DK-E306" => "remove the write, or take the region without `in`",
        "DK-E307" => "implement every interface method with the declared signature",
        "DK-E308" => "use a field, column, or method that exists on the receiver",
        "DK-E309" => "move `break` or `continue` inside a loop",
        "DK-E312" => "match physical unit dimensions or declare the unit",
        _ => "fix the type error at the caret",
    }
}

fn type_repair(code: &str, message: &str) -> String {
    match code {
        "DK-E301" => {
            if let Some(name) = first_backtick(message) {
                format!("replace `{name}` with a declared type such as `u64`")
            } else {
                "replace the unknown type with a declared type such as `u64`".into()
            }
        }
        "DK-E302" => {
            if let Some(name) = first_backtick(message) {
                format!("declare `{name}` before this use")
            } else {
                "declare the missing name before use".into()
            }
        }
        "DK-E303" => "change the value so its type matches the expected type".into(),
        "DK-E304" => {
            if let Some(name) = first_backtick(message) {
                format!("call `{name}` with the declared argument list")
            } else {
                "pass every declared argument, in order".into()
            }
        }
        "DK-E305" => {
            if let Some(name) = first_backtick(message) {
                format!("add `return <value>;` on every path of `{name}`")
            } else {
                "add `return <value>;` on every path".into()
            }
        }
        "DK-E306" => "remove the write, or declare the region parameter without `in`".into(),
        "DK-E307" => "implement every interface method with the declared signature".into(),
        "DK-E308" => {
            if let Some(name) = last_backtick(message) {
                format!("replace `{name}` with a field, column, or method that exists")
            } else {
                "use a field, column, or method that exists on the receiver".into()
            }
        }
        "DK-E309" => "move `break;` or `continue;` inside `while` / `for` / `foreach`".into(),
        "DK-E211" => "rename or remove the duplicate declaration".into(),
        "DK-E213" => "declare `columns Schema { ... }` or import the defining module".into(),
        _ => "repair the construct highlighted by the caret".into(),
    }
}

fn format_params(params: &[(String, Ty, ParamMode)]) -> String {
    params
        .iter()
        .map(|(name, ty, mode)| {
            let prefix = match mode {
                ParamMode::In => "in ",
                _ => "",
            };
            format!("{prefix}{} {name}", ty.display())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn expr_label(module: &Module, eid: ExprId) -> String {
    match module.arena.expr(eid) {
        Expr::Ident(sym) => module.arena.text.resolve(*sym).to_string(),
        Expr::Field { base, field } => format!(
            "{}.{}",
            expr_label(module, *base),
            module.arena.text.resolve(*field)
        ),
        _ => "value".into(),
    }
}

fn integer_literal_value(module: &Module, eid: ExprId) -> Option<i128> {
    match module.arena.expr(eid) {
        Expr::IntLit(raw) | Expr::FloatLit(raw) => {
            let parsed = dekker_front::units::parse_unit_literal(raw)?;
            let val = dekker_front::units::eval_exact_uint_in_unit(&parsed, None)?;
            i128::try_from(val).ok()
        }
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => integer_literal_value(module, *rhs)?.checked_neg(),
        Expr::Grouped(inner) => integer_literal_value(module, *inner),
        _ => None,
    }
}

fn default_literal(ty: &Ty) -> String {
    match ty {
        Ty::Bool => "false".into(),
        Ty::Str => "\"\"".into(),
        Ty::Float { unit, .. } | Ty::FloatLit { unit } => {
            if unit.is_dimensionless() {
                "0.0".into()
            } else {
                format!("0.0f<{}>", unit.display())
            }
        }
        Ty::Optional(_) => "none".into(),
        Ty::Void => "".into(),
        _ => "0".into(),
    }
}

fn conversion_guidance(target: &Ty) -> String {
    match target {
        Ty::Int { .. } | Ty::Float { .. } => format!(
            "use `.ProvenTo<{}>()` when safe, `.ClampTo<{}>()`, or `.TryTo<{}>()` and handle `none`",
            target.display(),
            target.display(),
            target.display()
        ),
        _ => "change the value to match the expected type".into(),
    }
}

fn is_printable_ty(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Str
            | Ty::Bool
            | Ty::Int { .. }
            | Ty::Float { .. }
            | Ty::IntLit
            | Ty::IntUnitLit { .. }
            | Ty::FloatLit { .. }
            | Ty::Unknown
    )
}

fn is_integer_operand(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Int { .. } | Ty::IntLit | Ty::IntUnitLit { .. } | Ty::Unknown
    )
}

fn is_arithmetic_numeric(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Int { .. }
            | Ty::Float { .. }
            | Ty::IntLit
            | Ty::IntUnitLit { .. }
            | Ty::FloatLit { .. }
            | Ty::Unknown
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum UnitTok {
    Ident(String),
    Int(i32),
    Star,
    Slash,
    Caret,
    Minus,
    LParen,
    RParen,
    Invalid,
}

fn tokenize_unit_expr(raw: &str) -> Vec<UnitTok> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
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
            b'-' => {
                out.push(UnitTok::Minus);
                i += 1;
            }
            b'(' => {
                out.push(UnitTok::LParen);
                i += 1;
            }
            b')' => {
                out.push(UnitTok::RParen);
                i += 1;
            }
            b'0'..=b'9' => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                match raw[start..i].parse::<i32>() {
                    Ok(n) => out.push(UnitTok::Int(n)),
                    Err(_) => out.push(UnitTok::Invalid),
                }
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                out.push(UnitTok::Ident(raw[start..i].to_string()));
            }
            _ => {
                out.push(UnitTok::Invalid);
                i += 1;
            }
        }
    }
    out
}

fn first_backtick(message: &str) -> Option<String> {
    let start = message.find('`')?;
    let rest = &message[start + 1..];
    let end = rest.find('`')?;
    Some(rest[..end].to_string())
}

fn last_backtick(message: &str) -> Option<String> {
    let mut last = None;
    let mut rest = message;
    while let Some(start) = rest.find('`') {
        rest = &rest[start + 1..];
        if let Some(end) = rest.find('`') {
            last = Some(rest[..end].to_string());
            rest = &rest[end + 1..];
        } else {
            break;
        }
    }
    last
}

fn closest_name(name: &str, candidates: &[String]) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for cand in candidates {
        if cand == name {
            continue;
        }
        let dist = edit_distance(name, cand);
        let limit = if name.len() <= 3 { 1 } else { 2 };
        if dist > 0 && dist <= limit {
            if best.as_ref().map(|(d, _)| dist < *d).unwrap_or(true) {
                best = Some((dist, cand.clone()));
            }
        } else if cand.eq_ignore_ascii_case(name) {
            return Some(cand.clone());
        }
    }
    best.map(|(_, n)| n)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = if ca == cb { 0 } else { 1 };
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

fn builtin_return(name: &str, argc: usize) -> Option<Ty> {
    let (_, _, result) = AGENT_BUILTINS
        .iter()
        .find(|(builtin, arity, _)| *builtin == name && *arity == argc)?;
    match *result {
        "void" => Some(Ty::Void),
        "bool" => Some(Ty::Bool),
        "u8" => Some(Ty::int(false, 8)),
        "u32" => Some(Ty::int(false, 32)),
        "str" => Some(Ty::Str),
        _ => None,
    }
}

fn expr_contains_wire_try_decode(
    module: &Module,
    wire_structs: &BTreeSet<String>,
    expr_id: ExprId,
) -> bool {
    match module.arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            if let Expr::Field { base, field } = module.arena.expr(*callee) {
                if module.arena.text.resolve(*field) == "TryDecode"
                    && (args.len() == 2 || args.len() == 3)
                {
                    if let Expr::Ident(sym) = module.arena.expr(*base) {
                        if wire_structs.contains(module.arena.text.resolve(*sym)) {
                            return true;
                        }
                    }
                }
            }
            expr_contains_wire_try_decode(module, wire_structs, *callee)
                || args
                    .iter()
                    .any(|&a| expr_contains_wire_try_decode(module, wire_structs, a))
        }
        Expr::Grouped(e)
        | Expr::Unary { rhs: e, .. }
        | Expr::Try(e)
        | Expr::Field { base: e, .. }
        | Expr::OkVal(Some(e))
        | Expr::ErrVal(e)
        | Expr::IsPattern { scrutinee: e, .. }
        | Expr::NumericConversion { receiver: e, .. } => {
            expr_contains_wire_try_decode(module, wire_structs, *e)
        }
        Expr::Binary { lhs, rhs, .. } => {
            expr_contains_wire_try_decode(module, wire_structs, *lhs)
                || expr_contains_wire_try_decode(module, wire_structs, *rhs)
        }
        _ => false,
    }
}

fn extract_negated_wire_try_decode(
    module: &Module,
    wire_structs: &BTreeSet<String>,
    expr_id: ExprId,
) -> Option<(String, String)> {
    let inner = match module.arena.expr(expr_id) {
        Expr::Grouped(g) => return extract_negated_wire_try_decode(module, wire_structs, *g),
        Expr::Unary {
            op: UnaryOp::Not,
            rhs,
        } => {
            let mut cur = *rhs;
            while let Expr::Grouped(g) = module.arena.expr(cur) {
                cur = *g;
            }
            cur
        }
        _ => return None,
    };
    if let Expr::Call { callee, args } = module.arena.expr(inner) {
        if let Expr::Field { base, field } = module.arena.expr(*callee) {
            if module.arena.text.resolve(*field) == "TryDecode"
                && (args.len() == 2 || args.len() == 3)
            {
                if let (Expr::Ident(ty_sym), Expr::OutVar(out_sym)) = (
                    module.arena.expr(*base),
                    module.arena.expr(*args.last().unwrap()),
                ) {
                    let ty_name = module.arena.text.resolve(*ty_sym).to_string();
                    if wire_structs.contains(&ty_name) {
                        return Some((ty_name, module.arena.text.resolve(*out_sym).to_string()));
                    }
                }
            }
        }
    }
    None
}

fn extract_try_get(module: &Module, expr_id: ExprId) -> Option<(String, String, bool)> {
    let (inner, negated) = match module.arena.expr(expr_id) {
        Expr::Unary {
            op: UnaryOp::Not,
            rhs,
        } => (*rhs, true),
        Expr::Grouped(g) => return extract_try_get(module, *g),
        _ => (expr_id, false),
    };
    if let Expr::Call { callee, args } = module.arena.expr(inner) {
        if let Expr::Field { base, field } = module.arena.expr(*callee) {
            if matches!(module.arena.text.resolve(*field), "TryGet" | "TryGetAt") && args.len() == 2
            {
                if let (Expr::Ident(reg), Expr::OutVar(outv)) =
                    (module.arena.expr(*base), module.arena.expr(args[1]))
                {
                    return Some((
                        module.arena.text.resolve(*reg).to_string(),
                        module.arena.text.resolve(*outv).to_string(),
                        negated,
                    ));
                }
            }
        }
    }
    None
}

fn block_returns(
    stmts: &[StmtId],
    module: &Module,
    comptime_branches: &BTreeMap<StmtId, bool>,
) -> bool {
    for &sid in stmts {
        match module.arena.stmt(sid) {
            Stmt::Return(_) | Stmt::Break | Stmt::Continue => return true,
            Stmt::Wrapping(body) | Stmt::Saturating(body) => {
                if block_returns(body, module, comptime_branches) {
                    return true;
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } if module.arena.comptime_if_stmts.contains(&sid) => {
                let selected = comptime_branches.get(&sid).copied().unwrap_or(false);
                if block_returns(
                    if selected { then_body } else { else_body },
                    module,
                    comptime_branches,
                ) {
                    return true;
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } if !else_body.is_empty()
                && block_returns(then_body, module, comptime_branches)
                && block_returns(else_body, module, comptime_branches) =>
            {
                return true;
            }
            Stmt::Switch { arms, .. }
                if !arms.is_empty()
                    && arms
                        .iter()
                        .all(|a| block_returns(&a.body, module, comptime_branches)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use dekker_front::parser::parse_module;

    #[test]
    fn type_mismatch_human_output_names_types_and_repair() {
        let src = "namespace Bad.Types;\ni32 Main() {\n    u64 x = \"hello\";\n    return 0;\n}\n";
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        typecheck_module(&module, &mut diags);
        let rendered = diags.to_human_with_source("ledger.dk", Some(src));
        assert!(
            rendered.contains("cannot initialize `x` of type `u64` with value of type `str`"),
            "{rendered}"
        );
        assert!(rendered.contains("\"hello\""), "{rendered}");
        assert!(rendered.contains('^'), "{rendered}");
        assert!(
            rendered.contains("= help: change the initializer to a `u64`"),
            "{rendered}"
        );
        assert!(rendered.contains("= repair: u64 x = 0;"), "{rendered}");
    }

    #[test]
    fn constants_are_typed_and_inactive_comptime_branch_is_not_checked() {
        let src = "namespace Comptime.Check; const u8 Letter = 'A'; i32 Main() { const u8 letter = Letter; comptime if (letter == 'A') { return 0; } else { return missingName; } }";
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let info = typecheck_module(&module, &mut diags);
        let branch = *module.arena.comptime_if_stmts.iter().next().unwrap();
        let local = *module.arena.const_stmts.iter().next().unwrap();
        assert_eq!(info.const_values.get("Letter"), Some(&ConstValue::Int(65)));
        assert_eq!(info.branches.get(&branch), Some(&true));
        let (value, ty) = info.local_const_values.get(&local).unwrap();
        assert_eq!(*value, ConstValue::Int(65));
        assert_eq!(ty.name, "u8");
        assert!(!diags.has_errors(), "{}", diags.to_human("comptime.dk"));
    }

    #[test]
    fn const_bindings_are_not_writable_or_out_arguments() {
        let src = "namespace Comptime.ConstWrite; const u8 Letter = 1; void Mutate(out u8 value) { value = 2; } void Main() { const u8 letter = 1; letter = 2; Mutate(letter); Letter = 3; Mutate(Letter); }";
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        typecheck_module(&module, &mut diags);
        let errors = diags.items().iter().filter(|d| d.code == "DK-E306").count();
        assert_eq!(errors, 4, "{}", diags.to_human("const-write.dk"));
    }

    #[test]
    fn integer_widths_are_exact_and_literals_are_range_checked() {
        let src = "namespace Numeric.Strict; void Main() { u64 wide = 1; u32 narrow = wide; i32 signedValue = 1; u32 unsignedValue = signedValue; u8 tooLarge = 300; u32 negative = -1; }";
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        typecheck_module(&module, &mut diags);
        let errors = diags
            .items()
            .iter()
            .filter(|diagnostic| diagnostic.code == "DK-E303")
            .count();
        assert_eq!(errors, 4, "{}", diags.to_human("strict-numeric.dk"));
    }

    #[test]
    fn f64_binary_and_unary_arithmetic_preserve_width() {
        let src = "namespace Numeric.Float; f64 Add(f64 left, f64 right) { f64 sum = left + right; return sum; } f64 Multiply(f64 left, f64 right) { return left * right; } f64 Negate(f64 value) { return -value; } f32 ExplicitF32() { return 1.0f; } f64 UnsuffixedLiteral() { return 1.0; }";
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        typecheck_module(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("float-width.dk"));
    }

    #[test]
    fn print_builtin_and_arena_mark_restore_typecheck_strictly() {
        let ok_src = r#"//! Zero-boilerplate script entry
void Main() {
    using var scratch = Arena.Scratch(16KB);
    var mark = scratch.Mark();
    scratch.AppendStr("hello");
    scratch.Restore(mark);
    Print("ok");
    Print(true);
    Print(42);
    Print(-7);
    Print(3.5);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        typecheck_module(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ok_p14a.dk"));
        let formatted = crate::fmt::format_source(ok_src).expect("format ok_p14a");
        assert!(
            !formatted.contains("namespace App;"),
            "fmt must not inject namespace on script entry:\n{formatted}"
        );
        assert_eq!(
            crate::fmt::format_source(&formatted).expect("reformat"),
            formatted
        );

        let bad_src = r#"namespace Bad.P14A;
struct Pair { u32 A; }
void Main() {
    using var scratch = Arena.Scratch(16KB);
    Pair p = Pair { A = 1 };
    Print(p);
    Print();
    var m = scratch.Mark(1);
    scratch.Restore("nope");
    scratch.Restore();
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        typecheck_module(&bad_mod, &mut bad_diags);
        let e303 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E303")
            .count();
        let e304 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E304")
            .count();
        assert_eq!(e303, 2, "{}", bad_diags.to_human("bad_p14a.dk"));
        assert_eq!(e304, 3, "{}", bad_diags.to_human("bad_p14a.dk"));
    }

    #[test]
    fn range_for_defer_struct_defaults_and_spawn_default_typecheck_and_format() {
        let ok_src = r#"namespace Ok.P14B;

struct Point {
    u32 X;
    u32 Y;
}

region Nodes[16] {
    u32 Value;
}

void Main() {
    using var nodes = Nodes.Init();
    var id = nodes.SpawnDefault();
    var p = Point { X = 7, .. };
    var zero = Point { .. };
    u8 limit = 255;
    for (var i in 0..limit) {
        defer {
            Print(i);
        }
        if (i == 2) {
            break;
        }
    }
    defer {
        for (var j in 0..3) {
            if (j == 1) {
                break;
            }
        }
    }
    Print(p.X);
    Print(zero.Y);
    nodes.Destroy(id);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        typecheck_module(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ok_p14b.dk"));
        let formatted = crate::fmt::format_source(ok_src).expect("format ok_p14b");
        assert!(formatted.contains("for (var i in 0..limit) {"));
        assert!(formatted.contains("defer {"));
        assert!(formatted.contains("Point { X = 7, .. }"));
        assert!(formatted.contains("Point { .. }"));
        assert_eq!(
            crate::fmt::format_source(&formatted).expect("reformat ok_p14b"),
            formatted
        );

        let bad_src = r#"namespace Bad.P14B;
enum E : u8 { Fail = 1 }
variant region Kind[8] { case A { u32 X; } }
u32 ! E Fallible() { return err E.Fail; }
u32 ! E Main() {
    using var k = Kind.Init();
    var kid = k.SpawnDefault();
    u32 lo = 0;
    u64 hi = 4;
    for (var i in lo..hi) {
        defer {
            break;
        }
    }
    defer {
        var v = Fallible()?;
        return ok v;
    }
    k.Destroy(kid);
    return ok 0;
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        typecheck_module(&bad_mod, &mut bad_diags);
        assert!(
            bad_diags.items().iter().any(|d| d.code == "DK-E308"),
            "expected DK-E308 for variant SpawnDefault:\n{}",
            bad_diags.to_human("bad_p14b.dk")
        );
        assert!(
            bad_diags.items().iter().any(|d| d.code == "DK-E303"),
            "expected DK-E303 for mismatched range bounds:\n{}",
            bad_diags.to_human("bad_p14b.dk")
        );
        let e309 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E309")
            .count();
        assert_eq!(e309, 3, "{}", bad_diags.to_human("bad_p14b.dk"));
    }

    #[test]
    fn switch_expr_and_bidirectional_inference_typecheck_and_format() {
        let ok_src = r#"namespace Ok.P14C;

enum MathErr : u8 {
    DivZero = 1,
}

enum Color : u8 {
    Red = 1,
    Blue = 2,
}

struct Point {
    u32 X;
    u32 Y;
}

struct Boxed {
    Point Center;
    u32? Tag;
}

Point MakePoint(u32 x) {
    return { X = x, .. };
}

u32 SumPoint(Point p) {
    return p.X + p.Y;
}

u32 ! MathErr SafeDiv(u32 a, u32 b) {
    return switch (b == 0) {
        case true: err MathErr.DivZero;
        case false: ok a / b;
    };
}

void Main() {
    Point p = { X = 5, .. };
    Point? maybePt = { X = 2, Y = 3 };
    Boxed b = { Center = { X = 1, .. }, Tag = none };
    u32 sum = SumPoint({ X = 3, Y = 4 });
    u32 ! MathErr localRes = ok 10;
    var inferredRes = switch (sum > 0) {
        case true: ok p.X;
        case false: err MathErr.DivZero;
    };
    var inferredOpt = switch (sum > 0) {
        case true: none;
        case false: p.X;
    };
    var fromOpt = switch (maybePt) {
        case some var pt: pt.X + pt.Y;
        case none: 0;
    };
    var fromRes = switch (SafeDiv(20, 4)) {
        case ok var q: switch (inferredOpt) {
            case some var v: q + v;
            case none: q;
        };
        case err var e: 99;
    };
    Color c = Color.Red;
    var fromEnum = switch (c) {
        case Color.Red: 1;
        case Color.Blue: 2;
    };
    switch (inferredRes) {
        case ok var okVal: {
            Print(okVal);
        }
        case err var errVal: {
            Print(errVal == MathErr.DivZero);
        }
    }
    Print(MakePoint(1).X + b.Center.X + fromOpt + fromRes + fromEnum);
    Print(localRes is ok);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        let dir = crate::lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ok_p14c.dk"));
        assert!(!dir.resolved_struct_lits.is_empty());
        let formatted = crate::fmt::format_source(ok_src).expect("format ok_p14c");
        assert!(formatted.contains("return { X = x, .. };"));
        assert!(formatted.contains("case some var pt:"));
        assert!(formatted.contains("case err var e:"));
        assert_eq!(
            crate::fmt::format_source(&formatted).expect("reformat ok_p14c"),
            formatted
        );

        let bad_src = r#"namespace Bad.P14C;
enum ErrCode : u8 { Bad = 1 }
enum Kind : u8 { A = 1, B = 2 }
struct Pt { u32 X; }
u32 ! ErrCode GetRes() { return ok 1; }
void Main() {
    var untyped = { X = 1 };
    var uninferredOk = ok 1;
    u32? opt = none;
    var missNone = switch (opt) {
        case some var v: v;
    };
    var missErr = switch (GetRes()) {
        case ok var v: v;
    };
    Kind k = Kind.A;
    var missEnum = switch (k) {
        case Kind.A: 1;
    };
    u32 n = 5;
    var missDefault = switch (n) {
        case 1: 10;
    };
    u8 small = 1;
    var mismatchArms = switch (n == 5) {
        case true: small;
        case false: "nope";
    };
    var oobArm = switch (n == 5) {
        case true: 300;
        case false: small;
    };
    Print(untyped);
    Print(uninferredOk);
    Print(missNone);
    Print(missErr);
    Print(missEnum);
    Print(missDefault);
    Print(mismatchArms);
    Print(oobArm);
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        crate::lower_to_dir(&bad_mod, &mut bad_diags);
        let e320 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E320")
            .count();
        let e303 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E303")
            .count();
        assert_eq!(e320, 4, "{}", bad_diags.to_human("bad_p14c.dk"));
        assert!(e303 >= 4, "{}", bad_diags.to_human("bad_p14c.dk"));
    }

    #[test]
    fn interpolated_strings_typecheck_format_and_reject_hidden_alloc() {
        let ok_src = r#"namespace Ok.P15A;

struct Pair {
    u32 A;
    u32 B;
}

void Main() {
    using var scratch = Arena.Scratch(16KB);
    u32 id = 7;
    i32 delta = -5;
    f64 ratio = 2.5;
    bool active = true;
    str staticMsg = $"literal {{braces}}";
    Print($"User {id}: {delta} ({ratio}, {active})");
    scratch.Append($"User {id}: ");
    scratch.Append($"{delta}");
    var formatted = scratch.Format($"tag={id + 1}, nested={scratch.Format($"v={Pair { A = 3, .. }.A}")}");
    Print(staticMsg);
    Print(formatted);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        crate::lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ok_p15a.dk"));
        let formatted = crate::fmt::format_source(ok_src).expect("format ok_p15a");
        assert!(formatted.contains("$\"literal {{braces}}\""));
        assert!(formatted.contains("Print($\"User {id}: {delta} ({ratio}, {active})\");"));
        assert_eq!(
            crate::fmt::format_source(&formatted).expect("reformat ok_p15a"),
            formatted
        );

        let bad_src = r#"namespace Bad.P15A;
struct Pair { u32 A; }
void Main() {
    u32 id = 1;
    Pair p = { A = 1 };
    str leaked = $"User {id}";
    Print($"bad={p}");
    Print(leaked);
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        crate::lower_to_dir(&bad_mod, &mut bad_diags);
        let e303 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E303")
            .count();
        assert_eq!(e303, 2, "{}", bad_diags.to_human("bad_p15a.dk"));
    }

    #[test]
    fn nonescaping_closures_typecheck_format_and_reject_escapes() {
        let ok_src = r#"namespace Ok.P15C;

u32 Apply(u32 x, fn(u32) -> u32 f) {
    return f(x);
}

T Fold<T>(T seed, u32 count, fn(T, u32) -> T combine) {
    var acc = seed;
    for (var i in 0..count) {
        acc = combine(acc, i);
    }
    return acc;
}

void Repeat(u32 count, fn(u32) -> void body) {
    for (var i in 0..count) {
        body(i);
    }
}

void Main() {
    u32 factor = 3;
    fn(u32, u32) -> u32 add = (a, b) => a + b;
    var scaled = Apply(5, x => x * factor);
    var sum = Fold<u32>(0, 5, (acc, i) => acc + i);
    u32 total = 0;
    Repeat(4, (u32 i) => {
        if (i > 0) {
            total += i * 2;
        }
    });
    Print(add(scaled, sum) + total);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        crate::lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ok_p15c.dk"));
        let formatted = crate::fmt::format_source(ok_src).expect("format ok_p15c");
        assert!(formatted.contains("fn(u32) -> u32 f"));
        assert!(formatted.contains("(a, b) => a + b"));
        assert!(formatted.contains("if (i > 0) { total += i * 2; }"));
        assert_eq!(
            crate::fmt::format_source(&formatted).expect("reformat ok_p15c"),
            formatted
        );

        let bad_src = r#"namespace Bad.P15C;

region Items[8] {
    u32 Val;
}

struct BoxedCb {
    fn(u32) -> u32 Cb;
    u32 ! fn(u32) -> u32 Wrapped;
}

columns BadCols {
    fn(u32) -> u32 ColCb;
}

region CbTable[8] {
    fn(u32) -> u32 Handler;
    include BadCols;
}

variant region VarCb[8] {
    case A {
        fn(u32) -> u32 CaseCb;
    }
}

fn(u32) -> u32 EscapeReturn() {
    return (u32 x) => x + 1;
}

u32 ! fn(u32) -> u32 EscapeWrapped() {
    return err (u32 x) => x + 1;
}

u32 Apply(u32 x, fn(u32) -> u32 f) {
    return f(x);
}

u32 ReadOnlyRegion(in Items r, fn(Items) -> u32 cb) {
    return cb(r);
}

void Main() {
    var untyped = (a, b) => a + b;
    fn(u32) -> u32 cb = x => x + 1;
    cb = x => x + 2;
    u32 badArity = Apply(1, (a, b) => a + b);
    var dup = (u32 a, u32 a) => a;
    fn(u32) -> u32 fromSwitch = switch (true) {
        case true: x => x + 1;
        case false: x => x + 2;
    };
    parallel {
        cb(1);
        cb(2);
    }
    Print(badArity);
    Print(cb(1));
    Print(untyped(1, 2));
    Print(dup(1, 2));
    Print(fromSwitch(1));
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        crate::lower_to_dir(&bad_mod, &mut bad_diags);
        let e303 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E303")
            .count();
        let e501 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E501")
            .count();
        let e306 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .count();
        let e211 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E211")
            .count();
        assert!(
            e303 >= 11,
            "expected >= 11 DK-E303 closure diagnostics, got {}:\n{}",
            e303,
            bad_diags.to_human("bad_p15c.dk")
        );
        assert!(e501 >= 2, "expected DK-E501 for closure call in parallel");
        assert!(
            e306 >= 1,
            "expected DK-E306 for `in` region passed to closure"
        );
        assert!(
            e211 >= 1,
            "expected DK-E211 for duplicate closure parameter"
        );
    }

    #[test]
    fn dimensional_unit_algebra_verifies_exponents_and_rejects_mismatches() {
        let ok_src = r#"namespace Ok.P16A;

unit m;
unit s;
unit kg;
unit mps = m / s;
unit mps2 = m / s^2;
unit Newton = kg * m / (s * s);
unit Joule = Newton * m;
unit Hz = 1 / s;

struct Motion {
    f32<m> Dist;
    f32<mps> Vel;
}

f32<mps> Speed(f32<m> dist, f32<s> dt) {
    return dist / dt;
}

f32<Joule> Work(f32<kg> mass, f32<mps2> accel, f32<m> dist) {
    f32<Newton> force = mass * accel;
    return force * dist;
}

void Main() {
    f32<m> d = 100.0f<m>;
    f32<s> t = 4.0f<s>;
    f32<mps> v = Speed(d, t);
    f32<m/s> vInline = d / t;
    f32<m> traveled = v * t;
    traveled += vInline * t;
    traveled *= 2.0f;
    f32 ratio = traveled / d;
    f32<Hz> freq = 1.0f / t;
    f32<Joule> energy = Work(2.0f<kg>, 9.8f<m/s^2>, d);
    Motion mRec = { Dist = traveled, Vel = v };
    bool cmp = traveled > d && v == vInline;
    f32<m>? optD = none;
    f32<m> resolved = optD ?? 0.0f<m>;
    Print(ratio);
    Print(freq);
    Print(energy);
    Print(mRec.Dist);
    Print(cmp);
    Print(resolved);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        crate::lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ok_p16a.dk"));

        let bad_src = r#"namespace Bad.P16A;

unit m;
unit s;
unit mps = m / s;
unit CycA = CycB * m;
unit CycB = CycA / m;

struct Pos {
    f32<m> X;
}

f32<m> BadRet(f32<mps> v) {
    return v;
}

void TakeMeters(f32<m> x) {
    Print(x);
}

void Main() {
    f32<m> d = 10.0f<m>;
    f32<s> t = 2.0f<s>;
    f32<m> badInit = 5.0f;
    f32<m> badAdd = d + t;
    bool badCmp = d < t;
    d *= t;
    TakeMeters(t);
    Pos p = { X = t };
    f32<unknownUnit> u = 1.0f;
    u32<m> intUnit = 1;
    f32<m>? optM = none;
    f32<m> badCoal = optM ?? 1.0f<s>;
    Print(badInit);
    Print(badAdd);
    Print(badCmp);
    Print(p.X);
    Print(u);
    Print(intUnit);
    Print(badCoal);
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        crate::lower_to_dir(&bad_mod, &mut bad_diags);
        let e312 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E312")
            .count();
        assert!(
            e312 >= 11,
            "expected >= 11 DK-E312 unit diagnostics, got {}:\n{}",
            e312,
            bad_diags.to_human("bad_p16a.dk")
        );
    }

    #[test]
    fn direct_unit_suffixes_infer_scale_and_reject_fractional_int_truncation() {
        let ok_src = r#"namespace Ok.DirectUnits;

unit F;
unit Em;

void TakeF64Ns(f64<ns> v) {
    Print(v);
}

void Main() {
    using var a = Arena.Scratch(16KB);
    using var b = Arena.Scratch(2.5KiB);
    using var c = Arena.Scratch(0x40KB);
    u64<Hz> freq = 2.4GHz;
    u64<Hz> sciFreq = 1e9Hz;
    u64<us> delay = 250us;
    u64<s> sec = 30s;
    u64<ms> binMs = 0b1010ms;
    u64<B> hexBytes = 0x1000<B>;
    u64<ns> sciNs = 1e-9s;
    u64<fs> ultra = 1fs;
    u64<F> cap = 1F;
    u64<Em> dist = 1Em;
    var t = 1.5ns;
    TakeF64Ns(t);
    u64<ps> exactPs = 1.5ns;
    Print(a.UsedBytes);
    Print(b.UsedBytes);
    Print(c.UsedBytes);
    Print(freq);
    Print(sciFreq);
    Print(delay);
    Print(sec);
    Print(binMs);
    Print(hexBytes);
    Print(sciNs);
    Print(ultra);
    Print(cap);
    Print(dist);
    Print(exactPs);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        crate::lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "direct unit suffixes should typecheck cleanly:\n{}",
            diags.to_human("direct_units.dk")
        );

        let bad_src = r#"namespace Bad.DirectUnits;

void Main() {
    u64<ns> t = 1.5ns;
    Print(t);
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        crate::lower_to_dir(&bad_mod, &mut bad_diags);
        assert!(
            bad_diags.items().iter().any(|d| d.code == "DK-E312"),
            "expected DK-E312 for non-integer `u64<ns> t = 1.5ns;`, got:\n{}",
            bad_diags.to_human("bad_direct_units.dk")
        );
    }

    #[test]
    fn wrapping_saturating_blocks_and_named_bitwise_methods_typecheck() {
        let ok_src = r#"namespace Ok.ArithModes;

[Wrapping]
u32 WrapFn(u32 a, u32 b) {
    return (a * b) + 1;
}

[Saturating]
u32 SatFn(u32 a, u32 b) {
    return a + b;
}

u32 Modes(u32 x, u32 y) {
    u32 acc = 0;
    wrapping {
        acc = (x + y) - 1;
    }
    saturating {
        acc = acc + y;
    }
    u32 m = x.WrapAdd(y).WrapSub(1).WrapMul(3).WrapShl(2);
    u32 s = x.SatAdd(y).SatSub(1).SatMul(2);
    u32 b = x.Xor(y).RotLeft(3).RotRight(1);
    u32 bits = b.LeadingZeros() + b.TrailingZeros() + b.PopCount();
    return acc.WrapAdd(m).WrapAdd(s).WrapAdd(bits);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        crate::lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "wrapping/saturating blocks and scalar bitwise methods should typecheck:\n{}",
            diags.to_human("arith_modes.dk")
        );
    }
}
