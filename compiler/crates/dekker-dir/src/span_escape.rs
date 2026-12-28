#![forbid(unsafe_code)]

//! P2.5 Static Lexical Scope-Depth Non-Escape Verification for `Span<T>` / `ReadOnlySpan<T>` (`R008`, Law 4).
//!
//! Emits `DK-E311` whenever a `Span<T>` or `ReadOnlySpan<T>` escapes its backing owner's lexical
//! scope (return, struct/column/const storage, outer-scope assignment, closure capture, or use
//! after owner invalidation such as `Reset`/`Restore`/`FlipFrame`/`Compact`/`move`/`Drop`/`PageFlip`/`PageFlipSwap`).

use std::collections::{BTreeMap, BTreeSet};

use dekker_front::ast::{
    AssignOp, AstArena, BinaryOp, Expr, ExprId, FnBody, FnDecl, InterpPart, LambdaBody, Module,
    ParamDecl, ParamMode, PatternKind, PipelineDecl, RegionMember, Stmt, StmtId, SwitchPattern,
    TypeRef,
};
use dekker_front::diag::{DiagnosticBag, Span};
use dekker_front::parser::parse_standalone_type;

use crate::refinement::ResolvedTypeAlias;

/// Returns `true` if `ty` (after cycle-guarded `type` alias unwrapping) is or wraps a
/// `Span<T>` or `ReadOnlySpan<T>` — including `T?` and `T ! E` (both payload and error type).
pub fn type_contains_span(
    ty: &TypeRef,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> bool {
    let mut visited = BTreeSet::new();
    type_contains_span_inner(ty, type_aliases, &mut visited, 0)
}

fn type_contains_span_inner(
    ty: &TypeRef,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    visited: &mut BTreeSet<String>,
    depth: u32,
) -> bool {
    if depth >= 32 {
        return false;
    }
    if ty.split_span_elem().is_some() || matches!(ty.name.as_str(), "Span" | "ReadOnlySpan") {
        return true;
    }
    if let Some(err_ty) = &ty.error_ty {
        if type_contains_span_inner(err_ty, type_aliases, visited, depth + 1) {
            return true;
        }
    }
    if let Some(alias) = type_aliases.get(&ty.name) {
        if visited.insert(ty.name.clone()) {
            let hit = type_contains_span_inner(&alias.base_ty, type_aliases, visited, depth + 1);
            visited.remove(&ty.name);
            if hit {
                return true;
            }
        }
    }
    false
}

/// Returns `true` if `ty` is a `fn(...) -> R` callable type (possibly behind an alias)
/// whose return type `R` contains a `Span<T>` / `ReadOnlySpan<T>`.
fn fn_type_returns_span(ty: &TypeRef, type_aliases: &BTreeMap<String, ResolvedTypeAlias>) -> bool {
    let mut visited = BTreeSet::new();
    fn_type_returns_span_inner(ty, type_aliases, &mut visited, 0)
}

fn fn_type_returns_span_inner(
    ty: &TypeRef,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    visited: &mut BTreeSet<String>,
    depth: u32,
) -> bool {
    if depth >= 32 {
        return false;
    }
    if let Some((_params, ret_raw)) = ty.split_fn_sig() {
        if let Some(ret_ty) = parse_standalone_type(&ret_raw, ty.span) {
            if type_contains_span(&ret_ty, type_aliases)
                || fn_type_returns_span_inner(&ret_ty, type_aliases, visited, depth + 1)
            {
                return true;
            }
        }
    }
    if let Some(err_ty) = &ty.error_ty {
        if fn_type_returns_span_inner(err_ty, type_aliases, visited, depth + 1) {
            return true;
        }
    }
    if let Some(alias) = type_aliases.get(&ty.name) {
        if visited.insert(ty.name.clone()) {
            let hit = fn_type_returns_span_inner(&alias.base_ty, type_aliases, visited, depth + 1);
            visited.remove(&ty.name);
            if hit {
                return true;
            }
        }
    }
    false
}

/// Resolves the underlying type name of `ty` through `type_aliases` (cycle-guarded).
fn unwrap_alias_name(ty: &TypeRef, type_aliases: &BTreeMap<String, ResolvedTypeAlias>) -> String {
    let mut cur = ty.name.as_str();
    let mut visited = BTreeSet::new();
    while let Some(alias) = type_aliases.get(cur) {
        if !visited.insert(cur.to_string()) {
            break;
        }
        cur = alias.base_ty.name.as_str();
    }
    cur.to_string()
}

/// Returns `true` if `ty` is a `fn(...) -> R` callable type (possibly behind an alias)
/// that declares an `out`/`ref` parameter containing `Span<T>` / `ReadOnlySpan<T>`.
fn fn_type_has_out_ref_span_param(
    ty: &TypeRef,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> bool {
    let mut visited = BTreeSet::new();
    fn_type_has_out_ref_span_param_inner(ty, type_aliases, &mut visited, 0)
}

fn fn_type_has_out_ref_span_param_inner(
    ty: &TypeRef,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    visited: &mut BTreeSet<String>,
    depth: u32,
) -> bool {
    if depth >= 32 {
        return false;
    }
    if let Some((params, ret_raw)) = ty.split_fn_sig() {
        for raw_param in &params {
            let trimmed = raw_param.trim();
            let rest = trimmed
                .strip_prefix("out ")
                .or_else(|| trimmed.strip_prefix("ref "));
            if let Some(inner_raw) = rest {
                if let Some(param_ty) = parse_standalone_type(inner_raw.trim(), ty.span) {
                    if type_contains_span(&param_ty, type_aliases) {
                        return true;
                    }
                }
            } else if let Some(param_ty) = parse_standalone_type(trimmed, ty.span) {
                if fn_type_has_out_ref_span_param_inner(&param_ty, type_aliases, visited, depth + 1)
                {
                    return true;
                }
            }
        }
        if let Some(ret_ty) = parse_standalone_type(&ret_raw, ty.span) {
            if fn_type_has_out_ref_span_param_inner(&ret_ty, type_aliases, visited, depth + 1) {
                return true;
            }
        }
    }
    if let Some(err_ty) = &ty.error_ty {
        if fn_type_has_out_ref_span_param_inner(err_ty, type_aliases, visited, depth + 1) {
            return true;
        }
    }
    if let Some(alias) = type_aliases.get(&ty.name) {
        if visited.insert(ty.name.clone()) {
            let hit = fn_type_has_out_ref_span_param_inner(
                &alias.base_ty,
                type_aliases,
                visited,
                depth + 1,
            );
            visited.remove(&ty.name);
            if hit {
                return true;
            }
        }
    }
    false
}

/// Verifies Law 4 (`DK-E311`): static lexical scope-depth non-escape and owner invalidation
/// soundness for `Span<T>` and `ReadOnlySpan<T>` across `module`.
pub fn verify_span_escape(
    module: &Module,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    expr_types: &BTreeMap<ExprId, TypeRef>,
    diags: &mut DiagnosticBag,
) {
    // 1. Storage, Return, and `out`/`ref` Parameter Prohibition (`DK-E311`)
    check_storage_and_signatures(module, type_aliases, diags);

    // Precompute interprocedural parameter and `self` invalidations (`Reset`/`Restore`/
    // `FlipFrame`/`Compact`/`Drop`/`Destroy`/`Release`/`PageFlip`/`PageFlipSwap`/`move`)
    // for sound call-site tracking.
    let inv_summaries = compute_invalidated_params(module, type_aliases, comptime_branches);

    let env = SpanEnv {
        module,
        type_aliases,
        comptime_branches,
        expr_types,
        fn_invalidated_params: &inv_summaries.fn_params,
        impl_invalidated_params: &inv_summaries.impl_params,
        impl_invalidates_self: &inv_summaries.impl_self,
    };

    // 2. Lexical Scope-Depth & Owner Invalidation Tracking (`DK-E311`)
    for func in &module.functions {
        if func.is_ghost {
            continue;
        }
        let mut checker = FnSpanChecker::new(&env, diags);
        checker.check_function(func, None);
    }
    for imp in &module.implements {
        for method in &imp.methods {
            if method.is_ghost {
                continue;
            }
            let mut checker = FnSpanChecker::new(&env, diags);
            checker.check_function(method, Some(imp.target_ty.as_str()));
        }
    }
    for pipe in &module.pipelines {
        let mut checker = FnSpanChecker::new(&env, diags);
        checker.check_pipeline(pipe);
    }
}

fn check_storage_and_signatures(
    module: &Module,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    diags: &mut DiagnosticBag,
) {
    for st in &module.structs {
        let kw = if st.is_wire { "wire struct" } else { "struct" };
        for f in &st.fields {
            if type_contains_span(&f.ty, type_aliases) {
                diags.error(
                    "DK-E311",
                    "span",
                    format!(
                        "{kw} field `{}.{}` cannot store non-escaping `{}` (Law 4: Spans cannot be stored in structs)",
                        st.name,
                        f.name,
                        f.ty.format_dekker()
                    ),
                    f.span,
                );
            }
        }
    }

    for cols in &module.columns {
        for col in &cols.columns {
            if type_contains_span(&col.ty, type_aliases) {
                diags.error(
                    "DK-E311",
                    "span",
                    format!(
                        "columns schema `{}.{}` cannot store non-escaping `{}` (Law 4: Spans cannot be stored in columns)",
                        cols.name,
                        col.name,
                        col.ty.format_dekker()
                    ),
                    col.span,
                );
            }
        }
    }

    for reg in &module.regions {
        for m in &reg.members {
            if let RegionMember::Column(col) = m {
                if type_contains_span(&col.ty, type_aliases) {
                    diags.error(
                        "DK-E311",
                        "span",
                        format!(
                            "region column `{}.{}` cannot store non-escaping `{}` (Law 4: Spans cannot be stored in regions)",
                            reg.name,
                            col.name,
                            col.ty.format_dekker()
                        ),
                        col.span,
                    );
                }
            }
        }
        for case in &reg.cases {
            for m in &case.members {
                if let RegionMember::Column(col) = m {
                    if type_contains_span(&col.ty, type_aliases) {
                        diags.error(
                            "DK-E311",
                            "span",
                            format!(
                                "variant region column `{}.{}.{}` cannot store non-escaping `{}` (Law 4: Spans cannot be stored in regions)",
                                reg.name,
                                case.name,
                                col.name,
                                col.ty.format_dekker()
                            ),
                            col.span,
                        );
                    }
                }
            }
        }
    }

    for c in &module.consts {
        if type_contains_span(&c.ty, type_aliases) {
            diags.error(
                "DK-E311",
                "span",
                format!(
                    "module `const` `{}` cannot store non-escaping `{}` (Law 4: Spans cannot be stored in constants)",
                    c.name,
                    c.ty.format_dekker()
                ),
                c.span,
            );
        }
    }

    for iface in &module.interfaces {
        for m in &iface.methods {
            if type_contains_span(&m.ret_ty, type_aliases) {
                diags.error(
                    "DK-E311",
                    "span",
                    format!(
                        "interface method `{}.{}` cannot return non-escaping `{}` (Law 4: Spans cannot escape via return)",
                        iface.name,
                        m.name,
                        m.ret_ty.format_dekker()
                    ),
                    m.ret_ty.span,
                );
            }
            let label = format!("interface method `{}.{}`", iface.name, m.name);
            check_params_for_span_escapes(&m.params, &label, type_aliases, diags);
        }
    }

    for f in &module.functions {
        if type_contains_span(&f.ret_ty, type_aliases) {
            diags.error(
                "DK-E311",
                "span",
                format!(
                    "function `{}` cannot return non-escaping `{}` (Law 4: Spans cannot escape via return)",
                    f.name,
                    f.ret_ty.format_dekker()
                ),
                f.ret_ty.span,
            );
        }
        let label = format!("function `{}`", f.name);
        check_params_for_span_escapes(&f.params, &label, type_aliases, diags);
    }

    for imp in &module.implements {
        for m in &imp.methods {
            if type_contains_span(&m.ret_ty, type_aliases) {
                diags.error(
                    "DK-E311",
                    "span",
                    format!(
                        "method `{}.{}` cannot return non-escaping `{}` (Law 4: Spans cannot escape via return)",
                        imp.target_ty,
                        m.name,
                        m.ret_ty.format_dekker()
                    ),
                    m.ret_ty.span,
                );
            }
            let label = format!("method `{}.{}`", imp.target_ty, m.name);
            check_params_for_span_escapes(&m.params, &label, type_aliases, diags);
        }
    }

    for pipe in &module.pipelines {
        let label = format!("pipeline `{}`", pipe.name);
        check_params_for_span_escapes(&pipe.params, &label, type_aliases, diags);
    }
}

fn check_params_for_span_escapes(
    params: &[ParamDecl],
    owner_label: &str,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    diags: &mut DiagnosticBag,
) {
    for p in params {
        if matches!(p.mode, ParamMode::Out | ParamMode::Ref)
            && type_contains_span(&p.ty, type_aliases)
        {
            let mode_kw = match p.mode {
                ParamMode::Out => "out",
                ParamMode::Ref => "ref",
                _ => "",
            };
            diags.error(
                "DK-E311",
                "span",
                format!(
                    "`{mode_kw}` parameter `{}` in {owner_label} cannot have non-escaping `{}` (Law 4: Spans cannot escape via `out`/`ref` parameters)",
                    p.name,
                    p.ty.format_dekker()
                ),
                p.span,
            );
        }
        if fn_type_returns_span(&p.ty, type_aliases) {
            diags.error(
                "DK-E311",
                "span",
                format!(
                    "callable parameter `{}` in {owner_label} cannot return `Span<T>` / `ReadOnlySpan<T>` (Law 4)",
                    p.name
                ),
                p.span,
            );
        }
        if fn_type_has_out_ref_span_param(&p.ty, type_aliases) {
            diags.error(
                "DK-E311",
                "span",
                format!(
                    "callable parameter `{}` in {owner_label} cannot take `out`/`ref` `Span<T>` / `ReadOnlySpan<T>` parameters (Law 4)",
                    p.name
                ),
                p.span,
            );
        }
    }
}

/// Identifies a specific lexical owner variable (disambiguated by declaration scope depth
/// so inner shadowing cannot falsely invalidate an outer span).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct OwnerKey {
    name: String,
    decl_depth: usize,
}

#[derive(Debug, Clone)]
struct SpanOrigin {
    owners: BTreeSet<OwnerKey>,
    origin_depth: usize,
    invalidated: bool,
    invalidation_reason: Option<String>,
}

impl SpanOrigin {
    fn empty(origin_depth: usize) -> Self {
        Self {
            owners: BTreeSet::new(),
            origin_depth,
            invalidated: false,
            invalidation_reason: None,
        }
    }

    fn from_owner(key: OwnerKey) -> Self {
        let depth = key.decl_depth;
        let mut owners = BTreeSet::new();
        owners.insert(key);
        Self {
            owners,
            origin_depth: depth,
            invalidated: false,
            invalidation_reason: None,
        }
    }

    fn merge(a: &Self, b: &Self) -> Self {
        let mut owners = a.owners.clone();
        owners.extend(b.owners.iter().cloned());
        let invalidated = a.invalidated || b.invalidated;
        let invalidation_reason = a
            .invalidation_reason
            .clone()
            .or_else(|| b.invalidation_reason.clone());
        Self {
            owners,
            origin_depth: a.origin_depth.max(b.origin_depth),
            invalidated,
            invalidation_reason,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct LambdaSummary {
    captured_spans: BTreeMap<String, SpanOrigin>,
    invalidated_owners: BTreeMap<OwnerKey, String>,
}

#[derive(Debug, Clone)]
struct VarInfo {
    decl_depth: usize,
    is_span: bool,
    is_out_or_ref_param: bool,
    span_origin: Option<SpanOrigin>,
    /// Owners backing a `str` local (e.g. `var s = arena.AsStr();`) so `s.AsBytes()`
    /// inherits invalidation from `arena` as well as `s`.
    str_backing_owners: BTreeSet<OwnerKey>,
    /// If this variable holds a lambda closure, track captured outer spans and invalidated owners.
    lambda_summary: Option<LambdaSummary>,
}

#[derive(Debug, Clone, Default)]
struct ScopeFrame {
    vars: BTreeMap<String, VarInfo>,
    var_types: BTreeMap<String, String>,
    defers: Vec<(Vec<StmtId>, Span)>,
}

#[derive(Debug, Clone)]
struct LoopCtx {
    scope_depth: usize,
    header_len: usize,
    break_states: Vec<Vec<ScopeFrame>>,
}

#[derive(Debug, Clone)]
struct LambdaCaptureCtx {
    outer_depth_limit: usize,
    captured_spans: BTreeMap<String, SpanOrigin>,
    invalidated_owners: BTreeMap<OwnerKey, String>,
}

struct SpanEnv<'a> {
    module: &'a Module,
    type_aliases: &'a BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &'a BTreeMap<StmtId, bool>,
    expr_types: &'a BTreeMap<ExprId, TypeRef>,
    fn_invalidated_params: &'a BTreeMap<String, BTreeSet<usize>>,
    impl_invalidated_params: &'a BTreeMap<(String, String), BTreeSet<usize>>,
    impl_invalidates_self: &'a BTreeSet<(String, String)>,
}

struct FnSpanChecker<'a, 'd> {
    env: &'a SpanEnv<'a>,
    diags: &'d mut DiagnosticBag,
    fn_label: String,
    scopes: Vec<ScopeFrame>,
    loop_stack: Vec<LoopCtx>,
    lambda_stack: Vec<LambdaCaptureCtx>,
    lambda_summaries: BTreeMap<ExprId, LambdaSummary>,
    in_defer: bool,
    reported_defer_errors: BTreeSet<(u32, u32, String)>,
}

impl<'a, 'd> FnSpanChecker<'a, 'd> {
    fn new(env: &'a SpanEnv<'a>, diags: &'d mut DiagnosticBag) -> Self {
        Self {
            env,
            diags,
            fn_label: String::new(),
            scopes: vec![ScopeFrame::default()],
            loop_stack: Vec::new(),
            lambda_stack: Vec::new(),
            lambda_summaries: BTreeMap::new(),
            in_defer: false,
            reported_defer_errors: BTreeSet::new(),
        }
    }

    fn arena(&self) -> &'a AstArena {
        &self.env.module.arena
    }

    fn current_depth(&self) -> usize {
        self.scopes.len().saturating_sub(1)
    }

    fn push_scope(&mut self) {
        self.scopes.push(ScopeFrame::default());
    }

    fn pop_scope(&mut self, run_defers: bool) {
        if run_defers && !self.in_defer {
            let defers = self
                .scopes
                .last_mut()
                .map(|f| std::mem::take(&mut f.defers))
                .unwrap_or_default();
            self.run_defer_list(defers);
        }
        self.scopes.pop();
    }

    fn run_defer_list(&mut self, defers: Vec<(Vec<StmtId>, Span)>) {
        if defers.is_empty() {
            return;
        }
        let prev = self.in_defer;
        self.in_defer = true;
        for (body, _span) in defers.into_iter().rev() {
            self.push_scope();
            let _ = self.check_stmts(&body);
            self.pop_scope(false);
        }
        self.in_defer = prev;
    }

    fn run_defers_for_early_exit(&mut self, from_depth: usize) {
        if self.in_defer {
            return;
        }
        let top = self.scopes.len();
        let mut all_defers: Vec<(Vec<StmtId>, Span)> = Vec::new();
        for depth in (from_depth..top).rev() {
            let frame_defers = self.scopes[depth].defers.clone();
            all_defers.extend(frame_defers.into_iter().rev());
        }
        if all_defers.is_empty() {
            return;
        }
        let prev = self.in_defer;
        self.in_defer = true;
        for (body, _span) in all_defers {
            self.push_scope();
            let _ = self.check_stmts(&body);
            self.pop_scope(false);
        }
        self.in_defer = prev;
    }

    fn emit_span_error(&mut self, message: String, span: Span) {
        if self.in_defer
            && !self
                .reported_defer_errors
                .insert((span.start, span.end, message.clone()))
        {
            return;
        }
        self.diags.error("DK-E311", "span", message, span);
    }

    fn bind_var(&mut self, name: String, info: VarInfo) {
        if let Some(frame) = self.scopes.last_mut() {
            frame.vars.insert(name, info);
        }
    }

    fn bind_var_type(&mut self, name: &str, ty_name: String) {
        if let Some(frame) = self.scopes.last_mut() {
            frame.var_types.insert(name.to_string(), ty_name);
        }
    }

    fn lookup_var_type(&self, name: &str) -> Option<String> {
        for frame in self.scopes.iter().rev() {
            if frame.vars.contains_key(name) {
                return frame.var_types.get(name).cloned();
            }
        }
        None
    }

    fn resolve_expr_type_name(&self, expr_id: ExprId) -> Option<String> {
        if let Some(ty) = self.env.expr_types.get(&expr_id) {
            return Some(unwrap_alias_name(ty, self.env.type_aliases));
        }
        let unwrapped = unwrap_grouped_ref_move(self.arena(), expr_id);
        match self.arena().expr(unwrapped) {
            Expr::Ident(sym) => self.lookup_var_type(self.arena().text.resolve(*sym)),
            Expr::Call { callee, .. } => {
                if let Expr::Field { base, field } = self.arena().expr(*callee) {
                    if self.arena().text.resolve(*field) == "Init" {
                        let b = unwrap_grouped_ref_move(self.arena(), *base);
                        if let Expr::Ident(sym) = self.arena().expr(b) {
                            return Some(self.arena().text.resolve(*sym).to_string());
                        }
                    }
                }
                None
            }
            Expr::StructLit {
                ty_name: Some(sym), ..
            } => Some(self.arena().text.resolve(*sym).to_string()),
            _ => None,
        }
    }

    fn lookup_var(&self, name: &str) -> Option<&VarInfo> {
        for frame in self.scopes.iter().rev() {
            if let Some(info) = frame.vars.get(name) {
                return Some(info);
            }
        }
        None
    }

    fn lookup_var_mut(&mut self, name: &str) -> Option<&mut VarInfo> {
        for frame in self.scopes.iter_mut().rev() {
            if let Some(info) = frame.vars.get_mut(name) {
                return Some(info);
            }
        }
        None
    }

    fn check_function(&mut self, func: &FnDecl, impl_target: Option<&str>) {
        self.fn_label = match impl_target {
            Some(t) => format!("{t}.{}", func.name),
            None => func.name.clone(),
        };

        // Depth 0: `self` (for `implement` methods) and parameters.
        if let Some(target) = impl_target {
            self.bind_var(
                "self".to_string(),
                VarInfo {
                    decl_depth: 0,
                    is_span: false,
                    is_out_or_ref_param: false,
                    span_origin: None,
                    str_backing_owners: BTreeSet::new(),
                    lambda_summary: None,
                },
            );
            self.bind_var_type("self", target.to_string());
        }
        for p in &func.params {
            self.bind_param(p);
        }

        // Depth 1: function body.
        if let FnBody::Block(stmts) = &func.body {
            self.push_scope();
            let exited = self.check_stmts(stmts);
            self.pop_scope(!exited);
            if !exited {
                self.check_out_ref_param_validity(func.span);
            }
        }
    }

    fn check_pipeline(&mut self, pipe: &PipelineDecl) {
        self.fn_label = pipe.name.clone();
        for p in &pipe.params {
            self.bind_param(p);
        }
        self.push_scope();
        let exited = self.check_stmts(&pipe.steps);
        self.pop_scope(!exited);
    }

    fn bind_param(&mut self, p: &ParamDecl) {
        let is_span = type_contains_span(&p.ty, self.env.type_aliases);
        let is_out_or_ref = matches!(p.mode, ParamMode::Out | ParamMode::Ref);
        self.bind_var(
            p.name.clone(),
            VarInfo {
                decl_depth: 0,
                is_span,
                is_out_or_ref_param: is_out_or_ref,
                span_origin: is_span.then(|| SpanOrigin::empty(0)),
                str_backing_owners: BTreeSet::new(),
                lambda_summary: None,
            },
        );
        self.bind_var_type(&p.name, unwrap_alias_name(&p.ty, self.env.type_aliases));
    }

    fn check_out_ref_param_validity(&mut self, exit_span: Span) {
        let bad: Vec<(String, String)> = self
            .scopes
            .first()
            .map(|frame| {
                frame
                    .vars
                    .iter()
                    .filter_map(|(name, info)| {
                        if info.is_span && info.is_out_or_ref_param {
                            if let Some(origin) = &info.span_origin {
                                if origin.invalidated {
                                    let reason = origin
                                        .invalidation_reason
                                        .clone()
                                        .unwrap_or_else(|| "backing owner was invalidated".into());
                                    return Some((name.clone(), reason));
                                }
                            }
                        }
                        None
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (name, reason) in bad {
            self.emit_span_error(
                format!(
                    "`out`/`ref` Span parameter `{name}` holds an invalidated Span on exit from `{}` ({reason})",
                    self.fn_label
                ),
                exit_span,
            );
        }
    }

    fn check_stmts(&mut self, stmts: &[StmtId]) -> bool {
        for &sid in stmts {
            if self.check_stmt(sid) {
                return true;
            }
        }
        false
    }

    fn check_stmt(&mut self, stmt_id: StmtId) -> bool {
        if self.arena().ghost_stmts.contains(&stmt_id) {
            return false;
        }
        let span = self.arena().stmt_span(stmt_id);
        let stmt = self.arena().stmt(stmt_id).clone();
        match stmt {
            Stmt::VarDecl {
                is_using: _,
                ty,
                name,
                init,
            } => {
                let vname = self.arena().text.resolve(name).to_string();
                let is_local_const = self.arena().const_stmts.contains(&stmt_id);

                if let Some(ref t) = ty {
                    if fn_type_returns_span(t, self.env.type_aliases) {
                        self.emit_span_error(
                            format!(
                                "callable variable `{vname}` cannot return `Span<T>` / `ReadOnlySpan<T>` (Law 4)"
                            ),
                            t.span,
                        );
                    }
                    if fn_type_has_out_ref_span_param(t, self.env.type_aliases) {
                        self.emit_span_error(
                            format!(
                                "callable variable `{vname}` cannot take `out`/`ref` `Span<T>` / `ReadOnlySpan<T>` parameters (Law 4)"
                            ),
                            t.span,
                        );
                    }
                }

                // Evaluate `init` first (checking for uses of invalidated spans and applying any
                // inline invalidations such as `move`), then derive the resulting span origin.
                self.check_expr(init);
                let derived = self.derive_span_origin(init);
                let ty_is_span = ty
                    .as_ref()
                    .is_some_and(|t| type_contains_span(t, self.env.type_aliases));
                let expr_ty_is_span = self
                    .env
                    .expr_types
                    .get(&init)
                    .is_some_and(|t| type_contains_span(t, self.env.type_aliases));
                let is_span = ty_is_span || expr_ty_is_span || derived.is_some();

                if is_local_const && is_span {
                    self.emit_span_error(
                        format!(
                            "local `const` `{vname}` cannot hold a `Span<T>` / `ReadOnlySpan<T>` (Law 4: Spans cannot be stored in constants)"
                        ),
                        span,
                    );
                }

                let str_backing_owners = self.derive_str_backing_owners(init);
                let lambda_summary = self.lambda_summaries.get(&init).cloned();
                let decl_depth = self.current_depth();
                let span_origin = if is_span {
                    Some(derived.unwrap_or_else(|| SpanOrigin::empty(0)))
                } else {
                    None
                };
                let resolved_ty_name = ty
                    .as_ref()
                    .map(|t| unwrap_alias_name(t, self.env.type_aliases))
                    .or_else(|| self.resolve_expr_type_name(init));

                self.bind_var(
                    vname.clone(),
                    VarInfo {
                        decl_depth,
                        is_span,
                        is_out_or_ref_param: false,
                        span_origin,
                        str_backing_owners,
                        lambda_summary,
                    },
                );
                if let Some(ty_name) = resolved_ty_name {
                    self.bind_var_type(&vname, ty_name);
                }
                false
            }
            Stmt::Assign { target, op, value } => {
                let before_errs = self.diags.len();
                self.check_expr(value);
                let value_emitted_err = self.diags.len() > before_errs;

                let unwrapped_target = unwrap_grouped(self.arena(), target);
                if matches!(op, AssignOp::Assign) {
                    if let Expr::Ident(dst_sym) = self.arena().expr(unwrapped_target) {
                        let dst_name = self.arena().text.resolve(*dst_sym).to_string();
                        let dst_info = self
                            .lookup_var(&dst_name)
                            .map(|info| (info.decl_depth, info.is_span));

                        if let Some((dst_depth, true)) = dst_info {
                            let src_origin = self
                                .derive_span_origin(value)
                                .unwrap_or_else(|| SpanOrigin::empty(0));
                            if src_origin.invalidated {
                                if !value_emitted_err {
                                    let reason = src_origin
                                        .invalidation_reason
                                        .clone()
                                        .unwrap_or_else(|| "backing owner was invalidated".into());
                                    self.emit_span_error(
                                        format!(
                                            "cannot assign invalidated Span into `{dst_name}` ({reason})"
                                        ),
                                        span,
                                    );
                                }
                                if let Some(var) = self.lookup_var_mut(&dst_name) {
                                    var.span_origin = Some(src_origin);
                                }
                            } else if src_origin.origin_depth > dst_depth {
                                self.emit_span_error(
                                    format!(
                                        "cannot assign Span derived from inner scope (depth {}) into outer variable `{dst_name}` (depth {}) (Law 4: non-escaping spans)",
                                        src_origin.origin_depth, dst_depth
                                    ),
                                    span,
                                );
                            } else if let Some(var) = self.lookup_var_mut(&dst_name) {
                                var.span_origin = Some(src_origin);
                            }
                            return false;
                        }

                        // Reassigning a non-span variable invalidates any spans owned by it.
                        let new_str_owners = self.derive_str_backing_owners(value);
                        let new_lambda = self.lambda_summaries.get(&value).cloned();
                        self.invalidate_owner_by_name(
                            &dst_name,
                            format!("owner `{dst_name}` was reassigned"),
                        );
                        if let Some(var) = self.lookup_var_mut(&dst_name) {
                            var.str_backing_owners = new_str_owners;
                            var.lambda_summary = new_lambda;
                        }
                        return false;
                    }
                }

                // Compound assignment or indexed/field assignment (e.g. `sp[i] = v`):
                // check `target` as an expression so writing through an invalidated span is caught.
                self.check_expr(target);
                false
            }
            Stmt::ExprStmt(expr_id) => {
                self.check_expr(expr_id);
                false
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if self.arena().comptime_if_stmts.contains(&stmt_id) {
                    let selected = self
                        .env
                        .comptime_branches
                        .get(&stmt_id)
                        .copied()
                        .unwrap_or(true);
                    let branch = if selected { &then_body } else { &else_body };
                    self.push_scope();
                    let exited = self.check_stmts(branch);
                    self.pop_scope(!exited);
                    return exited;
                }

                self.check_expr(cond);
                let mut pat_bindings = Vec::new();
                self.collect_is_pattern_bindings(cond, &mut pat_bindings);

                let before = self.scopes.clone();

                // Then-branch
                self.push_scope();
                let then_depth = self.current_depth();
                for (bname, borigin) in pat_bindings {
                    let is_span = borigin.is_some();
                    self.bind_var(
                        bname,
                        VarInfo {
                            decl_depth: then_depth,
                            is_span,
                            is_out_or_ref_param: false,
                            span_origin: borigin,
                            str_backing_owners: BTreeSet::new(),
                            lambda_summary: None,
                        },
                    );
                }
                let then_exited = self.check_stmts(&then_body);
                self.pop_scope(!then_exited);
                let after_then = self.scopes.clone();

                // Else-branch
                self.scopes = before;
                let else_exited = if else_body.is_empty() {
                    false
                } else {
                    self.push_scope();
                    let ex = self.check_stmts(&else_body);
                    self.pop_scope(!ex);
                    ex
                };
                let after_else = self.scopes.clone();

                match (then_exited, else_exited) {
                    (true, true) => true,
                    (true, false) => {
                        self.scopes = after_else;
                        false
                    }
                    (false, true) => {
                        self.scopes = after_then;
                        false
                    }
                    (false, false) => {
                        self.scopes = merge_scope_stacks(&[after_then, after_else]);
                        false
                    }
                }
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                self.check_expr(init);
                let init_origin = self.derive_span_origin(init);
                let init_is_span = init_origin.is_some()
                    || self
                        .env
                        .expr_types
                        .get(&init)
                        .is_some_and(|t| type_contains_span(t, self.env.type_aliases));
                let var_name = self.arena().text.resolve(var).to_string();

                let before = self.scopes.clone();

                // Body branch
                self.push_scope();
                let body_depth = self.current_depth();
                self.bind_var(
                    var_name,
                    VarInfo {
                        decl_depth: body_depth,
                        is_span: init_is_span,
                        is_out_or_ref_param: false,
                        span_origin: if init_is_span {
                            Some(init_origin.unwrap_or_else(|| SpanOrigin::empty(0)))
                        } else {
                            None
                        },
                        str_backing_owners: self.derive_str_backing_owners(init),
                        lambda_summary: self.lambda_summaries.get(&init).cloned(),
                    },
                );
                let body_exited = self.check_stmts(&body);
                self.pop_scope(!body_exited);
                let after_body = self.scopes.clone();

                // Else branch
                self.scopes = before;
                let else_exited = if else_body.is_empty() {
                    false
                } else {
                    self.push_scope();
                    let ex = self.check_stmts(&else_body);
                    self.pop_scope(!ex);
                    ex
                };
                let after_else = self.scopes.clone();

                match (body_exited, else_exited) {
                    (true, true) => true,
                    (true, false) => {
                        self.scopes = after_else;
                        false
                    }
                    (false, true) => {
                        self.scopes = after_body;
                        false
                    }
                    (false, false) => {
                        self.scopes = merge_scope_stacks(&[after_body, after_else]);
                        false
                    }
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                self.check_expr(scrutinee);
                let scrut_origin = self.derive_span_origin(scrutinee);
                let before = self.scopes.clone();

                let has_default = arms
                    .iter()
                    .any(|a| matches!(a.pattern, SwitchPattern::Default));
                let has_ok = arms
                    .iter()
                    .any(|a| matches!(a.pattern, SwitchPattern::Ok(_)));
                let has_err = arms
                    .iter()
                    .any(|a| matches!(a.pattern, SwitchPattern::Err(_)));
                let has_some = arms
                    .iter()
                    .any(|a| matches!(a.pattern, SwitchPattern::Some(_)));
                let has_none = arms
                    .iter()
                    .any(|a| matches!(a.pattern, SwitchPattern::None));
                let exhaustive = has_default || (has_ok && has_err) || (has_some && has_none);

                let mut live_branches: Vec<Vec<ScopeFrame>> = Vec::new();
                for arm in arms {
                    self.scopes = before.clone();
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        self.check_expr(pe);
                    }
                    self.push_scope();
                    let arm_depth = self.current_depth();
                    if let Some(bsym) = arm.pattern.binding() {
                        let bname = self.arena().text.resolve(bsym).to_string();
                        let arm_origin = match arm.pattern {
                            SwitchPattern::Some(_) | SwitchPattern::Ok(_) => scrut_origin.clone(),
                            SwitchPattern::Err(_) => self.derive_err_span_origin(scrutinee),
                            _ => None,
                        };
                        let is_span = arm_origin.is_some();
                        self.bind_var(
                            bname,
                            VarInfo {
                                decl_depth: arm_depth,
                                is_span,
                                is_out_or_ref_param: false,
                                span_origin: arm_origin,
                                str_backing_owners: BTreeSet::new(),
                                lambda_summary: None,
                            },
                        );
                    }
                    let arm_exited = self.check_stmts(&arm.body);
                    self.pop_scope(!arm_exited);
                    if !arm_exited {
                        live_branches.push(self.scopes.clone());
                    }
                }

                if !exhaustive {
                    live_branches.push(before);
                }

                if live_branches.is_empty() {
                    true
                } else {
                    self.scopes = merge_scope_stacks(&live_branches);
                    false
                }
            }
            Stmt::While { cond, body } => {
                let pre_invs = self.scan_loop_invalidations(Some(cond), None, &body);
                let before_loop = self.scopes.clone();
                let header_len = before_loop.len();

                self.apply_loop_back_edge_invalidations(&pre_invs);
                self.check_expr(cond);

                self.push_scope();
                let body_depth = self.current_depth();
                self.loop_stack.push(LoopCtx {
                    scope_depth: body_depth,
                    header_len,
                    break_states: Vec::new(),
                });
                let body_exited = self.check_stmts(&body);
                self.pop_scope(!body_exited);
                let loop_ctx = self.loop_stack.pop();

                let mut exit_states = vec![before_loop];
                if !body_exited {
                    exit_states.push(self.scopes.clone());
                }
                if let Some(ctx) = loop_ctx {
                    exit_states.extend(ctx.break_states);
                }
                self.scopes = merge_scope_stacks(&exit_states);
                false
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                self.push_scope();
                if let Some(init_sid) = init {
                    let _ = self.check_stmt(init_sid);
                }

                let pre_invs = self.scan_loop_invalidations(cond, step, &body);
                let before_loop = self.scopes.clone();
                let header_len = before_loop.len();

                self.apply_loop_back_edge_invalidations(&pre_invs);
                if let Some(cond_eid) = cond {
                    self.check_expr(cond_eid);
                }

                self.push_scope();
                let body_depth = self.current_depth();
                self.loop_stack.push(LoopCtx {
                    scope_depth: body_depth,
                    header_len,
                    break_states: Vec::new(),
                });
                let body_exited = self.check_stmts(&body);
                self.pop_scope(!body_exited);
                if !body_exited {
                    if let Some(step_sid) = step {
                        let _ = self.check_stmt(step_sid);
                    }
                }
                let loop_ctx = self.loop_stack.pop();

                let mut exit_states = vec![before_loop];
                if !body_exited {
                    exit_states.push(self.scopes.clone());
                }
                if let Some(ctx) = loop_ctx {
                    exit_states.extend(ctx.break_states);
                }
                self.scopes = merge_scope_stacks(&exit_states);
                self.pop_scope(true);
                false
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                self.check_expr(start);
                self.check_expr(end);

                let pre_invs = self.scan_loop_invalidations(None, None, &body);
                let before_loop = self.scopes.clone();
                let header_len = before_loop.len();

                self.apply_loop_back_edge_invalidations(&pre_invs);

                self.push_scope();
                let body_depth = self.current_depth();
                let vname = self.arena().text.resolve(var).to_string();
                self.bind_var(
                    vname,
                    VarInfo {
                        decl_depth: body_depth,
                        is_span: false,
                        is_out_or_ref_param: false,
                        span_origin: None,
                        str_backing_owners: BTreeSet::new(),
                        lambda_summary: None,
                    },
                );
                self.loop_stack.push(LoopCtx {
                    scope_depth: body_depth,
                    header_len,
                    break_states: Vec::new(),
                });
                let body_exited = self.check_stmts(&body);
                self.pop_scope(!body_exited);
                let loop_ctx = self.loop_stack.pop();

                let mut exit_states = vec![before_loop];
                if !body_exited {
                    exit_states.push(self.scopes.clone());
                }
                if let Some(ctx) = loop_ctx {
                    exit_states.extend(ctx.break_states);
                }
                self.scopes = merge_scope_stacks(&exit_states);
                false
            }
            Stmt::Foreach {
                parallel: _,
                var,
                region_expr,
                reductions: _,
                body,
            } => {
                self.check_expr(region_expr);

                let pre_invs = self.scan_loop_invalidations(None, None, &body);
                let before_loop = self.scopes.clone();
                let header_len = before_loop.len();

                self.apply_loop_back_edge_invalidations(&pre_invs);

                self.push_scope();
                let body_depth = self.current_depth();
                let vname = self.arena().text.resolve(var).to_string();
                self.bind_var(
                    vname,
                    VarInfo {
                        decl_depth: body_depth,
                        is_span: false,
                        is_out_or_ref_param: false,
                        span_origin: None,
                        str_backing_owners: BTreeSet::new(),
                        lambda_summary: None,
                    },
                );
                self.loop_stack.push(LoopCtx {
                    scope_depth: body_depth,
                    header_len,
                    break_states: Vec::new(),
                });
                let body_exited = self.check_stmts(&body);
                self.pop_scope(!body_exited);
                let loop_ctx = self.loop_stack.pop();

                let mut exit_states = vec![before_loop];
                if !body_exited {
                    exit_states.push(self.scopes.clone());
                }
                if let Some(ctx) = loop_ctx {
                    exit_states.extend(ctx.break_states);
                }
                self.scopes = merge_scope_stacks(&exit_states);
                false
            }
            Stmt::Defer { body } => {
                if let Some(frame) = self.scopes.last_mut() {
                    frame.defers.push((body, span));
                }
                false
            }
            Stmt::Break => {
                if let Some(loop_ctx) = self.loop_stack.last().cloned() {
                    self.run_defers_for_early_exit(loop_ctx.scope_depth);
                    let snap = self.scopes[..loop_ctx.header_len].to_vec();
                    if let Some(ctx_mut) = self.loop_stack.last_mut() {
                        ctx_mut.break_states.push(snap);
                    }
                }
                true
            }
            Stmt::Continue => {
                if let Some(loop_ctx) = self.loop_stack.last().cloned() {
                    self.run_defers_for_early_exit(loop_ctx.scope_depth);
                }
                true
            }
            Stmt::Parallel(stmts) => {
                // Any owner invalidated by one parallel arm renders pre-existing spans derived
                // from that owner unsafe across sibling arms as well.
                let par_invs = self.scan_loop_invalidations(None, None, &stmts);
                self.push_scope();
                self.apply_loop_back_edge_invalidations(&par_invs);
                let exited = self.check_stmts(&stmts);
                self.pop_scope(!exited);
                exited
            }
            Stmt::Snapshot { region_expr, body } => {
                self.check_expr(region_expr);
                if let Some(owner) = extract_root_ident(self.arena(), region_expr) {
                    self.invalidate_owner_by_name(&owner, format!("`snapshot ({owner})`"));
                }
                self.push_scope();
                let exited = self.check_stmts(&body);
                self.pop_scope(!exited);
                exited
            }
            Stmt::GhostBlock(_) => false,
            Stmt::Return(opt_val) => {
                if let Some(val) = opt_val {
                    self.check_expr(val);
                    if self.expr_is_span(val) {
                        let val_span = self.arena().expr_span(val);
                        let target = if self.lambda_stack.is_empty() {
                            format!("function `{}`", self.fn_label)
                        } else {
                            "lambda".to_string()
                        };
                        self.emit_span_error(
                            format!(
                                "cannot return a `Span<T>` / `ReadOnlySpan<T>` from {target} (Law 4: non-escaping spans)"
                            ),
                            val_span,
                        );
                    }
                }
                let exit_from = self
                    .lambda_stack
                    .last()
                    .map_or(0, |ctx| ctx.outer_depth_limit);
                self.run_defers_for_early_exit(exit_from);
                if self.lambda_stack.is_empty() {
                    self.check_out_ref_param_validity(span);
                }
                true
            }
        }
    }

    fn check_expr(&mut self, expr_id: ExprId) {
        let span = self.arena().expr_span(expr_id);
        let expr = self.arena().expr(expr_id).clone();
        match expr {
            Expr::IntLit(_)
            | Expr::FloatLit(_)
            | Expr::StrLit(_)
            | Expr::CharLit(_, _)
            | Expr::BoolLit(_)
            | Expr::NoneLit
            | Expr::GenericInst { .. } => {}
            Expr::InterpStr(parts) => {
                for part in parts {
                    if let InterpPart::Expr(e) = part {
                        self.check_expr(e);
                    }
                }
            }
            Expr::Ident(sym) => {
                let name = self.arena().text.resolve(sym).to_string();
                self.check_ident_use(&name, span);
            }
            Expr::OutVar(sym) => {
                let name = self.arena().text.resolve(sym).to_string();
                let decl_depth = self.current_depth();
                let is_span = self
                    .env
                    .expr_types
                    .get(&expr_id)
                    .is_some_and(|t| type_contains_span(t, self.env.type_aliases));
                self.bind_var(
                    name,
                    VarInfo {
                        decl_depth,
                        is_span,
                        is_out_or_ref_param: false,
                        span_origin: is_span.then(|| SpanOrigin::empty(decl_depth)),
                        str_backing_owners: BTreeSet::new(),
                        lambda_summary: None,
                    },
                );
            }
            Expr::Field { base, field: _ } | Expr::OptionalField { base, field: _ } => {
                self.check_expr(base);
            }
            Expr::NumericConversion { receiver, .. } => {
                self.check_expr(receiver);
            }
            Expr::BitIndex { base, bit } => {
                self.check_expr(base);
                self.check_expr(bit);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.check_expr(base);
                self.check_expr(hi);
                self.check_expr(lo);
            }
            Expr::Grouped(inner) | Expr::Try(inner) | Expr::Ref(inner) => {
                self.check_expr(inner);
            }
            Expr::Move(inner) => {
                self.check_expr(inner);
                let target = unwrap_grouped_ref_move(self.arena(), inner);
                if let Expr::Ident(sym) = self.arena().expr(target) {
                    let owner = self.arena().text.resolve(*sym).to_string();
                    self.invalidate_owner_by_name(&owner, format!("moved via `move {owner}`"));
                }
            }
            Expr::Unary { op: _, rhs } => {
                self.check_expr(rhs);
            }
            Expr::Binary { op, lhs, rhs } => {
                self.check_expr(lhs);
                if matches!(op, BinaryOp::And) {
                    let mut pat_bindings = Vec::new();
                    self.collect_is_pattern_bindings(lhs, &mut pat_bindings);
                    let before_rhs = self.scopes.clone();
                    if !pat_bindings.is_empty() {
                        self.push_scope();
                        let d = self.current_depth();
                        for (bname, borigin) in pat_bindings {
                            let is_span = borigin.is_some();
                            self.bind_var(
                                bname,
                                VarInfo {
                                    decl_depth: d,
                                    is_span,
                                    is_out_or_ref_param: false,
                                    span_origin: borigin,
                                    str_backing_owners: BTreeSet::new(),
                                    lambda_summary: None,
                                },
                            );
                        }
                        self.check_expr(rhs);
                        self.pop_scope(false);
                    } else {
                        self.check_expr(rhs);
                    }
                    let after_rhs = self.scopes.clone();
                    self.scopes = merge_scope_stacks(&[before_rhs, after_rhs]);
                } else if matches!(op, BinaryOp::Or | BinaryOp::Coalesce) {
                    let before_rhs = self.scopes.clone();
                    self.check_expr(rhs);
                    let after_rhs = self.scopes.clone();
                    self.scopes = merge_scope_stacks(&[before_rhs, after_rhs]);
                } else {
                    self.check_expr(rhs);
                }
            }
            Expr::Call { callee, args } => {
                self.check_call(callee, &args);
            }
            Expr::StructLit { fields, .. } => {
                for (_fname, fval) in fields {
                    self.check_expr(fval);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.check_expr(scrutinee);
                let scrut_origin = self.derive_span_origin(scrutinee);
                let before = self.scopes.clone();
                let mut arm_states = Vec::new();
                for arm in arms {
                    self.scopes = before.clone();
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        self.check_expr(pe);
                    }
                    self.push_scope();
                    let arm_depth = self.current_depth();
                    if let Some(bsym) = arm.pattern.binding() {
                        let bname = self.arena().text.resolve(bsym).to_string();
                        let arm_origin = match arm.pattern {
                            SwitchPattern::Some(_) | SwitchPattern::Ok(_) => scrut_origin.clone(),
                            SwitchPattern::Err(_) => self.derive_err_span_origin(scrutinee),
                            _ => None,
                        };
                        let is_span = arm_origin.is_some();
                        self.bind_var(
                            bname,
                            VarInfo {
                                decl_depth: arm_depth,
                                is_span,
                                is_out_or_ref_param: false,
                                span_origin: arm_origin,
                                str_backing_owners: BTreeSet::new(),
                                lambda_summary: None,
                            },
                        );
                    }
                    self.check_expr(arm.value);
                    self.pop_scope(false);
                    arm_states.push(self.scopes.clone());
                }
                if !arm_states.is_empty() {
                    self.scopes = merge_scope_stacks(&arm_states);
                }
            }
            Expr::IsPattern { scrutinee, .. } => {
                self.check_expr(scrutinee);
            }
            Expr::Query { source, stages } => {
                self.check_expr(source);
                for stage in stages {
                    if let Some(rhs) = stage.rhs_region {
                        self.check_expr(rhs);
                    }
                    self.push_scope();
                    let d = self.current_depth();
                    let pname = self.arena().text.resolve(stage.lambda_param).to_string();
                    self.bind_var(
                        pname,
                        VarInfo {
                            decl_depth: d,
                            is_span: false,
                            is_out_or_ref_param: false,
                            span_origin: None,
                            str_backing_owners: BTreeSet::new(),
                            lambda_summary: None,
                        },
                    );
                    if let Some(sp) = stage.second_param {
                        let sp_name = self.arena().text.resolve(sp).to_string();
                        self.bind_var(
                            sp_name,
                            VarInfo {
                                decl_depth: d,
                                is_span: false,
                                is_out_or_ref_param: false,
                                span_origin: None,
                                str_backing_owners: BTreeSet::new(),
                                lambda_summary: None,
                            },
                        );
                    }
                    self.check_expr(stage.lambda_body);
                    self.pop_scope(false);
                }
            }
            Expr::Lambda { params, body } => {
                self.check_lambda(expr_id, &params, &body, span);
            }
            Expr::OkVal(opt_e) => {
                if let Some(e) = opt_e {
                    self.check_expr(e);
                }
            }
            Expr::ErrVal(e) => {
                self.check_expr(e);
            }
        }
    }

    fn check_ident_use(&mut self, name: &str, span: Span) {
        let lookup = self.lookup_var(name).cloned();
        let Some(info) = lookup else {
            return;
        };

        if info.is_span {
            if let Some(origin) = &info.span_origin {
                if origin.invalidated {
                    let reason = origin
                        .invalidation_reason
                        .clone()
                        .unwrap_or_else(|| "backing owner was invalidated".into());
                    self.emit_span_error(
                        format!(
                            "cannot use Span `{name}` after its backing owner was invalidated ({reason}) (Law 4)"
                        ),
                        span,
                    );
                }
                // Record outer span captures for active enclosing lambdas.
                for lctx in &mut self.lambda_stack {
                    if info.decl_depth < lctx.outer_depth_limit {
                        lctx.captured_spans
                            .entry(name.to_string())
                            .and_modify(|prev| *prev = SpanOrigin::merge(prev, origin))
                            .or_insert_with(|| origin.clone());
                    }
                }
            }
        }

        if let Some(summary) = &info.lambda_summary {
            for (sp_name, sp_origin) in &summary.captured_spans {
                if sp_origin.invalidated {
                    let reason = sp_origin
                        .invalidation_reason
                        .clone()
                        .unwrap_or_else(|| "backing owner was invalidated".into());
                    self.emit_span_error(
                        format!(
                            "cannot use lambda `{name}` capturing Span `{sp_name}` after its backing owner was invalidated ({reason}) (Law 4)"
                        ),
                        span,
                    );
                }
            }
        }
    }

    fn check_call(&mut self, callee: ExprId, args: &[ExprId]) {
        let callee_expr = self.arena().expr(callee).clone();
        if let Expr::Field { base, field } = callee_expr {
            let method = self.arena().text.resolve(field).to_string();
            self.check_expr(base);

            // For `r.ColumnSpan(Col)`, `args[0]` is a column identifier, not a local variable.
            if method != "ColumnSpan" {
                for &arg in args {
                    self.check_expr(arg);
                }
                for &arg in args {
                    self.apply_inline_lambda_invalidations(arg);
                }
            }

            match method.as_str() {
                "Reset" | "Restore" | "FlipFrame" | "Compact" | "Drop" | "Destroy" | "Release"
                | "Rollback" | "SweepOrphans" => {
                    if let Some(owner) = extract_root_ident(self.arena(), base) {
                        self.invalidate_owner_by_name(&owner, format!("`{owner}.{method}(...)`"));
                    }
                }
                "PageFlip" | "PageFlipSwap" => {
                    let dst_owner = extract_root_ident(self.arena(), base);
                    let src_owner = args
                        .first()
                        .and_then(|&a| extract_root_ident(self.arena(), a));
                    if let Some(dst) = &dst_owner {
                        self.invalidate_owner_by_name(dst, format!("`{dst}.{method}(...)`"));
                    }
                    if let Some(src) = &src_owner {
                        let label = match &dst_owner {
                            Some(dst) => format!("`{dst}.{method}(...)`"),
                            None => format!("`{method}(...)`"),
                        };
                        self.invalidate_owner_by_name(src, label);
                    }
                }
                _ => {
                    if let Some(base_ty_name) = self.resolve_expr_type_name(base) {
                        let impl_key = (base_ty_name.clone(), method.clone());
                        if self.env.impl_invalidates_self.contains(&impl_key) {
                            if let Some(owner) = extract_root_ident(self.arena(), base) {
                                self.invalidate_owner_by_name(
                                    &owner,
                                    format!("call to `{base_ty_name}.{method}`"),
                                );
                            }
                        }
                        if let Some(inv_params) = self.env.impl_invalidated_params.get(&impl_key) {
                            for &idx in inv_params {
                                if let Some(&arg_id) = args.get(idx) {
                                    if let Some(owner) = extract_root_ident(self.arena(), arg_id) {
                                        self.invalidate_owner_by_name(
                                            &owner,
                                            format!("call to `{base_ty_name}.{method}`"),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            return;
        }

        // Free function call or lambda invocation
        self.check_expr(callee);
        for &arg in args {
            self.check_expr(arg);
        }
        for &arg in args {
            self.apply_inline_lambda_invalidations(arg);
        }

        let unwrapped_callee = unwrap_grouped(self.arena(), callee);
        if let Expr::Ident(sym) = self.arena().expr(unwrapped_callee) {
            let fname = self.arena().text.resolve(*sym).to_string();
            // If `fname` is a local lambda variable, apply any owner invalidations its body performs.
            if let Some(summary) = self
                .lookup_var(&fname)
                .and_then(|v| v.lambda_summary.clone())
            {
                for (owner_key, reason) in summary.invalidated_owners {
                    self.invalidate_owner_key(&owner_key, reason, false);
                }
            }
            if let Some(inv_params) = self.env.fn_invalidated_params.get(&fname) {
                for &idx in inv_params {
                    if let Some(&arg_id) = args.get(idx) {
                        if let Some(owner) = extract_root_ident(self.arena(), arg_id) {
                            self.invalidate_owner_by_name(&owner, format!("call to `{fname}`"));
                        }
                    }
                }
            }
        }
    }

    fn apply_inline_lambda_invalidations(&mut self, arg: ExprId) {
        let unwrapped = unwrap_grouped(self.arena(), arg);
        if let Some(summary) = self.lambda_summaries.get(&unwrapped).cloned() {
            for (owner_key, reason) in summary.invalidated_owners {
                self.invalidate_owner_key(&owner_key, reason, false);
            }
        }
    }

    fn check_lambda(
        &mut self,
        expr_id: ExprId,
        params: &[dekker_front::ast::LambdaParam],
        body: &LambdaBody,
        span: Span,
    ) {
        let saved_scopes = self.scopes.clone();
        let outer_depth_limit = self.scopes.len();

        self.push_scope();
        let lambda_depth = self.current_depth();
        for p in params {
            let pname = self.arena().text.resolve(p.name).to_string();
            let is_span =
                p.ty.as_ref()
                    .is_some_and(|t| type_contains_span(t, self.env.type_aliases));
            if let Some(ref t) = p.ty {
                if fn_type_returns_span(t, self.env.type_aliases) {
                    self.emit_span_error(
                        format!(
                            "lambda parameter `{pname}` cannot have a callable type returning `Span<T>` / `ReadOnlySpan<T>` (Law 4)"
                        ),
                        p.span,
                    );
                }
                if fn_type_has_out_ref_span_param(t, self.env.type_aliases) {
                    self.emit_span_error(
                        format!(
                            "lambda parameter `{pname}` cannot have a callable type with `out`/`ref` `Span<T>` / `ReadOnlySpan<T>` parameters (Law 4)"
                        ),
                        p.span,
                    );
                }
            }
            self.bind_var(
                pname.clone(),
                VarInfo {
                    decl_depth: lambda_depth,
                    is_span,
                    is_out_or_ref_param: false,
                    span_origin: is_span.then(|| SpanOrigin::empty(lambda_depth)),
                    str_backing_owners: BTreeSet::new(),
                    lambda_summary: None,
                },
            );
            if let Some(ref t) = p.ty {
                self.bind_var_type(&pname, unwrap_alias_name(t, self.env.type_aliases));
            }
        }

        self.lambda_stack.push(LambdaCaptureCtx {
            outer_depth_limit,
            captured_spans: BTreeMap::new(),
            invalidated_owners: BTreeMap::new(),
        });

        let mut reported_return_span = false;
        match body {
            LambdaBody::Expr(body_eid) => {
                self.check_expr(*body_eid);
                if self.expr_is_span(*body_eid) {
                    reported_return_span = true;
                    self.emit_span_error(
                        "lambda cannot return a `Span<T>` / `ReadOnlySpan<T>` (Law 4: non-escaping spans)".to_string(),
                        self.arena().expr_span(*body_eid),
                    );
                }
            }
            LambdaBody::Block(stmts) => {
                let exited = self.check_stmts(stmts);
                self.pop_scope(!exited);
                // Re-push dummy frame so uniform pop/restore below works cleanly.
                self.push_scope();
            }
        }

        if !reported_return_span {
            if let Some(lty) = self.env.expr_types.get(&expr_id) {
                if fn_type_returns_span(lty, self.env.type_aliases) {
                    self.emit_span_error(
                        "lambda cannot return a `Span<T>` / `ReadOnlySpan<T>` (Law 4: non-escaping spans)".to_string(),
                        span,
                    );
                }
            }
        }

        let capture_ctx = self.lambda_stack.pop();
        self.scopes = saved_scopes;

        if let Some(ctx) = capture_ctx {
            // Reject capturing any span whose backing owner is mutated/invalidated inside the lambda.
            for (sp_name, sp_origin) in &ctx.captured_spans {
                for owner in &sp_origin.owners {
                    if let Some(reason) = ctx.invalidated_owners.get(owner) {
                        self.emit_span_error(
                            format!(
                                "lambda captures Span `{sp_name}` whose backing owner `{}` is invalidated inside the lambda ({reason}) (Law 4)",
                                owner.name
                            ),
                            span,
                        );
                    }
                }
            }

            // Propagate outer captures / invalidations to any enclosing outer lambda.
            for outer_ctx in &mut self.lambda_stack {
                for (sp_name, sp_origin) in &ctx.captured_spans {
                    if sp_origin.origin_depth < outer_ctx.outer_depth_limit {
                        outer_ctx
                            .captured_spans
                            .entry(sp_name.clone())
                            .and_modify(|prev| *prev = SpanOrigin::merge(prev, sp_origin))
                            .or_insert_with(|| sp_origin.clone());
                    }
                }
                for (owner_key, reason) in &ctx.invalidated_owners {
                    if owner_key.decl_depth < outer_ctx.outer_depth_limit {
                        outer_ctx
                            .invalidated_owners
                            .entry(owner_key.clone())
                            .or_insert_with(|| reason.clone());
                    }
                }
            }

            self.lambda_summaries.insert(
                expr_id,
                LambdaSummary {
                    captured_spans: ctx.captured_spans,
                    invalidated_owners: ctx.invalidated_owners,
                },
            );
        }
    }

    fn invalidate_owner_by_name(&mut self, name: &str, reason: String) {
        let Some(decl_depth) = self.lookup_var(name).map(|v| v.decl_depth) else {
            return;
        };
        let key = OwnerKey {
            name: name.to_string(),
            decl_depth,
        };
        self.invalidate_owner_key(&key, reason, false);
    }

    fn invalidate_owner_key(&mut self, owner: &OwnerKey, reason: String, is_back_edge: bool) {
        // Record outer owner invalidation for active enclosing lambdas.
        for lctx in &mut self.lambda_stack {
            if owner.decl_depth < lctx.outer_depth_limit {
                lctx.invalidated_owners
                    .entry(owner.clone())
                    .or_insert_with(|| reason.clone());
            }
        }

        for frame in &mut self.scopes {
            for info in frame.vars.values_mut() {
                if let Some(origin) = &mut info.span_origin {
                    if origin.owners.contains(owner) {
                        if !origin.invalidated || !is_back_edge {
                            origin.invalidation_reason = Some(reason.clone());
                        }
                        origin.invalidated = true;
                    }
                }
                if let Some(summary) = &mut info.lambda_summary {
                    for sp_origin in summary.captured_spans.values_mut() {
                        if sp_origin.owners.contains(owner) {
                            if !sp_origin.invalidated || !is_back_edge {
                                sp_origin.invalidation_reason = Some(reason.clone());
                            }
                            sp_origin.invalidated = true;
                        }
                    }
                }
            }
        }
    }

    fn apply_loop_back_edge_invalidations(&mut self, invs: &BTreeMap<OwnerKey, String>) {
        for (owner_key, reason) in invs {
            self.invalidate_owner_key(
                owner_key,
                format!("{reason} on a previous loop iteration"),
                true,
            );
        }
    }

    /// Returns `true` if `expr_id` evaluates to a `Span<T>` or `ReadOnlySpan<T>` (including
    /// `T?` / `T ! E`).
    fn expr_is_span(&self, expr_id: ExprId) -> bool {
        if self
            .env
            .expr_types
            .get(&expr_id)
            .is_some_and(|t| type_contains_span(t, self.env.type_aliases))
        {
            return true;
        }
        self.derive_span_origin(expr_id).is_some()
    }

    /// Derives the `SpanOrigin` of an expression if it produces a `Span<T>` / `ReadOnlySpan<T>`.
    fn derive_span_origin(&self, expr_id: ExprId) -> Option<SpanOrigin> {
        match self.arena().expr(expr_id) {
            Expr::Ident(sym) => {
                let name = self.arena().text.resolve(*sym);
                let info = self.lookup_var(name)?;
                if info.is_span {
                    Some(
                        info.span_origin
                            .clone()
                            .unwrap_or_else(|| SpanOrigin::empty(info.decl_depth)),
                    )
                } else {
                    None
                }
            }
            Expr::Grouped(inner)
            | Expr::Move(inner)
            | Expr::Ref(inner)
            | Expr::Try(inner)
            | Expr::OkVal(Some(inner))
            | Expr::ErrVal(inner) => self.derive_span_origin(*inner),
            Expr::Binary {
                op: BinaryOp::Coalesce,
                lhs,
                rhs,
            } => match (self.derive_span_origin(*lhs), self.derive_span_origin(*rhs)) {
                (Some(a), Some(b)) => Some(SpanOrigin::merge(&a, &b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            },
            Expr::Switch { scrutinee, arms } => {
                let scrut_origin = self.derive_span_origin(*scrutinee);
                let mut merged: Option<SpanOrigin> = None;
                for arm in arms {
                    let arm_origin = if let Some(bsym) = arm.pattern.binding() {
                        let bname = self.arena().text.resolve(bsym);
                        let bind_origin = match arm.pattern {
                            SwitchPattern::Some(_) | SwitchPattern::Ok(_) => scrut_origin.clone(),
                            SwitchPattern::Err(_) => self.derive_err_span_origin(*scrutinee),
                            _ => None,
                        };
                        self.derive_span_origin_with_binding(arm.value, bname, bind_origin.as_ref())
                    } else {
                        self.derive_span_origin(arm.value)
                    };
                    if let Some(o) = arm_origin {
                        merged = Some(match merged {
                            Some(prev) => SpanOrigin::merge(&prev, &o),
                            None => o,
                        });
                    }
                }
                merged
            }
            Expr::Call { callee, args } => {
                if let Expr::Field { base, field } = self.arena().expr(*callee) {
                    let method = self.arena().text.resolve(*field);
                    match method {
                        "AsBytes" | "AsReadOnlyBytes" | "SliceBytes" | "AsSpan" => {
                            return Some(self.origin_from_owner_expr(*base, true));
                        }
                        "ColumnSpan" => {
                            return Some(self.origin_from_owner_expr(*base, false));
                        }
                        "Slice" | "AsReadOnly" => {
                            if let Some(o) = self.derive_span_origin(*base) {
                                return Some(o);
                            }
                            if self
                                .env
                                .expr_types
                                .get(&expr_id)
                                .is_some_and(|t| type_contains_span(t, self.env.type_aliases))
                            {
                                return Some(SpanOrigin::empty(self.current_depth()));
                            }
                            return None;
                        }
                        _ => {}
                    }
                }
                // Fallback for any call whose resolved type in `expr_types` is a span.
                if self
                    .env
                    .expr_types
                    .get(&expr_id)
                    .is_some_and(|t| type_contains_span(t, self.env.type_aliases))
                {
                    let mut acc: Option<SpanOrigin> = None;
                    for &arg in args {
                        if let Some(ao) = self.derive_span_origin(arg) {
                            acc = Some(match acc {
                                Some(prev) => SpanOrigin::merge(&prev, &ao),
                                None => ao,
                            });
                        }
                    }
                    return Some(acc.unwrap_or_else(|| SpanOrigin::empty(self.current_depth())));
                }
                None
            }
            _ => {
                if self
                    .env
                    .expr_types
                    .get(&expr_id)
                    .is_some_and(|t| type_contains_span(t, self.env.type_aliases))
                {
                    Some(SpanOrigin::empty(self.current_depth()))
                } else {
                    None
                }
            }
        }
    }

    fn derive_span_origin_with_binding(
        &self,
        expr_id: ExprId,
        bound_name: &str,
        bound_origin: Option<&SpanOrigin>,
    ) -> Option<SpanOrigin> {
        match self.arena().expr(expr_id) {
            Expr::Ident(sym) if self.arena().text.resolve(*sym) == bound_name => {
                bound_origin.cloned()
            }
            Expr::Grouped(inner)
            | Expr::Move(inner)
            | Expr::Ref(inner)
            | Expr::Try(inner)
            | Expr::OkVal(Some(inner))
            | Expr::ErrVal(inner) => {
                self.derive_span_origin_with_binding(*inner, bound_name, bound_origin)
            }
            Expr::Call { callee, .. } => {
                if let Expr::Field { base, field } = self.arena().expr(*callee) {
                    let method = self.arena().text.resolve(*field);
                    if matches!(method, "Slice" | "AsReadOnly") {
                        return self.derive_span_origin_with_binding(
                            *base,
                            bound_name,
                            bound_origin,
                        );
                    }
                }
                self.derive_span_origin(expr_id)
            }
            Expr::Binary {
                op: BinaryOp::Coalesce,
                lhs,
                rhs,
            } => {
                let lo = self.derive_span_origin_with_binding(*lhs, bound_name, bound_origin);
                let ro = self.derive_span_origin_with_binding(*rhs, bound_name, bound_origin);
                match (lo, ro) {
                    (Some(a), Some(b)) => Some(SpanOrigin::merge(&a, &b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                }
            }
            _ => self.derive_span_origin(expr_id),
        }
    }

    fn derive_err_span_origin(&self, scrutinee: ExprId) -> Option<SpanOrigin> {
        if let Some(ty) = self.env.expr_types.get(&scrutinee) {
            if let Some(err_ty) = &ty.error_ty {
                if type_contains_span(err_ty, self.env.type_aliases) {
                    return self
                        .derive_span_origin(scrutinee)
                        .or_else(|| Some(SpanOrigin::empty(self.current_depth())));
                }
            }
        }
        None
    }

    fn origin_from_owner_expr(&self, base: ExprId, allow_static_str_lit: bool) -> SpanOrigin {
        let unwrapped = unwrap_grouped_ref_move(self.arena(), base);
        if allow_static_str_lit && matches!(self.arena().expr(unwrapped), Expr::StrLit(_)) {
            return SpanOrigin::empty(0);
        }
        if let Expr::Ident(sym) = self.arena().expr(unwrapped) {
            let name = self.arena().text.resolve(*sym);
            if let Some(info) = self.lookup_var(name) {
                let mut origin = SpanOrigin::from_owner(OwnerKey {
                    name: name.to_string(),
                    decl_depth: info.decl_depth,
                });
                for backing in &info.str_backing_owners {
                    origin.origin_depth = origin.origin_depth.max(backing.decl_depth);
                    origin.owners.insert(backing.clone());
                }
                return origin;
            }
            // Module-level constant string (e.g. `const str Header = "abc"; Header.AsBytes()`)
            if allow_static_str_lit && self.env.module.consts.iter().any(|c| c.name == name) {
                return SpanOrigin::empty(0);
            }
        }
        if let Some(root_name) = extract_root_ident(self.arena(), unwrapped) {
            if let Some(info) = self.lookup_var(&root_name) {
                let mut origin = SpanOrigin::from_owner(OwnerKey {
                    name: root_name,
                    decl_depth: info.decl_depth,
                });
                for backing in &info.str_backing_owners {
                    origin.origin_depth = origin.origin_depth.max(backing.decl_depth);
                    origin.owners.insert(backing.clone());
                }
                return origin;
            }
        }
        // Conservative default for temporary expressions: bound to current scope depth.
        SpanOrigin::empty(self.current_depth())
    }

    /// Tracks backing owners when a `str` local is derived from an `Arena` (e.g. `arena.AsStr()`
    /// or `arena.Format(...)`), so `s.AsBytes()` also becomes invalid if `arena` is reset/restored.
    fn derive_str_backing_owners(&self, expr_id: ExprId) -> BTreeSet<OwnerKey> {
        let mut out = BTreeSet::new();
        let unwrapped = unwrap_grouped_ref_move(self.arena(), expr_id);
        match self.arena().expr(unwrapped) {
            Expr::Call { callee, .. } => {
                if let Expr::Field { base, field } = self.arena().expr(*callee) {
                    let method = self.arena().text.resolve(*field);
                    if matches!(method, "AsStr" | "Format") {
                        if let Some(owner_name) = extract_root_ident(self.arena(), *base) {
                            if let Some(info) = self.lookup_var(&owner_name) {
                                out.insert(OwnerKey {
                                    name: owner_name,
                                    decl_depth: info.decl_depth,
                                });
                            }
                        }
                    }
                }
            }
            Expr::Ident(sym) => {
                let name = self.arena().text.resolve(*sym);
                if let Some(info) = self.lookup_var(name) {
                    out.extend(info.str_backing_owners.iter().cloned());
                }
            }
            _ => {}
        }
        out
    }

    fn collect_is_pattern_bindings(
        &self,
        expr_id: ExprId,
        out: &mut Vec<(String, Option<SpanOrigin>)>,
    ) {
        match self.arena().expr(expr_id) {
            Expr::Grouped(inner) => self.collect_is_pattern_bindings(*inner, out),
            Expr::Binary {
                op: BinaryOp::And,
                lhs,
                rhs,
            } => {
                self.collect_is_pattern_bindings(*lhs, out);
                self.collect_is_pattern_bindings(*rhs, out);
            }
            Expr::IsPattern {
                scrutinee,
                kind,
                binding: Some(sym),
            } => {
                let name = self.arena().text.resolve(*sym).to_string();
                let origin = match kind {
                    PatternKind::Some | PatternKind::Ok => self.derive_span_origin(*scrutinee),
                    PatternKind::Err => self.derive_err_span_origin(*scrutinee),
                };
                out.push((name, origin));
            }
            _ => {}
        }
    }

    /// Pre-scans a loop (`cond`, `step`, `body`) for any invalidations of pre-loop owners,
    /// respecting `comptime_branches` and ignoring shadowed inner locals.
    fn scan_loop_invalidations(
        &self,
        cond: Option<ExprId>,
        step: Option<StmtId>,
        body: &[StmtId],
    ) -> BTreeMap<OwnerKey, String> {
        let mut invs = BTreeMap::new();
        let mut shadowed = BTreeSet::new();
        if let Some(c) = cond {
            self.scan_expr_invalidations(c, &shadowed, &mut invs);
        }
        self.scan_stmts_invalidations(body, &mut shadowed, &mut invs);
        if let Some(s) = step {
            self.scan_stmt_invalidations(s, &mut shadowed, &mut invs);
        }
        invs
    }

    fn record_scanned_owner_invalidation(
        &self,
        name: &str,
        reason: String,
        shadowed: &BTreeSet<String>,
        invs: &mut BTreeMap<OwnerKey, String>,
    ) {
        if shadowed.contains(name) {
            return;
        }
        if let Some(info) = self.lookup_var(name) {
            invs.entry(OwnerKey {
                name: name.to_string(),
                decl_depth: info.decl_depth,
            })
            .or_insert(reason);
        }
    }

    fn scan_stmts_invalidations(
        &self,
        stmts: &[StmtId],
        shadowed: &mut BTreeSet<String>,
        invs: &mut BTreeMap<OwnerKey, String>,
    ) {
        for &sid in stmts {
            self.scan_stmt_invalidations(sid, shadowed, invs);
        }
    }

    fn scan_stmt_invalidations(
        &self,
        stmt_id: StmtId,
        shadowed: &mut BTreeSet<String>,
        invs: &mut BTreeMap<OwnerKey, String>,
    ) {
        if self.arena().ghost_stmts.contains(&stmt_id) {
            return;
        }
        match self.arena().stmt(stmt_id) {
            Stmt::VarDecl { name, init, .. } => {
                self.scan_expr_invalidations(*init, shadowed, invs);
                shadowed.insert(self.arena().text.resolve(*name).to_string());
            }
            Stmt::Assign { target, op, value } => {
                self.scan_expr_invalidations(*value, shadowed, invs);
                self.scan_expr_invalidations(*target, shadowed, invs);
                if matches!(op, AssignOp::Assign) {
                    let unwrapped = unwrap_grouped(self.arena(), *target);
                    if let Expr::Ident(sym) = self.arena().expr(unwrapped) {
                        let name = self.arena().text.resolve(*sym);
                        if !shadowed.contains(name)
                            && self.lookup_var(name).is_some_and(|v| !v.is_span)
                        {
                            self.record_scanned_owner_invalidation(
                                name,
                                format!("owner `{name}` was reassigned"),
                                shadowed,
                                invs,
                            );
                        }
                    }
                }
            }
            Stmt::ExprStmt(e) => self.scan_expr_invalidations(*e, shadowed, invs),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if self.arena().comptime_if_stmts.contains(&stmt_id) {
                    let selected = self
                        .env
                        .comptime_branches
                        .get(&stmt_id)
                        .copied()
                        .unwrap_or(true);
                    let mut inner = shadowed.clone();
                    if selected {
                        self.scan_stmts_invalidations(then_body, &mut inner, invs);
                    } else {
                        self.scan_stmts_invalidations(else_body, &mut inner, invs);
                    }
                    return;
                }
                self.scan_expr_invalidations(*cond, shadowed, invs);
                let mut then_sh = shadowed.clone();
                self.scan_stmts_invalidations(then_body, &mut then_sh, invs);
                let mut else_sh = shadowed.clone();
                self.scan_stmts_invalidations(else_body, &mut else_sh, invs);
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                self.scan_expr_invalidations(*init, shadowed, invs);
                let mut body_sh = shadowed.clone();
                body_sh.insert(self.arena().text.resolve(*var).to_string());
                self.scan_stmts_invalidations(body, &mut body_sh, invs);
                let mut else_sh = shadowed.clone();
                self.scan_stmts_invalidations(else_body, &mut else_sh, invs);
            }
            Stmt::Switch { scrutinee, arms } => {
                self.scan_expr_invalidations(*scrutinee, shadowed, invs);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        self.scan_expr_invalidations(pe, shadowed, invs);
                    }
                    let mut arm_sh = shadowed.clone();
                    if let Some(b) = arm.pattern.binding() {
                        arm_sh.insert(self.arena().text.resolve(b).to_string());
                    }
                    self.scan_stmts_invalidations(&arm.body, &mut arm_sh, invs);
                }
            }
            Stmt::While { cond, body } => {
                self.scan_expr_invalidations(*cond, shadowed, invs);
                let mut inner = shadowed.clone();
                self.scan_stmts_invalidations(body, &mut inner, invs);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut inner = shadowed.clone();
                if let Some(i) = init {
                    self.scan_stmt_invalidations(*i, &mut inner, invs);
                }
                if let Some(c) = cond {
                    self.scan_expr_invalidations(*c, &inner, invs);
                }
                self.scan_stmts_invalidations(body, &mut inner, invs);
                if let Some(s) = step {
                    self.scan_stmt_invalidations(*s, &mut inner, invs);
                }
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                self.scan_expr_invalidations(*start, shadowed, invs);
                self.scan_expr_invalidations(*end, shadowed, invs);
                let mut inner = shadowed.clone();
                inner.insert(self.arena().text.resolve(*var).to_string());
                self.scan_stmts_invalidations(body, &mut inner, invs);
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                self.scan_expr_invalidations(*region_expr, shadowed, invs);
                let mut inner = shadowed.clone();
                inner.insert(self.arena().text.resolve(*var).to_string());
                self.scan_stmts_invalidations(body, &mut inner, invs);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                let mut inner = shadowed.clone();
                self.scan_stmts_invalidations(body, &mut inner, invs);
            }
            Stmt::Snapshot { region_expr, body } => {
                self.scan_expr_invalidations(*region_expr, shadowed, invs);
                if let Some(owner) = extract_root_ident(self.arena(), *region_expr) {
                    self.record_scanned_owner_invalidation(
                        &owner,
                        format!("`snapshot ({owner})`"),
                        shadowed,
                        invs,
                    );
                }
                let mut inner = shadowed.clone();
                self.scan_stmts_invalidations(body, &mut inner, invs);
            }
            Stmt::Return(Some(e)) => self.scan_expr_invalidations(*e, shadowed, invs),
            Stmt::GhostBlock(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }

    fn scan_expr_invalidations(
        &self,
        expr_id: ExprId,
        shadowed: &BTreeSet<String>,
        invs: &mut BTreeMap<OwnerKey, String>,
    ) {
        match self.arena().expr(expr_id) {
            Expr::IntLit(_)
            | Expr::FloatLit(_)
            | Expr::StrLit(_)
            | Expr::CharLit(_, _)
            | Expr::BoolLit(_)
            | Expr::NoneLit
            | Expr::Ident(_)
            | Expr::OutVar(_)
            | Expr::GenericInst { .. } => {}
            Expr::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        self.scan_expr_invalidations(*e, shadowed, invs);
                    }
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::NumericConversion { receiver: base, .. }
            | Expr::Grouped(base)
            | Expr::Try(base)
            | Expr::Ref(base)
            | Expr::Unary { rhs: base, .. }
            | Expr::IsPattern {
                scrutinee: base, ..
            }
            | Expr::OkVal(Some(base))
            | Expr::ErrVal(base) => {
                self.scan_expr_invalidations(*base, shadowed, invs);
            }
            Expr::OkVal(None) => {}
            Expr::Move(inner) => {
                self.scan_expr_invalidations(*inner, shadowed, invs);
                let target = unwrap_grouped_ref_move(self.arena(), *inner);
                if let Expr::Ident(sym) = self.arena().expr(target) {
                    let name = self.arena().text.resolve(*sym);
                    self.record_scanned_owner_invalidation(
                        name,
                        format!("moved via `move {name}`"),
                        shadowed,
                        invs,
                    );
                }
            }
            Expr::BitIndex { base, bit } => {
                self.scan_expr_invalidations(*base, shadowed, invs);
                self.scan_expr_invalidations(*bit, shadowed, invs);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.scan_expr_invalidations(*base, shadowed, invs);
                self.scan_expr_invalidations(*hi, shadowed, invs);
                self.scan_expr_invalidations(*lo, shadowed, invs);
            }
            Expr::Binary { lhs, rhs, .. } => {
                self.scan_expr_invalidations(*lhs, shadowed, invs);
                self.scan_expr_invalidations(*rhs, shadowed, invs);
            }
            Expr::Call { callee, args } => {
                self.scan_expr_invalidations(*callee, shadowed, invs);
                for &a in args {
                    self.scan_expr_invalidations(a, shadowed, invs);
                }
                if let Expr::Field { base, field } = self.arena().expr(*callee) {
                    let method = self.arena().text.resolve(*field);
                    match method {
                        "Reset" | "Restore" | "FlipFrame" | "Compact" | "Drop" | "Destroy"
                        | "Release" | "Rollback" | "SweepOrphans" => {
                            if let Some(owner) = extract_root_ident(self.arena(), *base) {
                                self.record_scanned_owner_invalidation(
                                    &owner,
                                    format!("`{owner}.{method}(...)`"),
                                    shadowed,
                                    invs,
                                );
                            }
                        }
                        "PageFlip" | "PageFlipSwap" => {
                            let dst_owner = extract_root_ident(self.arena(), *base);
                            let src_owner = args
                                .first()
                                .and_then(|&a| extract_root_ident(self.arena(), a));
                            if let Some(dst) = &dst_owner {
                                self.record_scanned_owner_invalidation(
                                    dst,
                                    format!("`{dst}.{method}(...)`"),
                                    shadowed,
                                    invs,
                                );
                            }
                            if let Some(src) = &src_owner {
                                let label = match &dst_owner {
                                    Some(dst) => format!("`{dst}.{method}(...)`"),
                                    None => format!("`{method}(...)`"),
                                };
                                self.record_scanned_owner_invalidation(src, label, shadowed, invs);
                            }
                        }
                        _ => {
                            if let Some(base_ty_name) = self.resolve_expr_type_name(*base) {
                                let impl_key = (base_ty_name.clone(), method.to_string());
                                if self.env.impl_invalidates_self.contains(&impl_key) {
                                    if let Some(owner) = extract_root_ident(self.arena(), *base) {
                                        self.record_scanned_owner_invalidation(
                                            &owner,
                                            format!("call to `{base_ty_name}.{method}`"),
                                            shadowed,
                                            invs,
                                        );
                                    }
                                }
                                if let Some(inv_params) =
                                    self.env.impl_invalidated_params.get(&impl_key)
                                {
                                    for &idx in inv_params {
                                        if let Some(&arg_id) = args.get(idx) {
                                            if let Some(owner) =
                                                extract_root_ident(self.arena(), arg_id)
                                            {
                                                self.record_scanned_owner_invalidation(
                                                    &owner,
                                                    format!("call to `{base_ty_name}.{method}`"),
                                                    shadowed,
                                                    invs,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else {
                    let unwrapped = unwrap_grouped(self.arena(), *callee);
                    if let Expr::Ident(sym) = self.arena().expr(unwrapped) {
                        let fname = self.arena().text.resolve(*sym);
                        if !shadowed.contains(fname) {
                            if let Some(summary) = self
                                .lookup_var(fname)
                                .and_then(|v| v.lambda_summary.as_ref())
                            {
                                for (k, reason) in &summary.invalidated_owners {
                                    invs.entry(k.clone()).or_insert_with(|| reason.clone());
                                }
                            }
                        }
                        if let Some(inv_params) = self.env.fn_invalidated_params.get(fname) {
                            for &idx in inv_params {
                                if let Some(&arg_id) = args.get(idx) {
                                    if let Some(owner) = extract_root_ident(self.arena(), arg_id) {
                                        self.record_scanned_owner_invalidation(
                                            &owner,
                                            format!("call to `{fname}`"),
                                            shadowed,
                                            invs,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Expr::StructLit { fields, .. } => {
                for (_f, e) in fields {
                    self.scan_expr_invalidations(*e, shadowed, invs);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.scan_expr_invalidations(*scrutinee, shadowed, invs);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        self.scan_expr_invalidations(pe, shadowed, invs);
                    }
                    let mut arm_sh = shadowed.clone();
                    if let Some(b) = arm.pattern.binding() {
                        arm_sh.insert(self.arena().text.resolve(b).to_string());
                    }
                    self.scan_expr_invalidations(arm.value, &arm_sh, invs);
                }
            }
            Expr::Query { source, stages } => {
                self.scan_expr_invalidations(*source, shadowed, invs);
                for st in stages {
                    if let Some(rhs) = st.rhs_region {
                        self.scan_expr_invalidations(rhs, shadowed, invs);
                    }
                    let mut sh = shadowed.clone();
                    sh.insert(self.arena().text.resolve(st.lambda_param).to_string());
                    if let Some(sp) = st.second_param {
                        sh.insert(self.arena().text.resolve(sp).to_string());
                    }
                    self.scan_expr_invalidations(st.lambda_body, &sh, invs);
                }
            }
            Expr::Lambda { params, body } => {
                let mut lsh = shadowed.clone();
                for p in params {
                    lsh.insert(self.arena().text.resolve(p.name).to_string());
                }
                match body {
                    LambdaBody::Expr(e) => self.scan_expr_invalidations(*e, &lsh, invs),
                    LambdaBody::Block(stmts) => {
                        self.scan_stmts_invalidations(stmts, &mut lsh, invs)
                    }
                }
            }
        }
    }
}

fn merge_scope_stacks(branches: &[Vec<ScopeFrame>]) -> Vec<ScopeFrame> {
    let Some(first) = branches.first() else {
        return Vec::new();
    };
    let mut merged = first.clone();
    for branch in branches.iter().skip(1) {
        let len = merged.len().min(branch.len());
        for depth in 0..len {
            let dst_vars = &mut merged[depth].vars;
            let src_vars = &branch[depth].vars;
            for (name, dst_info) in dst_vars.iter_mut() {
                if let Some(src_info) = src_vars.get(name) {
                    if dst_info.is_span {
                        dst_info.span_origin = match (&dst_info.span_origin, &src_info.span_origin)
                        {
                            (Some(a), Some(b)) => Some(SpanOrigin::merge(a, b)),
                            (Some(a), None) => Some(a.clone()),
                            (None, Some(b)) => Some(b.clone()),
                            (None, None) => None,
                        };
                    }
                    dst_info
                        .str_backing_owners
                        .extend(src_info.str_backing_owners.iter().cloned());
                    if let (Some(dst_lam), Some(src_lam)) =
                        (&mut dst_info.lambda_summary, &src_info.lambda_summary)
                    {
                        for (sp_name, src_sp) in &src_lam.captured_spans {
                            dst_lam
                                .captured_spans
                                .entry(sp_name.clone())
                                .and_modify(|dst_sp| *dst_sp = SpanOrigin::merge(dst_sp, src_sp))
                                .or_insert_with(|| src_sp.clone());
                        }
                        for (ok, reason) in &src_lam.invalidated_owners {
                            dst_lam
                                .invalidated_owners
                                .entry(ok.clone())
                                .or_insert_with(|| reason.clone());
                        }
                    }
                }
            }
        }
    }
    merged
}

fn unwrap_grouped(arena: &AstArena, mut expr_id: ExprId) -> ExprId {
    while let Expr::Grouped(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    expr_id
}

fn unwrap_grouped_ref_move(arena: &AstArena, mut expr_id: ExprId) -> ExprId {
    while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    expr_id
}

fn extract_root_ident(arena: &AstArena, mut expr_id: ExprId) -> Option<String> {
    loop {
        match arena.expr(expr_id) {
            Expr::Ident(sym) => return Some(arena.text.resolve(*sym).to_string()),
            Expr::Grouped(inner)
            | Expr::Ref(inner)
            | Expr::Move(inner)
            | Expr::Field { base: inner, .. }
            | Expr::OptionalField { base: inner, .. }
            | Expr::BitIndex { base: inner, .. }
            | Expr::BitSlice { base: inner, .. } => {
                expr_id = *inner;
            }
            Expr::Call { callee, .. } => {
                if let Expr::Field { base, .. } = arena.expr(*callee) {
                    expr_id = *base;
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
}

const SELF_PARAM_IDX: usize = usize::MAX;

struct InvalidatedCallSummaries {
    fn_params: BTreeMap<String, BTreeSet<usize>>,
    impl_params: BTreeMap<(String, String), BTreeSet<usize>>,
    impl_self: BTreeSet<(String, String)>,
}

struct ParamInvCtx<'a> {
    arena: &'a AstArena,
    comptime_branches: &'a BTreeMap<StmtId, bool>,
    pmap: &'a BTreeMap<&'a str, usize>,
    var_types: &'a BTreeMap<&'a str, String>,
    fn_invs: &'a BTreeMap<String, BTreeSet<usize>>,
    impl_invs: &'a BTreeMap<(String, String), BTreeSet<usize>>,
    impl_self: &'a BTreeSet<(String, String)>,
}

/// Computes which parameter indices (and `self` receivers for `implement` methods) are
/// invalidated (via `Reset`/`Restore`/`FlipFrame`/`Compact`/`Drop`/`Destroy`/`Release`/
/// `PageFlip`/`PageFlipSwap`/`move`), propagated to a deterministic fixed point across
/// direct function and `implement` method calls.
fn compute_invalidated_params(
    module: &Module,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
) -> InvalidatedCallSummaries {
    let mut fn_invs: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut impl_invs: BTreeMap<(String, String), BTreeSet<usize>> = BTreeMap::new();
    let mut impl_self: BTreeSet<(String, String)> = BTreeSet::new();

    // Seed with explicit `move` parameters and direct body invalidations.
    for f in &module.functions {
        let mut set = BTreeSet::new();
        for (idx, p) in f.params.iter().enumerate() {
            if p.mode == ParamMode::Move {
                set.insert(idx);
            }
        }
        if let FnBody::Block(stmts) = &f.body {
            let pmap: BTreeMap<&str, usize> = f
                .params
                .iter()
                .enumerate()
                .map(|(i, p)| (p.name.as_str(), i))
                .collect();
            let var_types: BTreeMap<&str, String> = f
                .params
                .iter()
                .map(|p| (p.name.as_str(), unwrap_alias_name(&p.ty, type_aliases)))
                .collect();
            let mut shadowed = BTreeSet::new();
            let ctx = ParamInvCtx {
                arena: &module.arena,
                comptime_branches,
                pmap: &pmap,
                var_types: &var_types,
                fn_invs: &fn_invs,
                impl_invs: &impl_invs,
                impl_self: &impl_self,
            };
            collect_direct_param_invalidations(&ctx, stmts, &mut shadowed, &mut set);
        }
        if !set.is_empty() {
            fn_invs.insert(f.name.clone(), set);
        }
    }

    for imp in &module.implements {
        for m in &imp.methods {
            let mut set = BTreeSet::new();
            for (idx, p) in m.params.iter().enumerate() {
                if p.mode == ParamMode::Move {
                    set.insert(idx);
                }
            }
            if let FnBody::Block(stmts) = &m.body {
                let mut pmap: BTreeMap<&str, usize> = m
                    .params
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (p.name.as_str(), i))
                    .collect();
                pmap.insert("self", SELF_PARAM_IDX);
                let mut var_types: BTreeMap<&str, String> = m
                    .params
                    .iter()
                    .map(|p| (p.name.as_str(), unwrap_alias_name(&p.ty, type_aliases)))
                    .collect();
                var_types.insert("self", imp.target_ty.clone());
                let mut shadowed = BTreeSet::new();
                let ctx = ParamInvCtx {
                    arena: &module.arena,
                    comptime_branches,
                    pmap: &pmap,
                    var_types: &var_types,
                    fn_invs: &fn_invs,
                    impl_invs: &impl_invs,
                    impl_self: &impl_self,
                };
                collect_direct_param_invalidations(&ctx, stmts, &mut shadowed, &mut set);
            }
            let key = (imp.target_ty.clone(), m.name.clone());
            if set.remove(&SELF_PARAM_IDX) {
                impl_self.insert(key.clone());
            }
            if !set.is_empty() {
                impl_invs.insert(key, set);
            }
        }
    }

    // Bounded fixed-point propagation over free function and `implement` method calls.
    for _ in 0..16 {
        let mut changed = false;
        let fn_snap = fn_invs.clone();
        let impl_snap = impl_invs.clone();
        let self_snap = impl_self.clone();
        for f in &module.functions {
            if let FnBody::Block(stmts) = &f.body {
                let pmap: BTreeMap<&str, usize> = f
                    .params
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (p.name.as_str(), i))
                    .collect();
                let var_types: BTreeMap<&str, String> = f
                    .params
                    .iter()
                    .map(|p| (p.name.as_str(), unwrap_alias_name(&p.ty, type_aliases)))
                    .collect();
                let mut set = fn_invs.get(&f.name).cloned().unwrap_or_default();
                let before = set.len();
                let mut shadowed = BTreeSet::new();
                let ctx = ParamInvCtx {
                    arena: &module.arena,
                    comptime_branches,
                    pmap: &pmap,
                    var_types: &var_types,
                    fn_invs: &fn_snap,
                    impl_invs: &impl_snap,
                    impl_self: &self_snap,
                };
                collect_direct_param_invalidations(&ctx, stmts, &mut shadowed, &mut set);
                if set.len() > before {
                    fn_invs.insert(f.name.clone(), set);
                    changed = true;
                }
            }
        }
        for imp in &module.implements {
            for m in &imp.methods {
                if let FnBody::Block(stmts) = &m.body {
                    let mut pmap: BTreeMap<&str, usize> = m
                        .params
                        .iter()
                        .enumerate()
                        .map(|(i, p)| (p.name.as_str(), i))
                        .collect();
                    pmap.insert("self", SELF_PARAM_IDX);
                    let mut var_types: BTreeMap<&str, String> = m
                        .params
                        .iter()
                        .map(|p| (p.name.as_str(), unwrap_alias_name(&p.ty, type_aliases)))
                        .collect();
                    var_types.insert("self", imp.target_ty.clone());
                    let key = (imp.target_ty.clone(), m.name.clone());
                    let mut set = impl_invs.get(&key).cloned().unwrap_or_default();
                    let had_self = impl_self.contains(&key);
                    let before_params = set.len();
                    let mut shadowed = BTreeSet::new();
                    let ctx = ParamInvCtx {
                        arena: &module.arena,
                        comptime_branches,
                        pmap: &pmap,
                        var_types: &var_types,
                        fn_invs: &fn_snap,
                        impl_invs: &impl_snap,
                        impl_self: &self_snap,
                    };
                    collect_direct_param_invalidations(&ctx, stmts, &mut shadowed, &mut set);
                    if set.remove(&SELF_PARAM_IDX) && !had_self {
                        impl_self.insert(key.clone());
                        changed = true;
                    }
                    if set.len() > before_params {
                        impl_invs.insert(key, set);
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    InvalidatedCallSummaries {
        fn_params: fn_invs,
        impl_params: impl_invs,
        impl_self,
    }
}

fn collect_direct_param_invalidations(
    ctx: &ParamInvCtx<'_>,
    stmts: &[StmtId],
    shadowed: &mut BTreeSet<String>,
    out: &mut BTreeSet<usize>,
) {
    let arena = ctx.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { name, init, .. } => {
                collect_expr_param_invalidations(ctx, *init, shadowed, out);
                shadowed.insert(arena.text.resolve(*name).to_string());
            }
            Stmt::Assign { target, value, .. } => {
                collect_expr_param_invalidations(ctx, *value, shadowed, out);
                collect_expr_param_invalidations(ctx, *target, shadowed, out);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                collect_expr_param_invalidations(ctx, *e, shadowed, out);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = ctx.comptime_branches.get(&sid).copied().unwrap_or(true);
                    let mut inner = shadowed.clone();
                    let branch = if selected { then_body } else { else_body };
                    collect_direct_param_invalidations(ctx, branch, &mut inner, out);
                    continue;
                }
                collect_expr_param_invalidations(ctx, *cond, shadowed, out);
                let mut sh_then = shadowed.clone();
                collect_direct_param_invalidations(ctx, then_body, &mut sh_then, out);
                let mut sh_else = shadowed.clone();
                collect_direct_param_invalidations(ctx, else_body, &mut sh_else, out);
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                collect_expr_param_invalidations(ctx, *init, shadowed, out);
                let mut sh_body = shadowed.clone();
                sh_body.insert(arena.text.resolve(*var).to_string());
                collect_direct_param_invalidations(ctx, body, &mut sh_body, out);
                let mut sh_else = shadowed.clone();
                collect_direct_param_invalidations(ctx, else_body, &mut sh_else, out);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_expr_param_invalidations(ctx, *scrutinee, shadowed, out);
                for arm in arms {
                    let mut sh_arm = shadowed.clone();
                    if let Some(b) = arm.pattern.binding() {
                        sh_arm.insert(arena.text.resolve(b).to_string());
                    }
                    collect_direct_param_invalidations(ctx, &arm.body, &mut sh_arm, out);
                }
            }
            Stmt::While { cond, body } => {
                collect_expr_param_invalidations(ctx, *cond, shadowed, out);
                let mut inner = shadowed.clone();
                collect_direct_param_invalidations(ctx, body, &mut inner, out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut inner = shadowed.clone();
                if let Some(i) = init {
                    collect_direct_param_invalidations(ctx, &[*i], &mut inner, out);
                }
                if let Some(c) = cond {
                    collect_expr_param_invalidations(ctx, *c, &inner, out);
                }
                collect_direct_param_invalidations(ctx, body, &mut inner, out);
                if let Some(s) = step {
                    collect_direct_param_invalidations(ctx, &[*s], &mut inner, out);
                }
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                collect_expr_param_invalidations(ctx, *start, shadowed, out);
                collect_expr_param_invalidations(ctx, *end, shadowed, out);
                let mut inner = shadowed.clone();
                inner.insert(arena.text.resolve(*var).to_string());
                collect_direct_param_invalidations(ctx, body, &mut inner, out);
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                collect_expr_param_invalidations(ctx, *region_expr, shadowed, out);
                let mut inner = shadowed.clone();
                inner.insert(arena.text.resolve(*var).to_string());
                collect_direct_param_invalidations(ctx, body, &mut inner, out);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                let mut inner = shadowed.clone();
                collect_direct_param_invalidations(ctx, body, &mut inner, out);
            }
            Stmt::Snapshot { region_expr, body } => {
                collect_expr_param_invalidations(ctx, *region_expr, shadowed, out);
                if let Some(owner) = extract_root_ident(arena, *region_expr) {
                    if !shadowed.contains(&owner) {
                        if let Some(&idx) = ctx.pmap.get(owner.as_str()) {
                            out.insert(idx);
                        }
                    }
                }
                let mut inner = shadowed.clone();
                collect_direct_param_invalidations(ctx, body, &mut inner, out);
            }
            Stmt::GhostBlock(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn collect_expr_param_invalidations(
    ctx: &ParamInvCtx<'_>,
    expr_id: ExprId,
    shadowed: &BTreeSet<String>,
    out: &mut BTreeSet<usize>,
) {
    let arena = ctx.arena;
    match arena.expr(expr_id) {
        Expr::Move(inner) => {
            collect_expr_param_invalidations(ctx, *inner, shadowed, out);
            let target = unwrap_grouped_ref_move(arena, *inner);
            if let Expr::Ident(sym) = arena.expr(target) {
                let name = arena.text.resolve(*sym);
                if !shadowed.contains(name) {
                    if let Some(&idx) = ctx.pmap.get(name) {
                        out.insert(idx);
                    }
                }
            }
        }
        Expr::Call { callee, args } => {
            collect_expr_param_invalidations(ctx, *callee, shadowed, out);
            for &a in args {
                collect_expr_param_invalidations(ctx, a, shadowed, out);
            }
            if let Expr::Field { base, field } = arena.expr(*callee) {
                let method = arena.text.resolve(*field);
                if matches!(
                    method,
                    "Reset"
                        | "Restore"
                        | "FlipFrame"
                        | "Compact"
                        | "Drop"
                        | "Destroy"
                        | "Release"
                        | "Rollback"
                        | "SweepOrphans"
                        | "PageFlip"
                        | "PageFlipSwap"
                ) {
                    if let Some(owner) = extract_root_ident(arena, *base) {
                        if !shadowed.contains(&owner) {
                            if let Some(&idx) = ctx.pmap.get(owner.as_str()) {
                                out.insert(idx);
                            }
                        }
                    }
                    if matches!(method, "PageFlip" | "PageFlipSwap") {
                        if let Some(&a0) = args.first() {
                            if let Some(src) = extract_root_ident(arena, a0) {
                                if !shadowed.contains(&src) {
                                    if let Some(&idx) = ctx.pmap.get(src.as_str()) {
                                        out.insert(idx);
                                    }
                                }
                            }
                        }
                    }
                } else if let Some(owner) = extract_root_ident(arena, *base) {
                    if !shadowed.contains(&owner) {
                        if let Some(base_ty) = ctx.var_types.get(owner.as_str()) {
                            let key = (base_ty.clone(), method.to_string());
                            if ctx.impl_self.contains(&key) {
                                if let Some(&idx) = ctx.pmap.get(owner.as_str()) {
                                    out.insert(idx);
                                }
                            }
                            if let Some(callee_invs) = ctx.impl_invs.get(&key) {
                                for &cidx in callee_invs {
                                    if let Some(&arg_id) = args.get(cidx) {
                                        if let Some(arg_owner) = extract_root_ident(arena, arg_id) {
                                            if !shadowed.contains(&arg_owner) {
                                                if let Some(&pidx) =
                                                    ctx.pmap.get(arg_owner.as_str())
                                                {
                                                    out.insert(pidx);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                let unwrapped = unwrap_grouped(arena, *callee);
                if let Expr::Ident(sym) = arena.expr(unwrapped) {
                    let fname = arena.text.resolve(*sym);
                    if let Some(callee_invs) = ctx.fn_invs.get(fname) {
                        for &cidx in callee_invs {
                            if let Some(&arg_id) = args.get(cidx) {
                                if let Some(owner) = extract_root_ident(arena, arg_id) {
                                    if !shadowed.contains(&owner) {
                                        if let Some(&pidx) = ctx.pmap.get(owner.as_str()) {
                                            out.insert(pidx);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Grouped(base)
        | Expr::Try(base)
        | Expr::Ref(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::IsPattern {
            scrutinee: base, ..
        }
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base) => {
            collect_expr_param_invalidations(ctx, *base, shadowed, out);
        }
        Expr::BitIndex { base, bit } => {
            collect_expr_param_invalidations(ctx, *base, shadowed, out);
            collect_expr_param_invalidations(ctx, *bit, shadowed, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_expr_param_invalidations(ctx, *base, shadowed, out);
            collect_expr_param_invalidations(ctx, *hi, shadowed, out);
            collect_expr_param_invalidations(ctx, *lo, shadowed, out);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_expr_param_invalidations(ctx, *lhs, shadowed, out);
            collect_expr_param_invalidations(ctx, *rhs, shadowed, out);
        }
        Expr::InterpStr(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    collect_expr_param_invalidations(ctx, *e, shadowed, out);
                }
            }
        }
        Expr::StructLit { fields, .. } => {
            for (_f, e) in fields {
                collect_expr_param_invalidations(ctx, *e, shadowed, out);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_expr_param_invalidations(ctx, *scrutinee, shadowed, out);
            for arm in arms {
                collect_expr_param_invalidations(ctx, arm.value, shadowed, out);
            }
        }
        Expr::Query { source, stages } => {
            collect_expr_param_invalidations(ctx, *source, shadowed, out);
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    collect_expr_param_invalidations(ctx, rhs, shadowed, out);
                }
                collect_expr_param_invalidations(ctx, st.lambda_body, shadowed, out);
            }
        }
        Expr::Lambda { .. }
        | Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::Ident(_)
        | Expr::OutVar(_)
        | Expr::GenericInst { .. }
        | Expr::OkVal(None) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refinement::resolve_type_aliases;
    use dekker_front::parser::parse_module;

    fn run_span_escape(src: &str) -> DiagnosticBag {
        let mut parse_diags = DiagnosticBag::new();
        let module = parse_module(src, &mut parse_diags);
        assert!(
            !parse_diags.has_errors(),
            "parse failed:\n{}",
            parse_diags.to_human("span_escape_test.dk")
        );
        let mut alias_diags = DiagnosticBag::new();
        let aliases = resolve_type_aliases(&module, &mut alias_diags);
        let branches = BTreeMap::new();
        let expr_types = BTreeMap::new();
        let mut diags = DiagnosticBag::new();
        verify_span_escape(&module, &aliases, &branches, &expr_types, &mut diags);
        diags
    }

    fn assert_span_ok(src: &str) {
        let diags = run_span_escape(src);
        assert!(
            !diags.has_errors(),
            "expected no DK-E311 errors, got:\n{}",
            diags.to_human("span_escape_test.dk")
        );
    }

    fn assert_span_err(src: &str) {
        let diags = run_span_escape(src);
        assert!(
            diags.items().iter().any(|d| d.code == "DK-E311"),
            "expected DK-E311 error, got:\n{}",
            diags.to_human("span_escape_test.dk")
        );
    }

    #[test]
    fn allows_valid_arena_region_and_str_spans_within_owner_scope() {
        let src = r#"
namespace SpanValid;

region Buf[64] {
    u32 Val;
}

u32 Sum(ReadOnlySpan<u8> bytes) {
    var acc = 0;
    for (var i = 0; i < bytes.Len; i += 1) {
        acc += bytes[i];
    }
    return acc;
}

u32 UseArenaAndRegion(Buf r, str label) {
    using var arena = Arena.Scratch(64);
    var sp = arena.AsBytes();
    var sub = sp.Slice(0, 8);
    ReadOnlySpan<u8> ro = sub.AsReadOnly();
    var s1 = Sum(ro);

    var col = r.ColumnSpan(Val);
    col[0] = 42;
    var first = col[0];

    var lbytes = label.AsBytes();
    var s2 = Sum(lbytes);

    var lit = "hello".AsBytes();
    var s3 = Sum(lit);

    return s1 + first + s2 + s3;
}
"#;
        assert_span_ok(src);
    }

    #[test]
    fn allows_same_owner_reassignment_and_rederivation_after_reset() {
        let src = r#"
namespace SpanValidReassign;

[Frame]
region Scratch[32] {
    u32 Val;
}

u32 ReassignSameOwner(bool flag, Scratch r) {
    using var arena = Arena.Scratch(64);
    var sp = arena.AsBytes();
    if (flag) {
        var sub = sp.Slice(0, 4);
        sp = sub;
    }
    var a = sp[0];

    arena.Reset();
    sp = arena.AsBytes();
    var b = sp[0];

    for (var i = 0; i < 4; i += 1) {
        var fresh = r.ColumnSpan(Val);
        var v = fresh[0];
        r.FlipFrame();
    }

    return a + b;
}
"#;
        assert_span_ok(src);
    }

    #[test]
    fn rejects_returning_span_and_readonly_span_and_aliases() {
        assert_span_err(
            r#"
namespace SpanRetBad1;
Span<u8> LeakSpan() {
    using var arena = Arena.Scratch(64);
    return arena.AsBytes();
}
"#,
        );

        assert_span_err(
            r#"
namespace SpanRetBad2;
ReadOnlySpan<u8> LeakRo(str s) {
    return s.AsBytes();
}
"#,
        );

        assert_span_err(
            r#"
namespace SpanRetBadAlias;
type ByteView = ReadOnlySpan<u8>?;
ByteView LeakAlias(str s) {
    return s.AsBytes();
}
"#,
        );

        assert_span_err(
            r#"
namespace SpanRetBadResult;
u32 ! Span<u8> LeakErrSpan() {
    return ok 0;
}
"#,
        );

        assert_span_err(
            r#"
namespace SpanRetBadLambda;
void BadLambda() {
    using var arena = Arena.Scratch(64);
    var f = () => arena.AsBytes();
}
"#,
        );
    }

    #[test]
    fn rejects_storing_span_in_struct_columns_region_or_const() {
        assert_span_err(
            r#"
namespace SpanStoreStruct;
struct Holder {
    Span<u8> Data;
}
"#,
        );

        assert_span_err(
            r#"
namespace SpanStoreRegion;
region BadReg[16] {
    ReadOnlySpan<u8> Data;
}
"#,
        );

        assert_span_err(
            r#"
namespace SpanStoreColumns;
columns BadCols {
    Span<u32> Vals;
}
"#,
        );

        assert_span_err(
            r#"
namespace SpanStoreModuleConst;
const ReadOnlySpan<u8> BadConst = "hi".AsBytes();
"#,
        );

        assert_span_err(
            r#"
namespace SpanStoreLocalConst;
void BadLocalConst() {
    const ReadOnlySpan<u8> Local = "hi".AsBytes();
}
"#,
        );
    }

    #[test]
    fn rejects_inner_scope_span_assigned_to_outer_scope_or_out_param() {
        // Law 4 depth violation: depth 2 arena -> depth 1 outer variable
        assert_span_err(
            r#"
namespace SpanOuterEscape;
void EscapeInner(bool cond) {
    using var outerArena = Arena.Scratch(64);
    Span<u8> outer = outerArena.AsBytes();
    if (cond) {
        using var innerArena = Arena.Scratch(64);
        outer = innerArena.AsBytes();
    }
    var x = outer[0];
}
"#,
        );

        // Law 4 depth violation into optional outer variable
        assert_span_err(
            r#"
namespace SpanOuterOptEscape;
void EscapeOpt(bool cond) {
    Span<u8>? outer = none;
    if (cond) {
        using var innerArena = Arena.Scratch(64);
        var sliced = innerArena.AsBytes().Slice(0, 8);
        outer = sliced;
    }
}
"#,
        );

        // Law 4 depth violation into `out` parameter (depth 0) from depth 1 local arena
        assert_span_err(
            r#"
namespace SpanOutParamEscape;
void EscapeOutParam(out Span<u8> dst) {
    using var arena = Arena.Scratch(64);
    dst = arena.AsBytes();
}
"#,
        );
    }

    #[test]
    fn rejects_span_use_after_arena_restore_or_reset() {
        assert_span_err(
            r#"
namespace SpanAfterRestore;
u8 BadRestore() {
    using var arena = Arena.Scratch(64);
    var mark = arena.Mark();
    var sp = arena.AsBytes();
    arena.Restore(mark);
    return sp[0];
}
"#,
        );

        assert_span_err(
            r#"
namespace SpanAfterReset;
u32 BadReset() {
    using var arena = Arena.Scratch(64);
    var sp = arena.AsBytes().Slice(0, 8);
    arena.Reset();
    return sp.Len;
}
"#,
        );
    }

    #[test]
    fn rejects_column_span_after_compact_flip_pageflip_move_or_drop() {
        // After Compact()
        assert_span_err(
            r#"
namespace SpanAfterCompact;
region Items[32] {
    u32 Val;
}
u32 BadCompact(Items r) {
    var sp = r.ColumnSpan(Val);
    r.Compact();
    return sp[0];
}
"#,
        );

        // After FlipFrame()
        assert_span_err(
            r#"
namespace SpanAfterFlip;
[Frame]
region Scratch[32] {
    u32 Val;
}
u32 BadFlip(Scratch r) {
    var sp = r.ColumnSpan(Val);
    r.FlipFrame();
    return sp[0];
}
"#,
        );

        // After PageFlip(move src) — invalidates BOTH dst and src!
        assert_span_err(
            r#"
namespace SpanAfterPageFlipDst;
[PageFlip]
region Slab[32] {
    u32 Val;
}
u32 BadPageFlipDst(Slab dst, Slab src) {
    var spDst = dst.ColumnSpan(Val);
    dst.PageFlip(move src);
    return spDst[0];
}
"#,
        );

        assert_span_err(
            r#"
namespace SpanAfterPageFlipSrc;
[PageFlip]
region Slab[32] {
    u32 Val;
}
u32 BadPageFlipSrc(Slab dst, Slab src) {
    var spSrc = src.ColumnSpan(Val);
    dst.PageFlip(move src);
    return spSrc[0];
}
"#,
        );

        // After PageFlipSwap(ref b) — invalidates BOTH a and b!
        assert_span_err(
            r#"
namespace SpanAfterPageFlipSwap;
[PageFlip]
region Slab[32] {
    u32 Val;
}
u32 BadPageFlipSwap(Slab a, Slab b) {
    var spB = b.ColumnSpan(Val);
    a.PageFlipSwap(ref b);
    return spB[0];
}
"#,
        );

        // After moving an OwnedRegion island
        assert_span_err(
            r#"
namespace SpanAfterMoveIsland;
columns ItemSchema {
    u32 Val;
}
void Consume(move OwnedRegion<ItemSchema, 16> island) {
    island.Drop();
}
u32 BadMoveIsland() {
    var island = OwnedRegion<ItemSchema, 16>.Init();
    var sp = island.ColumnSpan(Val);
    Consume(move island);
    return sp[0];
}
"#,
        );

        // After island.Drop()
        assert_span_err(
            r#"
namespace SpanAfterDrop;
columns ItemSchema {
    u32 Val;
}
u32 BadDrop() {
    var island = OwnedRegion<ItemSchema, 16>.Init();
    var sp = island.ColumnSpan(Val);
    island.Drop();
    return sp[0];
}
"#,
        );
    }

    #[test]
    fn rejects_loop_back_edge_and_defer_and_lambda_capture_invalidations() {
        // Loop back-edge invalidation
        assert_span_err(
            r#"
namespace SpanLoopBackEdge;
[Frame]
region Scratch[32] {
    u32 Val;
}
u32 BadLoop(Scratch r) {
    var sp = r.ColumnSpan(Val);
    var acc = 0;
    for (var i = 0; i < 4; i += 1) {
        acc += sp[0];
        r.FlipFrame();
    }
    return acc;
}
"#,
        );

        // Defer using span invalidated before scope exit
        assert_span_err(
            r#"
namespace SpanDeferInvalidated;
void BadDefer() {
    using var arena = Arena.Scratch(64);
    var sp = arena.AsBytes();
    defer {
        var x = sp[0];
    }
    arena.Reset();
}
"#,
        );

        // Lambda capturing span whose owner is invalidated before invocation
        assert_span_err(
            r#"
namespace SpanLambdaCapture;
u8 BadLambdaCapture() {
    using var arena = Arena.Scratch(64);
    var sp = arena.AsBytes();
    var f = () => sp[0];
    arena.Reset();
    return f();
}
"#,
        );

        // Lambda mutating owner of captured span inside its own body
        assert_span_err(
            r#"
namespace SpanLambdaMutatesOwner;
void BadLambdaMutatesOwner() {
    using var arena = Arena.Scratch(64);
    var sp = arena.AsBytes();
    var f = () => {
        var x = sp[0];
        arena.Reset();
        return x;
    };
}
"#,
        );
    }

    #[test]
    fn merges_span_origins_soundly_across_branches_switch_and_coalesce() {
        // Conditional invalidation in `if` branch invalidates span after `if`
        assert_span_err(
            r#"
namespace SpanIfInvalidate;
u8 BadIfInvalidate(bool cond) {
    using var arena = Arena.Scratch(64);
    var sp = arena.AsBytes();
    if (cond) {
        arena.Reset();
    }
    return sp[0];
}
"#,
        );

        // Early-returning `if` branch that invalidates does NOT invalidate surviving fallthrough path
        assert_span_ok(
            r#"
namespace SpanIfEarlyReturnOk;
u8 GoodEarlyReturn(bool cond) {
    using var arena = Arena.Scratch(64);
    var sp = arena.AsBytes();
    if (cond) {
        arena.Reset();
        return 0;
    }
    return sp[0];
}
"#,
        );

        // `switch` expression unions owners and takes max depth
        assert_span_err(
            r#"
namespace SpanSwitchMerge;
u8 BadSwitchMerge(bool cond) {
    using var a1 = Arena.Scratch(64);
    using var a2 = Arena.Scratch(64);
    var sp = switch (cond) {
        case true: a1.AsBytes();
        case false: a2.AsBytes();
    };
    a2.Reset();
    return sp[0];
}
"#,
        );

        // Optional coalesce `??` unions owners and propagates invalidation
        assert_span_err(
            r#"
namespace SpanCoalesceMerge;
u8 BadCoalesce() {
    using var a1 = Arena.Scratch(64);
    Span<u8>? opt = none;
    var sp = opt ?? a1.AsBytes();
    a1.Reset();
    return sp[0];
}
"#,
        );
    }

    #[test]
    fn rejects_out_and_ref_span_parameters_across_signatures() {
        // H3: `ref Span<u8>` helper bypass attempt
        assert_span_err(
            r#"
namespace SpanRefParamBypass;
void Leak(in Arena a, ref Span<u8> dst) {
    dst = a.AsBytes();
}
"#,
        );

        // H3: `out ReadOnlySpan<u8>` parameter
        assert_span_err(
            r#"
namespace SpanOutRoParam;
void LeakRo(str s, out ReadOnlySpan<u8> dst) {
    dst = s.AsBytes();
}
"#,
        );

        // H3: aliased `ref` Span parameter in `implement` method
        assert_span_err(
            r#"
namespace SpanImplRefParam;
type ByteView = Span<u8>;
struct Helper {
    u32 Tag;
}
interface LeakApi {
    void Fill(ref ByteView dst);
}
implement LeakApi for Helper {
    void Fill(ref ByteView dst) {
        return;
    }
}
"#,
        );

        // H3: `out Span<u8>` parameter in `pipeline`
        assert_span_err(
            r#"
namespace SpanPipelineOutParam;
pipeline BadPipe(out Span<u8> dst) {
    return;
}
"#,
        );
    }

    #[test]
    fn rejects_column_span_use_after_destroy_or_release() {
        // M1: `r.Destroy(id)` invalidates active `ColumnSpan`
        assert_span_err(
            r#"
namespace SpanAfterDestroy;
region Items[32] {
    u32 Val;
}
u32 BadDestroy(Items r, Id<Items> id) {
    var sp = r.ColumnSpan(Val);
    r.Destroy(id);
    return sp[0];
}
"#,
        );

        // M1: `r.Release(move id)` invalidates active `ColumnSpan`
        assert_span_err(
            r#"
namespace SpanAfterRelease;
region Items[32] {
    u32 Val;
}
u32 BadRelease(Items r, OwnedId<Items> id) {
    var sp = r.ColumnSpan(Val);
    r.Release(move id);
    return sp[0];
}
"#,
        );
    }

    #[test]
    fn rejects_column_span_use_after_implement_method_invalidates_self() {
        // M2: direct `self.FlipFrame()` inside `implement` method
        assert_span_err(
            r#"
namespace SpanImplSelfDirect;
[Frame]
region Scratch[32] {
    u32 Val;
}
interface Wipeable {
    void Wipe();
}
implement Wipeable for Scratch {
    void Wipe() {
        self.FlipFrame();
    }
}
u32 BadImplWipe(Scratch scratch) {
    var sp = scratch.ColumnSpan(Val);
    scratch.Wipe();
    return sp[0];
}
"#,
        );

        // M2: transitive invalidation through helper calling `self.Wipe()` and loop back-edge
        assert_span_err(
            r#"
namespace SpanImplSelfTransitive;
[Frame]
region Scratch[32] {
    u32 Val;
}
interface Wipeable {
    void WipeInner();
    void WipeOuter();
}
implement Wipeable for Scratch {
    void WipeInner() {
        self.FlipFrame();
    }
    void WipeOuter() {
        self.WipeInner();
    }
}
void DoWipe(Scratch r) {
    r.WipeOuter();
}
u32 BadTransitive(Scratch scratch) {
    var sp = scratch.ColumnSpan(Val);
    DoWipe(scratch);
    return sp[0];
}
"#,
        );
    }

    #[test]
    fn snapshot_invalidates_active_span_derived_from_region() {
        assert_span_err(
            r#"
namespace SpanSnapshotInside;
[Snapshot]
region World[16] {
    u32 Val;
}
u32 BadInside(World w) {
    var sp = w.ColumnSpan(Val);
    snapshot (w) {
        return sp[0];
    }
    return 0;
}
"#,
        );

        assert_span_err(
            r#"
namespace SpanSnapshotAfter;
[Snapshot]
region World[16] {
    u32 Val;
}
u32 BadAfter(World w) {
    var sp = w.ColumnSpan(Val);
    snapshot (w) {
        w.Rollback();
    }
    return sp[0];
}
"#,
        );
    }
}
