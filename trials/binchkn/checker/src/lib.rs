//! Binchkn (`/bin/chkn`) Freeze 0.2 Modular Semantic Checker Reference Crate.
//!
//! Enforces:
//! - `E_LINK_FORGERY`: Rejects integer-to-handle casts, numeric literals, and raw `Link` construction.
//! - `E_BRAND_ESCAPE`: Rank-2 existential `@G` pool-scope confinement (no handle outlives its pool).
//! - `E_BRAND_MISMATCH` & `E_DEAD_POOL_DEREF`: Rejects cross-pool handle confusion and dead-pool `~>`.
//! - `E_SECOND_CLASS_ESCAPE`: Forbids storing `in` / `inout` borrows in structs, containers, or returns.
//! - `E_ALIAS_OVERLAP` & `E_IMMUT_MUTATION`: Second-Class Disjoint Syntactic Access-Path Borrow Checker.
//! - `E_USE_AFTER_MOVE`: Affine `iso` consumption tracking across straight-line statements, branches, and loops.
//! - `E_UNIT_MISMATCH` & `E_CAP_ESCALATION`: Abelian physical unit algebra and call-graph `using [...]` checks.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagCode {
    LinkForgery,
    BrandEscape,
    BrandMismatch,
    DeadPoolDeref,
    SecondClassEscape,
    AliasOverlap,
    ImmutMutation,
    UseAfterMove,
    UnitMismatch,
    CapEscalation,
}

impl DiagCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LinkForgery => "E_LINK_FORGERY",
            Self::BrandEscape => "E_BRAND_ESCAPE",
            Self::BrandMismatch => "E_BRAND_MISMATCH",
            Self::DeadPoolDeref => "E_DEAD_POOL_DEREF",
            Self::SecondClassEscape => "E_SECOND_CLASS_ESCAPE",
            Self::AliasOverlap => "E_ALIAS_OVERLAP",
            Self::ImmutMutation => "E_IMMUT_MUTATION",
            Self::UseAfterMove => "E_USE_AFTER_MOVE",
            Self::UnitMismatch => "E_UNIT_MISMATCH",
            Self::CapEscalation => "E_CAP_ESCALATION",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemaError {
    pub code: DiagCode,
    pub line: u32,
    pub message: String,
}

impl fmt::Display for SemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: [{}] {}", self.line, self.code.as_str(), self.message)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassMode {
    Val,
    In,
    InOut,
    Iso,
    Secret,
}

impl PassMode {
    #[must_use]
    pub const fn is_second_class_borrow(self) -> bool {
        matches!(self, Self::In | Self::InOut)
    }

    #[must_use]
    pub const fn requires_exclusive_access(self) -> bool {
        matches!(self, Self::InOut | Self::Iso)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitVec(pub BTreeMap<String, i32>);

impl UnitVec {
    #[must_use]
    pub fn dimensionless() -> Self {
        Self(BTreeMap::new())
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Unit,
    Bool,
    Int { bits: u16, signed: bool, units: UnitVec },
    Float { bits: u16, units: UnitVec },
    Link { schema: String, brand: String, bits: u8 },
    Topology { schema: String, brand: String },
    Option(Box<Type>),
    Schema { name: String, brand: Option<String>, state: Option<String> },
    Borrowed { mode: PassMode, inner: Box<Type> },
}

impl Type {
    #[must_use]
    pub fn is_numeric(&self) -> bool {
        matches!(self, Self::Int { .. } | Self::Float { .. })
    }

    #[must_use]
    pub fn is_link_or_opt_link(&self) -> bool {
        match self {
            Self::Link { .. } => true,
            Self::Option(inner) => inner.is_link_or_opt_link(),
            _ => false,
        }
    }

    #[must_use]
    pub fn link_brand(&self) -> Option<(&str, &str)> {
        match self {
            Self::Link { schema, brand, .. } => Some((schema.as_str(), brand.as_str())),
            Self::Option(inner) => inner.link_brand(),
            _ => None,
        }
    }

    pub fn collect_brands<'a>(&'a self, out: &mut BTreeSet<&'a str>) {
        match self {
            Self::Link { brand, .. } | Self::Topology { brand, .. } => {
                out.insert(brand.as_str());
            }
            Self::Schema { brand: Some(b), .. } => {
                out.insert(b.as_str());
            }
            Self::Option(inner) | Self::Borrowed { inner, .. } => inner.collect_brands(out),
            _ => {}
        }
    }

    /// Verify that a type may be stored in a first-class slot (schema field, local, or return).
    ///
    /// # Errors
    ///
    /// Returns [`SemaError`] with [`DiagCode::SecondClassEscape`] if a second-class `in` or
    /// `inout` borrow appears directly or nested inside `Option`.
    pub fn check_storable(&self, line: u32, where_desc: &str) -> Result<(), SemaError> {
        match self {
            Self::Borrowed { mode, .. } if mode.is_second_class_borrow() => Err(SemaError {
                code: DiagCode::SecondClassEscape,
                line,
                message: format!("second-class borrow '{mode:?}' cannot appear in {where_desc}"),
            }),
            Self::Option(inner) => inner.check_storable(line, where_desc),
            _ => Ok(()),
        }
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
        Self { root: root.to_owned(), steps: Vec::new() }
    }

    #[must_use]
    pub fn field(mut self, name: &str) -> Self {
        self.steps.push(PathStep::Field(name.to_owned()));
        self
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
}

#[derive(Debug, Clone)]
pub struct SchemaDecl {
    pub name: String,
    pub brand_param: Option<String>,
    pub fields: BTreeMap<String, Type>,
}

#[derive(Debug, Clone)]
pub struct ParamDecl {
    pub name: String,
    pub mode: PassMode,
    pub ty: Type,
}

#[derive(Debug, Clone)]
pub enum Expr {
    IntLit { val: i64, units: UnitVec, line: u32 },
    Var { path: AccessPath, pass_mode: Option<PassMode>, line: u32 },
    RawLinkForge { line: u32 },
    Some(Box<Expr>, u32),
    NoneLit(u32),
    Add(Box<Expr>, Box<Expr>, u32),
    Mul(Box<Expr>, Box<Expr>, u32),
    PoolMint { pool_var: String, init: Box<Expr>, line: u32 },
    PoolGet { pool_var: String, handle: Box<Expr>, mutable: bool, line: u32 },
    LinkDeref { handle: Box<Expr>, field: String, line: u32 },
    MorphState { base_var: String, next_state: String, field_args: Vec<Expr>, line: u32 },
    Call { callee: String, args: Vec<Expr>, line: u32 },
    EffectCall { effect: String, op: String, args: Vec<Expr>, line: u32 },
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let { name: String, mutable: bool, ann: Option<Type>, init: Expr, line: u32 },
    Assign { target: AccessPath, rhs: Expr, line: u32 },
    LinkStore { handle: Expr, field: String, rhs: Expr, line: u32 },
    TopologyScope { pool_name: String, schema: String, body: Vec<Stmt>, line: u32 },
    If { cond: Expr, then_body: Vec<Stmt>, else_body: Vec<Stmt>, line: u32 },
    Loop { body: Vec<Stmt>, line: u32 },
    ExprStmt(Expr),
    Return(Option<Expr>, u32),
}

#[derive(Debug, Clone)]
pub struct FnDecl {
    pub name: String,
    pub brand_params: Vec<String>,
    pub params: Vec<ParamDecl>,
    pub ret_ty: Type,
    pub explicit_caps: Option<BTreeSet<String>>,
    pub body: Vec<Stmt>,
    pub line: u32,
}

#[derive(Debug, Clone, Default)]
pub struct ModuleIr {
    pub module_ceiling_caps: Option<BTreeSet<String>>,
    pub schemas: BTreeMap<String, SchemaDecl>,
    pub functions: BTreeMap<String, FnDecl>,
}

#[derive(Debug, Clone)]
struct LocalVar {
    ty: Type,
    mutable: bool,
    is_iso: bool,
    scope_depth: usize,
}

#[derive(Debug, Clone)]
struct CheckedExpr {
    ty: Type,
    path: Option<AccessPath>,
    explicit_mode: Option<PassMode>,
}

/// Run the Freeze 0.2 modular semantic checker over `module` and return the transitively
/// inferred `OCap` effect set for every function.
///
/// # Errors
///
/// Returns [`SemaError`] on second-class borrow escapes, `Link[T @G]` forgery, existential `@G`
/// brand escapes/mismatches, dead-pool dereferences, overlapping `in`/`inout` access paths,
/// immutable mutations, linear `iso` use-after-move, unit mismatches, or ungranted capability
/// escalations.
pub fn verify_module_freeze02(module: &ModuleIr) -> Result<BTreeMap<String, BTreeSet<String>>, SemaError> {
    for s in module.schemas.values() {
        for (fname, fty) in &s.fields {
            fty.check_storable(1, &format!("schema field '{}.{fname}'", s.name))?;
        }
    }
    for f in module.functions.values() {
        f.ret_ty.check_storable(f.line, &format!("return type of '{}'", f.name))?;
        for p in &f.params {
            if let Type::Option(inner) = &p.ty {
                inner.check_storable(f.line, &format!("parameter '{}' of '{}'", p.name, f.name))?;
            }
        }
    }

    let mut direct_caps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut call_edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for f in module.functions.values() {
        let mut ctx = FnCheckCtx::new(module, f);
        ctx.check_stmts(&f.body)?;
        direct_caps.insert(f.name.clone(), ctx.used_effects);
        call_edges.insert(f.name.clone(), ctx.callees);
    }

    let mut changed = true;
    while changed {
        changed = false;
        let names: Vec<String> = module.functions.keys().cloned().collect();
        for name in names {
            let callees = call_edges.get(&name).cloned().unwrap_or_default();
            let mut add = BTreeSet::new();
            for c in callees {
                if let Some(cf) = module.functions.get(&c) {
                    if let Some(exp) = &cf.explicit_caps {
                        add.extend(exp.iter().cloned());
                    } else if let Some(inf) = direct_caps.get(&c) {
                        add.extend(inf.iter().cloned());
                    }
                }
            }
            let entry = direct_caps.entry(name).or_default();
            let before = entry.len();
            entry.extend(add);
            if entry.len() > before {
                changed = true;
            }
        }
    }

    for f in module.functions.values() {
        let used = direct_caps.get(&f.name).cloned().unwrap_or_default();
        let allowed = f
            .explicit_caps
            .clone()
            .or_else(|| module.module_ceiling_caps.clone())
            .unwrap_or_default();
        if let Some(ungranted) = used.difference(&allowed).next() {
            return Err(SemaError {
                code: DiagCode::CapEscalation,
                line: f.line,
                message: format!("function '{}' invokes ungranted capability '{ungranted}'", f.name),
            });
        }
    }

    Ok(direct_caps)
}

struct FnCheckCtx<'a> {
    module: &'a ModuleIr,
    func: &'a FnDecl,
    scope_depth: usize,
    locals: BTreeMap<String, LocalVar>,
    consumed_iso: BTreeSet<String>,
    loop_iso_floor: Option<usize>,
    live_pools: BTreeMap<String, (String, bool, usize)>,
    existential_brands: BTreeMap<String, usize>,
    used_effects: BTreeSet<String>,
    callees: BTreeSet<String>,
}

impl<'a> FnCheckCtx<'a> {
    fn new(module: &'a ModuleIr, func: &'a FnDecl) -> Self {
        let mut locals = BTreeMap::new();
        let mut live_pools = BTreeMap::new();
        for p in &func.params {
            let is_mut = matches!(p.mode, PassMode::InOut | PassMode::Iso);
            let is_iso = p.mode == PassMode::Iso;
            if let Type::Topology { schema, brand } = &p.ty {
                live_pools.insert(brand.clone(), (schema.clone(), is_mut, 1));
            }
            locals.insert(
                p.name.clone(),
                LocalVar { ty: p.ty.clone(), mutable: is_mut, is_iso, scope_depth: 1 },
            );
        }
        Self {
            module,
            func,
            scope_depth: 1,
            locals,
            consumed_iso: BTreeSet::new(),
            loop_iso_floor: None,
            live_pools,
            existential_brands: BTreeMap::new(),
            used_effects: BTreeSet::new(),
            callees: BTreeSet::new(),
        }
    }

    fn check_no_brand_escape(&self, ty: &Type, target_depth: usize, line: u32, action: &str) -> Result<(), SemaError> {
        let mut brands = BTreeSet::new();
        ty.collect_brands(&mut brands);
        for b in brands {
            if let Some(&minted_at) = self.existential_brands.get(b) {
                if target_depth < minted_at {
                    return Err(SemaError {
                        code: DiagCode::BrandEscape,
                        line,
                        message: format!("existential pool brand '{b}' cannot escape topology scope via {action}"),
                    });
                }
            }
        }
        Ok(())
    }

    fn verify_assignable(target: &Type, actual: &Type, line: u32, ctx_desc: &str) -> Result<(), SemaError> {
        if target.is_link_or_opt_link() {
            if actual.is_numeric() || !actual.is_link_or_opt_link() {
                return Err(SemaError {
                    code: DiagCode::LinkForgery,
                    line,
                    message: format!("cannot forge Link handle from non-Link expression in {ctx_desc}"),
                });
            }
            if let (Some((_, tb)), Some((_, ab))) = (target.link_brand(), actual.link_brand()) {
                if !tb.is_empty() && !ab.is_empty() && tb != ab {
                    return Err(SemaError {
                        code: DiagCode::BrandMismatch,
                        line,
                        message: format!("pool brand mismatch in {ctx_desc}: expected '{tb}', got '{ab}'"),
                    });
                }
            }
            return Ok(());
        }

        match (target, actual) {
            (Type::Int { units: u1, .. }, Type::Int { units: u2, .. })
            | (Type::Float { units: u1, .. }, Type::Float { units: u2, .. })
                if u1 != u2 =>
            {
                return Err(SemaError {
                    code: DiagCode::UnitMismatch,
                    line,
                    message: format!("unit mismatch in {ctx_desc}: {u1:?} vs {u2:?}"),
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn consume_iso(&mut self, name: &str, line: u32) -> Result<(), SemaError> {
        if let Some(lv) = self.locals.get(name) {
            if !lv.is_iso {
                return Ok(());
            }
            if self.consumed_iso.contains(name) {
                return Err(SemaError {
                    code: DiagCode::UseAfterMove,
                    line,
                    message: format!("linear 'iso' binding '{name}' used after move"),
                });
            }
            if let Some(floor) = self.loop_iso_floor {
                if lv.scope_depth <= floor {
                    return Err(SemaError {
                        code: DiagCode::UseAfterMove,
                        line,
                        message: format!("outer linear 'iso' binding '{name}' cannot be consumed inside a loop"),
                    });
                }
            }
            self.consumed_iso.insert(name.to_owned());
        }
        Ok(())
    }

    fn check_var_live(&self, name: &str, line: u32) -> Result<&LocalVar, SemaError> {
        if self.consumed_iso.contains(name) {
            return Err(SemaError {
                code: DiagCode::UseAfterMove,
                line,
                message: format!("linear 'iso' binding '{name}' accessed after consumption"),
            });
        }
        self.locals.get(name).ok_or_else(|| SemaError {
            code: DiagCode::ImmutMutation,
            line,
            message: format!("unknown local '{name}'"),
        })
    }

    fn check_stmts(&mut self, stmts: &[Stmt]) -> Result<(), SemaError> {
        for s in stmts {
            self.check_stmt(s)?;
        }
        Ok(())
    }

    fn check_stmt(&mut self, stmt: &Stmt) -> Result<(), SemaError> {
        match stmt {
            Stmt::Let { name, mutable, ann, init, line } => {
                if let Some(t) = ann {
                    t.check_storable(*line, &format!("local '{name}'"))?;
                }
                let rhs = self.check_expr(init)?;
                if let Some(t) = ann {
                    Self::verify_assignable(t, &rhs.ty, *line, &format!("let '{name}'"))?;
                }
                if rhs.explicit_mode == Some(PassMode::Iso) {
                    if let Some(p) = &rhs.path {
                        if p.steps.is_empty() {
                            self.consume_iso(&p.root, *line)?;
                        }
                    }
                }
                let final_ty = ann.clone().unwrap_or(rhs.ty);
                let is_iso = rhs.explicit_mode == Some(PassMode::Iso);
                self.locals.insert(
                    name.clone(),
                    LocalVar { ty: final_ty, mutable: *mutable, is_iso, scope_depth: self.scope_depth },
                );
            }
            Stmt::Assign { target, rhs, line } => {
                let lv = self.check_var_live(&target.root, *line)?.clone();
                if !lv.mutable {
                    return Err(SemaError {
                        code: DiagCode::ImmutMutation,
                        line: *line,
                        message: format!("cannot mutate immutable binding '{}'", target.root),
                    });
                }
                let target_ty = self.resolve_path_type(&lv.ty, &target.steps);
                let r = self.check_expr(rhs)?;
                Self::verify_assignable(&target_ty, &r.ty, *line, "assignment")?;
                self.check_no_brand_escape(&r.ty, lv.scope_depth, *line, "outer variable assignment")?;
            }
            Stmt::LinkStore { handle, field, rhs, line } => {
                self.check_link_store_stmt(handle, field, rhs, *line)?;
            }
            Stmt::TopologyScope { pool_name, schema, body, line } => {
                self.check_topology_scope_stmt(pool_name, schema, body, *line)?;
            }
            Stmt::If { cond, then_body, else_body, .. } => {
                let _ = self.check_expr(cond)?;
                let base_c = self.consumed_iso.clone();
                let saved_locals = self.locals.clone();
                self.check_stmts(then_body)?;
                let mut joined = self.consumed_iso.clone();
                self.locals = saved_locals.clone();
                self.consumed_iso = base_c;
                self.check_stmts(else_body)?;
                joined.extend(self.consumed_iso.iter().cloned());
                self.locals = saved_locals;
                self.consumed_iso = joined;
            }
            Stmt::Loop { body, .. } => {
                let prev_floor = self.loop_iso_floor;
                self.loop_iso_floor = Some(prev_floor.map_or(self.scope_depth, |f| f.max(self.scope_depth)));
                let saved_locals = self.locals.clone();
                let res = self.check_stmts(body);
                self.locals = saved_locals;
                self.loop_iso_floor = prev_floor;
                res?;
            }
            Stmt::ExprStmt(e) => {
                let _ = self.check_expr(e)?;
            }
            Stmt::Return(opt_e, line) => {
                if let Some(e) = opt_e {
                    let r = self.check_expr(e)?;
                    if r.explicit_mode == Some(PassMode::Iso) {
                        if let Some(p) = &r.path {
                            if p.steps.is_empty() {
                                self.consume_iso(&p.root, *line)?;
                            }
                        }
                    }
                    self.check_no_brand_escape(&r.ty, 0, *line, "return")?;
                    Self::verify_assignable(&self.func.ret_ty, &r.ty, *line, "return")?;
                }
            }
        }
        Ok(())
    }

    fn check_link_store_stmt(&mut self, handle: &Expr, field: &str, rhs: &Expr, line: u32) -> Result<(), SemaError> {
        let h = self.check_expr(handle)?;
        let (schema_name, brand) = h.ty.link_brand().ok_or_else(|| SemaError {
            code: DiagCode::LinkForgery,
            line,
            message: "operator '~>' requires Link[T @G]".to_owned(),
        })?;
        let (_, pool_mut, pool_depth) = self
            .live_pools
            .get(brand)
            .map(|(_, m, d)| ("", *m, *d))
            .ok_or_else(|| SemaError {
                code: DiagCode::DeadPoolDeref,
                line,
                message: format!("no live topology pool for brand '{brand}'"),
            })?;
        if !pool_mut {
            return Err(SemaError {
                code: DiagCode::ImmutMutation,
                line,
                message: format!("cannot mutate through Link when pool '{brand}' is read-only"),
            });
        }
        let fty = self.resolve_schema_field(schema_name, field, brand);
        let r = self.check_expr(rhs)?;
        Self::verify_assignable(&fty, &r.ty, line, "link field store")?;
        self.check_no_brand_escape(&r.ty, pool_depth, line, "link field store")
    }

    fn check_topology_scope_stmt(
        &mut self,
        pool_name: &str,
        schema: &str,
        body: &[Stmt],
        line: u32,
    ) -> Result<(), SemaError> {
        let next_depth = self.scope_depth + 1;
        let ex_brand = format!("@G#{pool_name}_{line}");
        let saved_locals = self.locals.clone();
        let saved_pools = self.live_pools.clone();
        let saved_brands = self.existential_brands.clone();

        self.scope_depth = next_depth;
        self.existential_brands.insert(ex_brand.clone(), next_depth);
        self.live_pools.insert(ex_brand.clone(), (schema.to_owned(), true, next_depth));
        self.locals.insert(
            pool_name.to_owned(),
            LocalVar {
                ty: Type::Topology { schema: schema.to_owned(), brand: ex_brand },
                mutable: true,
                is_iso: false,
                scope_depth: next_depth,
            },
        );

        let res = self.check_stmts(body);
        self.locals = saved_locals;
        self.live_pools = saved_pools;
        self.existential_brands = saved_brands;
        self.scope_depth -= 1;
        res
    }

    fn resolve_schema_field(&self, schema_name: &str, field: &str, actual_brand: &str) -> Type {
        if let Some(s) = self.module.schemas.get(schema_name) {
            if let Some(fty) = s.fields.get(field) {
                return Self::subst_brand(fty, s.brand_param.as_deref(), actual_brand);
            }
        }
        Type::Unit
    }

    fn subst_brand(ty: &Type, formal: Option<&str>, actual: &str) -> Type {
        let Some(f) = formal else { return ty.clone() };
        match ty {
            Type::Link { schema, brand, bits } if brand == f => Type::Link {
                schema: schema.clone(),
                brand: actual.to_owned(),
                bits: *bits,
            },
            Type::Option(inner) => Type::Option(Box::new(Self::subst_brand(inner, formal, actual))),
            other => other.clone(),
        }
    }

    fn resolve_path_type(&self, base_ty: &Type, steps: &[PathStep]) -> Type {
        let mut cur = base_ty.clone();
        for st in steps {
            if let PathStep::Field(f) = st {
                if let Type::Schema { name, brand, .. } = &cur {
                    cur = self.resolve_schema_field(name, f, brand.as_deref().unwrap_or(""));
                }
            }
        }
        cur
    }

    fn check_expr(&mut self, expr: &Expr) -> Result<CheckedExpr, SemaError> {
        match expr {
            Expr::IntLit { units, .. } => Ok(CheckedExpr {
                ty: Type::Int { bits: 64, signed: true, units: units.clone() },
                path: None,
                explicit_mode: None,
            }),
            Expr::RawLinkForge { line } => Err(SemaError {
                code: DiagCode::LinkForgery,
                line: *line,
                message: "direct Link construction or integer-to-Link cast is forbidden in safe code".to_owned(),
            }),
            Expr::NoneLit(_) => Ok(CheckedExpr {
                ty: Type::Option(Box::new(Type::Link { schema: String::new(), brand: String::new(), bits: 64 })),
                path: None,
                explicit_mode: None,
            }),
            Expr::Some(inner, _) => {
                let c = self.check_expr(inner)?;
                Ok(CheckedExpr { ty: Type::Option(Box::new(c.ty)), path: None, explicit_mode: None })
            }
            Expr::Var { path, pass_mode, line } => {
                let lv = self.check_var_live(&path.root, *line)?.clone();
                if *pass_mode == Some(PassMode::InOut) && !lv.mutable {
                    return Err(SemaError {
                        code: DiagCode::ImmutMutation,
                        line: *line,
                        message: format!("cannot borrow immutable binding '{}' as 'inout'", path.root),
                    });
                }
                let ty = self.resolve_path_type(&lv.ty, &path.steps);
                Ok(CheckedExpr { ty, path: Some(path.clone()), explicit_mode: *pass_mode })
            }
            Expr::Add(a, b, line) => {
                let ca = self.check_expr(a)?;
                let cb = self.check_expr(b)?;
                Self::verify_assignable(&ca.ty, &cb.ty, *line, "'+'")?;
                Ok(CheckedExpr { ty: ca.ty, path: None, explicit_mode: None })
            }
            Expr::Mul(a, b, _) => {
                let ca = self.check_expr(a)?;
                let cb = self.check_expr(b)?;
                let ty = match (&ca.ty, &cb.ty) {
                    (Type::Int { bits, signed, units: u1 }, Type::Int { units: u2, .. }) => Type::Int {
                        bits: *bits,
                        signed: *signed,
                        units: u1.combine(u2, 1),
                    },
                    (Type::Float { bits, units: u1 }, Type::Float { units: u2, .. }) => Type::Float {
                        bits: *bits,
                        units: u1.combine(u2, 1),
                    },
                    _ => ca.ty,
                };
                Ok(CheckedExpr { ty, path: None, explicit_mode: None })
            }
            Expr::PoolMint { pool_var, init, line } => self.check_pool_mint_expr(pool_var, init, *line),
            Expr::PoolGet { pool_var, handle, mutable, line } => {
                self.check_pool_get_expr(pool_var, handle, *mutable, *line)
            }
            Expr::LinkDeref { handle, field, line } => self.check_link_deref_expr(handle, field, *line),
            Expr::MorphState { base_var, next_state, field_args, line } => {
                for fa in field_args {
                    let _ = self.check_expr(fa)?;
                }
                let lv = self.check_var_live(base_var, *line)?.clone();
                self.consume_iso(base_var, *line)?;
                let ty = match lv.ty {
                    Type::Schema { name, brand, .. } => Type::Schema { name, brand, state: Some(next_state.clone()) },
                    other => other,
                };
                Ok(CheckedExpr { ty, path: None, explicit_mode: Some(PassMode::Iso) })
            }
            Expr::EffectCall { effect, args, .. } => {
                self.used_effects.insert(effect.clone());
                for a in args {
                    let _ = self.check_expr(a)?;
                }
                Ok(CheckedExpr { ty: Type::Unit, path: None, explicit_mode: None })
            }
            Expr::Call { callee, args, line } => self.check_call_expr(callee, args, *line),
        }
    }

    fn check_pool_mint_expr(&mut self, pool_var: &str, init: &Expr, line: u32) -> Result<CheckedExpr, SemaError> {
        let lv = self.check_var_live(pool_var, line)?.clone();
        if !lv.mutable {
            return Err(SemaError {
                code: DiagCode::ImmutMutation,
                line,
                message: format!("cannot call 'mint' on read-only pool '{pool_var}'"),
            });
        }
        let Type::Topology { schema, brand } = lv.ty else {
            return Err(SemaError {
                code: DiagCode::DeadPoolDeref,
                line,
                message: format!("'{pool_var}' is not a topology pool"),
            });
        };
        let _ = self.check_expr(init)?;
        Ok(CheckedExpr { ty: Type::Link { schema, brand, bits: 64 }, path: None, explicit_mode: None })
    }

    fn check_pool_get_expr(
        &mut self,
        pool_var: &str,
        handle: &Expr,
        mutable: bool,
        line: u32,
    ) -> Result<CheckedExpr, SemaError> {
        let lv = self.check_var_live(pool_var, line)?.clone();
        if mutable && !lv.mutable {
            return Err(SemaError {
                code: DiagCode::ImmutMutation,
                line,
                message: format!("cannot call 'get_mut' on read-only pool '{pool_var}'"),
            });
        }
        let Type::Topology { schema, brand } = lv.ty else {
            return Err(SemaError {
                code: DiagCode::DeadPoolDeref,
                line,
                message: format!("'{pool_var}' is not a topology pool"),
            });
        };
        let h = self.check_expr(handle)?;
        let expected = Type::Link { schema: schema.clone(), brand: brand.clone(), bits: 64 };
        Self::verify_assignable(&expected, &h.ty, line, "pool.get")?;
        Ok(CheckedExpr {
            ty: Type::Option(Box::new(Type::Schema { name: schema, brand: Some(brand), state: None })),
            path: None,
            explicit_mode: None,
        })
    }

    fn check_link_deref_expr(&mut self, handle: &Expr, field: &str, line: u32) -> Result<CheckedExpr, SemaError> {
        let h = self.check_expr(handle)?;
        let Type::Link { schema, brand, .. } = &h.ty else {
            return Err(SemaError {
                code: DiagCode::LinkForgery,
                line,
                message: "operator '~>' requires non-optional Link[T @G]".to_owned(),
            });
        };
        if !self.live_pools.contains_key(brand) {
            return Err(SemaError {
                code: DiagCode::DeadPoolDeref,
                line,
                message: format!("cannot dereference Link[{schema} {brand}]: pool is not live in scope"),
            });
        }
        let fty = self.resolve_schema_field(schema, field, brand);
        Ok(CheckedExpr { ty: fty, path: None, explicit_mode: None })
    }

    fn check_call_expr(&mut self, callee: &str, args: &[Expr], line: u32) -> Result<CheckedExpr, SemaError> {
        self.callees.insert(callee.to_owned());
        let target_fn = self.module.functions.get(callee).cloned().ok_or_else(|| SemaError {
            code: DiagCode::ImmutMutation,
            line,
            message: format!("unknown function '{callee}'"),
        })?;

        let mut checked_args = Vec::with_capacity(args.len());
        for a in args {
            checked_args.push(self.check_expr(a)?);
        }

        let mut brand_map: BTreeMap<String, String> = BTreeMap::new();
        for (p, ca) in target_fn.params.iter().zip(checked_args.iter()) {
            if p.mode == PassMode::InOut {
                let Some(path) = &ca.path else {
                    return Err(SemaError {
                        code: DiagCode::ImmutMutation,
                        line,
                        message: format!("parameter '{}' requires mutable place", p.name),
                    });
                };
                let lv = self.check_var_live(&path.root, line)?;
                if !lv.mutable {
                    return Err(SemaError {
                        code: DiagCode::ImmutMutation,
                        line,
                        message: format!("cannot pass immutable '{}' as 'inout'", path.root),
                    });
                }
            }

            for bp in &target_fn.brand_params {
                let mut p_brands = BTreeSet::new();
                p.ty.collect_brands(&mut p_brands);
                if p_brands.contains(bp.as_str()) {
                    let mut a_brands = BTreeSet::new();
                    ca.ty.collect_brands(&mut a_brands);
                    if let Some(&actual_b) = a_brands.iter().next() {
                        if let Some(prev_b) = brand_map.get(bp) {
                            if prev_b != actual_b {
                                return Err(SemaError {
                                    code: DiagCode::BrandMismatch,
                                    line,
                                    message: format!("conflicting pool brands '{prev_b}' vs '{actual_b}' in '{callee}'"),
                                });
                            }
                        } else {
                            brand_map.insert(bp.clone(), actual_b.to_owned());
                        }
                    }
                }
            }

            let expected_p = if let Some((bp, ab)) = brand_map.iter().next() {
                Self::subst_brand(&p.ty, Some(bp.as_str()), ab)
            } else {
                p.ty.clone()
            };
            Self::verify_assignable(&expected_p, &ca.ty, line, &format!("arg '{}' of '{callee}'", p.name))?;
        }

        for i in 0..checked_args.len() {
            for j in (i + 1)..checked_args.len() {
                let m_i = target_fn.params[i].mode;
                let m_j = target_fn.params[j].mode;
                if m_i.requires_exclusive_access() || m_j.requires_exclusive_access() {
                    if let (Some(pi), Some(pj)) = (&checked_args[i].path, &checked_args[j].path) {
                        if pi.overlaps(pj) {
                            return Err(SemaError {
                                code: DiagCode::AliasOverlap,
                                line,
                                message: format!("overlapping access paths in call to '{callee}'"),
                            });
                        }
                    }
                }
            }
        }

        for (p, ca) in target_fn.params.iter().zip(checked_args.iter()) {
            if p.mode == PassMode::Iso || ca.explicit_mode == Some(PassMode::Iso) {
                if let Some(path) = &ca.path {
                    if path.steps.is_empty() {
                        self.consume_iso(&path.root, line)?;
                    }
                }
            }
        }

        Ok(CheckedExpr { ty: target_fn.ret_ty.clone(), path: None, explicit_mode: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node_schema_module() -> ModuleIr {
        let mut fields = BTreeMap::new();
        fields.insert("id".to_owned(), Type::Int { bits: 32, signed: false, units: UnitVec::dimensionless() });
        fields.insert(
            "next".to_owned(),
            Type::Option(Box::new(Type::Link {
                schema: "Node".to_owned(),
                brand: "@G".to_owned(),
                bits: 64,
            })),
        );
        let mut schemas = BTreeMap::new();
        schemas.insert(
            "Node".to_owned(),
            SchemaDecl { name: "Node".to_owned(), brand_param: Some("@G".to_owned()), fields },
        );
        ModuleIr { module_ceiling_caps: None, schemas, functions: BTreeMap::new() }
    }

    #[test]
    fn rejects_integer_to_link_forgery() {
        let mut m = node_schema_module();
        m.functions.insert(
            "forge".to_owned(),
            FnDecl {
                name: "forge".to_owned(),
                brand_params: vec!["@G".to_owned()],
                params: vec![],
                ret_ty: Type::Link { schema: "Node".to_owned(), brand: "@G".to_owned(), bits: 64 },
                explicit_caps: None,
                body: vec![Stmt::Return(Some(Expr::IntLit { val: 42, units: UnitVec::dimensionless(), line: 5 }), 5)],
                line: 4,
            },
        );
        assert_eq!(verify_module_freeze02(&m).unwrap_err().code, DiagCode::LinkForgery);
    }

    #[test]
    fn rejects_existential_brand_escape_via_return() {
        let mut m = node_schema_module();
        m.functions.insert(
            "escape_ret".to_owned(),
            FnDecl {
                name: "escape_ret".to_owned(),
                brand_params: vec![],
                params: vec![],
                ret_ty: Type::Link { schema: "Node".to_owned(), brand: String::new(), bits: 64 },
                explicit_caps: None,
                body: vec![Stmt::TopologyScope {
                    pool_name: "pool".to_owned(),
                    schema: "Node".to_owned(),
                    body: vec![
                        Stmt::Let {
                            name: "h".to_owned(),
                            mutable: false,
                            ann: None,
                            init: Expr::PoolMint {
                                pool_var: "pool".to_owned(),
                                init: Box::new(Expr::IntLit { val: 1, units: UnitVec::dimensionless(), line: 6 }),
                                line: 6,
                            },
                            line: 6,
                        },
                        Stmt::Return(Some(Expr::Var { path: AccessPath::var("h"), pass_mode: None, line: 7 }), 7),
                    ],
                    line: 5,
                }],
                line: 3,
            },
        );
        assert_eq!(verify_module_freeze02(&m).unwrap_err().code, DiagCode::BrandEscape);
    }

    #[test]
    fn checks_disjoint_vs_overlapping_second_class_access_paths() {
        let p_whole = AccessPath::var("vec");
        let p_x = AccessPath::var("vec").field("x");
        let p_y = AccessPath::var("vec").field("y");
        assert!(p_whole.overlaps(&p_x));
        assert!(!p_x.overlaps(&p_y));
    }
}
