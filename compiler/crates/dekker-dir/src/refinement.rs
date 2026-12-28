#![forbid(unsafe_code)]

//! Dependent refinement type alias resolution (`type NonZeroU64 = u64 where self != 0;`)
//! and inline refinement predicate validation (`u32 where self < cap`).
//!
//! Refinement types erase completely to their underlying scalar/value type in C23
//! codegen (zero runtime overhead), while their predicates are preserved in
//! `DirModule::type_aliases` and `TypeRef::refinement` for `dekker-smt` proof
//! obligation lowering.

use std::collections::{BTreeMap, BTreeSet};

use dekker_front::ast::{
    AstArena, BinaryOp, Expr, ExprId, FnBody, FnDecl, Module, RegionMember, Stmt, StmtId,
    TypeAliasDecl, TypeRef, UnaryOp,
};
use dekker_front::diag::{is_builtin_type_name, DiagnosticBag, Span};
use dekker_front::parser::{parse_standalone_expr, parse_standalone_type};

/// Resolved top-level `type Name = BaseType [where <pred>];` declaration.
#[derive(Debug, Clone)]
pub struct ResolvedTypeAlias {
    pub name: String,
    /// Underlying non-alias `TypeRef` (with `refinement` cleared; `optional` and `error_ty` preserved).
    pub base_ty: TypeRef,
    /// Conjoined refinement predicates in base-to-derived order.
    pub predicates: Vec<String>,
    pub span: Span,
}

/// Resolves all top-level `type` alias declarations, detecting duplicate names,
/// collisions with other type declarations, and cyclic alias chains.
pub fn resolve_type_aliases(
    module: &Module,
    diags: &mut DiagnosticBag,
) -> BTreeMap<String, ResolvedTypeAlias> {
    let mut existing_types = BTreeSet::new();
    for e in &module.enums {
        existing_types.insert(e.name.clone());
    }
    for s in &module.structs {
        existing_types.insert(s.name.clone());
    }
    for r in &module.regions {
        existing_types.insert(r.name.clone());
        if r.is_variant {
            existing_types.insert(format!("{}Tag", r.name));
        }
    }
    for i in &module.interfaces {
        existing_types.insert(i.name.clone());
    }
    for p in &module.protocols {
        existing_types.insert(p.name.clone());
    }

    let mut raw: BTreeMap<String, &TypeAliasDecl> = BTreeMap::new();
    for decl in &module.type_aliases {
        if existing_types.contains(&decl.name) {
            diags.error(
                "DK-E211",
                "type",
                format!(
                    "duplicate type declaration `{}` conflicts with an existing declaration",
                    decl.name
                ),
                decl.span,
            );
            continue;
        }
        if raw.contains_key(&decl.name) {
            diags.error(
                "DK-E211",
                "type",
                format!("duplicate `type` declaration `{}`", decl.name),
                decl.span,
            );
            continue;
        }
        raw.insert(decl.name.clone(), decl);
    }

    let mut resolved = BTreeMap::new();
    let mut visiting = BTreeSet::new();
    let names: Vec<String> = raw.keys().cloned().collect();
    for name in names {
        resolve_one(&name, &raw, &mut resolved, &mut visiting, diags);
    }
    resolved
}

fn resolve_one(
    name: &str,
    raw: &BTreeMap<String, &TypeAliasDecl>,
    resolved: &mut BTreeMap<String, ResolvedTypeAlias>,
    visiting: &mut BTreeSet<String>,
    diags: &mut DiagnosticBag,
) -> Option<ResolvedTypeAlias> {
    if let Some(done) = resolved.get(name) {
        return Some(done.clone());
    }
    let decl = *raw.get(name)?;
    if !visiting.insert(name.to_string()) {
        diags.error(
            "DK-E301",
            "type",
            format!("cyclic `type` alias definition involving `{name}`"),
            decl.span,
        );
        return None;
    }

    let mut predicates = Vec::new();
    let mut base_ty = decl.base_ty.clone();
    let own_pred = base_ty.refinement.take();

    // Detect cyclic alias chains through `! E` and `fn(...) -> R` components too.
    if let Some(ref err_ty) = base_ty.error_ty {
        if !check_nested_type_cycles(err_ty, raw, resolved, visiting, diags) {
            visiting.remove(name);
            return None;
        }
    }
    if base_ty.name == "fn" {
        if let Some((params, ret)) = base_ty.split_fn_sig() {
            for p in &params {
                if let Some(pt) = parse_standalone_type(p, decl.span) {
                    if !check_nested_type_cycles(&pt, raw, resolved, visiting, diags) {
                        visiting.remove(name);
                        return None;
                    }
                }
            }
            if let Some(rt) = parse_standalone_type(&ret, decl.span) {
                if !check_nested_type_cycles(&rt, raw, resolved, visiting, diags) {
                    visiting.remove(name);
                    return None;
                }
            }
        }
    }

    if raw.contains_key(&base_ty.name) {
        if let Some(parent) = resolve_one(&base_ty.name, raw, resolved, visiting, diags) {
            let outer_opt = base_ty.optional;
            let outer_err = base_ty.error_ty;
            // Only inherit parent predicates directly if not wrapping an optional/result
            // or if the parent itself was not already optional/result.
            if !parent.base_ty.optional && parent.base_ty.error_ty.is_none() {
                predicates.extend(parent.predicates);
            }
            base_ty = parent.base_ty;
            if outer_opt {
                base_ty.optional = true;
            }
            if outer_err.is_some() {
                base_ty.error_ty = outer_err;
            }
        } else {
            visiting.remove(name);
            return None;
        }
    }

    if let Some(pred) = own_pred {
        if !is_refinable_scalar_or_enum(&base_ty, module_enums_or_scalar(&base_ty)) {
            // Checked in detail below against the full module enum set; still reject void/optional immediately.
        }
        if base_ty.name == "void" && !base_ty.optional && base_ty.error_ty.is_none() {
            diags.error(
                "DK-E303",
                "type",
                format!(
                    "cannot attach refinement predicate `where {pred}` to `void` in `type {name}`"
                ),
                decl.span,
            );
        } else if base_ty.optional {
            diags.error(
                "DK-E303",
                "type",
                format!(
                    "refinement predicate `where {pred}` in `type {name}` requires a non-optional base type"
                ),
                decl.span,
            );
        }
        predicates.push(pred);
    }

    visiting.remove(name);
    let entry = ResolvedTypeAlias {
        name: name.to_string(),
        base_ty,
        predicates,
        span: decl.span,
    };
    resolved.insert(name.to_string(), entry.clone());
    Some(entry)
}

fn check_nested_type_cycles(
    ty: &TypeRef,
    raw: &BTreeMap<String, &TypeAliasDecl>,
    resolved: &mut BTreeMap<String, ResolvedTypeAlias>,
    visiting: &mut BTreeSet<String>,
    diags: &mut DiagnosticBag,
) -> bool {
    if raw.contains_key(&ty.name) && resolve_one(&ty.name, raw, resolved, visiting, diags).is_none()
    {
        return false;
    }
    if let Some(err) = &ty.error_ty {
        if !check_nested_type_cycles(err, raw, resolved, visiting, diags) {
            return false;
        }
    }
    if ty.name == "fn" {
        if let Some((params, ret)) = ty.split_fn_sig() {
            for p in &params {
                if let Some(pt) = parse_standalone_type(p, ty.span) {
                    if !check_nested_type_cycles(&pt, raw, resolved, visiting, diags) {
                        return false;
                    }
                }
            }
            if let Some(rt) = parse_standalone_type(&ret, ty.span) {
                if !check_nested_type_cycles(&rt, raw, resolved, visiting, diags) {
                    return false;
                }
            }
        }
    }
    true
}

fn module_enums_or_scalar(_ty: &TypeRef) -> bool {
    true
}

fn is_refinable_scalar_or_enum(ty: &TypeRef, is_enum: bool) -> bool {
    if ty.optional {
        return false;
    }
    matches!(
        ty.name.as_str(),
        "u8" | "byte"
            | "u16"
            | "u32"
            | "u64"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "f32"
            | "f64"
            | "bool"
    ) || is_enum
}

/// Unwraps a `TypeRef` through `aliases` to its underlying non-alias `TypeRef`,
/// preserving outer `?` and `! E` wrappers and clearing `refinement`.
pub fn unwrap_alias_type_ref(
    ty: &TypeRef,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> TypeRef {
    unwrap_alias_type_ref_depth(ty, aliases, 0)
}

fn unwrap_alias_type_ref_depth(
    ty: &TypeRef,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
    depth: u32,
) -> TypeRef {
    if depth >= 32 {
        let mut fallback = ty.clone();
        fallback.refinement = None;
        fallback.error_ty = None;
        return fallback;
    }
    let mut out = if let Some(alias) = aliases.get(&ty.name) {
        let mut base = alias.base_ty.clone();
        base.span = ty.span;
        if ty.optional {
            base.optional = true;
        }
        if let Some(err) = &ty.error_ty {
            base.error_ty = Some(Box::new(unwrap_alias_type_ref_depth(
                err,
                aliases,
                depth + 1,
            )));
        } else if let Some(err) = &base.error_ty {
            base.error_ty = Some(Box::new(unwrap_alias_type_ref_depth(
                err,
                aliases,
                depth + 1,
            )));
        }
        base
    } else {
        let mut cloned = ty.clone();
        cloned.refinement = None;
        if let Some(err) = &ty.error_ty {
            cloned.error_ty = Some(Box::new(unwrap_alias_type_ref_depth(
                err,
                aliases,
                depth + 1,
            )));
        }
        cloned
    };
    out.refinement = None;
    out
}

/// Collects all effective refinement predicates attached to a direct (non-optional,
/// non-result) `TypeRef`. For `T?` or `T ! E`, returns empty — callers must use
/// `effective_payload_refinement_predicates` only on concrete non-`none` / `ok` payloads.
pub fn effective_refinement_predicates(
    ty: &TypeRef,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> Vec<String> {
    let base = unwrap_alias_type_ref(ty, aliases);
    if base.optional || base.error_ty.is_some() {
        return Vec::new();
    }
    effective_payload_refinement_predicates(ty, aliases)
}

/// Collects refinement predicates for the inner payload value of `ty` (used for direct
/// values as well as concrete `some` / `ok` payloads of `T?` / `T ! E`).
pub fn effective_payload_refinement_predicates(
    ty: &TypeRef,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> Vec<String> {
    let mut preds = Vec::new();
    if let Some(alias) = aliases.get(&ty.name) {
        preds.extend(alias.predicates.iter().cloned());
    }
    if let Some(inline) = &ty.refinement {
        preds.push(inline.clone());
    }
    preds
}

/// Validates all refinement predicates across top-level `type` aliases and inline
/// `T where <pred>` occurrences in `module`.
pub fn validate_all_refinements(
    module: &Module,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
    diags: &mut DiagnosticBag,
) {
    let mut validator = RefinementValidator::new(module, aliases, diags);
    validator.validate_module();
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PredTy {
    Int,
    Float,
    Bool,
    Enum(String),
    Other,
    Unknown,
}

impl PredTy {
    fn from_type_ref(
        ty: &TypeRef,
        aliases: &BTreeMap<String, ResolvedTypeAlias>,
        enums: &BTreeSet<String>,
    ) -> Self {
        let base = unwrap_alias_type_ref(ty, aliases);
        if base.optional || base.error_ty.is_some() {
            return Self::Other;
        }
        match base.name.as_str() {
            "u8" | "byte" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64" => Self::Int,
            "f32" | "f64" => Self::Float,
            "bool" => Self::Bool,
            other if enums.contains(other) => Self::Enum(other.to_string()),
            _ => Self::Other,
        }
    }
}

struct RefinementValidator<'a> {
    module: &'a Module,
    aliases: &'a BTreeMap<String, ResolvedTypeAlias>,
    diags: &'a mut DiagnosticBag,
    enums: BTreeSet<String>,
    enum_variants: BTreeMap<String, BTreeSet<String>>,
    const_env: BTreeMap<String, PredTy>,
}

impl<'a> RefinementValidator<'a> {
    fn new(
        module: &'a Module,
        aliases: &'a BTreeMap<String, ResolvedTypeAlias>,
        diags: &'a mut DiagnosticBag,
    ) -> Self {
        let mut enums = BTreeSet::new();
        let mut enum_variants = BTreeMap::new();
        for e in &module.enums {
            enums.insert(e.name.clone());
            enum_variants.insert(
                e.name.clone(),
                e.variants.iter().map(|v| v.name.clone()).collect(),
            );
        }
        for r in &module.regions {
            if r.is_variant {
                let tag = format!("{}Tag", r.name);
                enums.insert(tag.clone());
                enum_variants.insert(tag, r.cases.iter().map(|c| c.name.clone()).collect());
            }
        }
        let mut const_env = BTreeMap::new();
        for c in &module.consts {
            const_env.insert(
                c.name.clone(),
                PredTy::from_type_ref(&c.ty, aliases, &enums),
            );
        }
        Self {
            module,
            aliases,
            diags,
            enums,
            enum_variants,
            const_env,
        }
    }

    fn validate_module(&mut self) {
        // 1. Validate top-level `type` alias predicates
        for decl in &self.module.type_aliases {
            if let Some(pred) = &decl.base_ty.refinement {
                let base_ty = unwrap_alias_type_ref(&decl.base_ty, self.aliases);
                if !base_ty.optional
                    && base_ty.name != "void"
                    && !is_refinable_scalar_or_enum(&base_ty, self.enums.contains(&base_ty.name))
                {
                    self.diags.error(
                        "DK-E303",
                        "type",
                        format!(
                            "refinement predicate `where {pred}` in `type {}` requires a scalar or enum base type, found `{}`",
                            decl.name, base_ty.name
                        ),
                        decl.span,
                    );
                    continue;
                }
                let mut env = self.const_env.clone();
                let payload_ty = TypeRef {
                    error_ty: None,
                    ..base_ty
                };
                env.insert(
                    "self".to_string(),
                    PredTy::from_type_ref(&payload_ty, self.aliases, &self.enums),
                );
                self.check_predicate(pred, &env, decl.span);
            }
        }

        // 2. Module constants
        for c in &self.module.consts {
            self.check_type_ref_inline(&c.ty, &self.const_env.clone());
        }

        // 3. Struct fields
        for st in &self.module.structs {
            let mut env = self.const_env.clone();
            for f in &st.fields {
                env.insert(
                    f.name.clone(),
                    PredTy::from_type_ref(&f.ty, self.aliases, &self.enums),
                );
            }
            for f in &st.fields {
                self.check_type_ref_inline(&f.ty, &env);
            }
        }

        // 4. Columns schemas and regions
        for cols in &self.module.columns {
            let mut env = self.const_env.clone();
            for col in &cols.columns {
                env.insert(
                    col.name.clone(),
                    PredTy::from_type_ref(&col.ty, self.aliases, &self.enums),
                );
            }
            for col in &cols.columns {
                self.check_type_ref_inline(&col.ty, &env);
            }
        }
        for reg in &self.module.regions {
            let mut env = self.const_env.clone();
            for m in &reg.members {
                if let RegionMember::Column(col) = m {
                    env.insert(
                        col.name.clone(),
                        PredTy::from_type_ref(&col.ty, self.aliases, &self.enums),
                    );
                }
            }
            for m in &reg.members {
                if let RegionMember::Column(col) = m {
                    self.check_type_ref_inline(&col.ty, &env);
                }
            }
            for case in &reg.cases {
                let mut case_env = env.clone();
                for m in &case.members {
                    if let RegionMember::Column(col) = m {
                        case_env.insert(
                            col.name.clone(),
                            PredTy::from_type_ref(&col.ty, self.aliases, &self.enums),
                        );
                    }
                }
                for m in &case.members {
                    if let RegionMember::Column(col) = m {
                        self.check_type_ref_inline(&col.ty, &case_env);
                    }
                }
            }
        }

        // 5. Interface method signatures
        for iface in &self.module.interfaces {
            for m in &iface.methods {
                let mut env = self.const_env.clone();
                for p in &m.params {
                    env.insert(
                        p.name.clone(),
                        PredTy::from_type_ref(&p.ty, self.aliases, &self.enums),
                    );
                }
                for p in &m.params {
                    self.check_type_ref_inline(&p.ty, &env);
                }
                self.check_type_ref_inline(&m.ret_ty, &env);
            }
        }

        // 6. Functions and `implement` methods
        for f in &self.module.functions {
            self.validate_fn(f);
        }
        for imp in &self.module.implements {
            for m in &imp.methods {
                self.validate_fn(m);
            }
        }

        // 7. Pipelines
        for pipe in &self.module.pipelines {
            let mut env = self.const_env.clone();
            for p in &pipe.params {
                env.insert(
                    p.name.clone(),
                    PredTy::from_type_ref(&p.ty, self.aliases, &self.enums),
                );
            }
            for p in &pipe.params {
                self.check_type_ref_inline(&p.ty, &env);
            }
            self.validate_stmts(&pipe.steps, &mut env);
        }
    }

    fn validate_fn(&mut self, func: &FnDecl) {
        let mut env = self.const_env.clone();
        for p in &func.params {
            env.insert(
                p.name.clone(),
                PredTy::from_type_ref(&p.ty, self.aliases, &self.enums),
            );
        }
        for p in &func.params {
            self.check_type_ref_inline(&p.ty, &env);
        }
        self.check_type_ref_inline(&func.ret_ty, &env);
        if let FnBody::Block(stmts) = &func.body {
            self.validate_stmts(stmts, &mut env);
        }
    }

    fn validate_stmts(&mut self, stmts: &[StmtId], env: &mut BTreeMap<String, PredTy>) {
        for &sid in stmts {
            match self.module.arena.stmt(sid) {
                Stmt::VarDecl { ty, name, .. } => {
                    let vname = self.module.arena.text.resolve(*name).to_string();
                    if let Some(t) = ty {
                        self.check_type_ref_inline(t, env);
                        env.insert(vname, PredTy::from_type_ref(t, self.aliases, &self.enums));
                    } else {
                        // Inferred local variable — treat as numeric/unknown conservatively.
                        env.insert(vname, PredTy::Unknown);
                    }
                }
                Stmt::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    let mut then_env = env.clone();
                    self.validate_stmts(then_body, &mut then_env);
                    let mut else_env = env.clone();
                    self.validate_stmts(else_body, &mut else_env);
                }
                Stmt::With {
                    var,
                    body,
                    else_body,
                    ..
                } => {
                    let mut body_env = env.clone();
                    body_env.insert(
                        self.module.arena.text.resolve(*var).to_string(),
                        PredTy::Unknown,
                    );
                    self.validate_stmts(body, &mut body_env);
                    let mut else_env = env.clone();
                    self.validate_stmts(else_body, &mut else_env);
                }
                Stmt::Switch { arms, .. } => {
                    for arm in arms {
                        let mut arm_env = env.clone();
                        if let Some(b) = arm.pattern.binding() {
                            arm_env.insert(
                                self.module.arena.text.resolve(b).to_string(),
                                PredTy::Unknown,
                            );
                        }
                        self.validate_stmts(&arm.body, &mut arm_env);
                    }
                }
                Stmt::While { body, .. }
                | Stmt::Defer { body }
                | Stmt::Parallel(body)
                | Stmt::Snapshot { body, .. }
                | Stmt::GhostBlock(body) => {
                    let mut inner = env.clone();
                    self.validate_stmts(body, &mut inner);
                }
                Stmt::For {
                    init, step, body, ..
                } => {
                    let mut inner = env.clone();
                    if let Some(i) = init {
                        self.validate_stmts(&[*i], &mut inner);
                    }
                    self.validate_stmts(body, &mut inner);
                    if let Some(s) = step {
                        self.validate_stmts(&[*s], &mut inner);
                    }
                }
                Stmt::ForRange { var, body, .. } => {
                    let mut inner = env.clone();
                    inner.insert(
                        self.module.arena.text.resolve(*var).to_string(),
                        PredTy::Int,
                    );
                    self.validate_stmts(body, &mut inner);
                }
                Stmt::Foreach { var, body, .. } => {
                    let mut inner = env.clone();
                    inner.insert(
                        self.module.arena.text.resolve(*var).to_string(),
                        PredTy::Other,
                    );
                    self.validate_stmts(body, &mut inner);
                }
                _ => {}
            }
        }
    }

    fn check_type_ref_inline(&mut self, ty: &TypeRef, outer_env: &BTreeMap<String, PredTy>) {
        if let Some(pred) = &ty.refinement {
            let base = unwrap_alias_type_ref(ty, self.aliases);
            if base.name == "void" && !base.optional {
                self.diags.error(
                    "DK-E303",
                    "type",
                    format!("cannot attach refinement predicate `where {pred}` to `void`"),
                    ty.span,
                );
                return;
            }
            if base.optional {
                self.diags.error(
                    "DK-E303",
                    "type",
                    format!(
                        "refinement predicate `where {pred}` requires a non-optional base type"
                    ),
                    ty.span,
                );
                return;
            }
            if !is_refinable_scalar_or_enum(&base, self.enums.contains(&base.name)) {
                self.diags.error(
                    "DK-E303",
                    "type",
                    format!(
                        "refinement predicate `where {pred}` requires a scalar or enum base type, found `{}`",
                        base.name
                    ),
                    ty.span,
                );
                return;
            }
            let mut env = outer_env.clone();
            let self_ty = PredTy::from_type_ref(
                &TypeRef {
                    name: base.name.clone(),
                    unit: base.unit.clone(),
                    optional: false,
                    refinement: None,
                    error_ty: None,
                    span: base.span,
                },
                self.aliases,
                &self.enums,
            );
            env.insert("self".to_string(), self_ty);
            self.check_predicate(pred, &env, ty.span);
        }
        if let Some(err) = &ty.error_ty {
            self.check_type_ref_inline(err, outer_env);
        }
    }

    fn check_predicate(&mut self, pred: &str, env: &BTreeMap<String, PredTy>, span: Span) {
        let mut parse_diags = DiagnosticBag::new();
        let Some((arena, root)) = parse_standalone_expr(pred, &mut parse_diags) else {
            self.diags.error(
                "DK-E303",
                "type",
                format!("invalid refinement predicate `{pred}`"),
                span,
            );
            return;
        };
        if parse_diags.has_errors() {
            for d in parse_diags.items() {
                self.diags
                    .error(&d.code, &d.category, d.message.clone(), span);
            }
            return;
        }
        let prev_errs = self.diags.len();
        let ty = self.check_pred_expr(root, &arena, env, span);
        let emitted_inner_err = self.diags.len() > prev_errs;
        if !matches!(ty, PredTy::Bool) && !(matches!(ty, PredTy::Unknown) && emitted_inner_err) {
            self.diags.error(
                "DK-E303",
                "type",
                format!(
                    "refinement predicate `where {pred}` must evaluate to `bool`, found `{}`",
                    match ty {
                        PredTy::Int => "integer",
                        PredTy::Float => "float",
                        PredTy::Enum(ref n) => n.as_str(),
                        PredTy::Other => "non-boolean",
                        PredTy::Bool | PredTy::Unknown => "bool",
                    }
                ),
                span,
            );
        }
    }

    fn check_pred_expr(
        &mut self,
        id: ExprId,
        arena: &AstArena,
        env: &BTreeMap<String, PredTy>,
        span: Span,
    ) -> PredTy {
        match arena.expr(id) {
            Expr::IntLit(_) | Expr::CharLit(_, _) => PredTy::Int,
            Expr::FloatLit(_) => PredTy::Float,
            Expr::BoolLit(_) => PredTy::Bool,
            Expr::Grouped(inner) => self.check_pred_expr(*inner, arena, env, span),
            Expr::Ident(sym) => {
                let name = arena.text.resolve(*sym);
                if let Some(ty) = env.get(name) {
                    ty.clone()
                } else if self.enums.contains(name) || is_builtin_type_name(name) {
                    PredTy::Other
                } else {
                    self.diags.error(
                        "DK-E302",
                        "name",
                        format!("undeclared identifier `{name}` in refinement predicate"),
                        span,
                    );
                    PredTy::Unknown
                }
            }
            Expr::Field { base, field } => {
                let fname = arena.text.resolve(*field);
                if let Expr::Ident(bsym) = arena.expr(*base) {
                    let bname = arena.text.resolve(*bsym);
                    if let Some(vars) = self.enum_variants.get(bname) {
                        if vars.contains(fname) {
                            return PredTy::Enum(bname.to_string());
                        }
                        self.diags.error(
                            "DK-E308",
                            "type",
                            format!("enum `{bname}` has no variant `{fname}`"),
                            span,
                        );
                        return PredTy::Unknown;
                    }
                    if matches!(fname, "MinValue" | "MaxValue")
                        && matches!(
                            bname,
                            "u8" | "byte" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64"
                        )
                    {
                        return PredTy::Int;
                    }
                }
                let _ = self.check_pred_expr(*base, arena, env, span);
                self.diags.error(
                    "DK-E308",
                    "type",
                    format!("unsupported field access `.{fname}` in refinement predicate"),
                    span,
                );
                PredTy::Unknown
            }
            Expr::Unary { op, rhs } => {
                let rty = self.check_pred_expr(*rhs, arena, env, span);
                match op {
                    UnaryOp::Neg => {
                        if !matches!(rty, PredTy::Int | PredTy::Float | PredTy::Unknown) {
                            self.diags.error(
                                "DK-E303",
                                "type",
                                "unary `-` in refinement predicate requires a numeric operand",
                                span,
                            );
                        }
                        rty
                    }
                    UnaryOp::Not => {
                        if !matches!(rty, PredTy::Bool | PredTy::Unknown) {
                            self.diags.error(
                                "DK-E303",
                                "type",
                                "unary `!` in refinement predicate requires a `bool` operand",
                                span,
                            );
                        }
                        PredTy::Bool
                    }
                }
            }
            Expr::Binary { op, lhs, rhs } => {
                let lty = self.check_pred_expr(*lhs, arena, env, span);
                let rty = self.check_pred_expr(*rhs, arena, env, span);
                match op {
                    BinaryOp::And | BinaryOp::Or | BinaryOp::Implies => {
                        if !matches!(lty, PredTy::Bool | PredTy::Unknown)
                            || !matches!(rty, PredTy::Bool | PredTy::Unknown)
                        {
                            self.diags.error(
                                "DK-E303",
                                "type",
                                "logical operator in refinement predicate requires `bool` operands",
                                span,
                            );
                        }
                        PredTy::Bool
                    }
                    BinaryOp::Eq | BinaryOp::Ne => {
                        if !pred_types_compatible(&lty, &rty) {
                            self.diags.error(
                                "DK-E303",
                                "type",
                                "incompatible operand types in refinement equality comparison",
                                span,
                            );
                        }
                        PredTy::Bool
                    }
                    BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                        if !matches!(lty, PredTy::Int | PredTy::Float | PredTy::Unknown)
                            || !matches!(rty, PredTy::Int | PredTy::Float | PredTy::Unknown)
                            || !pred_types_compatible(&lty, &rty)
                        {
                            self.diags.error(
                                "DK-E303",
                                "type",
                                "ordering comparison in refinement predicate requires compatible numeric operands",
                                span,
                            );
                        }
                        PredTy::Bool
                    }
                    BinaryOp::Add
                    | BinaryOp::Sub
                    | BinaryOp::Mul
                    | BinaryOp::Div
                    | BinaryOp::Rem
                    | BinaryOp::AddWrap
                    | BinaryOp::SubWrap
                    | BinaryOp::MulWrap
                    | BinaryOp::AddSat
                    | BinaryOp::SubSat
                    | BinaryOp::MulSat => {
                        if !matches!(lty, PredTy::Int | PredTy::Float | PredTy::Unknown)
                            || !matches!(rty, PredTy::Int | PredTy::Float | PredTy::Unknown)
                            || !pred_types_compatible(&lty, &rty)
                        {
                            self.diags.error(
                                "DK-E303",
                                "type",
                                "arithmetic operator in refinement predicate requires compatible numeric operands",
                                span,
                            );
                            PredTy::Unknown
                        } else if matches!(lty, PredTy::Float) || matches!(rty, PredTy::Float) {
                            PredTy::Float
                        } else {
                            PredTy::Int
                        }
                    }
                    BinaryOp::BitAnd
                    | BinaryOp::BitOr
                    | BinaryOp::BitXor
                    | BinaryOp::Shl
                    | BinaryOp::Shr => {
                        if !matches!(lty, PredTy::Int | PredTy::Unknown)
                            || !matches!(rty, PredTy::Int | PredTy::Unknown)
                        {
                            self.diags.error(
                                "DK-E303",
                                "type",
                                "bitwise operator in refinement predicate requires integer operands",
                                span,
                            );
                            PredTy::Unknown
                        } else {
                            PredTy::Int
                        }
                    }
                    BinaryOp::Coalesce => {
                        self.diags.error(
                            "DK-E303",
                            "type",
                            "`??` is not permitted inside a refinement predicate",
                            span,
                        );
                        PredTy::Unknown
                    }
                }
            }
            _ => {
                self.diags.error(
                    "DK-E303",
                    "type",
                    "refinement predicates must be pure scalar expressions (no calls, `out var`, or control flow)",
                    span,
                );
                PredTy::Unknown
            }
        }
    }
}

fn pred_types_compatible(a: &PredTy, b: &PredTy) -> bool {
    matches!(a, PredTy::Unknown) || matches!(b, PredTy::Unknown) || a == b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fmt::format_source;
    use crate::lower_to_dir;
    use crate::visibility::resolve_package_visibility;
    use dekker_front::parser::parse_module;

    #[test]
    fn resolves_chained_refinement_aliases_and_erases_for_typecheck() {
        let src = r#"
namespace Refined.Chain;

pub type NonZeroU64 = u64 where self != 0;
type SmallPositive = NonZeroU64 where self <= 100;

SmallPositive ClampPos(u64 x) {
    if (x == 0) {
        return 1;
    }
    if (x > 100) {
        return 100;
    }
    return x;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("chain.dk"));
        let sp = dir.type_aliases.get("SmallPositive").expect("alias exists");
        assert_eq!(sp.base_ty.name, "u64");
        assert_eq!(
            sp.predicates,
            vec!["self != 0".to_string(), "self <= 100".to_string()]
        );
    }

    #[test]
    fn rejects_cyclic_type_alias_and_non_bool_or_impure_predicates() {
        let cyc = r#"
namespace Refined.Cycle;
type A = B where self != 0;
type B = A where self < 10;
"#;
        let mut d1 = DiagnosticBag::new();
        let m1 = parse_module(cyc, &mut d1);
        let _ = lower_to_dir(&m1, &mut d1);
        assert!(
            d1.items().iter().any(|d| d.code == "DK-E301"),
            "expected cyclic alias DK-E301, got:\n{}",
            d1.to_human("cyc.dk")
        );

        let non_bool = r#"
namespace Refined.BadPred;
type Bad = u32 where self + 1;
"#;
        let mut d2 = DiagnosticBag::new();
        let m2 = parse_module(non_bool, &mut d2);
        let _ = lower_to_dir(&m2, &mut d2);
        assert!(
            d2.items().iter().any(|d| d.code == "DK-E303"),
            "expected non-bool predicate DK-E303, got:\n{}",
            d2.to_human("bad.dk")
        );

        let unknown_ident = r#"
namespace Refined.UnknownIdent;
u32 F(u32 where self < missing idx) {
    return idx;
}
"#;
        let mut d3 = DiagnosticBag::new();
        let m3 = parse_module(unknown_ident, &mut d3);
        let _ = lower_to_dir(&m3, &mut d3);
        assert!(
            d3.items().iter().any(|d| d.code == "DK-E302"),
            "expected unknown ident DK-E302, got:\n{}",
            d3.to_human("unk.dk")
        );

        let impure = r#"
namespace Refined.Impure;
u32 Helper() { return 1; }
u32 F(u32 where self < Helper() idx) {
    return idx;
}
"#;
        let mut d4 = DiagnosticBag::new();
        let m4 = parse_module(impure, &mut d4);
        let _ = lower_to_dir(&m4, &mut d4);
        assert!(
            d4.items().iter().any(|d| d.code == "DK-E303"),
            "expected impure predicate DK-E303, got:\n{}",
            d4.to_human("impure.dk")
        );
    }

    #[test]
    fn enforces_pub_visibility_and_formats_idempotently() {
        let lib_src = r#"
namespace Lib.Limits;

pub const u32 MaxCap = 64;
pub type NonZeroU64 = u64 where self != 0;
type SecretRange = u32 where self < MaxCap;
"#;
        let app_ok_src = r#"
namespace App.Use;

using Lib.Limits;

u64 IdFn(Limits.NonZeroU64 x, u32 where self < Limits.MaxCap idx) {
    return x + idx.ClampTo<u64>();
}
"#;
        let app_bad_src = r#"
namespace App.Bad;

using Lib.Limits;

u32 Leak(Limits.SecretRange x) {
    return x;
}
"#;
        let mut d_ok = DiagnosticBag::new();
        let m_lib = parse_module(lib_src, &mut d_ok);
        let m_app = parse_module(app_ok_src, &mut d_ok);
        let resolved = resolve_package_visibility(&[(&m_lib, false), (&m_app, false)], &mut d_ok);
        assert!(!d_ok.has_errors(), "{}", d_ok.to_human("ok.dk"));
        assert_eq!(resolved.len(), 2);

        let mut d_bad = DiagnosticBag::new();
        let m_bad = parse_module(app_bad_src, &mut d_bad);
        let _ = resolve_package_visibility(&[(&m_lib, false), (&m_bad, false)], &mut d_bad);
        assert!(
            d_bad.items().iter().any(|d| d.code == "DK-E313"),
            "expected DK-E313 for private type alias, got:\n{}",
            d_bad.to_human("bad.dk")
        );

        let fmt1 = format_source(lib_src).expect("format 1");
        let fmt2 = format_source(&fmt1).expect("format 2");
        assert_eq!(fmt1, fmt2, "formatter must be idempotent on `type` aliases");
    }

    #[test]
    fn regression_tests_for_cycles_fake_fields_wire_and_aliased_region_races() {
        // 1. Cyclic alias through `! E` and `fn(...)` must emit DK-E301 (no stack overflow)
        for src in [
            "namespace T.CycRes;\ntype A = u32 ! B;\ntype B = u32 ! A;\n",
            "namespace T.CycFn;\ntype F = fn(F) -> void;\n",
        ] {
            let mut d = DiagnosticBag::new();
            let m = parse_module(src, &mut d);
            let _ = lower_to_dir(&m, &mut d);
            assert!(
                d.items().iter().any(|x| x.code == "DK-E301"),
                "expected DK-E301 cycle error:\n{}",
                d.to_human("cyc.dk")
            );
        }

        // 2. Fake field access inside predicate must be rejected (DK-E308)
        let mut d_field = DiagnosticBag::new();
        let m_field = parse_module(
            "namespace T.FakeField;\ntype Bad = u32 where self.TotallyFakeField;\n",
            &mut d_field,
        );
        let _ = lower_to_dir(&m_field, &mut d_field);
        assert!(
            d_field.items().iter().any(|x| x.code == "DK-E308"),
            "expected DK-E308 for invalid field in predicate:\n{}",
            d_field.to_human("fake_field.dk")
        );

        // 3. `wire struct` with refined scalar field must fail closed with DK-E314
        let mut d_wire = DiagnosticBag::new();
        let m_wire = parse_module(
            "namespace T.WireRef;\ntype NonZeroU32 = u32 where self != 0;\n[Endian(Big)]\nwire struct Pkt { NonZeroU32 Id; }\n",
            &mut d_wire,
        );
        let _ = lower_to_dir(&m_wire, &mut d_wire);
        assert!(
            d_wire.items().iter().any(|x| x.code == "DK-E314"),
            "expected DK-E314 for refined field on wire struct:\n{}",
            d_wire.to_human("wire_ref.dk")
        );

        // 4. Aliased region must still trigger DK-E501 parallel write conflict
        let race_src = r#"
namespace T.AliasedRace;
region Particles[8] { u32 Pos; }
type ParticleAlias = Particles;
void WriteA(ParticleAlias p) {
    foreach (var e in p) { e.Pos = 1; }
}
void WriteB(ParticleAlias p) {
    foreach (var e in p) { e.Pos = 2; }
}
void Run(ParticleAlias p) {
    parallel {
        WriteA(p);
        WriteB(p);
    }
}
"#;
        let mut d_race = DiagnosticBag::new();
        let m_race = parse_module(race_src, &mut d_race);
        let _ = lower_to_dir(&m_race, &mut d_race);
        assert!(
            d_race.items().iter().any(|x| x.code == "DK-E501"),
            "expected DK-E501 on aliased region parallel race:\n{}",
            d_race.to_human("race.dk")
        );

        // 5. Generic type alias + const-generic refinement predicate
        let gen_src = r#"
namespace T.GenAlias;
struct Box<T> { T Val; }
type U32Box = Box<u32>;
u32 Bounded<const u32 N>(u32 where self < N idx) { return idx; }
void Main() {
    U32Box b = U32Box { Val = Bounded<16>(4) };
    Print(b.Val);
}
"#;
        let mut d_gen = DiagnosticBag::new();
        let m_gen = parse_module(gen_src, &mut d_gen);
        let _ = lower_to_dir(&m_gen, &mut d_gen);
        assert!(!d_gen.has_errors(), "{}", d_gen.to_human("gen_alias.dk"));
    }
}
