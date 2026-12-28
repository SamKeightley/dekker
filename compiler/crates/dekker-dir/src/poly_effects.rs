#![forbid(unsafe_code)]

//! P2.9 Shard B (`dekker-dir`):
//! - `R033` Polymorphic Interface Method Effect Contracts (`InterfaceMethodSig.effects`)
//!   and declared `effects` (`reads`, `writes`, `mutates_layout`) verification.
//!
//! Responsibilities:
//! 1. Parse and resolve `EffectClause`s (`reads(...)`, `writes(...)`, `mutates_layout(...)`)
//!    on free functions, `implement Interface for Target` methods, and `interface` method
//!    signatures (`InterfaceMethodSig.effects`).
//! 2. Verify declared-vs-inferred column effect containment for functions and `implement`
//!    methods, and verify that every `implement Interface for Target` method conforms to its
//!    `interface` method's declared effect contract (fail-closed `DK-E504`).
//! 3. Propagate polymorphic `where T : Interface` and `where P : has Schema` method effects
//!    (from `InterfaceMethodSig.effects`, conservative union of `implement`s, or fail-closed
//!    `Write("*")` when neither exists) to fixed point across the call graph, and flag any
//!    polymorphic `parallel { ... }` races not already caught by concrete baseline checks.
//! 4. Reject `in` (read-only) region receivers invoking interface methods or functions whose
//!    declared effect contract contains `writes(...)` or `mutates_layout(...)` (`DK-E306`).

use std::collections::{BTreeMap, BTreeSet};

use crate::check::{Checker, FnCtx, Ty};
use crate::refinement::{unwrap_alias_type_ref, ResolvedTypeAlias};
use crate::{
    collect_stmt_effects, extract_region_init_name, resolve_region_alias_name, CallEdge,
    ColumnAccess, ColumnEffect, DirFn, DirRegion, EffectCtx,
};
use dekker_front::ast::{
    AstArena, EffectClause, EffectKind, Expr, ExprId, FnBody, FnDecl, InterfaceMethodSig,
    InterpPart, LambdaBody, Module, ParamDecl, ParamMode, Stmt, StmtId, SwitchPattern, TypeRef,
    WherePred,
};
use dekker_front::diag::{DiagnosticBag, Span};

/// Resolved declared effect entry from `reads(...)`, `writes(...)`, or `mutates_layout(...)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DeclaredEffect {
    region: String,
    /// Column name, or `"*"` for region-wide / layout effects.
    column: String,
    kind: EffectKind,
}

/// Resolution environment for interpreting `EffectClause` targets in a function or method.
#[derive(Debug, Clone, Default)]
struct EffectScope {
    self_region: Option<String>,
    param_regions: BTreeMap<String, String>,
    where_regions: BTreeMap<String, String>,
    unique_region_param: Option<String>,
}

/// Receiver metadata for a region variable or polymorphic type-parameter variable in scope.
#[derive(Debug, Clone)]
struct ReceiverInfo {
    /// Canonical region identifier used in `ColumnEffect.region` (concrete region name,
    /// schema name for `where P : has Schema`, or type parameter name `T` for `where T : Iface`).
    effect_region: String,
    /// Interface bounds declared via `where T : Interface` (non-empty for interface-bounded params).
    interfaces: Vec<String>,
    /// Schema bound declared via `where P : has Schema`, if any.
    schema: Option<String>,
    /// Whether this binding is a polymorphic type parameter rather than a concrete region.
    is_type_param: bool,
}

/// Shared read-only context passed through `validate_declared_and_poly_effects` helpers.
struct PolyCtx<'a> {
    module: &'a Module,
    regions: &'a [DirRegion],
    region_index: &'a BTreeMap<String, usize>,
    interface_index: &'a BTreeMap<String, usize>,
    type_aliases: &'a BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &'a BTreeMap<StmtId, bool>,
    expr_types: &'a BTreeMap<ExprId, TypeRef>,
}

const BUILTIN_REGION_METHODS: &[&str] = &[
    "Init",
    "OpenPersistent",
    "OpenShared",
    "Spawn",
    "TrySpawn",
    "SpawnDefault",
    "TrySpawnDefault",
    "AcquireOwned",
    "TryAcquireOwned",
    "Release",
    "Destroy",
    "FlipFrame",
    "Compact",
    "ColumnSpan",
    "Drop",
    "PageFlip",
    "PageFlipSwap",
    "Get",
    "TryGet",
    "TryGetAt",
    "SweepOrphans",
    "Rollback",
    "Intern",
    "TryIntern",
    "Find",
    "Sum",
    "FreezeBase",
    "FlushDeltas",
    "DiscardDeltas",
    "Freeze",
    "AdvancePhase",
    "Reclaim",
    "Sync",
    "Commit",
    "AdviseCold",
    "DelegateCap",
    "MigrateTo",
    "Reserve",
    "Merge",
    "MergeFrom",
    "ZeroGrads",
];

fn is_builtin_region_method(name: &str) -> bool {
    BUILTIN_REGION_METHODS.contains(&name)
}

/// Returns `true` when `method_name` is explicitly declared by an interface bound on `recv`
/// (or implemented on `recv`'s concrete region / schema), so interface methods sharing names
/// with region builtins (e.g. `Sync`, `Commit`, `Find`, `Get`, `Merge`, `Release`) are not
/// silently filtered out.
fn receiver_declares_interface_method(
    recv: &ReceiverInfo,
    method_name: &str,
    ctx: &PolyCtx<'_>,
) -> bool {
    if recv
        .interfaces
        .iter()
        .any(|iface| find_interface_method(ctx, iface, method_name).is_some())
    {
        return true;
    }
    if !recv.is_type_param {
        return ctx.module.implements.iter().any(|imp| {
            resolve_region_alias_name(&imp.target_ty, ctx.module) == recv.effect_region
                && imp.methods.iter().any(|m| m.name == method_name)
        });
    }
    if let Some(schema) = &recv.schema {
        return ctx.module.implements.iter().any(|imp| {
            let target_ty = resolve_region_alias_name(&imp.target_ty, ctx.module);
            let has_schema = ctx
                .region_index
                .get(&target_ty)
                .and_then(|&idx| ctx.regions.get(idx))
                .is_some_and(|r| r.has_schema(schema));
            has_schema && imp.methods.iter().any(|m| m.name == method_name)
        });
    }
    false
}

fn unwrap_expr(arena: &AstArena, mut expr: ExprId) -> ExprId {
    while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) = arena.expr(expr) {
        expr = *inner;
    }
    expr
}

fn access_label(access: ColumnAccess) -> &'static str {
    match access {
        ColumnAccess::Read => "Read",
        ColumnAccess::Write => "Write",
        ColumnAccess::Spawn => "Spawn",
        ColumnAccess::Destroy => "Destroy",
    }
}

fn effect_kind_label(kind: EffectKind) -> &'static str {
    match kind {
        EffectKind::Reads => "reads",
        EffectKind::Writes => "writes",
        EffectKind::MutatesLayout => "mutates_layout",
    }
}

fn format_effect_clauses_summary(clauses: &[EffectClause]) -> String {
    clauses
        .iter()
        .map(|cl| format!("{}({})", effect_kind_label(cl.kind), cl.targets.join(", ")))
        .collect::<Vec<_>>()
        .join(" ")
}

fn scope_monitored_regions(
    scope: &EffectScope,
    declared: &BTreeSet<DeclaredEffect>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(sr) = &scope.self_region {
        out.insert(sr.clone());
    }
    for r in scope.param_regions.values() {
        out.insert(r.clone());
    }
    for r in scope.where_regions.values() {
        out.insert(r.clone());
    }
    for d in declared {
        out.insert(d.region.clone());
    }
    out
}

fn is_readonly_region_expr(checker: &Checker<'_>, ctx: &FnCtx<'_>, expr: ExprId) -> bool {
    let cur = unwrap_expr(&checker.module.arena, expr);
    if let Expr::Ident(sym) = checker.module.arena.expr(cur) {
        let name = checker.module.arena.text.resolve(*sym);
        if let Some(local) = checker.lookup(ctx, name) {
            return matches!(local.mode, ParamMode::In) || !local.mutable_region;
        }
    }
    false
}

fn region_has_column(
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    reg: &str,
    col: &str,
) -> bool {
    region_index
        .get(reg)
        .and_then(|&idx| regions.get(idx))
        .is_some_and(|r| r.columns.iter().any(|c| c.name == col))
}

fn resolve_known_region_or_schema(
    name: &str,
    module: &Module,
    region_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> Option<String> {
    if region_index.contains_key(name) {
        return Some(name.to_string());
    }
    if let Some(alias) = type_aliases.get(name) {
        let unwrapped = unwrap_alias_type_ref(&alias.base_ty, type_aliases).name;
        if region_index.contains_key(&unwrapped) {
            return Some(unwrapped);
        }
    }
    let resolved = resolve_region_alias_name(name, module);
    if region_index.contains_key(&resolved) {
        return Some(resolved);
    }
    if module.columns.iter().any(|c| c.name == name) {
        return Some(name.to_string());
    }
    None
}

fn resolve_region_name_in_checker(checker: &Checker<'_>, name: &str) -> Option<String> {
    if checker.regions.contains_key(name) {
        return Some(name.to_string());
    }
    if let Some(alias) = checker.type_aliases.get(name) {
        let unwrapped = unwrap_alias_type_ref(&alias.base_ty, &checker.type_aliases).name;
        if checker.regions.contains_key(&unwrapped) {
            return Some(unwrapped);
        }
    }
    let resolved = resolve_region_alias_name(name, checker.module);
    if checker.regions.contains_key(&resolved) {
        return Some(resolved);
    }
    if checker.module.columns.iter().any(|c| c.name == name) {
        return Some(name.to_string());
    }
    None
}

fn build_effect_scope(
    params: &[ParamDecl],
    type_params: &[String],
    where_preds: &[WherePred],
    self_region: Option<String>,
    ctx: &PolyCtx<'_>,
) -> EffectScope {
    let mut param_regions: BTreeMap<String, String> = BTreeMap::new();
    let mut where_regions: BTreeMap<String, String> = BTreeMap::new();

    for p in params {
        let unwrapped = unwrap_alias_type_ref(&p.ty, ctx.type_aliases).name;
        let resolved = resolve_region_alias_name(&unwrapped, ctx.module);
        if ctx.region_index.contains_key(&resolved) {
            param_regions.insert(p.name.clone(), resolved);
        } else if let Some(wp) = where_preds
            .iter()
            .find(|w| w.param == p.ty.name && w.is_has)
        {
            param_regions.insert(p.name.clone(), wp.target.clone());
        } else if where_preds
            .iter()
            .any(|w| w.param == p.ty.name && !w.is_has)
        {
            param_regions.insert(p.name.clone(), p.ty.name.clone());
        }
    }

    for wp in where_preds {
        if wp.is_has {
            let still_generic = type_params.iter().any(|t| t == &wp.param)
                || params.iter().any(|p| p.ty.name == wp.param);
            if still_generic {
                where_regions.insert(wp.param.clone(), wp.target.clone());
                where_regions.insert(wp.target.clone(), wp.target.clone());
            } else {
                let matching_concrete: BTreeSet<String> = param_regions
                    .values()
                    .filter(|r| {
                        ctx.region_index
                            .get(r.as_str())
                            .and_then(|&idx| ctx.regions.get(idx))
                            .is_some_and(|reg| reg.has_schema(&wp.target))
                    })
                    .cloned()
                    .collect();
                if matching_concrete.len() == 1 {
                    let only = matching_concrete.into_iter().next().unwrap();
                    where_regions.insert(wp.param.clone(), only.clone());
                    where_regions.insert(wp.target.clone(), only);
                } else {
                    where_regions.insert(wp.param.clone(), wp.target.clone());
                }
            }
        } else {
            let still_generic = type_params.iter().any(|t| t == &wp.param)
                || params.iter().any(|p| p.ty.name == wp.param);
            if still_generic {
                let target_region = where_preds
                    .iter()
                    .find(|w| w.param == wp.param && w.is_has)
                    .map_or_else(|| wp.param.clone(), |w| w.target.clone());
                where_regions.insert(wp.param.clone(), target_region);
            } else {
                // Monomorphized `where T : Interface` function: map `T` to the unique concrete
                // region parameter implementing `wp.target` (if unambiguous).
                let matching_concrete: BTreeSet<String> = param_regions
                    .values()
                    .filter(|r| {
                        ctx.module.implements.iter().any(|imp| {
                            imp.interface_name == wp.target
                                && resolve_region_alias_name(&imp.target_ty, ctx.module) == **r
                        })
                    })
                    .cloned()
                    .collect();
                if matching_concrete.len() == 1 {
                    let only = matching_concrete.into_iter().next().unwrap();
                    where_regions.insert(wp.param.clone(), only);
                } else {
                    where_regions.insert(wp.param.clone(), wp.param.clone());
                }
            }
        }
    }

    let distinct_param_regions: BTreeSet<String> = param_regions.values().cloned().collect();
    let unique_region_param = if distinct_param_regions.len() == 1 {
        distinct_param_regions.into_iter().next()
    } else {
        None
    };

    EffectScope {
        self_region,
        param_regions,
        where_regions,
        unique_region_param,
    }
}

fn resolve_effect_prefix(prefix: &str, scope: &EffectScope, ctx: &PolyCtx<'_>) -> String {
    if prefix == "self" || prefix == "Self" {
        if let Some(sr) = &scope.self_region {
            return sr.clone();
        }
    }
    if let Some(r) = scope.param_regions.get(prefix) {
        return r.clone();
    }
    if let Some(r) = scope.where_regions.get(prefix) {
        return r.clone();
    }
    if let Some(r) =
        resolve_known_region_or_schema(prefix, ctx.module, ctx.region_index, ctx.type_aliases)
    {
        return r;
    }
    prefix.to_string()
}

fn parse_effect_clauses(
    clauses: &[EffectClause],
    scope: &EffectScope,
    ctx: &PolyCtx<'_>,
) -> BTreeSet<DeclaredEffect> {
    let mut out = BTreeSet::new();
    for clause in clauses {
        for raw_target in &clause.targets {
            let target = raw_target.trim();
            if target.is_empty() {
                continue;
            }
            if clause.kind == EffectKind::MutatesLayout {
                let prefix = target.split_once('.').map_or(target, |(p, _)| p);
                let region = resolve_effect_prefix(prefix, scope, ctx);
                out.insert(DeclaredEffect {
                    region,
                    column: "*".to_string(),
                    kind: EffectKind::MutatesLayout,
                });
                continue;
            }
            if let Some((prefix, col)) = target.split_once('.') {
                let region = resolve_effect_prefix(prefix, scope, ctx);
                let col_name = if col.is_empty() { "*" } else { col };
                out.insert(DeclaredEffect {
                    region,
                    column: col_name.to_string(),
                    kind: clause.kind,
                });
            } else if target == "self" {
                if let Some(sr) = &scope.self_region {
                    out.insert(DeclaredEffect {
                        region: sr.clone(),
                        column: "*".to_string(),
                        kind: clause.kind,
                    });
                }
            } else if let Some(sr) = &scope.self_region {
                let is_self_col = region_has_column(ctx.regions, ctx.region_index, sr, target);
                if !is_self_col {
                    if let Some(r) = scope.param_regions.get(target) {
                        out.insert(DeclaredEffect {
                            region: r.clone(),
                            column: "*".to_string(),
                            kind: clause.kind,
                        });
                        continue;
                    }
                    if let Some(r) = resolve_known_region_or_schema(
                        target,
                        ctx.module,
                        ctx.region_index,
                        ctx.type_aliases,
                    ) {
                        out.insert(DeclaredEffect {
                            region: r,
                            column: "*".to_string(),
                            kind: clause.kind,
                        });
                        continue;
                    }
                }
                // Unqualified column name on `self` (e.g. `reads(Pos) writes(Vel)`).
                out.insert(DeclaredEffect {
                    region: sr.clone(),
                    column: target.to_string(),
                    kind: clause.kind,
                });
            } else if let Some(r) = scope.param_regions.get(target) {
                out.insert(DeclaredEffect {
                    region: r.clone(),
                    column: "*".to_string(),
                    kind: clause.kind,
                });
            } else if let Some(r) = scope.where_regions.get(target) {
                out.insert(DeclaredEffect {
                    region: r.clone(),
                    column: "*".to_string(),
                    kind: clause.kind,
                });
            } else if let Some(r) = resolve_known_region_or_schema(
                target,
                ctx.module,
                ctx.region_index,
                ctx.type_aliases,
            ) {
                out.insert(DeclaredEffect {
                    region: r,
                    column: "*".to_string(),
                    kind: clause.kind,
                });
            } else if let Some(ur) = &scope.unique_region_param {
                out.insert(DeclaredEffect {
                    region: ur.clone(),
                    column: target.to_string(),
                    kind: clause.kind,
                });
            } else {
                out.insert(DeclaredEffect {
                    region: target.to_string(),
                    column: "*".to_string(),
                    kind: clause.kind,
                });
            }
        }
    }
    out
}

fn expand_declared_for_coverage(
    declared: &BTreeSet<DeclaredEffect>,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
) -> BTreeSet<DeclaredEffect> {
    let mut expanded = BTreeSet::new();
    for d in declared {
        expanded.insert(d.clone());
        if d.column == "*" {
            continue;
        }
        if let Some(&r_idx) = region_index.get(&d.region) {
            if let Some(reg) = regions.get(r_idx) {
                if let Some(col) = reg.columns.iter().find(|c| c.name == d.column) {
                    if col.is_ghost {
                        continue;
                    }
                    if let Some(fg) = &col.fuse_group {
                        expanded.insert(DeclaredEffect {
                            region: d.region.clone(),
                            column: format!("@fuse:{}", fg.group),
                            kind: d.kind,
                        });
                    }
                    if col.derived_expr.is_some() {
                        for dep in &col.derived_deps {
                            expanded.insert(DeclaredEffect {
                                region: d.region.clone(),
                                column: dep.clone(),
                                kind: d.kind,
                            });
                            if let Some(dep_col) = reg.columns.iter().find(|c| &c.name == dep) {
                                if let Some(fg) = &dep_col.fuse_group {
                                    expanded.insert(DeclaredEffect {
                                        region: d.region.clone(),
                                        column: format!("@fuse:{}", fg.group),
                                        kind: d.kind,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    expanded
}

fn expand_column_effect(
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    region: String,
    column: &str,
    access: ColumnAccess,
    out: &mut BTreeSet<ColumnEffect>,
) {
    if column != "*" {
        if let Some(&r_idx) = region_index.get(&region) {
            if let Some(reg) = regions.get(r_idx) {
                if let Some(col) = reg.columns.iter().find(|c| c.name == column) {
                    if col.is_ghost {
                        return;
                    }
                    if let Some(fg) = &col.fuse_group {
                        out.insert(ColumnEffect {
                            region: region.clone(),
                            column: format!("@fuse:{}", fg.group),
                            access,
                        });
                    }
                    if access == ColumnAccess::Read && col.derived_expr.is_some() {
                        for dep in &col.derived_deps {
                            out.insert(ColumnEffect {
                                region: region.clone(),
                                column: dep.clone(),
                                access,
                            });
                            if let Some(dep_col) = reg.columns.iter().find(|c| &c.name == dep) {
                                if let Some(fg) = &dep_col.fuse_group {
                                    out.insert(ColumnEffect {
                                        region: region.clone(),
                                        column: format!("@fuse:{}", fg.group),
                                        access,
                                    });
                                }
                            }
                        }
                        return;
                    }
                }
            }
        }
    }
    out.insert(ColumnEffect {
        region,
        column: column.to_string(),
        access,
    });
}

fn declared_to_column_effects(
    declared: &BTreeSet<DeclaredEffect>,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
) -> BTreeSet<ColumnEffect> {
    let mut out = BTreeSet::new();
    for d in declared {
        match d.kind {
            EffectKind::Reads => {
                expand_column_effect(
                    regions,
                    region_index,
                    d.region.clone(),
                    &d.column,
                    ColumnAccess::Read,
                    &mut out,
                );
            }
            EffectKind::Writes => {
                expand_column_effect(
                    regions,
                    region_index,
                    d.region.clone(),
                    &d.column,
                    ColumnAccess::Write,
                    &mut out,
                );
            }
            EffectKind::MutatesLayout => {
                out.insert(ColumnEffect {
                    region: d.region.clone(),
                    column: "*".to_string(),
                    access: ColumnAccess::Spawn,
                });
                out.insert(ColumnEffect {
                    region: d.region.clone(),
                    column: "*".to_string(),
                    access: ColumnAccess::Destroy,
                });
            }
        }
    }
    out
}

fn effect_covered_by_declared(
    eff: &ColumnEffect,
    expanded_declared: &BTreeSet<DeclaredEffect>,
) -> bool {
    expanded_declared.iter().any(|d| {
        let region_match = d.region == eff.region || d.region == "*";
        let col_match = d.column == "*" || d.column == eff.column;
        let access_match = match eff.access {
            ColumnAccess::Read => matches!(d.kind, EffectKind::Reads | EffectKind::Writes),
            ColumnAccess::Write => matches!(d.kind, EffectKind::Writes),
            ColumnAccess::Spawn | ColumnAccess::Destroy => {
                matches!(d.kind, EffectKind::MutatesLayout)
            }
        };
        region_match && col_match && access_match
    })
}

fn declared_covered_by(sub: &DeclaredEffect, sup_expanded: &BTreeSet<DeclaredEffect>) -> bool {
    sup_expanded.iter().any(|d| {
        let region_match = d.region == sub.region || d.region == "*";
        let col_match = d.column == "*" || d.column == sub.column;
        let kind_match = match sub.kind {
            EffectKind::Reads => matches!(d.kind, EffectKind::Reads | EffectKind::Writes),
            EffectKind::Writes => matches!(d.kind, EffectKind::Writes),
            EffectKind::MutatesLayout => matches!(d.kind, EffectKind::MutatesLayout),
        };
        region_match && col_match && kind_match
    })
}

fn declared_mutates_region(declared: &BTreeSet<DeclaredEffect>, region: &str) -> bool {
    declared.iter().any(|d| {
        (d.region == region || d.region == "*")
            && matches!(d.kind, EffectKind::Writes | EffectKind::MutatesLayout)
    })
}

fn build_receiver_env(
    params: &[ParamDecl],
    where_preds: &[WherePred],
    self_region: Option<String>,
    ctx: &PolyCtx<'_>,
) -> BTreeMap<String, ReceiverInfo> {
    let mut env = BTreeMap::new();
    if let Some(sr) = self_region {
        env.insert(
            "self".to_string(),
            ReceiverInfo {
                effect_region: sr,
                interfaces: Vec::new(),
                schema: None,
                is_type_param: false,
            },
        );
    }
    for p in params {
        let unwrapped = unwrap_alias_type_ref(&p.ty, ctx.type_aliases).name;
        let resolved = resolve_region_alias_name(&unwrapped, ctx.module);
        if ctx.region_index.contains_key(&resolved) {
            let mono_interfaces: Vec<String> = where_preds
                .iter()
                .filter(|w| {
                    !w.is_has
                        && ctx.interface_index.contains_key(&w.target)
                        && ctx.module.implements.iter().any(|imp| {
                            imp.interface_name == w.target
                                && resolve_region_alias_name(&imp.target_ty, ctx.module) == resolved
                        })
                })
                .map(|w| w.target.clone())
                .collect();
            env.insert(
                p.name.clone(),
                ReceiverInfo {
                    effect_region: resolved,
                    interfaces: mono_interfaces,
                    schema: None,
                    is_type_param: false,
                },
            );
            continue;
        }
        let schema = where_preds
            .iter()
            .find(|w| w.param == p.ty.name && w.is_has)
            .map(|w| w.target.clone());
        let interfaces: Vec<String> = where_preds
            .iter()
            .filter(|w| {
                w.param == p.ty.name && !w.is_has && ctx.interface_index.contains_key(&w.target)
            })
            .map(|w| w.target.clone())
            .collect();
        if schema.is_some() || !interfaces.is_empty() {
            let effect_region = schema.clone().unwrap_or_else(|| p.ty.name.clone());
            env.insert(
                p.name.clone(),
                ReceiverInfo {
                    effect_region,
                    interfaces,
                    schema,
                    is_type_param: true,
                },
            );
        }
    }
    // Also bind unshadowed `where T : Interface` type-parameter identifiers for static `T.Method(x)` calls.
    for wp in where_preds {
        if wp.is_has || !ctx.interface_index.contains_key(&wp.target) {
            continue;
        }
        let effect_region = where_preds
            .iter()
            .find(|w| w.param == wp.param && w.is_has)
            .map_or_else(|| wp.param.clone(), |w| w.target.clone());
        let entry = env.entry(wp.param.clone()).or_insert_with(|| ReceiverInfo {
            effect_region,
            interfaces: Vec::new(),
            schema: None,
            is_type_param: true,
        });
        if entry.is_type_param && !entry.interfaces.contains(&wp.target) {
            entry.interfaces.push(wp.target.clone());
        }
    }
    env
}

fn resolve_expr_receiver(
    expr_id: ExprId,
    env: &BTreeMap<String, ReceiverInfo>,
    ctx: &PolyCtx<'_>,
) -> Option<ReceiverInfo> {
    let cur = unwrap_expr(&ctx.module.arena, expr_id);
    if let Expr::Ident(sym) = ctx.module.arena.expr(cur) {
        let name = ctx.module.arena.text.resolve(*sym);
        if let Some(info) = env.get(name) {
            return Some(info.clone());
        }
        let resolved = resolve_region_alias_name(name, ctx.module);
        if ctx.region_index.contains_key(&resolved) {
            return Some(ReceiverInfo {
                effect_region: resolved,
                interfaces: Vec::new(),
                schema: None,
                is_type_param: false,
            });
        }
    }
    if let Some(ty) = ctx
        .expr_types
        .get(&cur)
        .or_else(|| ctx.expr_types.get(&expr_id))
    {
        let unwrapped = unwrap_alias_type_ref(ty, ctx.type_aliases).name;
        let resolved = resolve_region_alias_name(&unwrapped, ctx.module);
        if ctx.region_index.contains_key(&resolved) {
            return Some(ReceiverInfo {
                effect_region: resolved,
                interfaces: Vec::new(),
                schema: None,
                is_type_param: false,
            });
        }
    }
    None
}

fn find_interface_method<'a>(
    ctx: &'a PolyCtx<'a>,
    iface_name: &str,
    method_name: &str,
) -> Option<&'a InterfaceMethodSig> {
    let &idx = ctx.interface_index.get(iface_name)?;
    ctx.module.interfaces[idx]
        .methods
        .iter()
        .find(|m| m.name == method_name)
}

fn parse_interface_method_effects_at_call(
    sig: &InterfaceMethodSig,
    recv_region: &str,
    args: &[ExprId],
    caller_env: &BTreeMap<String, ReceiverInfo>,
    ctx: &PolyCtx<'_>,
) -> BTreeSet<DeclaredEffect> {
    let mut scope = build_effect_scope(&sig.params, &[], &[], Some(recv_region.to_string()), ctx);
    for (idx, param) in sig.params.iter().enumerate() {
        if let Some(&arg_id) = args.get(idx) {
            if let Some(arg_recv) = resolve_expr_receiver(arg_id, caller_env, ctx) {
                scope
                    .param_regions
                    .insert(param.name.clone(), arg_recv.effect_region);
            }
        }
    }
    parse_effect_clauses(&sig.effects, &scope, ctx)
}

/// Resolves the conservative effect set of a polymorphic method call `recv.method(args...)`
/// on a `where T : Interface` or `where P : has Schema` receiver.
fn resolve_polymorphic_method_effects(
    recv: &ReceiverInfo,
    method_name: &str,
    args: &[ExprId],
    caller_env: &BTreeMap<String, ReceiverInfo>,
    impl_method_effects: &BTreeMap<String, BTreeSet<ColumnEffect>>,
    ctx: &PolyCtx<'_>,
) -> BTreeSet<ColumnEffect> {
    let mut out = BTreeSet::new();

    if !recv.interfaces.is_empty() {
        let mut matched_any_iface = false;
        for iface_name in &recv.interfaces {
            let Some(sig) = find_interface_method(ctx, iface_name, method_name) else {
                continue;
            };
            matched_any_iface = true;
            if !sig.effects.is_empty() {
                let declared = parse_interface_method_effects_at_call(
                    sig,
                    &recv.effect_region,
                    args,
                    caller_env,
                    ctx,
                );
                out.extend(declared_to_column_effects(
                    &declared,
                    ctx.regions,
                    ctx.region_index,
                ));
            } else {
                // No declared contract on `InterfaceMethodSig`: conservatively union all
                // `implement Interface for *` implementations in the module, or fail closed.
                let mut found_impl = false;
                for imp in &ctx.module.implements {
                    if imp.interface_name != *iface_name {
                        continue;
                    }
                    let Some(m) = imp.methods.iter().find(|m| m.name == method_name) else {
                        continue;
                    };
                    found_impl = true;
                    let target_ty = resolve_region_alias_name(&imp.target_ty, ctx.module);
                    let key = format!("{}.{}", target_ty, method_name);
                    if let Some(effs) = impl_method_effects.get(&key) {
                        for eff in effs {
                            let mapped = if eff.region == target_ty {
                                recv.effect_region.clone()
                            } else {
                                eff.region.clone()
                            };
                            expand_column_effect(
                                ctx.regions,
                                ctx.region_index,
                                mapped,
                                &eff.column,
                                eff.access,
                                &mut out,
                            );
                        }
                    } else if matches!(m.body, FnBody::Todo) {
                        out.insert(ColumnEffect {
                            region: recv.effect_region.clone(),
                            column: "*".to_string(),
                            access: ColumnAccess::Write,
                        });
                    }
                }
                if !found_impl {
                    // Fail-closed: neither declared effects nor known implementations.
                    out.insert(ColumnEffect {
                        region: recv.effect_region.clone(),
                        column: "*".to_string(),
                        access: ColumnAccess::Read,
                    });
                    out.insert(ColumnEffect {
                        region: recv.effect_region.clone(),
                        column: "*".to_string(),
                        access: ColumnAccess::Write,
                    });
                }
            }
        }
        if !matched_any_iface {
            out.insert(ColumnEffect {
                region: recv.effect_region.clone(),
                column: "*".to_string(),
                access: ColumnAccess::Read,
            });
            out.insert(ColumnEffect {
                region: recv.effect_region.clone(),
                column: "*".to_string(),
                access: ColumnAccess::Write,
            });
        }
        return out;
    }

    if let Some(schema) = &recv.schema {
        let mut found_any = false;
        for imp in &ctx.module.implements {
            let target_ty = resolve_region_alias_name(&imp.target_ty, ctx.module);
            let target_has_schema = ctx
                .region_index
                .get(&target_ty)
                .and_then(|&idx| ctx.regions.get(idx))
                .is_some_and(|r| r.has_schema(schema));
            if !target_has_schema {
                continue;
            }
            if !imp.methods.iter().any(|m| m.name == method_name) {
                continue;
            }
            found_any = true;
            if let Some(sig) = find_interface_method(ctx, &imp.interface_name, method_name) {
                if !sig.effects.is_empty() {
                    let declared =
                        parse_interface_method_effects_at_call(sig, schema, args, caller_env, ctx);
                    out.extend(declared_to_column_effects(
                        &declared,
                        ctx.regions,
                        ctx.region_index,
                    ));
                    continue;
                }
            }
            let key = format!("{}.{}", target_ty, method_name);
            if let Some(effs) = impl_method_effects.get(&key) {
                for eff in effs {
                    let mapped = if eff.region == target_ty {
                        schema.clone()
                    } else {
                        eff.region.clone()
                    };
                    expand_column_effect(
                        ctx.regions,
                        ctx.region_index,
                        mapped,
                        &eff.column,
                        eff.access,
                        &mut out,
                    );
                }
            }
        }
        if !found_any {
            out.insert(ColumnEffect {
                region: schema.clone(),
                column: "*".to_string(),
                access: ColumnAccess::Read,
            });
            out.insert(ColumnEffect {
                region: schema.clone(),
                column: "*".to_string(),
                access: ColumnAccess::Write,
            });
        }
    }

    out
}

/// Scans statements for polymorphic method calls and polymorphic/concrete call edges.
struct PolyScanState<'a> {
    ctx: &'a PolyCtx<'a>,
    impl_method_effects: &'a BTreeMap<String, BTreeSet<ColumnEffect>>,
    env: BTreeMap<String, ReceiverInfo>,
    effects: BTreeSet<ColumnEffect>,
    calls: Vec<CallEdge>,
}

impl<'a> PolyScanState<'a> {
    fn scan_stmts(&mut self, stmts: &[StmtId]) {
        for &sid in stmts {
            self.scan_stmt(sid);
        }
    }

    fn scan_stmt(&mut self, sid: StmtId) {
        let arena = &self.ctx.module.arena;
        if arena.ghost_stmts.contains(&sid) {
            return;
        }
        match arena.stmt(sid) {
            Stmt::Parallel(branches) => {
                for &b in branches {
                    self.scan_stmt(b);
                }
            }
            Stmt::Foreach {
                region_expr, body, ..
            } => {
                self.scan_expr(*region_expr);
                let saved = self.env.clone();
                self.scan_stmts(body);
                self.env = saved;
            }
            Stmt::Assign { target, value, .. } => {
                self.scan_expr(*target);
                self.scan_expr(*value);
            }
            Stmt::VarDecl { name, init, .. } => {
                self.scan_expr(*init);
                let vname = arena.text.resolve(*name).to_string();
                if let Some(pl_name) = extract_region_init_name(*init, arena) {
                    let resolved = resolve_region_alias_name(pl_name, self.ctx.module);
                    if self.ctx.region_index.contains_key(&resolved) {
                        self.env.insert(
                            vname,
                            ReceiverInfo {
                                effect_region: resolved,
                                interfaces: Vec::new(),
                                schema: None,
                                is_type_param: false,
                            },
                        );
                    }
                } else if let Some(src) = resolve_expr_receiver(*init, &self.env, self.ctx) {
                    self.env.insert(vname, src);
                } else {
                    self.env.remove(&vname);
                }
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                self.scan_expr(*e);
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = self
                        .ctx
                        .comptime_branches
                        .get(&sid)
                        .copied()
                        .unwrap_or(false);
                    let saved = self.env.clone();
                    if selected {
                        self.scan_stmts(then_body);
                    } else {
                        self.scan_stmts(else_body);
                    }
                    self.env = saved;
                    return;
                }
                self.scan_expr(*cond);
                let saved = self.env.clone();
                self.scan_stmts(then_body);
                self.env = saved.clone();
                self.scan_stmts(else_body);
                self.env = saved;
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                self.scan_expr(*init);
                let saved = self.env.clone();
                self.scan_stmts(body);
                self.env = saved.clone();
                self.scan_stmts(else_body);
                self.env = saved;
            }
            Stmt::Switch { scrutinee, arms } => {
                self.scan_expr(*scrutinee);
                let saved = self.env.clone();
                for arm in arms {
                    if let SwitchPattern::Expr(pat) = arm.pattern {
                        self.scan_expr(pat);
                    }
                    self.scan_stmts(&arm.body);
                    self.env = saved.clone();
                }
            }
            Stmt::While { cond, body } => {
                self.scan_expr(*cond);
                let saved = self.env.clone();
                self.scan_stmts(body);
                self.env = saved;
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let saved = self.env.clone();
                if let Some(i) = init {
                    self.scan_stmt(*i);
                }
                if let Some(c) = cond {
                    self.scan_expr(*c);
                }
                if let Some(st) = step {
                    self.scan_stmt(*st);
                }
                self.scan_stmts(body);
                self.env = saved;
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                self.scan_expr(*start);
                self.scan_expr(*end);
                let saved = self.env.clone();
                self.scan_stmts(body);
                self.env = saved;
            }
            Stmt::Defer { body } => {
                let saved = self.env.clone();
                self.scan_stmts(body);
                self.env = saved;
            }
            Stmt::Snapshot { region_expr, body } => {
                self.scan_expr(*region_expr);
                let saved = self.env.clone();
                self.scan_stmts(body);
                self.env = saved;
            }
            Stmt::GhostBlock(_) => {}
        }
    }

    fn scan_expr(&mut self, eid: ExprId) {
        let arena = &self.ctx.module.arena;
        match arena.expr(eid) {
            Expr::Call { callee, args } => {
                let cu = unwrap_expr(arena, *callee);
                if let Expr::Field { base, field } = arena.expr(cu) {
                    let method_name = arena.text.resolve(*field);
                    if let Some(recv) = resolve_expr_receiver(*base, &self.env, self.ctx) {
                        if receiver_declares_interface_method(&recv, method_name, self.ctx)
                            || !is_builtin_region_method(method_name)
                        {
                            if recv.is_type_param {
                                let effs = resolve_polymorphic_method_effects(
                                    &recv,
                                    method_name,
                                    args,
                                    &self.env,
                                    self.impl_method_effects,
                                    self.ctx,
                                );
                                self.effects.extend(effs);
                            } else {
                                // Monomorphized `where T : Interface` receiver: also propagate declared
                                // `InterfaceMethodSig.effects` so interface contracts govern race & ceiling checks.
                                for iface_name in &recv.interfaces {
                                    if let Some(sig) =
                                        find_interface_method(self.ctx, iface_name, method_name)
                                    {
                                        if !sig.effects.is_empty() {
                                            let declared = parse_interface_method_effects_at_call(
                                                sig,
                                                &recv.effect_region,
                                                args,
                                                &self.env,
                                                self.ctx,
                                            );
                                            self.effects.extend(declared_to_column_effects(
                                                &declared,
                                                self.ctx.regions,
                                                self.ctx.region_index,
                                            ));
                                        }
                                    }
                                }
                                // Concrete `implement` method call edge for transitive propagation.
                                for imp in &self.ctx.module.implements {
                                    let imp_ty =
                                        resolve_region_alias_name(&imp.target_ty, self.ctx.module);
                                    if imp_ty != recv.effect_region {
                                        continue;
                                    }
                                    if let Some(callee_meth) =
                                        imp.methods.iter().find(|m| m.name == method_name)
                                    {
                                        let remap = build_call_region_remap(
                                            &callee_meth.params,
                                            &callee_meth.where_preds,
                                            args,
                                            &self.env,
                                            self.ctx,
                                        );
                                        self.calls.push(CallEdge {
                                            callee: format!("{}.{}", imp_ty, method_name),
                                            region_remap: remap,
                                        });
                                    }
                                }
                            }
                        }
                    }
                } else if let Expr::Ident(fn_sym) = arena.expr(cu) {
                    let callee_name = arena.text.resolve(*fn_sym);
                    if let Some(callee_fn) = self
                        .ctx
                        .module
                        .functions
                        .iter()
                        .find(|f| f.name == callee_name)
                    {
                        let remap = build_call_region_remap(
                            &callee_fn.params,
                            &callee_fn.where_preds,
                            args,
                            &self.env,
                            self.ctx,
                        );
                        self.calls.push(CallEdge {
                            callee: callee_name.to_string(),
                            region_remap: remap,
                        });
                    }
                }
                self.scan_expr(*callee);
                for &arg in args {
                    self.scan_expr(arg);
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::NumericConversion { receiver: base, .. } => {
                self.scan_expr(*base);
            }
            Expr::BitIndex { base, bit } => {
                self.scan_expr(*base);
                self.scan_expr(*bit);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.scan_expr(*base);
                self.scan_expr(*hi);
                self.scan_expr(*lo);
            }
            Expr::Grouped(e)
            | Expr::Unary { rhs: e, .. }
            | Expr::Try(e)
            | Expr::Ref(e)
            | Expr::Move(e)
            | Expr::IsPattern { scrutinee: e, .. }
            | Expr::OkVal(Some(e))
            | Expr::ErrVal(e) => {
                self.scan_expr(*e);
            }
            Expr::Binary { lhs, rhs, .. } => {
                self.scan_expr(*lhs);
                self.scan_expr(*rhs);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, val) in fields {
                    self.scan_expr(val);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.scan_expr(*scrutinee);
                for arm in arms {
                    if let SwitchPattern::Expr(pat) = arm.pattern {
                        self.scan_expr(pat);
                    }
                    self.scan_expr(arm.value);
                }
            }
            Expr::Query { source, stages } => {
                self.scan_expr(*source);
                for st in stages {
                    if let Some(rhs) = st.rhs_region {
                        self.scan_expr(rhs);
                    }
                    self.scan_expr(st.lambda_body);
                }
            }
            Expr::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        self.scan_expr(*e);
                    }
                }
            }
            Expr::Lambda { params, body } => {
                let saved = self.env.clone();
                for p in params {
                    let pname = arena.text.resolve(p.name).to_string();
                    if let Some(ty) = &p.ty {
                        let unwrapped = unwrap_alias_type_ref(ty, self.ctx.type_aliases).name;
                        let resolved = resolve_region_alias_name(&unwrapped, self.ctx.module);
                        if self.ctx.region_index.contains_key(&resolved) {
                            self.env.insert(
                                pname,
                                ReceiverInfo {
                                    effect_region: resolved,
                                    interfaces: Vec::new(),
                                    schema: None,
                                    is_type_param: false,
                                },
                            );
                        } else {
                            self.env.remove(&pname);
                        }
                    } else {
                        self.env.remove(&pname);
                    }
                }
                match body {
                    LambdaBody::Expr(e) => self.scan_expr(*e),
                    LambdaBody::Block(stmts) => self.scan_stmts(stmts),
                }
                self.env = saved;
            }
            Expr::IntLit(_)
            | Expr::FloatLit(_)
            | Expr::StrLit(_)
            | Expr::CharLit(_, _)
            | Expr::BoolLit(_)
            | Expr::NoneLit
            | Expr::Ident(_)
            | Expr::GenericInst { .. }
            | Expr::OutVar(_)
            | Expr::OkVal(None) => {}
        }
    }
}

fn build_call_region_remap(
    callee_params: &[ParamDecl],
    callee_where_preds: &[WherePred],
    args: &[ExprId],
    caller_env: &BTreeMap<String, ReceiverInfo>,
    ctx: &PolyCtx<'_>,
) -> BTreeMap<String, String> {
    let mut remap = BTreeMap::new();
    for (idx, param) in callee_params.iter().enumerate() {
        let Some(&arg_id) = args.get(idx) else {
            continue;
        };
        let Some(arg_recv) = resolve_expr_receiver(arg_id, caller_env, ctx) else {
            continue;
        };
        if let Some(wp) = callee_where_preds
            .iter()
            .find(|w| w.param == param.ty.name && w.is_has)
        {
            remap.insert(wp.target.clone(), arg_recv.effect_region.clone());
            remap.insert(wp.param.clone(), arg_recv.effect_region.clone());
        } else if callee_where_preds
            .iter()
            .any(|w| w.param == param.ty.name && !w.is_has)
        {
            remap.insert(param.ty.name.clone(), arg_recv.effect_region.clone());
        } else {
            let unwrapped = unwrap_alias_type_ref(&param.ty, ctx.type_aliases).name;
            let resolved = resolve_region_alias_name(&unwrapped, ctx.module);
            if resolved != arg_recv.effect_region {
                remap.insert(resolved, arg_recv.effect_region);
            }
        }
    }
    remap
}

/// Computes `baseline_effects` identically to `lib.rs::compute_stmt_full_effects` so we
/// only emit polymorphic `parallel` diagnostics when Pass 3 would otherwise miss the race.
fn compute_baseline_stmt_effects(
    stmt_id: StmtId,
    baseline_param_region: &BTreeMap<String, String>,
    in_params: &BTreeSet<String>,
    resolved_fn_effects: &BTreeMap<String, BTreeSet<ColumnEffect>>,
    ctx: &PolyCtx<'_>,
) -> BTreeSet<ColumnEffect> {
    let mut effects = BTreeSet::new();
    let mut calls = Vec::new();
    let mut local_regions = baseline_param_region.clone();
    let mut cursor_region = BTreeMap::new();
    let ectx = EffectCtx {
        module: ctx.module,
        comptime_branches: ctx.comptime_branches,
        regions: ctx.regions,
        in_params,
    };
    collect_stmt_effects(
        stmt_id,
        ectx,
        &mut local_regions,
        &mut cursor_region,
        &mut effects,
        &mut calls,
    );
    for edge in calls {
        if let Some(callee_effs) = resolved_fn_effects.get(&edge.callee) {
            for eff in callee_effs {
                let mapped = edge
                    .region_remap
                    .get(&eff.region)
                    .cloned()
                    .unwrap_or_else(|| eff.region.clone());
                expand_column_effect(
                    ctx.regions,
                    ctx.region_index,
                    mapped,
                    &eff.column,
                    eff.access,
                    &mut effects,
                );
            }
        }
    }
    effects
}

fn compute_poly_stmt_effects(
    stmt_id: StmtId,
    baseline_param_region: &BTreeMap<String, String>,
    poly_env: &BTreeMap<String, ReceiverInfo>,
    in_params: &BTreeSet<String>,
    impl_method_effects: &BTreeMap<String, BTreeSet<ColumnEffect>>,
    resolved_fn_effects: &BTreeMap<String, BTreeSet<ColumnEffect>>,
    ctx: &PolyCtx<'_>,
) -> BTreeSet<ColumnEffect> {
    let mut effects = compute_baseline_stmt_effects(
        stmt_id,
        baseline_param_region,
        in_params,
        resolved_fn_effects,
        ctx,
    );
    let mut scan = PolyScanState {
        ctx,
        impl_method_effects,
        env: poly_env.clone(),
        effects: BTreeSet::new(),
        calls: Vec::new(),
    };
    scan.scan_stmt(stmt_id);
    effects.extend(scan.effects);
    for edge in scan.calls {
        if let Some(callee_effs) = resolved_fn_effects.get(&edge.callee) {
            for eff in callee_effs {
                let mapped = edge
                    .region_remap
                    .get(&eff.region)
                    .cloned()
                    .unwrap_or_else(|| eff.region.clone());
                expand_column_effect(
                    ctx.regions,
                    ctx.region_index,
                    mapped,
                    &eff.column,
                    eff.access,
                    &mut effects,
                );
            }
        }
    }
    effects
}

fn find_first_conflict(
    a: &BTreeSet<ColumnEffect>,
    b: &BTreeSet<ColumnEffect>,
) -> Option<(ColumnEffect, ColumnEffect)> {
    for ea in a {
        for eb in b {
            if ea.conflicts_with(eb) {
                return Some((ea.clone(), eb.clone()));
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn check_poly_parallel_stmts(
    stmts: &[StmtId],
    baseline_param_region: &BTreeMap<String, String>,
    poly_env: &BTreeMap<String, ReceiverInfo>,
    in_params: &BTreeSet<String>,
    impl_method_effects: &BTreeMap<String, BTreeSet<ColumnEffect>>,
    resolved_fn_effects: &BTreeMap<String, BTreeSet<ColumnEffect>>,
    ctx: &PolyCtx<'_>,
    diags: &mut DiagnosticBag,
) {
    let arena = &ctx.module.arena;
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::Parallel(branches) => {
                let mut baseline_effs = Vec::with_capacity(branches.len());
                let mut poly_effs = Vec::with_capacity(branches.len());
                for &b in branches {
                    baseline_effs.push(compute_baseline_stmt_effects(
                        b,
                        baseline_param_region,
                        in_params,
                        resolved_fn_effects,
                        ctx,
                    ));
                    poly_effs.push(compute_poly_stmt_effects(
                        b,
                        baseline_param_region,
                        poly_env,
                        in_params,
                        impl_method_effects,
                        resolved_fn_effects,
                        ctx,
                    ));
                }
                for i in 0..branches.len() {
                    for j in (i + 1)..branches.len() {
                        if find_first_conflict(&baseline_effs[i], &baseline_effs[j]).is_some() {
                            // `lib.rs` Pass 3 will emit the concrete `DK-E501` diagnostic.
                            continue;
                        }
                        if let Some((e1, e2)) = find_first_conflict(&poly_effs[i], &poly_effs[j]) {
                            diags.error(
                                "DK-E501",
                                "concurrency",
                                format!(
                                    "data race in `parallel` block (polymorphic effect): branch {} ({:?} on `{}.{}`) conflicts with branch {} ({:?} on `{}.{}`)",
                                    i + 1,
                                    e1.access,
                                    e1.region,
                                    e1.column,
                                    j + 1,
                                    e2.access,
                                    e2.region,
                                    e2.column
                                ),
                                arena.stmt_span(branches[j]),
                            );
                        }
                    }
                }
                for &b in branches {
                    if let Stmt::Parallel(_) = arena.stmt(b) {
                        check_poly_parallel_stmts(
                            &[b],
                            baseline_param_region,
                            poly_env,
                            in_params,
                            impl_method_effects,
                            resolved_fn_effects,
                            ctx,
                            diags,
                        );
                    } else if let Stmt::If {
                        then_body,
                        else_body,
                        ..
                    } = arena.stmt(b)
                    {
                        let bodies = if arena.comptime_if_stmts.contains(&b) {
                            let selected = ctx.comptime_branches.get(&b).copied().unwrap_or(false);
                            if selected {
                                [Some(then_body.as_slice()), None]
                            } else {
                                [Some(else_body.as_slice()), None]
                            }
                        } else {
                            [Some(then_body.as_slice()), Some(else_body.as_slice())]
                        };
                        for body in bodies.into_iter().flatten() {
                            check_poly_parallel_stmts(
                                body,
                                baseline_param_region,
                                poly_env,
                                in_params,
                                impl_method_effects,
                                resolved_fn_effects,
                                ctx,
                                diags,
                            );
                        }
                    } else if let Stmt::With {
                        body, else_body, ..
                    } = arena.stmt(b)
                    {
                        check_poly_parallel_stmts(
                            body,
                            baseline_param_region,
                            poly_env,
                            in_params,
                            impl_method_effects,
                            resolved_fn_effects,
                            ctx,
                            diags,
                        );
                        check_poly_parallel_stmts(
                            else_body,
                            baseline_param_region,
                            poly_env,
                            in_params,
                            impl_method_effects,
                            resolved_fn_effects,
                            ctx,
                            diags,
                        );
                    }
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = ctx.comptime_branches.get(&sid).copied().unwrap_or(false);
                    check_poly_parallel_stmts(
                        if selected { then_body } else { else_body },
                        baseline_param_region,
                        poly_env,
                        in_params,
                        impl_method_effects,
                        resolved_fn_effects,
                        ctx,
                        diags,
                    );
                } else {
                    check_poly_parallel_stmts(
                        then_body,
                        baseline_param_region,
                        poly_env,
                        in_params,
                        impl_method_effects,
                        resolved_fn_effects,
                        ctx,
                        diags,
                    );
                    check_poly_parallel_stmts(
                        else_body,
                        baseline_param_region,
                        poly_env,
                        in_params,
                        impl_method_effects,
                        resolved_fn_effects,
                        ctx,
                        diags,
                    );
                }
            }
            Stmt::With {
                body, else_body, ..
            } => {
                check_poly_parallel_stmts(
                    body,
                    baseline_param_region,
                    poly_env,
                    in_params,
                    impl_method_effects,
                    resolved_fn_effects,
                    ctx,
                    diags,
                );
                check_poly_parallel_stmts(
                    else_body,
                    baseline_param_region,
                    poly_env,
                    in_params,
                    impl_method_effects,
                    resolved_fn_effects,
                    ctx,
                    diags,
                );
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    check_poly_parallel_stmts(
                        &arm.body,
                        baseline_param_region,
                        poly_env,
                        in_params,
                        impl_method_effects,
                        resolved_fn_effects,
                        ctx,
                        diags,
                    );
                }
            }
            Stmt::While { body, .. }
            | Stmt::For { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Defer { body }
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. } => {
                check_poly_parallel_stmts(
                    body,
                    baseline_param_region,
                    poly_env,
                    in_params,
                    impl_method_effects,
                    resolved_fn_effects,
                    ctx,
                    diags,
                );
            }
            Stmt::VarDecl { .. }
            | Stmt::Assign { .. }
            | Stmt::ExprStmt(_)
            | Stmt::GhostBlock(_)
            | Stmt::Break
            | Stmt::Continue
            | Stmt::Return(_) => {}
        }
    }
}

/// Checks every method call `recv.Method(args...)` in a function or `implement` method body
/// so read-only `in` regions cannot invoke interface/implement methods whose declared contract
/// contains `writes(...)` or `mutates_layout(...)` (`DK-E306`).
struct InReceiverChecker<'a> {
    ctx: &'a PolyCtx<'a>,
    env: BTreeMap<String, ReceiverInfo>,
    in_vars: BTreeSet<String>,
    diags: &'a mut DiagnosticBag,
}

impl<'a> InReceiverChecker<'a> {
    fn check_stmts(&mut self, stmts: &[StmtId]) {
        for &sid in stmts {
            self.check_stmt(sid);
        }
    }

    fn check_stmt(&mut self, sid: StmtId) {
        let arena = &self.ctx.module.arena;
        if arena.ghost_stmts.contains(&sid) {
            return;
        }
        match arena.stmt(sid) {
            Stmt::Parallel(branches) => {
                for &b in branches {
                    self.check_stmt(b);
                }
            }
            Stmt::Foreach {
                region_expr, body, ..
            } => {
                self.check_expr(*region_expr);
                let saved_env = self.env.clone();
                let saved_in = self.in_vars.clone();
                self.check_stmts(body);
                self.env = saved_env;
                self.in_vars = saved_in;
            }
            Stmt::Assign { target, value, .. } => {
                self.check_expr(*target);
                self.check_expr(*value);
            }
            Stmt::VarDecl { name, init, .. } => {
                self.check_expr(*init);
                let vname = arena.text.resolve(*name).to_string();
                let init_unwrapped = unwrap_expr(arena, *init);
                let init_is_in = match arena.expr(init_unwrapped) {
                    Expr::Ident(sym) => self.in_vars.contains(arena.text.resolve(*sym)),
                    _ => false,
                };
                if init_is_in {
                    self.in_vars.insert(vname.clone());
                } else {
                    self.in_vars.remove(&vname);
                }
                if let Some(pl_name) = extract_region_init_name(*init, arena) {
                    let resolved = resolve_region_alias_name(pl_name, self.ctx.module);
                    if self.ctx.region_index.contains_key(&resolved) {
                        self.env.insert(
                            vname,
                            ReceiverInfo {
                                effect_region: resolved,
                                interfaces: Vec::new(),
                                schema: None,
                                is_type_param: false,
                            },
                        );
                    }
                } else if let Some(src) = resolve_expr_receiver(*init, &self.env, self.ctx) {
                    self.env.insert(vname, src);
                } else {
                    self.env.remove(&vname);
                }
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                self.check_expr(*e);
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = self
                        .ctx
                        .comptime_branches
                        .get(&sid)
                        .copied()
                        .unwrap_or(false);
                    let saved_env = self.env.clone();
                    let saved_in = self.in_vars.clone();
                    if selected {
                        self.check_stmts(then_body);
                    } else {
                        self.check_stmts(else_body);
                    }
                    self.env = saved_env;
                    self.in_vars = saved_in;
                    return;
                }
                self.check_expr(*cond);
                let saved_env = self.env.clone();
                let saved_in = self.in_vars.clone();
                self.check_stmts(then_body);
                self.env = saved_env.clone();
                self.in_vars = saved_in.clone();
                self.check_stmts(else_body);
                self.env = saved_env;
                self.in_vars = saved_in;
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                self.check_expr(*init);
                let saved_env = self.env.clone();
                let saved_in = self.in_vars.clone();
                self.check_stmts(body);
                self.env = saved_env.clone();
                self.in_vars = saved_in.clone();
                self.check_stmts(else_body);
                self.env = saved_env;
                self.in_vars = saved_in;
            }
            Stmt::Switch { scrutinee, arms } => {
                self.check_expr(*scrutinee);
                let saved_env = self.env.clone();
                let saved_in = self.in_vars.clone();
                for arm in arms {
                    if let SwitchPattern::Expr(pat) = arm.pattern {
                        self.check_expr(pat);
                    }
                    self.check_stmts(&arm.body);
                    self.env = saved_env.clone();
                    self.in_vars = saved_in.clone();
                }
            }
            Stmt::While { cond, body } => {
                self.check_expr(*cond);
                let saved_env = self.env.clone();
                let saved_in = self.in_vars.clone();
                self.check_stmts(body);
                self.env = saved_env;
                self.in_vars = saved_in;
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let saved_env = self.env.clone();
                let saved_in = self.in_vars.clone();
                if let Some(i) = init {
                    self.check_stmt(*i);
                }
                if let Some(c) = cond {
                    self.check_expr(*c);
                }
                if let Some(st) = step {
                    self.check_stmt(*st);
                }
                self.check_stmts(body);
                self.env = saved_env;
                self.in_vars = saved_in;
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                self.check_expr(*start);
                self.check_expr(*end);
                let saved_env = self.env.clone();
                let saved_in = self.in_vars.clone();
                self.check_stmts(body);
                self.env = saved_env;
                self.in_vars = saved_in;
            }
            Stmt::Defer { body } => {
                let saved_env = self.env.clone();
                let saved_in = self.in_vars.clone();
                self.check_stmts(body);
                self.env = saved_env;
                self.in_vars = saved_in;
            }
            Stmt::Snapshot { region_expr, body } => {
                self.check_expr(*region_expr);
                let saved_env = self.env.clone();
                let saved_in = self.in_vars.clone();
                self.check_stmts(body);
                self.env = saved_env;
                self.in_vars = saved_in;
            }
            Stmt::GhostBlock(_) => {}
        }
    }

    fn is_in_var_expr(&self, expr: ExprId) -> Option<String> {
        let cur = unwrap_expr(&self.ctx.module.arena, expr);
        if let Expr::Ident(sym) = self.ctx.module.arena.expr(cur) {
            let name = self.ctx.module.arena.text.resolve(*sym);
            if self.in_vars.contains(name) {
                return Some(name.to_string());
            }
        }
        None
    }

    fn check_method_call_contract(
        &mut self,
        base: ExprId,
        method_name: &str,
        args: &[ExprId],
        call_span: Span,
    ) {
        let Some(recv) = resolve_expr_receiver(base, &self.env, self.ctx) else {
            return;
        };
        if !receiver_declares_interface_method(&recv, method_name, self.ctx)
            && is_builtin_region_method(method_name)
        {
            return;
        }

        struct MethodContract {
            label: String,
            declared: BTreeSet<DeclaredEffect>,
            params: Vec<ParamDecl>,
            raw_clauses: Vec<EffectClause>,
        }
        let mut contracts: Vec<MethodContract> = Vec::new();
        if recv.is_type_param {
            for iface_name in &recv.interfaces {
                if let Some(sig) = find_interface_method(self.ctx, iface_name, method_name) {
                    if !sig.effects.is_empty() {
                        let decl = parse_interface_method_effects_at_call(
                            sig,
                            &recv.effect_region,
                            args,
                            &self.env,
                            self.ctx,
                        );
                        contracts.push(MethodContract {
                            label: format!("{}.{}", iface_name, method_name),
                            declared: decl,
                            params: sig.params.clone(),
                            raw_clauses: sig.effects.clone(),
                        });
                    }
                }
            }
        } else {
            for imp in &self.ctx.module.implements {
                let target_ty = resolve_region_alias_name(&imp.target_ty, self.ctx.module);
                if target_ty != recv.effect_region {
                    continue;
                }
                let Some(imp_meth) = imp.methods.iter().find(|m| m.name == method_name) else {
                    continue;
                };
                if let Some(sig) = find_interface_method(self.ctx, &imp.interface_name, method_name)
                {
                    if !sig.effects.is_empty() {
                        let decl = parse_interface_method_effects_at_call(
                            sig, &target_ty, args, &self.env, self.ctx,
                        );
                        contracts.push(MethodContract {
                            label: format!("{}.{}", imp.interface_name, method_name),
                            declared: decl,
                            params: sig.params.clone(),
                            raw_clauses: sig.effects.clone(),
                        });
                    }
                }
                if !imp_meth.effects.is_empty() {
                    let scope = build_effect_scope(
                        &imp_meth.params,
                        &imp_meth.type_params,
                        &imp_meth.where_preds,
                        Some(target_ty.clone()),
                        self.ctx,
                    );
                    let decl = parse_effect_clauses(&imp_meth.effects, &scope, self.ctx);
                    contracts.push(MethodContract {
                        label: format!("{}.{}", target_ty, method_name),
                        declared: decl,
                        params: imp_meth.params.clone(),
                        raw_clauses: imp_meth.effects.clone(),
                    });
                }
            }
        }

        if let Some(recv_var) = self.is_in_var_expr(base) {
            for c in &contracts {
                if clauses_mutate_self(
                    &c.raw_clauses,
                    &c.params,
                    &recv.effect_region,
                    self.ctx.module,
                ) {
                    self.diags.error_with_repair(
                        "DK-E306",
                        "type",
                        format!(
                            "cannot call mutating interface method `{}` on read-only `in` region `{recv_var}`",
                            c.label
                        ),
                        call_span,
                        format!(
                            "`{}` declares `writes(...)` or `mutates_layout(...)` on its receiver",
                            c.label
                        ),
                        format!("remove `in` from `{recv_var}`, or use a read-only interface method"),
                    );
                    break;
                }
            }
        }

        // Also check `in` region arguments passed to parameters that the interface method writes.
        for (idx, &arg_id) in args.iter().enumerate() {
            let Some(arg_var) = self.is_in_var_expr(arg_id) else {
                continue;
            };
            let Some(arg_recv) = resolve_expr_receiver(arg_id, &self.env, self.ctx) else {
                continue;
            };
            for c in &contracts {
                let Some(param) = c.params.get(idx) else {
                    continue;
                };
                let directly_mutates_param = c.raw_clauses.iter().any(|cl| {
                    matches!(cl.kind, EffectKind::Writes | EffectKind::MutatesLayout)
                        && cl.targets.iter().any(|raw| {
                            let t = raw.trim();
                            t.split_once('.').map_or(t, |(p, _)| p) == param.name
                        })
                });
                let mutates_non_in_param = !matches!(param.mode, ParamMode::In)
                    && declared_mutates_region(&c.declared, &arg_recv.effect_region);
                if directly_mutates_param || mutates_non_in_param {
                    let arg_span = self.ctx.module.arena.expr_span(arg_id);
                    self.diags.error_with_repair(
                        "DK-E306",
                        "type",
                        format!(
                            "cannot pass read-only `in` region `{arg_var}` to mutating interface method `{}`",
                            c.label
                        ),
                        arg_span,
                        format!(
                            "`{}` declares `writes(...)` or `mutates_layout(...)` on `{}`",
                            c.label, arg_recv.effect_region
                        ),
                        format!("remove `in` from `{arg_var}`"),
                    );
                    break;
                }
            }
        }
    }

    fn check_expr(&mut self, eid: ExprId) {
        let arena = &self.ctx.module.arena;
        match arena.expr(eid) {
            Expr::Call { callee, args } => {
                let cu = unwrap_expr(arena, *callee);
                if let Expr::Field { base, field } = arena.expr(cu) {
                    let method_name = arena.text.resolve(*field).to_string();
                    let call_span = arena.expr_span(eid);
                    self.check_method_call_contract(*base, &method_name, args, call_span);
                }
                self.check_expr(*callee);
                for &arg in args {
                    self.check_expr(arg);
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::NumericConversion { receiver: base, .. } => {
                self.check_expr(*base);
            }
            Expr::BitIndex { base, bit } => {
                self.check_expr(*base);
                self.check_expr(*bit);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.check_expr(*base);
                self.check_expr(*hi);
                self.check_expr(*lo);
            }
            Expr::Grouped(e)
            | Expr::Unary { rhs: e, .. }
            | Expr::Try(e)
            | Expr::Ref(e)
            | Expr::Move(e)
            | Expr::IsPattern { scrutinee: e, .. }
            | Expr::OkVal(Some(e))
            | Expr::ErrVal(e) => {
                self.check_expr(*e);
            }
            Expr::Binary { lhs, rhs, .. } => {
                self.check_expr(*lhs);
                self.check_expr(*rhs);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, val) in fields {
                    self.check_expr(val);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.check_expr(*scrutinee);
                for arm in arms {
                    if let SwitchPattern::Expr(pat) = arm.pattern {
                        self.check_expr(pat);
                    }
                    self.check_expr(arm.value);
                }
            }
            Expr::Query { source, stages } => {
                self.check_expr(*source);
                for st in stages {
                    if let Some(rhs) = st.rhs_region {
                        self.check_expr(rhs);
                    }
                    self.check_expr(st.lambda_body);
                }
            }
            Expr::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        self.check_expr(*e);
                    }
                }
            }
            Expr::Lambda { params, body } => {
                let saved_env = self.env.clone();
                let saved_in = self.in_vars.clone();
                for p in params {
                    let pname = arena.text.resolve(p.name).to_string();
                    self.in_vars.remove(&pname);
                    if let Some(ty) = &p.ty {
                        let unwrapped = unwrap_alias_type_ref(ty, self.ctx.type_aliases).name;
                        let resolved = resolve_region_alias_name(&unwrapped, self.ctx.module);
                        if self.ctx.region_index.contains_key(&resolved) {
                            self.env.insert(
                                pname,
                                ReceiverInfo {
                                    effect_region: resolved,
                                    interfaces: Vec::new(),
                                    schema: None,
                                    is_type_param: false,
                                },
                            );
                        } else {
                            self.env.remove(&pname);
                        }
                    } else {
                        self.env.remove(&pname);
                    }
                }
                match body {
                    LambdaBody::Expr(e) => self.check_expr(*e),
                    LambdaBody::Block(stmts) => self.check_stmts(stmts),
                }
                self.env = saved_env;
                self.in_vars = saved_in;
            }
            Expr::IntLit(_)
            | Expr::FloatLit(_)
            | Expr::StrLit(_)
            | Expr::CharLit(_, _)
            | Expr::BoolLit(_)
            | Expr::NoneLit
            | Expr::Ident(_)
            | Expr::GenericInst { .. }
            | Expr::OutVar(_)
            | Expr::OkVal(None) => {}
        }
    }
}

/// Checks whether an `EffectClause` slice on a method declares `writes(...)`
/// or `mutates_layout(...)` targeting `self` (the receiver) rather than another parameter.
fn clauses_mutate_self(
    clauses: &[EffectClause],
    params: &[ParamDecl],
    target_region: &str,
    module: &Module,
) -> bool {
    let param_names: BTreeSet<&str> = params.iter().map(|p| p.name.as_str()).collect();
    for clause in clauses {
        if !matches!(clause.kind, EffectKind::Writes | EffectKind::MutatesLayout) {
            continue;
        }
        for raw in &clause.targets {
            let t = raw.trim();
            if t.is_empty() {
                continue;
            }
            if clause.kind == EffectKind::MutatesLayout {
                let pfx = t.split_once('.').map_or(t, |(p, _)| p);
                if pfx == "self"
                    || (!param_names.contains(pfx)
                        && (pfx == target_region
                            || resolve_region_alias_name(pfx, module) == target_region))
                {
                    return true;
                }
                continue;
            }
            if let Some((pfx, _)) = t.split_once('.') {
                if pfx == "self"
                    || (!param_names.contains(pfx)
                        && (pfx == target_region
                            || resolve_region_alias_name(pfx, module) == target_region))
                {
                    return true;
                }
            } else if t == "self" || !param_names.contains(t) {
                // Unqualified column name (e.g. `writes(Vel)`) targets `self`.
                return true;
            }
        }
    }
    false
}

/// Checks whether an `InterfaceMethodSig` declares `writes(...)` or `mutates_layout(...)`
/// on `self` (receiver) — used by `check_polymorphic_call_effects`.
fn interface_sig_mutates_self(
    sig: &InterfaceMethodSig,
    target_region: &str,
    module: &Module,
) -> bool {
    clauses_mutate_self(&sig.effects, &sig.params, target_region, module)
}

/// Collects method names invoked directly on `param_name` inside `stmts`.
fn collect_methods_called_on_var(
    stmts: &[StmtId],
    var_name: &str,
    arena: &AstArena,
    out: &mut BTreeSet<String>,
) {
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::Parallel(branches) => {
                collect_methods_called_on_var(branches, var_name, arena, out);
            }
            Stmt::Foreach {
                region_expr, body, ..
            } => {
                collect_methods_in_expr(*region_expr, var_name, arena, out);
                collect_methods_called_on_var(body, var_name, arena, out);
            }
            Stmt::Assign { target, value, .. } => {
                collect_methods_in_expr(*target, var_name, arena, out);
                collect_methods_in_expr(*value, var_name, arena, out);
            }
            Stmt::VarDecl { init, .. } => {
                collect_methods_in_expr(*init, var_name, arena, out);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                collect_methods_in_expr(*e, var_name, arena, out);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_methods_in_expr(*cond, var_name, arena, out);
                collect_methods_called_on_var(then_body, var_name, arena, out);
                collect_methods_called_on_var(else_body, var_name, arena, out);
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                collect_methods_in_expr(*init, var_name, arena, out);
                collect_methods_called_on_var(body, var_name, arena, out);
                collect_methods_called_on_var(else_body, var_name, arena, out);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_methods_in_expr(*scrutinee, var_name, arena, out);
                for arm in arms {
                    if let SwitchPattern::Expr(pat) = arm.pattern {
                        collect_methods_in_expr(pat, var_name, arena, out);
                    }
                    collect_methods_called_on_var(&arm.body, var_name, arena, out);
                }
            }
            Stmt::While { cond, body } => {
                collect_methods_in_expr(*cond, var_name, arena, out);
                collect_methods_called_on_var(body, var_name, arena, out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    collect_methods_called_on_var(&[*i], var_name, arena, out);
                }
                if let Some(c) = cond {
                    collect_methods_in_expr(*c, var_name, arena, out);
                }
                if let Some(st) = step {
                    collect_methods_called_on_var(&[*st], var_name, arena, out);
                }
                collect_methods_called_on_var(body, var_name, arena, out);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                collect_methods_in_expr(*start, var_name, arena, out);
                collect_methods_in_expr(*end, var_name, arena, out);
                collect_methods_called_on_var(body, var_name, arena, out);
            }
            Stmt::Defer { body } => {
                collect_methods_called_on_var(body, var_name, arena, out);
            }
            Stmt::Snapshot { region_expr, body } => {
                collect_methods_in_expr(*region_expr, var_name, arena, out);
                collect_methods_called_on_var(body, var_name, arena, out);
            }
            Stmt::GhostBlock(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn collect_methods_in_expr(
    eid: ExprId,
    var_name: &str,
    arena: &AstArena,
    out: &mut BTreeSet<String>,
) {
    match arena.expr(eid) {
        Expr::Call { callee, args } => {
            let cu = unwrap_expr(arena, *callee);
            if let Expr::Field { base, field } = arena.expr(cu) {
                let bu = unwrap_expr(arena, *base);
                if let Expr::Ident(sym) = arena.expr(bu) {
                    if arena.text.resolve(*sym) == var_name {
                        let m = arena.text.resolve(*field);
                        out.insert(m.to_string());
                    }
                }
            }
            collect_methods_in_expr(*callee, var_name, arena, out);
            for &a in args {
                collect_methods_in_expr(a, var_name, arena, out);
            }
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. } => {
            collect_methods_in_expr(*base, var_name, arena, out);
        }
        Expr::BitIndex { base, bit } => {
            collect_methods_in_expr(*base, var_name, arena, out);
            collect_methods_in_expr(*bit, var_name, arena, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_methods_in_expr(*base, var_name, arena, out);
            collect_methods_in_expr(*hi, var_name, arena, out);
            collect_methods_in_expr(*lo, var_name, arena, out);
        }
        Expr::Grouped(e)
        | Expr::Unary { rhs: e, .. }
        | Expr::Try(e)
        | Expr::Ref(e)
        | Expr::Move(e)
        | Expr::IsPattern { scrutinee: e, .. }
        | Expr::OkVal(Some(e))
        | Expr::ErrVal(e) => {
            collect_methods_in_expr(*e, var_name, arena, out);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_methods_in_expr(*lhs, var_name, arena, out);
            collect_methods_in_expr(*rhs, var_name, arena, out);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, val) in fields {
                collect_methods_in_expr(val, var_name, arena, out);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_methods_in_expr(*scrutinee, var_name, arena, out);
            for arm in arms {
                if let SwitchPattern::Expr(pat) = arm.pattern {
                    collect_methods_in_expr(pat, var_name, arena, out);
                }
                collect_methods_in_expr(arm.value, var_name, arena, out);
            }
        }
        Expr::Query { source, stages } => {
            collect_methods_in_expr(*source, var_name, arena, out);
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    collect_methods_in_expr(rhs, var_name, arena, out);
                }
                collect_methods_in_expr(st.lambda_body, var_name, arena, out);
            }
        }
        Expr::InterpStr(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    collect_methods_in_expr(*e, var_name, arena, out);
                }
            }
        }
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(e) => collect_methods_in_expr(*e, var_name, arena, out),
            LambdaBody::Block(stmts) => collect_methods_called_on_var(stmts, var_name, arena, out),
        },
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::Ident(_)
        | Expr::GenericInst { .. }
        | Expr::OutVar(_)
        | Expr::OkVal(None) => {}
    }
}

fn fn_declared_effects_mutate_param(
    checker: &Checker<'_>,
    callee: &FnDecl,
    param_idx: usize,
    arg_region: &str,
) -> bool {
    let Some(param) = callee.params.get(param_idx) else {
        return false;
    };
    let mut matching_prefixes: BTreeSet<String> = BTreeSet::new();
    matching_prefixes.insert(param.name.clone());
    matching_prefixes.insert(param.ty.name.clone());
    matching_prefixes.insert(arg_region.to_string());
    if let Some(resolved) = resolve_region_name_in_checker(checker, &param.ty.name) {
        matching_prefixes.insert(resolved);
    }
    for wp in &callee.where_preds {
        if wp.param == param.ty.name {
            matching_prefixes.insert(wp.param.clone());
            if wp.is_has {
                matching_prefixes.insert(wp.target.clone());
            }
        } else if !wp.is_has
            && checker.module.implements.iter().any(|imp| {
                imp.interface_name == wp.target
                    && resolve_region_alias_name(&imp.target_ty, checker.module) == arg_region
            })
        {
            matching_prefixes.insert(wp.param.clone());
        }
    }

    for clause in &callee.effects {
        if !matches!(clause.kind, EffectKind::Writes | EffectKind::MutatesLayout) {
            continue;
        }
        for raw in &clause.targets {
            let t = raw.trim();
            if t.is_empty() {
                continue;
            }
            let pfx = t.split_once('.').map_or(t, |(p, _)| p);
            if matching_prefixes.contains(pfx) {
                return true;
            }
            if let Some(resolved) = resolve_region_name_in_checker(checker, pfx) {
                if matching_prefixes.contains(&resolved) {
                    return true;
                }
            }
        }
    }
    false
}

/// Validates call-site polymorphic & declared effect contracts during `check.rs`.
/// Rejects passing a read-only `in` region argument to a function whose declared
/// effect contract (`writes(...)` / `mutates_layout(...)`) or invoked interface method
/// contract mutates that parameter (`DK-E306`).
pub(crate) fn check_polymorphic_call_effects(
    checker: &mut Checker<'_>,
    ctx: &FnCtx<'_>,
    fn_name: &str,
    args: &[(ExprId, Ty)],
    span: Span,
) {
    let Some(callee) = checker
        .module
        .functions
        .iter()
        .find(|f| f.name == fn_name)
        .cloned()
    else {
        return;
    };

    for (idx, &(arg_expr, ref arg_ty)) in args.iter().enumerate() {
        let Ty::Region(arg_region) = arg_ty else {
            continue;
        };
        if !is_readonly_region_expr(checker, ctx, arg_expr) {
            continue;
        }
        let Some(param) = callee.params.get(idx) else {
            continue;
        };
        let arg_span = checker.module.arena.expr_span(arg_expr);
        let arg_label = match checker
            .module
            .arena
            .expr(unwrap_expr(&checker.module.arena, arg_expr))
        {
            Expr::Ident(sym) => checker.module.arena.text.resolve(*sym).to_string(),
            _ => arg_region.clone(),
        };

        if fn_declared_effects_mutate_param(checker, &callee, idx, arg_region) {
            checker.err_fix(
                "DK-E306",
                format!(
                    "cannot pass read-only `in` region `{arg_label}` to `{fn_name}` whose declared effects mutate `{}`",
                    param.name
                ),
                arg_span,
                format!(
                    "`{fn_name}` declares `writes(...)` or `mutates_layout(...)` on parameter `{}`",
                    param.name
                ),
                format!("remove `in` from `{arg_label}`"),
            );
            continue;
        }

        // If the callee parameter is already `in`, any mutating interface call inside `callee`
        // is reported on the method call itself inside `callee` rather than duplicating here.
        if matches!(param.mode, ParamMode::In) {
            continue;
        }

        if let FnBody::Block(stmts) = &callee.body {
            let mut called_methods = BTreeSet::new();
            collect_methods_called_on_var(
                stmts,
                &param.name,
                &checker.module.arena,
                &mut called_methods,
            );
            if called_methods.is_empty() {
                continue;
            }
            let mut mutating_iface_method: Option<String> = None;
            for method_name in &called_methods {
                // Check interfaces referenced by `where T : Interface` on `callee`.
                for wp in &callee.where_preds {
                    if wp.is_has {
                        continue;
                    }
                    if let Some(iface) = checker
                        .module
                        .interfaces
                        .iter()
                        .find(|i| i.name == wp.target)
                    {
                        if let Some(sig) = iface.methods.iter().find(|m| m.name == *method_name) {
                            if interface_sig_mutates_self(sig, arg_region, checker.module) {
                                mutating_iface_method =
                                    Some(format!("{}.{}", iface.name, sig.name));
                                break;
                            }
                        }
                    }
                }
                if mutating_iface_method.is_some() {
                    break;
                }
                // Check concrete `implement Interface for arg_region` contracts.
                for imp in &checker.module.implements {
                    let target_ty = resolve_region_alias_name(&imp.target_ty, checker.module);
                    if target_ty != *arg_region {
                        continue;
                    }
                    if !imp.methods.iter().any(|m| m.name == *method_name) {
                        continue;
                    }
                    if let Some(iface) = checker
                        .module
                        .interfaces
                        .iter()
                        .find(|i| i.name == imp.interface_name)
                    {
                        if let Some(sig) = iface.methods.iter().find(|m| m.name == *method_name) {
                            if interface_sig_mutates_self(sig, arg_region, checker.module) {
                                mutating_iface_method =
                                    Some(format!("{}.{}", iface.name, sig.name));
                                break;
                            }
                        }
                    }
                }
                if mutating_iface_method.is_some() {
                    break;
                }
            }
            if let Some(iface_method) = mutating_iface_method {
                let err_span = if arg_span.start == arg_span.end {
                    span
                } else {
                    arg_span
                };
                checker.err_fix(
                    "DK-E306",
                    format!(
                        "cannot pass read-only `in` region `{arg_label}` to `{fn_name}` which invokes mutating interface method `{iface_method}`"
                    ),
                    err_span,
                    format!(
                        "`{iface_method}` declares `writes(...)` or `mutates_layout(...)` on its receiver"
                    ),
                    format!("remove `in` from `{arg_label}`, or call a read-only interface method"),
                );
            }
        }
    }
}

/// Validates declared `effects` clauses on functions, `implement` methods, and `interface`
/// method signatures; propagates polymorphic `where T : Interface` and `where P : has Schema`
/// effects to fixed point across the call graph; enforces `in` receiver immutability against
/// mutating interface contracts (`DK-E306`); and flags polymorphic `parallel` races (`DK-E501`).
#[allow(clippy::too_many_arguments)]
pub fn validate_declared_and_poly_effects(
    module: &Module,
    regions: &[DirRegion],
    region_index: &BTreeMap<String, usize>,
    interface_index: &BTreeMap<String, usize>,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    expr_types: &BTreeMap<ExprId, TypeRef>,
    functions: &mut [DirFn],
    impl_method_effects: &mut BTreeMap<String, BTreeSet<ColumnEffect>>,
    resolved_fn_effects: &mut BTreeMap<String, BTreeSet<ColumnEffect>>,
    diags: &mut DiagnosticBag,
) {
    let ctx = PolyCtx {
        module,
        regions,
        region_index,
        interface_index,
        type_aliases,
        comptime_branches,
        expr_types,
    };

    // Phase 1: Seed `todo;` functions and `implement` methods from declared effect contracts
    // (or fail-closed conservative `Write("*")` for unimplemented `implement` methods with no contract).
    for dfn in functions.iter_mut() {
        let func = &module.functions[dfn.ast_index];
        if func.is_ghost {
            continue;
        }
        if matches!(func.body, FnBody::Todo) && !func.effects.is_empty() {
            let scope = build_effect_scope(
                &func.params,
                &func.type_params,
                &func.where_preds,
                None,
                &ctx,
            );
            let declared = parse_effect_clauses(&func.effects, &scope, &ctx);
            let effs = declared_to_column_effects(&declared, regions, region_index);
            dfn.inferred_effects = effs.clone();
            resolved_fn_effects.insert(dfn.name.clone(), effs);
        }
    }

    for imp in &module.implements {
        let target_ty = resolve_region_alias_name(&imp.target_ty, module);
        for method in &imp.methods {
            if !matches!(method.body, FnBody::Todo) {
                continue;
            }
            let key = format!("{}.{}", target_ty, method.name);
            let mut seeded = BTreeSet::new();
            if let Some(sig) = find_interface_method(&ctx, &imp.interface_name, &method.name) {
                if !sig.effects.is_empty() {
                    let scope =
                        build_effect_scope(&sig.params, &[], &[], Some(target_ty.clone()), &ctx);
                    let decl = parse_effect_clauses(&sig.effects, &scope, &ctx);
                    seeded.extend(declared_to_column_effects(&decl, regions, region_index));
                }
            }
            if seeded.is_empty() && !method.effects.is_empty() {
                let scope = build_effect_scope(
                    &method.params,
                    &method.type_params,
                    &method.where_preds,
                    Some(target_ty.clone()),
                    &ctx,
                );
                let decl = parse_effect_clauses(&method.effects, &scope, &ctx);
                seeded.extend(declared_to_column_effects(&decl, regions, region_index));
            }
            if seeded.is_empty() && region_index.contains_key(&target_ty) {
                seeded.insert(ColumnEffect {
                    region: target_ty.clone(),
                    column: "*".to_string(),
                    access: ColumnAccess::Read,
                });
                seeded.insert(ColumnEffect {
                    region: target_ty.clone(),
                    column: "*".to_string(),
                    access: ColumnAccess::Write,
                });
            }
            if !seeded.is_empty() {
                impl_method_effects
                    .entry(key.clone())
                    .or_default()
                    .extend(seeded.clone());
                resolved_fn_effects.entry(key).or_default().extend(seeded);
            }
        }
    }

    // Phase 2: Scan functions and `implement` methods for polymorphic `where T : Interface` /
    // `where P : has Schema` method calls, and propagate effects to fixed point across call graph.
    let mut all_call_edges: Vec<(String, Vec<CallEdge>)> = Vec::new();
    let mut fn_poly_envs: Vec<BTreeMap<String, ReceiverInfo>> = Vec::with_capacity(functions.len());

    for dfn in functions.iter_mut() {
        let func = &module.functions[dfn.ast_index];
        let env = build_receiver_env(&func.params, &func.where_preds, None, &ctx);
        fn_poly_envs.push(env.clone());
        if func.is_ghost {
            continue;
        }
        if let FnBody::Block(stmts) = &func.body {
            let mut scan = PolyScanState {
                ctx: &ctx,
                impl_method_effects,
                env,
                effects: BTreeSet::new(),
                calls: Vec::new(),
            };
            scan.scan_stmts(stmts);
            let PolyScanState { effects, calls, .. } = scan;
            if !effects.is_empty() {
                dfn.inferred_effects.extend(effects.clone());
                resolved_fn_effects
                    .entry(dfn.name.clone())
                    .or_default()
                    .extend(effects);
            }
            if !calls.is_empty() {
                all_call_edges.push((dfn.name.clone(), calls));
            }
        }
    }

    let mut impl_poly_envs: Vec<BTreeMap<String, ReceiverInfo>> = Vec::new();
    for imp in &module.implements {
        let target_ty = resolve_region_alias_name(&imp.target_ty, module);
        for method in &imp.methods {
            let key = format!("{}.{}", target_ty, method.name);
            let env = build_receiver_env(
                &method.params,
                &method.where_preds,
                Some(target_ty.clone()),
                &ctx,
            );
            impl_poly_envs.push(env.clone());
            if let FnBody::Block(stmts) = &method.body {
                let mut scan = PolyScanState {
                    ctx: &ctx,
                    impl_method_effects,
                    env,
                    effects: BTreeSet::new(),
                    calls: Vec::new(),
                };
                scan.scan_stmts(stmts);
                let PolyScanState { effects, calls, .. } = scan;
                if !effects.is_empty() {
                    impl_method_effects
                        .entry(key.clone())
                        .or_default()
                        .extend(effects.clone());
                    resolved_fn_effects
                        .entry(key.clone())
                        .or_default()
                        .extend(effects);
                }
                if !calls.is_empty() {
                    all_call_edges.push((key, calls));
                }
            }
        }
    }

    // Transitive fixed-point propagation over polymorphic and concrete call edges.
    loop {
        let mut changed = false;
        for (caller_key, edges) in &all_call_edges {
            let mut additions = Vec::new();
            for edge in edges {
                if let Some(callee_effs) = resolved_fn_effects.get(&edge.callee) {
                    let caller_effs = resolved_fn_effects.get(caller_key);
                    for eff in callee_effs {
                        let mapped_region = edge
                            .region_remap
                            .get(&eff.region)
                            .cloned()
                            .unwrap_or_else(|| eff.region.clone());
                        let mut expanded = BTreeSet::new();
                        expand_column_effect(
                            regions,
                            region_index,
                            mapped_region,
                            &eff.column,
                            eff.access,
                            &mut expanded,
                        );
                        for prop in expanded {
                            if caller_effs.is_none_or(|cur| !cur.contains(&prop)) {
                                additions.push(prop);
                            }
                        }
                    }
                }
            }
            if !additions.is_empty() {
                changed = true;
                let entry = resolved_fn_effects.entry(caller_key.clone()).or_default();
                for eff in additions {
                    entry.insert(eff);
                }
            }
        }
        if !changed {
            break;
        }
    }

    // Sync propagated effects back into `DirFn.inferred_effects` and `impl_method_effects`.
    for dfn in functions.iter_mut() {
        if let Some(resolved) = resolved_fn_effects.get(&dfn.name) {
            dfn.inferred_effects = resolved.clone();
        }
    }
    for (k, effs) in impl_method_effects.iter_mut() {
        if let Some(resolved) = resolved_fn_effects.get(k) {
            *effs = resolved.clone();
        }
    }

    // Phase 3: Verify declared `effects` contracts on free functions, `implement` methods,
    // and `interface` method signatures (`InterfaceMethodSig.effects`) (`DK-E504`).
    for dfn in functions.iter() {
        let func = &module.functions[dfn.ast_index];
        if func.is_ghost || func.effects.is_empty() || !matches!(func.body, FnBody::Block(_)) {
            continue;
        }
        let scope = build_effect_scope(
            &func.params,
            &func.type_params,
            &func.where_preds,
            None,
            &ctx,
        );
        let declared = parse_effect_clauses(&func.effects, &scope, &ctx);
        let monitored = scope_monitored_regions(&scope, &declared);
        let expanded = expand_declared_for_coverage(&declared, regions, region_index);
        let ceiling_str = format_effect_clauses_summary(&func.effects);
        for eff in &dfn.inferred_effects {
            if eff.column.starts_with("@fuse:") || !monitored.contains(&eff.region) {
                continue;
            }
            if !effect_covered_by_declared(eff, &expanded) {
                diags.error_with_repair(
                    "DK-E504",
                    "effects",
                    format!(
                        "effect contract violation in function `{}`: inferred {} on `{}.{}` exceeds declared `{}`",
                        func.name,
                        access_label(eff.access),
                        eff.region,
                        eff.column,
                        ceiling_str
                    ),
                    func.span,
                    format!(
                        "function `{}` performs {} on `{}.{}`, which is not permitted by its declared `{}` ceiling",
                        func.name,
                        access_label(eff.access),
                        eff.region,
                        eff.column,
                        ceiling_str
                    ),
                    format!(
                        "add `{}.{}` to the function's declared effect clauses, or remove the undeclared access",
                        eff.region, eff.column
                    ),
                );
            }
        }
    }

    for imp in &module.implements {
        let target_ty = resolve_region_alias_name(&imp.target_ty, module);
        for method in &imp.methods {
            let key = format!("{}.{}", target_ty, method.name);
            let inferred = impl_method_effects.get(&key);

            // 3a. Verify `implement` method's own declared `effects`, if present.
            let mut impl_declared_opt: Option<BTreeSet<DeclaredEffect>> = None;
            if !method.effects.is_empty() {
                let scope = build_effect_scope(
                    &method.params,
                    &method.type_params,
                    &method.where_preds,
                    Some(target_ty.clone()),
                    &ctx,
                );
                let declared = parse_effect_clauses(&method.effects, &scope, &ctx);
                let monitored = scope_monitored_regions(&scope, &declared);
                let ceiling_str = format_effect_clauses_summary(&method.effects);
                if matches!(method.body, FnBody::Block(_)) {
                    let expanded = expand_declared_for_coverage(&declared, regions, region_index);
                    if let Some(inf_set) = inferred {
                        for eff in inf_set {
                            if eff.column.starts_with("@fuse:") || !monitored.contains(&eff.region)
                            {
                                continue;
                            }
                            if !effect_covered_by_declared(eff, &expanded) {
                                diags.error_with_repair(
                                    "DK-E504",
                                    "effects",
                                    format!(
                                        "effect contract violation in `implement {} for {}` method `{}`: inferred {} on `{}.{}` exceeds declared `{}`",
                                        imp.interface_name,
                                        target_ty,
                                        method.name,
                                        access_label(eff.access),
                                        eff.region,
                                        eff.column,
                                        ceiling_str
                                    ),
                                    method.span,
                                    format!(
                                        "method `{}.{}` performs {} on `{}.{}`, which is outside its declared `{}` contract",
                                        target_ty,
                                        method.name,
                                        access_label(eff.access),
                                        eff.region,
                                        eff.column,
                                        ceiling_str
                                    ),
                                    format!(
                                        "declare `{}.{}` in the method's effect clauses or remove the access",
                                        eff.region, eff.column
                                    ),
                                );
                            }
                        }
                    }
                }
                impl_declared_opt = Some(declared);
            }

            // 3b. Verify `implement` method conforms to `interface` method's `InterfaceMethodSig.effects`
            //     and `ParamMode::In` region parameter contracts.
            if let Some(sig) = find_interface_method(&ctx, &imp.interface_name, &method.name) {
                if !sig.effects.is_empty() {
                    let mut iface_scope =
                        build_effect_scope(&sig.params, &[], &[], Some(target_ty.clone()), &ctx);
                    for (k, sp) in sig.params.iter().enumerate() {
                        if sp.ty.name == "Self" && region_index.contains_key(&target_ty) {
                            iface_scope
                                .param_regions
                                .insert(sp.name.clone(), target_ty.clone());
                        }
                        if let (Some(reg), Some(mp)) = (
                            iface_scope.param_regions.get(&sp.name).cloned(),
                            method.params.get(k),
                        ) {
                            iface_scope
                                .param_regions
                                .entry(mp.name.clone())
                                .or_insert(reg);
                        }
                    }
                    let iface_declared = parse_effect_clauses(&sig.effects, &iface_scope, &ctx);
                    let iface_monitored = scope_monitored_regions(&iface_scope, &iface_declared);
                    let iface_expanded =
                        expand_declared_for_coverage(&iface_declared, regions, region_index);
                    let iface_ceiling_str = format_effect_clauses_summary(&sig.effects);

                    if let Some(inf_set) = inferred {
                        for eff in inf_set {
                            if eff.column.starts_with("@fuse:")
                                || !iface_monitored.contains(&eff.region)
                            {
                                continue;
                            }
                            if !effect_covered_by_declared(eff, &iface_expanded) {
                                diags.error_with_repair(
                                    "DK-E504",
                                    "effects",
                                    format!(
                                        "interface effect contract violation in `implement {} for {}` method `{}`: inferred {} on `{}.{}` violates `interface {}` declared `{}`",
                                        imp.interface_name,
                                        target_ty,
                                        method.name,
                                        access_label(eff.access),
                                        eff.region,
                                        eff.column,
                                        imp.interface_name,
                                        iface_ceiling_str
                                    ),
                                    method.span,
                                    format!(
                                        "`interface {}` (`{}`) forbids undeclared {} on `{}.{}` in `{}.{}`",
                                        imp.interface_name,
                                        iface_ceiling_str,
                                        access_label(eff.access),
                                        eff.region,
                                        eff.column,
                                        target_ty,
                                        method.name
                                    ),
                                    format!(
                                        "remove the {} on `{}.{}` or widen `interface {}`'s effect contract",
                                        access_label(eff.access),
                                        eff.region,
                                        eff.column,
                                        imp.interface_name
                                    ),
                                );
                            }
                        }
                    }

                    if let Some(m_decl) = &impl_declared_opt {
                        for md in m_decl {
                            if !declared_covered_by(md, &iface_expanded) {
                                diags.error_with_repair(
                                    "DK-E504",
                                    "effects",
                                    format!(
                                        "interface effect contract violation in `implement {} for {}` method `{}`: declared `{}({}.{})` exceeds `interface {}` declared `{}`",
                                        imp.interface_name,
                                        target_ty,
                                        method.name,
                                        effect_kind_label(md.kind),
                                        md.region,
                                        md.column,
                                        imp.interface_name,
                                        iface_ceiling_str
                                    ),
                                    method.span,
                                    format!(
                                        "`implement` method effect clauses must be a subset of `interface {}` effect clauses (`{}`)",
                                        imp.interface_name,
                                        iface_ceiling_str
                                    ),
                                    format!(
                                        "restrict `{}.{}` effect clauses to those permitted by `interface {}`",
                                        target_ty, method.name, imp.interface_name
                                    ),
                                );
                            }
                        }
                    }
                }

                // 3c. Even when `sig.effects` is empty, enforce `ParamMode::In` on interface region parameters.
                for (k, sp) in sig.params.iter().enumerate() {
                    if !matches!(sp.mode, ParamMode::In) {
                        continue;
                    }
                    let sp_reg_opt =
                        if sp.ty.name == "Self" && region_index.contains_key(&target_ty) {
                            Some(target_ty.clone())
                        } else {
                            resolve_known_region_or_schema(
                                &sp.ty.name,
                                module,
                                region_index,
                                type_aliases,
                            )
                        };
                    let Some(sp_reg) = sp_reg_opt else {
                        continue;
                    };
                    if !region_index.contains_key(&sp_reg) {
                        continue;
                    }
                    let is_self_param = sp.name == "self"
                        || method.params.get(k).is_some_and(|mp| mp.name == "self");
                    let impl_dropped_in = method
                        .params
                        .get(k)
                        .is_some_and(|mp| !matches!(mp.mode, ParamMode::In));
                    if !is_self_param && !impl_dropped_in {
                        continue;
                    }

                    let mut bad_access: Option<(String, ColumnAccess)> = None;
                    if is_self_param || sp_reg != target_ty {
                        if let Some(inf_set) = inferred {
                            for eff in inf_set {
                                if eff.region == sp_reg
                                    && !eff.column.starts_with("@fuse:")
                                    && matches!(
                                        eff.access,
                                        ColumnAccess::Write
                                            | ColumnAccess::Spawn
                                            | ColumnAccess::Destroy
                                    )
                                {
                                    bad_access = Some((eff.column.clone(), eff.access));
                                    break;
                                }
                            }
                        }
                    } else if let (Some(mp), FnBody::Block(stmts)) =
                        (method.params.get(k), &method.body)
                    {
                        let tag = format!("@in_param_{k}");
                        let mut isolated_params = BTreeMap::new();
                        isolated_params.insert("self".to_string(), target_ty.clone());
                        isolated_params.insert(mp.name.clone(), tag.clone());
                        let empty_in = BTreeSet::new();
                        let ectx = EffectCtx {
                            module,
                            comptime_branches,
                            regions,
                            in_params: &empty_in,
                        };
                        let mut cursor_reg = BTreeMap::new();
                        let mut direct = BTreeSet::new();
                        let mut calls = Vec::new();
                        for &sid in stmts {
                            collect_stmt_effects(
                                sid,
                                ectx,
                                &mut isolated_params,
                                &mut cursor_reg,
                                &mut direct,
                                &mut calls,
                            );
                        }
                        for eff in direct {
                            if eff.region == tag
                                && matches!(
                                    eff.access,
                                    ColumnAccess::Write
                                        | ColumnAccess::Spawn
                                        | ColumnAccess::Destroy
                                )
                            {
                                bad_access = Some((eff.column, eff.access));
                                break;
                            }
                        }
                    }

                    if let Some((col, access)) = bad_access {
                        diags.error_with_repair(
                            "DK-E504",
                            "effects",
                            format!(
                                "interface effect contract violation in `implement {} for {}` method `{}`: {} on `{}.{}` violates read-only `in {} {}` parameter in `interface {}`",
                                imp.interface_name,
                                target_ty,
                                method.name,
                                access_label(access),
                                sp_reg,
                                col,
                                sp.ty.format_dekker(),
                                sp.name,
                                imp.interface_name
                            ),
                            method.span,
                            format!(
                                "`interface {}` declares parameter `{}` as read-only `in {}`",
                                imp.interface_name,
                                sp.name,
                                sp.ty.format_dekker()
                            ),
                            format!("in {} {}", sp.ty.format_dekker(), sp.name),
                        );
                    }
                }
            }
        }
    }

    // Phase 4: Verify `in` region receivers cannot invoke interface/implement methods
    // whose declared contract contains `writes(...)` or `mutates_layout(...)` (`DK-E306`).
    for (f_idx, dfn) in functions.iter().enumerate() {
        let func = &module.functions[dfn.ast_index];
        if func.is_ghost {
            continue;
        }
        if let FnBody::Block(stmts) = &func.body {
            let in_vars: BTreeSet<String> = func
                .params
                .iter()
                .filter(|p| matches!(p.mode, ParamMode::In))
                .map(|p| p.name.clone())
                .collect();
            let mut checker = InReceiverChecker {
                ctx: &ctx,
                env: fn_poly_envs[f_idx].clone(),
                in_vars,
                diags,
            };
            checker.check_stmts(stmts);
        }
    }

    let mut impl_env_idx = 0usize;
    for imp in &module.implements {
        for method in &imp.methods {
            let env = impl_poly_envs[impl_env_idx].clone();
            impl_env_idx += 1;
            if let FnBody::Block(stmts) = &method.body {
                let in_vars: BTreeSet<String> = method
                    .params
                    .iter()
                    .filter(|p| matches!(p.mode, ParamMode::In))
                    .map(|p| p.name.clone())
                    .collect();
                let mut checker = InReceiverChecker {
                    ctx: &ctx,
                    env,
                    in_vars,
                    diags,
                };
                checker.check_stmts(stmts);
            }
        }
    }

    // Phase 5: Re-check `parallel { ... }` blocks for polymorphic conflicts not visible
    // to `lib.rs` Pass 3's concrete/schema-only baseline check.
    for (f_idx, dfn) in functions.iter().enumerate() {
        let func = &module.functions[dfn.ast_index];
        if func.is_ghost {
            continue;
        }
        if let FnBody::Block(stmts) = &func.body {
            let mut baseline_param_region = BTreeMap::new();
            let mut in_params = BTreeSet::new();
            for p in &func.params {
                if matches!(p.mode, ParamMode::In) {
                    in_params.insert(p.name.clone());
                }
                let resolved = resolve_region_alias_name(&p.ty.name, module);
                if region_index.contains_key(&resolved) {
                    baseline_param_region.insert(p.name.clone(), resolved);
                } else if let Some(wp) = func
                    .where_preds
                    .iter()
                    .find(|w| w.param == p.ty.name && w.is_has)
                {
                    baseline_param_region.insert(p.name.clone(), wp.target.clone());
                }
            }
            check_poly_parallel_stmts(
                stmts,
                &baseline_param_region,
                &fn_poly_envs[f_idx],
                &in_params,
                impl_method_effects,
                resolved_fn_effects,
                &ctx,
                diags,
            );
        }
    }

    let mut impl_par_idx = 0usize;
    for imp in &module.implements {
        let target_ty = resolve_region_alias_name(&imp.target_ty, module);
        for method in &imp.methods {
            let env = impl_poly_envs[impl_par_idx].clone();
            impl_par_idx += 1;
            if let FnBody::Block(stmts) = &method.body {
                let mut baseline_param_region = BTreeMap::new();
                let mut in_params = BTreeSet::new();
                if region_index.contains_key(&target_ty) {
                    baseline_param_region.insert("self".to_string(), target_ty.clone());
                }
                for p in &method.params {
                    if matches!(p.mode, ParamMode::In) {
                        in_params.insert(p.name.clone());
                    }
                    let pname = unwrap_alias_type_ref(&p.ty, type_aliases).name;
                    if region_index.contains_key(&pname) {
                        baseline_param_region.insert(p.name.clone(), pname);
                    }
                }
                check_poly_parallel_stmts(
                    stmts,
                    &baseline_param_region,
                    &env,
                    &in_params,
                    impl_method_effects,
                    resolved_fn_effects,
                    &ctx,
                    diags,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lower_to_dir;
    use dekker_front::parser::parse_module;

    #[test]
    fn valid_interface_effect_contract_and_conforming_implement_passes() {
        let src = r#"
namespace PolyEffects.ValidContract;

interface Stepper {
    void Step() reads(Pos) writes(Vel);
    f32 SumPos() reads(Pos);
}

region Bodies[64] {
    f32 Pos;
    f32 Vel;
}

implement Stepper for Bodies {
    void Step() {
        foreach (var b in self) {
            b.Vel += b.Pos;
        }
    }
    f32 SumPos() {
        f32 acc = 0.0f;
        foreach (var b in self) {
            acc += b.Pos;
        }
        return acc;
    }
}

f32 RunValid(Bodies b, in Bodies ro) reads(Bodies.Pos) writes(Bodies.Vel) {
    b.Step();
    return ro.SumPos();
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let _dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "expected valid interface/implement effect contracts to pass, got:\n{}",
            diags.to_human("valid_contract.dk")
        );
    }

    #[test]
    fn implement_writing_undeclared_column_violates_interface_contract() {
        let src = r#"
namespace PolyEffects.BadImplement;

interface Stepper {
    void Step() reads(Pos) writes(Vel);
}

region Bodies[64] {
    f32 Pos;
    f32 Vel;
    u32 Health;
}

implement Stepper for Bodies {
    void Step() {
        foreach (var b in self) {
            b.Vel = b.Pos + 1.0f;
            b.Health = 0;
        }
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let _dir = lower_to_dir(&module, &mut diags);
        let e504: Vec<_> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E504")
            .collect();
        assert!(
            !e504.is_empty(),
            "expected DK-E504 for implement writing undeclared `Health`, got:\n{}",
            diags.to_human("bad_impl.dk")
        );
        assert!(
            e504.iter()
                .any(|d| d.message.contains("Bodies.Health") && d.message.contains("Write")),
            "expected diagnostic naming undeclared `Write` on `Bodies.Health`, got:\n{}",
            diags.to_human("bad_impl.dk")
        );
    }

    #[test]
    fn implement_writing_readonly_declared_column_or_spawning_fails_closed() {
        let src = r#"
namespace PolyEffects.BadImplWriteReadAndSpawn;

interface PureReader {
    void Inspect() reads(self.Pos);
}

region Bodies[64] {
    f32 Pos;
}

implement PureReader for Bodies {
    void Inspect() {
        var id = self.Spawn();
        foreach (var b in self) {
            b.Pos = 0.0f;
        }
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let _dir = lower_to_dir(&module, &mut diags);
        let e504: Vec<_> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E504")
            .collect();
        assert!(
            e504.iter()
                .any(|d| d.message.contains("Write") && d.message.contains("Bodies.Pos")),
            "expected DK-E504 for writing `reads`-only column `Bodies.Pos`, got:\n{}",
            diags.to_human("bad_impl_ro_spawn.dk")
        );
        assert!(
            e504.iter()
                .any(|d| d.message.contains("Spawn") && d.message.contains("Bodies")),
            "expected DK-E504 for undeclared `Spawn` without `mutates_layout`, got:\n{}",
            diags.to_human("bad_impl_ro_spawn.dk")
        );
    }

    #[test]
    fn fn_with_explicit_reads_writing_other_column_fails_closed() {
        let src = r#"
namespace PolyEffects.FnContract;

region A[32] {
    u32 X;
    u32 Y;
}

u32 GoodRead(in A a) reads(a.X) {
    u32 sum = 0;
    foreach (var e in a) {
        sum += e.X;
    }
    return sum;
}

void BadWrite(A a) reads(a.X) {
    foreach (var e in a) {
        e.Y = e.X;
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let _dir = lower_to_dir(&module, &mut diags);
        let e504: Vec<_> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E504")
            .collect();
        assert_eq!(
            e504.len(),
            1,
            "expected exactly 1 DK-E504 (GoodRead passes, BadWrite fails), got:\n{}",
            diags.to_human("fn_contract.dk")
        );
        assert!(
            e504[0].message.contains("A.Y") && e504[0].message.contains("Write"),
            "expected diagnostic naming `Write` on `A.Y`, got: {}",
            e504[0].message
        );
    }

    #[test]
    fn has_schema_fn_declared_effects_rejects_spawn_without_mutates_layout() {
        let bad_src = r#"
namespace PolyEffects.HasSchemaBad;

columns Kinematics {
    u64 Pos;
    u64 Vel;
}

region Drones[32] {
    include Kinematics;
}

void BadSpawn<P>(P p) where P : has Kinematics reads(p.Pos) writes(p.Vel) {
    foreach (var e in p) {
        e.Vel = e.Pos;
    }
    var id = p.Spawn();
    p[id].Vel = 0;
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        let _bad_dir = lower_to_dir(&bad_mod, &mut bad_diags);
        assert!(
            bad_diags
                .items()
                .iter()
                .any(|d| d.code == "DK-E504" && d.message.contains("Spawn")),
            "expected DK-E504 on Spawn exceeding reads/writes, got:\n{}",
            bad_diags.to_human("has_schema_bad.dk")
        );

        let ok_src = r#"
namespace PolyEffects.HasSchemaOk;

columns Kinematics {
    u64 Pos;
    u64 Vel;
}

region Drones[32] {
    include Kinematics;
}

void GoodStep<P>(P p) where P : has Kinematics reads(p.Pos) writes(p.Vel) {
    foreach (var e in p) {
        e.Vel = e.Pos;
    }
}

void GoodSpawn<P>(P p) where P : has Kinematics writes(p.Vel) mutates_layout(p) {
    var id = p.Spawn();
    p[id].Vel = 1;
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        let _ok_dir = lower_to_dir(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "expected valid where P : has Kinematics effect contracts to pass, got:\n{}",
            ok_diags.to_human("has_schema_ok.dk")
        );
    }

    #[test]
    fn monomorphized_poly_fn_propagates_declared_interface_effects_even_with_pure_impl() {
        let src = r#"
namespace PolyEffects.ContractOverPureImpl;

region Items[16] {
    u64 Val;
}

interface DeclaredWriter {
    u64 Touch() writes(self.Val);
}

implement DeclaredWriter for Items {
    u64 Touch() {
        return 0;
    }
}

void PolyTouch<T>(T r) where T : DeclaredWriter {
    var x = r.Touch();
}

void PolyCeilingViolated<T>(T r) where T : DeclaredWriter reads(r.Val) {
    var x = r.Touch();
}

void BadParallel(Items r) {
    parallel {
        PolyTouch(r);
        PolyTouch(r);
    }
}

void TriggerCeiling(Items r) {
    PolyCeilingViolated(r);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let _dir = lower_to_dir(&module, &mut diags);
        assert!(
            diags.items().iter().any(|d| d.code == "DK-E501"),
            "expected DK-E501 parallel conflict from propagated interface writes(self.Val), got:\n{}",
            diags.to_human("contract_over_pure_impl.dk")
        );
        assert!(
            diags.items().iter().any(|d| d.code == "DK-E504"),
            "expected DK-E504 ceiling violation on PolyCeilingViolated, got:\n{}",
            diags.to_human("contract_over_pure_impl.dk")
        );
    }

    #[test]
    fn in_region_receiver_calling_mutating_interface_method_emits_e306() {
        let src = r#"
namespace PolyEffects.InReceiverMut;

interface Stepper {
    void Step() reads(Pos) writes(Vel);
    f32 ReadPos() reads(Pos);
    void AddSlot() mutates_layout(self);
}

region Bodies[64] {
    f32 Pos;
    f32 Vel;
}

implement Stepper for Bodies {
    void Step() {
        foreach (var b in self) {
            b.Vel += b.Pos;
        }
    }
    f32 ReadPos() {
        f32 acc = 0.0f;
        foreach (var b in self) {
            acc += b.Pos;
        }
        return acc;
    }
    void AddSlot() {
        var id = self.Spawn();
    }
}

void PolyMut<T>(T r) where T : Stepper {
    r.Step();
}

f32 OkRead(in Bodies b) {
    return b.ReadPos();
}

void BadDirectWrite(in Bodies b) {
    b.Step();
}

void BadDirectLayout(in Bodies b) {
    b.AddSlot();
}

void BadPolyCall(in Bodies b) {
    PolyMut(b);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let _dir = lower_to_dir(&module, &mut diags);
        let e306: Vec<_> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .collect();
        assert_eq!(
            e306.len(),
            3,
            "expected 3 DK-E306 errors (BadDirectWrite, BadDirectLayout, BadPolyCall; OkRead passes), got:\n{}",
            diags.to_human("in_receiver_mut.dk")
        );
    }

    #[test]
    fn polymorphic_interface_calls_in_parallel_reject_races_and_allow_disjoint_columns() {
        let ok_src = r#"
namespace PolyEffects.ParallelDisjointOk;

interface PosReader {
    f32 ReadPos() reads(Pos);
}

interface VelWriter {
    void ClearVel() writes(Vel);
}

region Bodies[64] {
    f32 Pos;
    f32 Vel;
}

implement PosReader for Bodies {
    f32 ReadPos() {
        f32 acc = 0.0f;
        foreach (var b in self) {
            acc += b.Pos;
        }
        return acc;
    }
}

implement VelWriter for Bodies {
    void ClearVel() {
        foreach (var b in self) {
            b.Vel = 0.0f;
        }
    }
}

void PolyReadPos<T>(in T r) where T : PosReader {
    var s = r.ReadPos();
}

void PolyClearVel<T>(T r) where T : VelWriter {
    r.ClearVel();
}

void DisjointParallel(Bodies a) {
    parallel {
        PolyReadPos(a);
        PolyClearVel(a);
    }
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        let _ok_dir = lower_to_dir(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "expected disjoint-column polymorphic parallel calls to pass, got:\n{}",
            ok_diags.to_human("poly_parallel_ok.dk")
        );

        let race_src = r#"
namespace PolyEffects.ParallelRace;

interface Stepper {
    void Step() reads(Pos) writes(Vel);
}

interface VelReader {
    f32 SumVel() reads(Vel);
}

region Bodies[64] {
    f32 Pos;
    f32 Vel;
}

implement Stepper for Bodies {
    void Step() {
        foreach (var b in self) {
            b.Vel += b.Pos;
        }
    }
}

implement VelReader for Bodies {
    f32 SumVel() {
        f32 acc = 0.0f;
        foreach (var b in self) {
            acc += b.Vel;
        }
        return acc;
    }
}

void PolyMut<T>(T r) where T : Stepper {
    r.Step();
}

void PolyReadVel<T>(in T r) where T : VelReader {
    var s = r.SumVel();
}

void WriteWriteRace(Bodies a) {
    parallel {
        PolyMut(a);
        PolyMut(a);
    }
}

void ReadWriteRace(Bodies a) {
    parallel {
        PolyReadVel(a);
        PolyMut(a);
    }
}
"#;
        let mut race_diags = DiagnosticBag::new();
        let race_mod = parse_module(race_src, &mut race_diags);
        let _race_dir = lower_to_dir(&race_mod, &mut race_diags);
        let e501: Vec<_> = race_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E501")
            .collect();
        assert_eq!(
            e501.len(),
            2,
            "expected 2 DK-E501 races (WriteWriteRace + ReadWriteRace), got:\n{}",
            race_diags.to_human("poly_parallel_race.dk")
        );
    }

    #[test]
    fn unmonomorphized_where_interface_propagates_effects_and_fails_closed_without_impl() {
        let src = r#"
namespace PolyEffects.UnmonoPoly;

interface Stepper {
    void Step() reads(Pos) writes(Vel);
}

interface OpaqueApi {
    void Mutate();
}

void PolyStep<T>(T r) where T : Stepper {
    r.Step();
}

void PolyOpaque<T>(T r) where T : OpaqueApi {
    r.Mutate();
}

void PolyParallelRace<T>(T a) where T : Stepper {
    parallel {
        PolyStep(a);
        PolyStep(a);
    }
}

void PolyDirectStepRace<T>(T a) where T : Stepper {
    parallel {
        a.Step();
        a.Step();
    }
}

void PolyOpaqueRace<T>(T a) where T : OpaqueApi {
    parallel {
        a.Mutate();
        a.Mutate();
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("unmono_poly.dk"));

        let regions: Vec<DirRegion> = Vec::new();
        let region_index: BTreeMap<String, usize> = BTreeMap::new();
        let mut interface_index: BTreeMap<String, usize> = BTreeMap::new();
        for (idx, iface) in module.interfaces.iter().enumerate() {
            interface_index.insert(iface.name.clone(), idx);
        }
        let type_aliases: BTreeMap<String, ResolvedTypeAlias> = BTreeMap::new();
        let comptime_branches: BTreeMap<StmtId, bool> = BTreeMap::new();
        let expr_types: BTreeMap<ExprId, TypeRef> = BTreeMap::new();
        let mut functions: Vec<DirFn> = module
            .functions
            .iter()
            .enumerate()
            .map(|(ast_index, f)| DirFn {
                name: f.name.clone(),
                is_vectorize: false,
                is_hot: false,
                is_seal_logic: false,
                is_todo: false,
                is_diff_fn: false,
                is_ghost: false,
                capabilities: BTreeSet::new(),
                inferred_effects: BTreeSet::new(),
                stream_write_cols: BTreeMap::new(),
                vectorizable_loops: BTreeSet::new(),
                ast_index,
            })
            .collect();
        let mut impl_method_effects: BTreeMap<String, BTreeSet<ColumnEffect>> = BTreeMap::new();
        let mut resolved_fn_effects: BTreeMap<String, BTreeSet<ColumnEffect>> = BTreeMap::new();

        validate_declared_and_poly_effects(
            &module,
            &regions,
            &region_index,
            &interface_index,
            &type_aliases,
            &comptime_branches,
            &expr_types,
            &mut functions,
            &mut impl_method_effects,
            &mut resolved_fn_effects,
            &mut diags,
        );

        let poly_step = functions.iter().find(|f| f.name == "PolyStep").unwrap();
        assert!(poly_step.inferred_effects.contains(&ColumnEffect {
            region: "T".to_string(),
            column: "Pos".to_string(),
            access: ColumnAccess::Read,
        }));
        assert!(poly_step.inferred_effects.contains(&ColumnEffect {
            region: "T".to_string(),
            column: "Vel".to_string(),
            access: ColumnAccess::Write,
        }));

        // Opaque interface with neither declared effects nor known implementations fails closed with Write("*").
        let poly_opaque = functions.iter().find(|f| f.name == "PolyOpaque").unwrap();
        assert!(poly_opaque.inferred_effects.contains(&ColumnEffect {
            region: "T".to_string(),
            column: "*".to_string(),
            access: ColumnAccess::Write,
        }));

        // Transitive propagation into `PolyParallelRace` (deferred to `lib.rs` Pass 3 to avoid
        // duplicates since `resolved_fn_effects["PolyStep"]` is now populated), while direct
        // polymorphic method calls (`PolyDirectStepRace`, `PolyOpaqueRace`) emit 2 DK-E501s here.
        let poly_race = functions
            .iter()
            .find(|f| f.name == "PolyParallelRace")
            .unwrap();
        assert!(poly_race.inferred_effects.contains(&ColumnEffect {
            region: "T".to_string(),
            column: "Vel".to_string(),
            access: ColumnAccess::Write,
        }));

        let e501_count = diags.items().iter().filter(|d| d.code == "DK-E501").count();
        assert_eq!(
            e501_count,
            2,
            "expected 2 DK-E501 diagnostics for direct polymorphic parallel races (PolyDirectStepRace + PolyOpaqueRace), got:\n{}",
            diags.to_human("unmono_poly.dk")
        );
    }

    #[test]
    fn interface_method_named_like_region_builtin_propagates_effects_and_enforces_contracts() {
        let src = r#"
namespace PolyEffects.BuiltinNameCollision;

interface Syncable {
    void Sync() writes(Vel);
    void Find() reads(Pos) writes(Vel);
}

void PolySync<T>(T r) where T : Syncable {
    r.Sync();
}

void BadInSync<T>(in T r) where T : Syncable {
    r.Sync();
}

void ParallelFindRace<T>(T a) where T : Syncable {
    parallel {
        a.Find();
        a.Find();
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("builtin_name_collision.dk")
        );

        // Verify `collect_methods_called_on_var` retains `Sync` for `check_polymorphic_call_effects`.
        let poly_sync_ast = module
            .functions
            .iter()
            .find(|f| f.name == "PolySync")
            .unwrap();
        let mut called = BTreeSet::new();
        if let FnBody::Block(stmts) = &poly_sync_ast.body {
            collect_methods_called_on_var(stmts, "r", &module.arena, &mut called);
        }
        assert!(
            called.contains("Sync"),
            "expected `collect_methods_called_on_var` to retain interface method `Sync`, got: {:?}",
            called
        );

        let regions: Vec<DirRegion> = Vec::new();
        let region_index: BTreeMap<String, usize> = BTreeMap::new();
        let mut interface_index: BTreeMap<String, usize> = BTreeMap::new();
        for (idx, iface) in module.interfaces.iter().enumerate() {
            interface_index.insert(iface.name.clone(), idx);
        }
        let type_aliases: BTreeMap<String, ResolvedTypeAlias> = BTreeMap::new();
        let comptime_branches: BTreeMap<StmtId, bool> = BTreeMap::new();
        let expr_types: BTreeMap<ExprId, TypeRef> = BTreeMap::new();
        let mut functions: Vec<DirFn> = module
            .functions
            .iter()
            .enumerate()
            .map(|(ast_index, f)| DirFn {
                name: f.name.clone(),
                is_vectorize: false,
                is_hot: false,
                is_seal_logic: false,
                is_todo: false,
                is_diff_fn: false,
                is_ghost: false,
                capabilities: BTreeSet::new(),
                inferred_effects: BTreeSet::new(),
                stream_write_cols: BTreeMap::new(),
                vectorizable_loops: BTreeSet::new(),
                ast_index,
            })
            .collect();
        let mut impl_method_effects: BTreeMap<String, BTreeSet<ColumnEffect>> = BTreeMap::new();
        let mut resolved_fn_effects: BTreeMap<String, BTreeSet<ColumnEffect>> = BTreeMap::new();

        validate_declared_and_poly_effects(
            &module,
            &regions,
            &region_index,
            &interface_index,
            &type_aliases,
            &comptime_branches,
            &expr_types,
            &mut functions,
            &mut impl_method_effects,
            &mut resolved_fn_effects,
            &mut diags,
        );

        let poly_sync = functions.iter().find(|f| f.name == "PolySync").unwrap();
        assert!(
            poly_sync.inferred_effects.contains(&ColumnEffect {
                region: "T".to_string(),
                column: "Vel".to_string(),
                access: ColumnAccess::Write,
            }),
            "expected `PolySync` to infer `Write` on `T.Vel`, got: {:?}",
            poly_sync.inferred_effects
        );

        let e306_count = diags.items().iter().filter(|d| d.code == "DK-E306").count();
        assert_eq!(
            e306_count,
            1,
            "expected 1 DK-E306 for `BadInSync` calling `Sync` on `in T`, got:\n{}",
            diags.to_human("builtin_name_collision.dk")
        );

        let e501_count = diags.items().iter().filter(|d| d.code == "DK-E501").count();
        assert_eq!(
            e501_count,
            1,
            "expected 1 DK-E501 for `ParallelFindRace` calling mutating interface method `Find`, got:\n{}",
            diags.to_human("builtin_name_collision.dk")
        );
    }
}
