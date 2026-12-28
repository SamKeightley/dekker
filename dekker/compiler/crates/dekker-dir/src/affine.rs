#![forbid(unsafe_code)]

//! P2.5 Affine Ownership Verification (`R006`, `M11`, `M17`):
//! - Plain `OwnedId<R>` (1-arg, non-protocol): `AcquireOwned()`, `TryAcquireOwned()`, `move`, `Release(move id)`
//! - `OwnedRegion<Schema, Cap>` (`M11`): affine move-only cyclic islands (`Init()`, `move`, `Drop()`, `using var`)
//! - `[PageFlip]` (`M17`): zero-copy slab ownership transfer (`dst.PageFlip(move src)`)
//!
//! Emits `DK-E315` (use-after-move) and `DK-E316` (drop-without-release/move or forbidden container/capture).
//! Protocol-tagged `OwnedId<R, Proto.State>` remains owned by `crate::protocol` (`DK-E317`).

use std::collections::{BTreeMap, BTreeSet};

use dekker_front::ast::{
    AstArena, Attr, BinaryOp, Expr, ExprId, FnBody, FnDecl, InterpPart, LambdaBody, LambdaParam,
    Module, ParamDecl, ParamMode, PatternKind, PipelineDecl, RegionMember, Stmt, StmtId,
    SwitchPattern, TypeRef,
};
use dekker_front::diag::{DiagnosticBag, Span};

use crate::refinement::{unwrap_alias_type_ref, ResolvedTypeAlias};

#[derive(Debug, Clone, PartialEq, Eq)]
enum AffineKind {
    /// Plain 1-arg `OwnedId<R>` (distinct from 2-arg protocol `OwnedId<R, Proto.State>`).
    OwnedId { region: String },
    /// `OwnedRegion<Schema, Cap>` or synthesized `[OwnedIsland]` region.
    OwnedRegion { name: String },
    /// Regular `[PageFlip]` slab region.
    PageFlip { region: String },
}

impl AffineKind {
    fn display(&self) -> String {
        match self {
            Self::OwnedId { region } => format!("OwnedId<{region}>"),
            Self::OwnedRegion { name } => name.clone(),
            Self::PageFlip { region } => format!("[PageFlip] {region}"),
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::OwnedId { .. } => "affine handle",
            Self::OwnedRegion { .. } => "owned region island",
            Self::PageFlip { .. } => "[PageFlip] region",
        }
    }

    fn is_page_flip(&self) -> bool {
        matches!(self, Self::PageFlip { .. })
    }

    fn is_owned_region(&self) -> bool {
        matches!(self, Self::OwnedRegion { .. })
    }

    fn default_auto_drop(&self, is_using: bool) -> bool {
        match self {
            Self::OwnedId { .. } => false,
            Self::OwnedRegion { .. } => is_using,
            Self::PageFlip { .. } => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WrapFlags {
    optional: bool,
    result: bool,
}

impl WrapFlags {
    const fn direct() -> Self {
        Self {
            optional: false,
            result: false,
        }
    }

    const fn optional() -> Self {
        Self {
            optional: true,
            result: false,
        }
    }

    const fn is_direct(self) -> bool {
        !self.optional && !self.result
    }

    const fn is_optional_only(self) -> bool {
        self.optional && !self.result
    }

    const fn is_result(self) -> bool {
        self.result
    }

    const fn unwrap_result(self) -> Self {
        Self {
            optional: self.optional,
            result: false,
        }
    }

    const fn unwrap_optional(self) -> Self {
        Self {
            optional: false,
            result: self.result,
        }
    }

    const fn with_result(self) -> Self {
        Self {
            optional: self.optional,
            result: true,
        }
    }

    fn display_with(self, kind: &AffineKind) -> String {
        let mut s = kind.display();
        if self.optional {
            s.push('?');
        }
        if self.result {
            s.push_str(" ! ...");
        }
        s
    }
}

fn has_top_level_comma(s: &str) -> bool {
    let mut depth = 0u32;
    for ch in s.chars() {
        match ch {
            '<' | '(' => depth += 1,
            '>' | ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

fn extract_affine_type(
    ty: &TypeRef,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
    owned_island_regions: &BTreeSet<&str>,
    page_flip_regions: &BTreeSet<&str>,
) -> Option<(AffineKind, WrapFlags)> {
    let unwrapped = unwrap_alias_type_ref(ty, aliases);
    let wrap = WrapFlags {
        optional: unwrapped.optional,
        result: unwrapped.error_ty.is_some(),
    };

    // 1. Plain 1-arg `OwnedId<R>` ONLY (ignore 2-arg protocol `OwnedId<R, Proto.State>`)
    if unwrapped.name == "OwnedId" && unwrapped.split_owned_protocol().is_none() {
        if let Some(raw_unit) = unwrapped.unit.as_deref() {
            let trimmed = raw_unit.trim();
            if !trimmed.is_empty() && !has_top_level_comma(trimmed) {
                let region = aliases
                    .get(trimmed)
                    .map_or_else(|| trimmed.to_string(), |a| a.base_ty.name.clone());
                return Some((AffineKind::OwnedId { region }, wrap));
            }
        }
        return None;
    }

    // 2. `OwnedRegion<Schema, Cap>` or synthesized `[OwnedIsland]` region
    if let Some((schema, cap)) = unwrapped.split_owned_region() {
        let name = match cap {
            Some(c) => format!("OwnedRegion<{schema}, {c}>"),
            None => format!("OwnedRegion<{schema}>"),
        };
        return Some((AffineKind::OwnedRegion { name }, wrap));
    }
    if owned_island_regions.contains(unwrapped.name.as_str()) {
        return Some((
            AffineKind::OwnedRegion {
                name: unwrapped.name.clone(),
            },
            wrap,
        ));
    }

    // 3. `[PageFlip]` slab region
    if page_flip_regions.contains(unwrapped.name.as_str()) {
        return Some((
            AffineKind::PageFlip {
                region: unwrapped.name.clone(),
            },
            wrap,
        ));
    }

    None
}

/// Returns `true` if `ty` directly is or recursively embeds a plain `OwnedId<R>` or
/// `OwnedRegion` (excluding `[PageFlip]` regular regions and 2-arg protocol handles).
fn contains_prohibited_affine(
    ty: &TypeRef,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
    owned_island_regions: &BTreeSet<&str>,
    page_flip_regions: &BTreeSet<&str>,
) -> bool {
    contains_prohibited_affine_depth(ty, aliases, owned_island_regions, page_flip_regions, 0)
}

fn contains_prohibited_affine_depth(
    ty: &TypeRef,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
    owned_island_regions: &BTreeSet<&str>,
    page_flip_regions: &BTreeSet<&str>,
    depth: u32,
) -> bool {
    if depth >= 16 {
        return false;
    }
    let unwrapped = unwrap_alias_type_ref(ty, aliases);
    if let Some((kind, _)) =
        extract_affine_type(&unwrapped, aliases, owned_island_regions, page_flip_regions)
    {
        if !kind.is_page_flip() {
            return true;
        }
    }
    if let Some(err) = &unwrapped.error_ty {
        if contains_prohibited_affine_depth(
            err,
            aliases,
            owned_island_regions,
            page_flip_regions,
            depth + 1,
        ) {
            return true;
        }
    }
    false
}

/// Verifies affine ownership rules for plain `OwnedId<R>`, `OwnedRegion` islands (`M11`),
/// and `[PageFlip]` slabs (`M17`) across all functions, `implement` methods, `pipeline`s,
/// and `Expr::Lambda` bodies.
pub fn verify_affine_usage(
    module: &Module,
    type_aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    expr_types: &BTreeMap<ExprId, TypeRef>,
    diags: &mut DiagnosticBag,
) {
    let mut region_names: BTreeSet<&str> = BTreeSet::new();
    let mut owned_island_regions: BTreeSet<&str> = BTreeSet::new();
    let mut page_flip_regions: BTreeSet<&str> = BTreeSet::new();
    for reg in &module.regions {
        region_names.insert(reg.name.as_str());
        if has_attr(&reg.attrs, "OwnedIsland") {
            owned_island_regions.insert(reg.name.as_str());
        }
        if has_attr(&reg.attrs, "PageFlip") {
            page_flip_regions.insert(reg.name.as_str());
        }
    }

    // 1. Container prohibition (`DK-E316`): reject plain `OwnedId<R>` and `OwnedRegion`
    //    in `const`, `struct` fields, `columns` schemas, and `region`/`variant region` columns.
    for c in &module.consts {
        if contains_prohibited_affine(
            &c.ty,
            type_aliases,
            &owned_island_regions,
            &page_flip_regions,
        ) {
            diags.error(
                "DK-E316",
                "affine",
                format!(
                    "constant `{}` cannot hold an affine value `{}`",
                    c.name,
                    c.ty.format_dekker()
                ),
                c.span,
            );
        }
    }
    for st in &module.structs {
        for f in &st.fields {
            if contains_prohibited_affine(
                &f.ty,
                type_aliases,
                &owned_island_regions,
                &page_flip_regions,
            ) {
                diags.error(
                    "DK-E316",
                    "affine",
                    format!(
                        "struct field `{}.{}` cannot store affine value `{}`",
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
        for c in &cols.columns {
            if contains_prohibited_affine(
                &c.ty,
                type_aliases,
                &owned_island_regions,
                &page_flip_regions,
            ) {
                diags.error(
                    "DK-E316",
                    "affine",
                    format!(
                        "columns schema `{}.{}` cannot store affine value `{}`",
                        cols.name,
                        c.name,
                        c.ty.format_dekker()
                    ),
                    c.span,
                );
            }
        }
    }
    for reg in &module.regions {
        for m in &reg.members {
            if let RegionMember::Column(col) = m {
                if contains_prohibited_affine(
                    &col.ty,
                    type_aliases,
                    &owned_island_regions,
                    &page_flip_regions,
                ) {
                    diags.error(
                        "DK-E316",
                        "affine",
                        format!(
                            "region column `{}.{}` cannot store affine value `{}`",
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
                    if contains_prohibited_affine(
                        &col.ty,
                        type_aliases,
                        &owned_island_regions,
                        &page_flip_regions,
                    ) {
                        diags.error(
                            "DK-E316",
                            "affine",
                            format!(
                                "variant region column `{}.{}.{}` cannot store affine value `{}`",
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

    // Reject affine values smuggled in the error position of `T ! E` in type aliases and interfaces.
    for ta in &module.type_aliases {
        validate_error_slot(
            &ta.base_ty,
            type_aliases,
            &owned_island_regions,
            &page_flip_regions,
            diags,
        );
    }
    for iface in &module.interfaces {
        for m in &iface.methods {
            validate_error_slot(
                &m.ret_ty,
                type_aliases,
                &owned_island_regions,
                &page_flip_regions,
                diags,
            );
            for p in &m.params {
                validate_error_slot(
                    &p.ty,
                    type_aliases,
                    &owned_island_regions,
                    &page_flip_regions,
                    diags,
                );
            }
        }
    }

    // 2. Build callable lookup tables
    let mut fn_map: BTreeMap<&str, &FnDecl> = BTreeMap::new();
    for f in &module.functions {
        fn_map.insert(f.name.as_str(), f);
    }
    let mut impl_map: BTreeMap<(&str, &str), &FnDecl> = BTreeMap::new();
    for imp in &module.implements {
        for m in &imp.methods {
            impl_map.insert((imp.target_ty.as_str(), m.name.as_str()), m);
        }
    }
    let mut pipe_map: BTreeMap<&str, &PipelineDecl> = BTreeMap::new();
    for p in &module.pipelines {
        pipe_map.insert(p.name.as_str(), p);
    }
    let mut enum_names: BTreeSet<String> = BTreeSet::new();
    for e in &module.enums {
        enum_names.insert(e.name.clone());
    }
    for r in &module.regions {
        if r.is_variant {
            enum_names.insert(format!("{}Tag", r.name));
        }
    }

    let env = AffineEnv {
        module,
        aliases: type_aliases,
        comptime_branches,
        expr_types,
        fn_map: &fn_map,
        impl_map: &impl_map,
        pipe_map: &pipe_map,
        region_names: &region_names,
        owned_island_regions: &owned_island_regions,
        page_flip_regions: &page_flip_regions,
        enum_names: &enum_names,
    };

    // 3. Verify all free functions, `implement` methods, and `pipeline`s
    for func in &module.functions {
        if func.is_ghost {
            continue;
        }
        let mut checker = FnAffineChecker::new(&env, diags);
        checker.check_function(func, None);
    }
    for imp in &module.implements {
        for method in &imp.methods {
            if method.is_ghost {
                continue;
            }
            let mut checker = FnAffineChecker::new(&env, diags);
            checker.check_function(method, Some(imp.target_ty.as_str()));
        }
    }
    for pipe in &module.pipelines {
        let mut checker = FnAffineChecker::new(&env, diags);
        checker.check_pipeline(pipe);
    }
    for lat in &module.lattices {
        let mut checker = FnAffineChecker::new(&env, diags);
        checker.check_function(lat, None);
    }
}

fn validate_error_slot(
    ty: &TypeRef,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
    owned_island_regions: &BTreeSet<&str>,
    page_flip_regions: &BTreeSet<&str>,
    diags: &mut DiagnosticBag,
) {
    let unwrapped = unwrap_alias_type_ref(ty, aliases);
    if let Some(err) = &unwrapped.error_ty {
        if contains_prohibited_affine(err, aliases, owned_island_regions, page_flip_regions) {
            diags.error(
                "DK-E316",
                "affine",
                format!(
                    "affine value `{}` cannot be used as the error type in `T ! E`",
                    err.format_dekker()
                ),
                err.span,
            );
        }
    }
}

struct AffineEnv<'a> {
    module: &'a Module,
    aliases: &'a BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &'a BTreeMap<StmtId, bool>,
    expr_types: &'a BTreeMap<ExprId, TypeRef>,
    fn_map: &'a BTreeMap<&'a str, &'a FnDecl>,
    impl_map: &'a BTreeMap<(&'a str, &'a str), &'a FnDecl>,
    pipe_map: &'a BTreeMap<&'a str, &'a PipelineDecl>,
    region_names: &'a BTreeSet<&'a str>,
    owned_island_regions: &'a BTreeSet<&'a str>,
    page_flip_regions: &'a BTreeSet<&'a str>,
    enum_names: &'a BTreeSet<String>,
}

impl<'a> AffineEnv<'a> {
    fn extract_affine(&self, ty: &TypeRef) -> Option<(AffineKind, WrapFlags)> {
        extract_affine_type(
            ty,
            self.aliases,
            self.owned_island_regions,
            self.page_flip_regions,
        )
    }
}

#[derive(Debug, Clone)]
enum SlotState {
    Live {
        kind: AffineKind,
        wrap: WrapFlags,
        auto_drop: bool,
        borrowed: bool,
        span: Span,
    },
    /// Optional/Result affine value known to be `none` or `err` (safe to drop or overwrite, not moved).
    Empty {
        kind: AffineKind,
        wrap: WrapFlags,
        auto_drop: bool,
    },
    Moved {
        kind: AffineKind,
        wrap: WrapFlags,
        auto_drop: bool,
        moved_at: Span,
    },
}

impl SlotState {
    fn kind(&self) -> &AffineKind {
        match self {
            Self::Live { kind, .. } | Self::Empty { kind, .. } | Self::Moved { kind, .. } => kind,
        }
    }

    fn wrap(&self) -> WrapFlags {
        match self {
            Self::Live { wrap, .. } | Self::Empty { wrap, .. } | Self::Moved { wrap, .. } => *wrap,
        }
    }

    fn auto_drop(&self) -> bool {
        match self {
            Self::Live { auto_drop, .. }
            | Self::Empty { auto_drop, .. }
            | Self::Moved { auto_drop, .. } => *auto_drop,
        }
    }
}

#[derive(Debug, Clone)]
enum LocalSlot {
    NonAffine,
    Affine(SlotState),
}

type ScopeMap = BTreeMap<String, LocalSlot>;

#[derive(Debug, Clone)]
struct LoopCtx {
    scope_depth: usize,
    entry_scopes: Vec<ScopeMap>,
    break_states: Vec<Vec<ScopeMap>>,
}

enum IfCondAction {
    BindThen {
        name: String,
        kind: AffineKind,
        wrap: WrapFlags,
        span: Span,
    },
    NarrowThenEmpty {
        var_name: String,
        err_binding: Option<String>,
    },
}

struct IfCondResult {
    then_actions: Vec<IfCondAction>,
    else_states: Vec<Vec<ScopeMap>>,
}

struct FnAffineChecker<'a, 'd> {
    env: &'a AffineEnv<'a>,
    diags: &'d mut DiagnosticBag,
    scopes: Vec<ScopeMap>,
    region_scopes: Vec<BTreeMap<String, String>>,
    defer_scopes: Vec<Vec<(Vec<StmtId>, Span)>>,
    loop_stack: Vec<LoopCtx>,
    parallel_scope_depth: Option<usize>,
    in_defer: bool,
}

impl<'a, 'd> FnAffineChecker<'a, 'd> {
    fn new(env: &'a AffineEnv<'a>, diags: &'d mut DiagnosticBag) -> Self {
        Self {
            env,
            diags,
            scopes: vec![BTreeMap::new()],
            region_scopes: vec![BTreeMap::new()],
            defer_scopes: vec![Vec::new()],
            loop_stack: Vec::new(),
            parallel_scope_depth: None,
            in_defer: false,
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
        self.region_scopes.push(BTreeMap::new());
        self.defer_scopes.push(Vec::new());
    }

    fn pop_scope(&mut self, check_exit: bool, exit_span: Span) {
        if check_exit {
            self.run_top_scope_defers();
            if let Some(frame) = self.scopes.last() {
                let leaks: Vec<(String, AffineKind, WrapFlags, Span)> = frame
                    .iter()
                    .filter_map(|(name, slot)| match slot {
                        LocalSlot::Affine(SlotState::Live {
                            kind,
                            wrap,
                            auto_drop: false,
                            borrowed: false,
                            span,
                        }) => Some((name.clone(), kind.clone(), *wrap, *span)),
                        _ => None,
                    })
                    .collect();
                for (name, kind, wrap, decl_span) in leaks {
                    self.emit_leak(&name, &kind, wrap, decl_span, exit_span, "at scope exit");
                }
            }
        }
        self.scopes.pop();
        self.region_scopes.pop();
        self.defer_scopes.pop();
    }

    fn emit_leak(
        &mut self,
        name: &str,
        kind: &AffineKind,
        wrap: WrapFlags,
        decl_span: Span,
        exit_span: Span,
        when: &str,
    ) {
        let how = match kind {
            AffineKind::OwnedId { .. } => "consume with `r.Release(move ...)` or `move`",
            AffineKind::OwnedRegion { .. } => "consume with `.Drop()`, `move`, or `using var`",
            AffineKind::PageFlip { .. } => "consume with `move`",
        };
        self.diags.error(
            "DK-E316",
            "affine",
            format!(
                "{} `{name}` (`{}`) dropped without release/move {when} (declared at line {}; {how})",
                kind.label(),
                wrap.display_with(kind),
                decl_span.line
            ),
            exit_span,
        );
    }

    fn run_top_scope_defers(&mut self) {
        let defers = self
            .defer_scopes
            .last_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        let prev = self.in_defer;
        self.in_defer = true;
        for (body, span) in defers.into_iter().rev() {
            self.push_scope();
            let exited = self.check_stmts(&body);
            self.pop_scope(!exited, span);
        }
        self.in_defer = prev;
    }

    /// Runs deferred bodies and checks affine leaks for all scopes `depth >= from_depth`
    /// (innermost to outermost) without popping the scopes themselves.
    fn exit_scopes_from(&mut self, from_depth: usize, exit_span: Span) {
        let top = self.scopes.len();
        for depth in (from_depth..top).rev() {
            let defers = std::mem::take(&mut self.defer_scopes[depth]);
            if !self.in_defer {
                self.in_defer = true;
                for (body, dspan) in defers.into_iter().rev() {
                    self.push_scope();
                    let exited = self.check_stmts(&body);
                    self.pop_scope(!exited, dspan);
                }
                self.in_defer = false;
            }
            let leaks: Vec<(String, AffineKind, WrapFlags, Span)> = self.scopes[depth]
                .iter()
                .filter_map(|(name, slot)| match slot {
                    LocalSlot::Affine(SlotState::Live {
                        kind,
                        wrap,
                        auto_drop: false,
                        borrowed: false,
                        span,
                    }) => Some((name.clone(), kind.clone(), *wrap, *span)),
                    _ => None,
                })
                .collect();
            for (name, kind, wrap, decl_span) in leaks {
                self.emit_leak(&name, &kind, wrap, decl_span, exit_span, "before exit");
            }
        }
    }

    /// Simulates an early-return error path (`?`) on a snapshot so any outer live
    /// non-`auto_drop` affine values not cleaned up by active `defer` blocks are flagged
    /// without mutating the happy-path state.
    fn check_early_return_leaks(&mut self, span: Span) {
        let saved_scopes = self.scopes.clone();
        let saved_regions = self.region_scopes.clone();
        let saved_defers = self.defer_scopes.clone();
        let saved_loops = self.loop_stack.clone();
        self.exit_scopes_from(0, span);
        self.scopes = saved_scopes;
        self.region_scopes = saved_regions;
        self.defer_scopes = saved_defers;
        self.loop_stack = saved_loops;
    }

    fn lookup_affine(&self, name: &str) -> Option<(usize, &SlotState)> {
        for (idx, frame) in self.scopes.iter().enumerate().rev() {
            if let Some(slot) = frame.get(name) {
                return match slot {
                    LocalSlot::Affine(st) => Some((idx, st)),
                    LocalSlot::NonAffine => None,
                };
            }
        }
        None
    }

    fn lookup_affine_mut(&mut self, name: &str) -> Option<(usize, &mut SlotState)> {
        for (idx, frame) in self.scopes.iter_mut().enumerate().rev() {
            if let Some(slot) = frame.get_mut(name) {
                return match slot {
                    LocalSlot::Affine(st) => Some((idx, st)),
                    LocalSlot::NonAffine => None,
                };
            }
        }
        None
    }

    fn lookup_region_var(&self, name: &str) -> Option<String> {
        for frame in self.region_scopes.iter().rev() {
            if let Some(r) = frame.get(name) {
                return Some(r.clone());
            }
        }
        None
    }

    fn bind_non_affine(&mut self, name: String) {
        if let Some(frame) = self.scopes.last_mut() {
            frame.insert(name, LocalSlot::NonAffine);
        }
    }

    fn bind_region_var(&mut self, name: String, region: String) {
        if let Some(frame) = self.region_scopes.last_mut() {
            frame.insert(name, region);
        }
    }

    fn bind_affine(&mut self, name: String, state: SlotState, span: Span) {
        let leaked = self.scopes.last().and_then(|frame| match frame.get(&name) {
            Some(LocalSlot::Affine(SlotState::Live {
                kind,
                wrap,
                auto_drop: false,
                borrowed: false,
                ..
            })) => Some((kind.clone(), *wrap)),
            _ => None,
        });
        if let Some((prev_kind, prev_wrap)) = leaked {
            self.diags.error(
                "DK-E316",
                "affine",
                format!(
                    "redeclaring `{name}` drops live {} `{}` without releasing/moving it",
                    prev_kind.label(),
                    prev_wrap.display_with(&prev_kind)
                ),
                span,
            );
        }
        if let Some(frame) = self.scopes.last_mut() {
            frame.insert(name, LocalSlot::Affine(state));
        }
    }

    fn check_function(&mut self, func: &FnDecl, impl_target: Option<&str>) {
        validate_error_slot(
            &func.ret_ty,
            self.env.aliases,
            self.env.owned_island_regions,
            self.env.page_flip_regions,
            self.diags,
        );

        if let Some(target) = impl_target {
            if self.env.region_names.contains(target) {
                self.bind_region_var("self".to_string(), target.to_string());
            }
            if self.env.owned_island_regions.contains(target) {
                self.bind_affine(
                    "self".to_string(),
                    SlotState::Live {
                        kind: AffineKind::OwnedRegion {
                            name: target.to_string(),
                        },
                        wrap: WrapFlags::direct(),
                        auto_drop: true,
                        borrowed: true,
                        span: func.span,
                    },
                    func.span,
                );
            } else if self.env.page_flip_regions.contains(target) {
                self.bind_affine(
                    "self".to_string(),
                    SlotState::Live {
                        kind: AffineKind::PageFlip {
                            region: target.to_string(),
                        },
                        wrap: WrapFlags::direct(),
                        auto_drop: true,
                        borrowed: false,
                        span: func.span,
                    },
                    func.span,
                );
            }
        }

        for p in &func.params {
            self.bind_param(p);
        }

        if let FnBody::Block(stmts) = &func.body {
            let exited = self.check_stmts(stmts);
            if !exited {
                self.exit_scopes_from(0, func.span);
            }
        }
    }

    fn check_pipeline(&mut self, pipe: &PipelineDecl) {
        for p in &pipe.params {
            self.bind_param(p);
        }
        let exited = self.check_stmts(&pipe.steps);
        if !exited {
            self.exit_scopes_from(0, pipe.span);
        }
    }

    fn check_lambda(&mut self, params: &[LambdaParam], body: &LambdaBody, span: Span) {
        for lp in params {
            let pname = self.env.module.arena.text.resolve(lp.name).to_string();
            if let Some(ty) = &lp.ty {
                let unwrapped = unwrap_alias_type_ref(ty, self.env.aliases);
                if self.env.region_names.contains(unwrapped.name.as_str()) {
                    self.bind_region_var(pname.clone(), unwrapped.name.clone());
                } else if unwrapped.split_owned_region().is_some() {
                    self.bind_region_var(pname.clone(), unwrapped.format_dekker());
                }
                if let Some((kind, wrap)) = self.env.extract_affine(ty) {
                    let auto_drop = match &kind {
                        AffineKind::OwnedId { .. } => false,
                        AffineKind::OwnedRegion { .. } | AffineKind::PageFlip { .. } => true,
                    };
                    let borrowed = kind.is_owned_region();
                    self.bind_affine(
                        pname,
                        SlotState::Live {
                            kind,
                            wrap,
                            auto_drop,
                            borrowed,
                            span: lp.span,
                        },
                        lp.span,
                    );
                    continue;
                }
            }
            self.bind_non_affine(pname);
        }
        match body {
            LambdaBody::Expr(e) => {
                let _ = self.eval_expr_for_affine(*e, false);
                self.exit_scopes_from(0, span);
            }
            LambdaBody::Block(stmts) => {
                let exited = self.check_stmts(stmts);
                if !exited {
                    self.exit_scopes_from(0, span);
                }
            }
        }
    }

    fn bind_param(&mut self, p: &ParamDecl) {
        validate_error_slot(
            &p.ty,
            self.env.aliases,
            self.env.owned_island_regions,
            self.env.page_flip_regions,
            self.diags,
        );
        let unwrapped = unwrap_alias_type_ref(&p.ty, self.env.aliases);
        if self.env.region_names.contains(unwrapped.name.as_str()) {
            self.bind_region_var(p.name.clone(), unwrapped.name.clone());
        } else if let Some((schema, cap)) = unwrapped.split_owned_region() {
            let rname = match cap {
                Some(c) => format!("OwnedRegion<{schema}, {c}>"),
                None => format!("OwnedRegion<{schema}>"),
            };
            self.bind_region_var(p.name.clone(), rname);
        }
        if let Some((kind, wrap)) = self.env.extract_affine(&p.ty) {
            let (borrowed, auto_drop) = match &kind {
                AffineKind::OwnedId { .. } => {
                    let borrowed =
                        matches!(p.mode, ParamMode::In | ParamMode::Ref | ParamMode::Out);
                    (borrowed, false)
                }
                AffineKind::OwnedRegion { .. } => {
                    if matches!(p.mode, ParamMode::Move) {
                        (false, false)
                    } else {
                        (true, true)
                    }
                }
                AffineKind::PageFlip { .. } => {
                    let borrowed = matches!(p.mode, ParamMode::In);
                    (borrowed, true)
                }
            };
            self.bind_affine(
                p.name.clone(),
                SlotState::Live {
                    kind,
                    wrap,
                    auto_drop,
                    borrowed,
                    span: p.span,
                },
                p.span,
            );
        } else {
            self.bind_non_affine(p.name.clone());
        }
    }

    fn check_stmts(&mut self, stmts: &[StmtId]) -> bool {
        let mut exited = false;
        for &sid in stmts {
            if exited {
                break;
            }
            exited = self.check_stmt(sid);
        }
        exited
    }

    fn check_stmt(&mut self, stmt_id: StmtId) -> bool {
        if self.env.module.arena.ghost_stmts.contains(&stmt_id) {
            return false;
        }
        let span = self.env.module.arena.stmt_span(stmt_id);
        match self.env.module.arena.stmt(stmt_id).clone() {
            Stmt::VarDecl {
                is_using,
                ty,
                name,
                init,
            } => {
                let vname = self.env.module.arena.text.resolve(name).to_string();
                let mut declared_affine = None;
                let mut declared_region = None;
                if let Some(ref t) = ty {
                    validate_error_slot(
                        t,
                        self.env.aliases,
                        self.env.owned_island_regions,
                        self.env.page_flip_regions,
                        self.diags,
                    );
                    declared_affine = self.env.extract_affine(t);
                    let unwrapped = unwrap_alias_type_ref(t, self.env.aliases);
                    if self.env.region_names.contains(unwrapped.name.as_str()) {
                        declared_region = Some(unwrapped.name);
                    } else if let Some((schema, cap)) = unwrapped.split_owned_region() {
                        declared_region = Some(match cap {
                            Some(c) => format!("OwnedRegion<{schema}, {c}>"),
                            None => format!("OwnedRegion<{schema}>"),
                        });
                    }
                }
                if declared_region.is_none() {
                    declared_region = self.resolve_expr_region(init);
                }

                let init_affine = self.eval_expr_for_affine(init, false);
                if let Some(reg) = declared_region {
                    self.bind_region_var(vname.clone(), reg);
                }

                let resolved = declared_affine.or(init_affine);
                if let Some((kind, wrap)) = resolved {
                    let auto_drop = kind.default_auto_drop(is_using);
                    let is_empty_init = (wrap.is_optional_only()
                        && is_none_expr(init, &self.env.module.arena))
                        || (wrap.is_result() && is_err_expr(init, &self.env.module.arena));
                    if is_empty_init {
                        self.bind_affine(
                            vname,
                            SlotState::Empty {
                                kind,
                                wrap,
                                auto_drop,
                            },
                            span,
                        );
                    } else {
                        self.bind_affine(
                            vname,
                            SlotState::Live {
                                kind,
                                wrap,
                                auto_drop,
                                borrowed: false,
                                span,
                            },
                            span,
                        );
                    }
                } else {
                    self.bind_non_affine(vname);
                }
                false
            }
            Stmt::Assign { target, value, .. } => {
                let target_ident = match self
                    .env
                    .module
                    .arena
                    .expr(unwrap_grouped_expr(target, &self.env.module.arena))
                {
                    Expr::Ident(sym) => Some(self.env.module.arena.text.resolve(*sym).to_string()),
                    _ => None,
                };
                let target_slot: Option<(usize, AffineKind, WrapFlags, bool)> =
                    target_ident.as_deref().and_then(|tname| {
                        self.lookup_affine(tname).map(|(depth, st)| {
                            (depth, st.kind().clone(), st.wrap(), st.auto_drop())
                        })
                    });

                // Evaluate RHS first so `id = Step(r, move id);` moves the old value before rebinding.
                let rhs_affine = self.eval_expr_for_affine(value, false);

                if let Some(tname) = target_ident {
                    if let Some(reg) = self.resolve_expr_region(value) {
                        self.bind_region_var(tname.clone(), reg);
                    }
                    if let Some((depth, kind, wrap, auto_drop)) = target_slot {
                        if let Some(LocalSlot::Affine(SlotState::Live {
                            kind: prev_kind,
                            wrap: prev_wrap,
                            auto_drop: prev_auto,
                            borrowed,
                            ..
                        })) = self.scopes[depth].get(&tname)
                        {
                            if *borrowed {
                                self.diags.error(
                                    "DK-E316",
                                    "affine",
                                    format!(
                                        "cannot overwrite borrowed {} `{tname}` (`{}`)",
                                        prev_kind.label(),
                                        prev_wrap.display_with(prev_kind)
                                    ),
                                    span,
                                );
                            } else if !*prev_auto {
                                self.diags.error(
                                    "DK-E316",
                                    "affine",
                                    format!(
                                        "overwriting `{tname}` drops live {} `{}` without releasing/moving it first",
                                        prev_kind.label(),
                                        prev_wrap.display_with(prev_kind)
                                    ),
                                    span,
                                );
                            }
                        }

                        let is_empty_rhs = (wrap.is_optional_only()
                            && is_none_expr(value, &self.env.module.arena))
                            || (wrap.is_result() && is_err_expr(value, &self.env.module.arena));
                        if is_empty_rhs {
                            self.scopes[depth].insert(
                                tname,
                                LocalSlot::Affine(SlotState::Empty {
                                    kind,
                                    wrap,
                                    auto_drop,
                                }),
                            );
                        } else {
                            let (new_kind, new_wrap) = rhs_affine.unwrap_or((kind, wrap));
                            self.scopes[depth].insert(
                                tname,
                                LocalSlot::Affine(SlotState::Live {
                                    kind: new_kind,
                                    wrap: new_wrap,
                                    auto_drop,
                                    borrowed: false,
                                    span,
                                }),
                            );
                        }
                    } else if let Some((rhs_kind, rhs_wrap)) = rhs_affine {
                        let auto_drop = rhs_kind.default_auto_drop(false);
                        self.bind_affine(
                            tname,
                            SlotState::Live {
                                kind: rhs_kind,
                                wrap: rhs_wrap,
                                auto_drop,
                                borrowed: false,
                                span,
                            },
                            span,
                        );
                    }
                } else {
                    self.walk_expr(target);
                }
                false
            }
            Stmt::ExprStmt(expr) => {
                if let Some((kind, wrap)) = self.eval_expr_for_affine(expr, false) {
                    if !kind.is_page_flip() {
                        self.diags.error(
                            "DK-E316",
                            "affine",
                            format!(
                                "discarded {} `{}` without releasing/moving it",
                                kind.label(),
                                wrap.display_with(&kind)
                            ),
                            span,
                        );
                    }
                }
                false
            }
            Stmt::Return(opt_expr) => {
                if let Some(e) = opt_expr {
                    let _ = self.eval_expr_for_affine(e, true);
                }
                self.exit_scopes_from(0, span);
                true
            }
            Stmt::Break => {
                if let Some(loop_depth) = self.loop_stack.last().map(|l| l.scope_depth) {
                    self.exit_scopes_from(loop_depth, span);
                    let snapshot = self.scopes[..loop_depth].to_vec();
                    if let Some(lctx) = self.loop_stack.last_mut() {
                        lctx.break_states.push(snapshot);
                    }
                }
                true
            }
            Stmt::Continue => {
                if let Some((loop_depth, entry_scopes)) = self
                    .loop_stack
                    .last()
                    .map(|l| (l.scope_depth, l.entry_scopes.clone()))
                {
                    self.exit_scopes_from(loop_depth, span);
                    self.check_loop_back_edge(&entry_scopes, span);
                }
                true
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if self.env.module.arena.comptime_if_stmts.contains(&stmt_id) {
                    let selected = self
                        .env
                        .comptime_branches
                        .get(&stmt_id)
                        .copied()
                        .unwrap_or(true);
                    let branch = if selected { &then_body } else { &else_body };
                    self.push_scope();
                    let exited = self.check_stmts(branch);
                    self.pop_scope(!exited, span);
                    return exited;
                }

                let pre_cond_scopes = self.scopes.clone();
                let cond_res = self.eval_if_cond_for_pattern(cond, span);

                let after_cond_then = self.scopes.clone();
                let before_regions = self.region_scopes.clone();
                let before_defers = self.defer_scopes.clone();

                // Then branch
                self.push_scope();
                for cond_action in cond_res.then_actions {
                    match cond_action {
                        IfCondAction::BindThen {
                            name,
                            kind,
                            wrap,
                            span: bspan,
                        } => {
                            let auto_drop = kind.default_auto_drop(false);
                            if let AffineKind::OwnedRegion { name: ref rname }
                            | AffineKind::PageFlip { region: ref rname } = kind
                            {
                                self.bind_region_var(name.clone(), rname.clone());
                            }
                            self.bind_affine(
                                name,
                                SlotState::Live {
                                    kind,
                                    wrap,
                                    auto_drop,
                                    borrowed: false,
                                    span: bspan,
                                },
                                bspan,
                            );
                        }
                        IfCondAction::NarrowThenEmpty {
                            var_name,
                            err_binding,
                        } => {
                            if let Some((_, slot)) = self.lookup_affine_mut(&var_name) {
                                let kind = slot.kind().clone();
                                let wrap = slot.wrap();
                                let auto_drop = slot.auto_drop();
                                *slot = SlotState::Empty {
                                    kind,
                                    wrap,
                                    auto_drop,
                                };
                            }
                            if let Some(eb) = err_binding {
                                self.bind_non_affine(eb);
                            }
                        }
                    }
                }
                let then_exits = self.check_stmts(&then_body);
                self.pop_scope(!then_exits, span);
                let after_then = self.scopes.clone();

                // Else branch
                let else_entry = if cond_res.else_states.len() <= 1 {
                    cond_res
                        .else_states
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| after_cond_then.clone())
                } else {
                    self.join_branch_states(&pre_cond_scopes, &cond_res.else_states, span)
                };
                self.scopes = else_entry;
                self.region_scopes = before_regions.clone();
                self.defer_scopes = before_defers.clone();
                self.push_scope();
                let else_exits = self.check_stmts(&else_body);
                self.pop_scope(!else_exits, span);
                let after_else = self.scopes.clone();

                self.region_scopes = before_regions;
                self.defer_scopes = before_defers;

                match (then_exits, else_exits) {
                    (true, true) => {
                        self.scopes = after_cond_then;
                        true
                    }
                    (true, false) => {
                        self.scopes = after_else;
                        false
                    }
                    (false, true) => {
                        self.scopes = after_then;
                        false
                    }
                    (false, false) => {
                        self.scopes = self.join_branch_states(
                            &after_cond_then,
                            &[after_then, after_else],
                            span,
                        );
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
                let init_affine = self.eval_expr_for_affine(init, false);
                let vname = self.env.module.arena.text.resolve(var).to_string();

                let before_scopes = self.scopes.clone();
                let before_regions = self.region_scopes.clone();
                let before_defers = self.defer_scopes.clone();

                // With body (when optional init is present)
                self.push_scope();
                if let Some((kind, wrap)) = init_affine {
                    let bound_wrap = if wrap.is_optional_only() {
                        wrap.unwrap_optional()
                    } else {
                        wrap
                    };
                    let auto_drop = kind.default_auto_drop(false);
                    if let AffineKind::OwnedRegion { name: ref rname }
                    | AffineKind::PageFlip { region: ref rname } = kind
                    {
                        self.bind_region_var(vname.clone(), rname.clone());
                    }
                    self.bind_affine(
                        vname,
                        SlotState::Live {
                            kind,
                            wrap: bound_wrap,
                            auto_drop,
                            borrowed: false,
                            span,
                        },
                        span,
                    );
                } else {
                    self.bind_non_affine(vname);
                }
                let body_exits = self.check_stmts(&body);
                self.pop_scope(!body_exits, span);
                let after_body = self.scopes.clone();

                // Else branch (when optional init is none)
                self.scopes = before_scopes.clone();
                self.region_scopes = before_regions.clone();
                self.defer_scopes = before_defers.clone();
                self.push_scope();
                let else_exits = self.check_stmts(&else_body);
                self.pop_scope(!else_exits, span);
                let after_else = self.scopes.clone();

                self.region_scopes = before_regions;
                self.defer_scopes = before_defers;

                match (body_exits, else_exits) {
                    (true, true) => {
                        self.scopes = before_scopes;
                        true
                    }
                    (true, false) => {
                        self.scopes = after_else;
                        false
                    }
                    (false, true) => {
                        self.scopes = after_body;
                        false
                    }
                    (false, false) => {
                        self.scopes = self.join_branch_states(
                            &before_scopes,
                            &[after_body, after_else],
                            span,
                        );
                        false
                    }
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                let scrut_wrapped = self.consume_wrapped_scrutinee(scrutinee);
                let is_exhaustive = self.switch_is_exhaustive(
                    scrutinee,
                    scrut_wrapped.as_ref().map(|(_, w)| *w),
                    arms.iter().map(|a| &a.pattern),
                );

                let before_scopes = self.scopes.clone();
                let before_regions = self.region_scopes.clone();
                let before_defers = self.defer_scopes.clone();

                let mut non_exiting_states = Vec::new();
                let mut all_exit = is_exhaustive && !arms.is_empty();

                for arm in &arms {
                    self.scopes = before_scopes.clone();
                    self.region_scopes = before_regions.clone();
                    self.defer_scopes = before_defers.clone();
                    self.push_scope();
                    self.bind_switch_pattern(&arm.pattern, scrut_wrapped.as_ref(), arm.span);
                    let arm_exits = self.check_stmts(&arm.body);
                    self.pop_scope(!arm_exits, arm.span);
                    if arm_exits {
                        continue;
                    }
                    all_exit = false;
                    non_exiting_states.push(self.scopes.clone());
                }

                if !is_exhaustive {
                    all_exit = false;
                    non_exiting_states.push(before_scopes.clone());
                }

                self.region_scopes = before_regions;
                self.defer_scopes = before_defers;

                if all_exit {
                    self.scopes = before_scopes;
                    true
                } else {
                    self.scopes =
                        self.join_branch_states(&before_scopes, &non_exiting_states, span);
                    false
                }
            }
            Stmt::While { cond, body } => {
                let before = self.scopes.clone();
                let cond_res = self.eval_if_cond_for_pattern(cond, span);
                self.check_loop_cond_no_consume(&before, span);
                self.scopes = before;
                self.check_loop_body_with_cond_binds(&body, None, &cond_res.then_actions, span);
                false
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                self.push_scope();
                if let Some(i) = init {
                    self.check_stmt(i);
                }
                let before = self.scopes.clone();
                if let Some(c) = cond {
                    self.walk_expr(c);
                    self.check_loop_cond_no_consume(&before, span);
                    self.scopes = before;
                }
                self.check_loop_body(&body, step, span);
                self.pop_scope(true, span);
                false
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                self.walk_expr(start);
                self.walk_expr(end);
                self.push_scope();
                let vname = self.env.module.arena.text.resolve(var).to_string();
                self.bind_non_affine(vname);
                self.check_loop_body(&body, None, span);
                self.pop_scope(true, span);
                false
            }
            Stmt::Foreach {
                parallel,
                var,
                region_expr,
                reductions: _,
                body,
            } => {
                self.walk_expr(region_expr);
                let prev_par = self.parallel_scope_depth;
                self.push_scope();
                if parallel && prev_par.is_none() {
                    self.parallel_scope_depth = Some(self.scopes.len() - 1);
                }
                let vname = self.env.module.arena.text.resolve(var).to_string();
                self.bind_non_affine(vname);
                self.check_loop_body(&body, None, span);
                self.pop_scope(true, span);
                self.parallel_scope_depth = prev_par;
                false
            }
            Stmt::Parallel(stmts) => {
                let prev_par = self.parallel_scope_depth;
                self.push_scope();
                if prev_par.is_none() {
                    self.parallel_scope_depth = Some(self.scopes.len() - 1);
                }
                let exited = self.check_stmts(&stmts);
                self.pop_scope(!exited, span);
                self.parallel_scope_depth = prev_par;
                false
            }
            Stmt::Snapshot { region_expr, body } => {
                self.walk_expr(region_expr);
                self.push_scope();
                let exited = self.check_stmts(&body);
                self.pop_scope(!exited, span);
                exited
            }
            Stmt::Defer { body } => {
                if let Some(top) = self.defer_scopes.last_mut() {
                    top.push((body, span));
                }
                false
            }
            Stmt::GhostBlock(_) => false,
        }
    }

    fn check_loop_cond_no_consume(&mut self, before: &[ScopeMap], span: Span) {
        for (depth, prev_frame) in before.iter().enumerate() {
            for (name, prev_slot) in prev_frame {
                if let LocalSlot::Affine(SlotState::Live {
                    kind: prev_kind,
                    wrap: prev_wrap,
                    borrowed: false,
                    ..
                }) = prev_slot
                {
                    let still_live = matches!(
                        self.scopes[depth].get(name),
                        Some(LocalSlot::Affine(SlotState::Live { .. }))
                    );
                    if !still_live {
                        self.diags.error(
                            "DK-E315",
                            "affine",
                            format!(
                                "loop condition cannot consume outer {} `{name}` (`{}`) across iterations",
                                prev_kind.label(),
                                prev_wrap.display_with(prev_kind)
                            ),
                            span,
                        );
                    }
                }
            }
        }
    }

    fn check_loop_back_edge(&mut self, entry_scopes: &[ScopeMap], span: Span) {
        for (depth, prev_frame) in entry_scopes.iter().enumerate() {
            for (name, prev_slot) in prev_frame {
                match prev_slot {
                    LocalSlot::Affine(SlotState::Live {
                        kind: prev_kind,
                        wrap: prev_wrap,
                        borrowed: false,
                        ..
                    }) => {
                        let still_live = matches!(
                            self.scopes[depth].get(name),
                            Some(LocalSlot::Affine(SlotState::Live { .. }))
                        );
                        if !still_live {
                            self.diags.error(
                                "DK-E315",
                                "affine",
                                format!(
                                    "{} `{name}` (`{}`) is moved inside a loop without being rebound before the next iteration",
                                    prev_kind.label(),
                                    prev_wrap.display_with(prev_kind)
                                ),
                                span,
                            );
                        }
                    }
                    LocalSlot::Affine(SlotState::Empty { .. } | SlotState::Moved { .. }) => {
                        if let Some(LocalSlot::Affine(SlotState::Live {
                            kind: cur_kind,
                            wrap: cur_wrap,
                            auto_drop: false,
                            borrowed: false,
                            ..
                        })) = self.scopes[depth].get(name)
                        {
                            self.diags.error(
                                "DK-E316",
                                "affine",
                                format!(
                                    "{} `{name}` (`{}`) is assigned inside a loop without being consumed before the next iteration (subsequent iteration would overwrite and leak it)",
                                    cur_kind.label(),
                                    cur_wrap.display_with(cur_kind)
                                ),
                                span,
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn check_loop_body(&mut self, body: &[StmtId], step: Option<StmtId>, span: Span) {
        self.check_loop_body_with_cond_binds(body, step, &[], span);
    }

    fn check_loop_body_with_cond_binds(
        &mut self,
        body: &[StmtId],
        step: Option<StmtId>,
        cond_binds: &[IfCondAction],
        span: Span,
    ) {
        let before = self.scopes.clone();
        let before_regions = self.region_scopes.clone();
        let before_defers = self.defer_scopes.clone();
        let loop_depth = self.scopes.len();

        self.loop_stack.push(LoopCtx {
            scope_depth: loop_depth,
            entry_scopes: before.clone(),
            break_states: Vec::new(),
        });

        self.push_scope();
        for action in cond_binds {
            if let IfCondAction::BindThen {
                name,
                kind,
                wrap,
                span: bspan,
            } = action
            {
                let auto_drop = kind.default_auto_drop(false);
                self.bind_affine(
                    name.clone(),
                    SlotState::Live {
                        kind: kind.clone(),
                        wrap: *wrap,
                        auto_drop,
                        borrowed: false,
                        span: *bspan,
                    },
                    *bspan,
                );
            }
        }
        let body_exits = self.check_stmts(body);
        if !body_exits {
            if let Some(st) = step {
                self.check_stmt(st);
            }
            self.pop_scope(true, span);
            self.check_loop_back_edge(&before, span);
        } else {
            self.pop_scope(false, span);
        }

        let post_body = (!body_exits).then(|| self.scopes.clone());
        let lctx = self.loop_stack.pop().unwrap();
        self.region_scopes = before_regions;
        self.defer_scopes = before_defers;

        let mut exit_states = Vec::with_capacity(2 + lctx.break_states.len());
        exit_states.push(before.clone());
        if let Some(pb) = post_body {
            exit_states.push(pb);
        }
        exit_states.extend(lctx.break_states);
        self.scopes = self.join_branch_states(&before, &exit_states, span);
    }

    fn join_branch_states(
        &mut self,
        before: &[ScopeMap],
        branches: &[Vec<ScopeMap>],
        span: Span,
    ) -> Vec<ScopeMap> {
        let mut joined = before.to_vec();
        for (depth, prev_frame) in before.iter().enumerate() {
            for (name, prev_slot) in prev_frame {
                let LocalSlot::Affine(prev_st) = prev_slot else {
                    continue;
                };
                let mut any_live = false;
                let mut any_moved = false;
                let mut any_empty = false;
                let mut live_sample: Option<(AffineKind, WrapFlags, bool, bool, Span)> = None;
                let mut moved_span = span;

                for br in branches {
                    if let Some(LocalSlot::Affine(st)) = br.get(depth).and_then(|f| f.get(name)) {
                        match st {
                            SlotState::Live {
                                kind,
                                wrap,
                                auto_drop,
                                borrowed,
                                span: lspan,
                            } => {
                                any_live = true;
                                live_sample =
                                    Some((kind.clone(), *wrap, *auto_drop, *borrowed, *lspan));
                            }
                            SlotState::Empty { .. } => {
                                any_empty = true;
                            }
                            SlotState::Moved { moved_at, .. } => {
                                any_moved = true;
                                moved_span = *moved_at;
                            }
                        }
                    }
                }

                let prev_kind = prev_st.kind().clone();
                let prev_wrap = prev_st.wrap();
                let prev_auto = prev_st.auto_drop();

                if any_live && any_moved {
                    if let Some((ref kind, wrap, auto_drop, borrowed, _)) = live_sample {
                        if !auto_drop && !borrowed {
                            self.diags.error(
                                "DK-E316",
                                "affine",
                                format!(
                                    "{} `{name}` (`{}`) is consumed on one branch but remains live on another",
                                    kind.label(),
                                    wrap.display_with(kind)
                                ),
                                span,
                            );
                        }
                    }
                    joined[depth].insert(
                        name.clone(),
                        LocalSlot::Affine(SlotState::Moved {
                            kind: prev_kind,
                            wrap: prev_wrap,
                            auto_drop: prev_auto,
                            moved_at: moved_span,
                        }),
                    );
                } else if any_live && any_empty {
                    // `Empty` only arises for wrapped (`T?` / `T ! E`) affine values known to be
                    // `none`/`err`; joining with `Live` yields a valid wrapped `Live` value that
                    // must still be unwrapped/consumed before scope exit.
                    if let Some((kind, wrap, auto_drop, borrowed, lspan)) = live_sample {
                        joined[depth].insert(
                            name.clone(),
                            LocalSlot::Affine(SlotState::Live {
                                kind,
                                wrap,
                                auto_drop,
                                borrowed,
                                span: lspan,
                            }),
                        );
                    }
                } else if any_moved {
                    joined[depth].insert(
                        name.clone(),
                        LocalSlot::Affine(SlotState::Moved {
                            kind: prev_kind,
                            wrap: prev_wrap,
                            auto_drop: prev_auto,
                            moved_at: moved_span,
                        }),
                    );
                } else if any_live {
                    if let Some((kind, wrap, auto_drop, borrowed, lspan)) = live_sample {
                        joined[depth].insert(
                            name.clone(),
                            LocalSlot::Affine(SlotState::Live {
                                kind,
                                wrap,
                                auto_drop,
                                borrowed,
                                span: lspan,
                            }),
                        );
                    }
                } else if any_empty {
                    joined[depth].insert(
                        name.clone(),
                        LocalSlot::Affine(SlotState::Empty {
                            kind: prev_kind,
                            wrap: prev_wrap,
                            auto_drop: prev_auto,
                        }),
                    );
                }
            }
        }
        joined
    }

    fn eval_if_cond_for_pattern(&mut self, cond: ExprId, stmt_span: Span) -> IfCondResult {
        let u = unwrap_grouped_expr(cond, &self.env.module.arena);
        match self.env.module.arena.expr(u).clone() {
            Expr::Binary {
                op: BinaryOp::And,
                lhs,
                rhs,
            } => {
                let mut lhs_res = self.eval_if_cond_for_pattern(lhs, stmt_span);
                for action in &lhs_res.then_actions {
                    if let IfCondAction::BindThen {
                        name,
                        kind,
                        wrap,
                        span,
                    } = action
                    {
                        if !kind.default_auto_drop(false) {
                            self.diags.error(
                                "DK-E316",
                                "affine",
                                format!(
                                    "affine binding `{name}` (`{}`) on the left-hand side of `&&` leaks if the right-hand side evaluates to `false`",
                                    wrap.display_with(kind)
                                ),
                                *span,
                            );
                        }
                    }
                }
                let rhs_res = self.eval_if_cond_for_pattern(rhs, stmt_span);
                lhs_res.then_actions.extend(rhs_res.then_actions);
                lhs_res.else_states.extend(rhs_res.else_states);
                lhs_res
            }
            Expr::IsPattern {
                scrutinee,
                kind,
                binding,
            } => match kind {
                PatternKind::Some => {
                    let mut then_actions = Vec::new();
                    if let Some((akind, wrap)) = self.eval_expr_for_affine(scrutinee, false) {
                        if wrap.is_optional_only() {
                            if let Some(bsym) = binding {
                                let bname = self.env.module.arena.text.resolve(bsym).to_string();
                                then_actions.push(IfCondAction::BindThen {
                                    name: bname,
                                    kind: akind,
                                    wrap: wrap.unwrap_optional(),
                                    span: self.env.module.arena.expr_span(u),
                                });
                            } else if !akind.is_page_flip() {
                                self.diags.error(
                                    "DK-E316",
                                    "affine",
                                    format!(
                                        "pattern match on `{}` discards live {} without binding `var ...`",
                                        wrap.display_with(&akind),
                                        akind.label()
                                    ),
                                    stmt_span,
                                );
                            }
                        }
                    }
                    IfCondResult {
                        then_actions,
                        else_states: vec![self.scopes.clone()],
                    }
                }
                PatternKind::Ok => {
                    let mut then_actions = Vec::new();
                    if let Some((akind, wrap)) = self.eval_expr_for_affine(scrutinee, false) {
                        if wrap.is_result() {
                            if let Some(bsym) = binding {
                                let bname = self.env.module.arena.text.resolve(bsym).to_string();
                                then_actions.push(IfCondAction::BindThen {
                                    name: bname,
                                    kind: akind,
                                    wrap: wrap.unwrap_result(),
                                    span: self.env.module.arena.expr_span(u),
                                });
                            } else if !akind.is_page_flip() {
                                self.diags.error(
                                    "DK-E316",
                                    "affine",
                                    format!(
                                        "pattern match on `{}` discards live {} without binding `var ...`",
                                        wrap.display_with(&akind),
                                        akind.label()
                                    ),
                                    stmt_span,
                                );
                            }
                        }
                    }
                    IfCondResult {
                        then_actions,
                        else_states: vec![self.scopes.clone()],
                    }
                }
                PatternKind::Err => {
                    let mut then_actions = Vec::new();
                    let su = unwrap_grouped_expr(scrutinee, &self.env.module.arena);
                    if let Expr::Ident(sym) = self.env.module.arena.expr(su) {
                        let name = self.env.module.arena.text.resolve(*sym).to_string();
                        if let Some((_, wrap)) =
                            self.borrow_affine(&name, self.env.module.arena.expr_span(su))
                        {
                            if wrap.is_result() {
                                then_actions.push(IfCondAction::NarrowThenEmpty {
                                    var_name: name,
                                    err_binding: binding
                                        .map(|s| self.env.module.arena.text.resolve(s).to_string()),
                                });
                            }
                        }
                    } else if let Some((akind, wrap)) = self.eval_expr_for_affine(scrutinee, false)
                    {
                        if !akind.is_page_flip() {
                            self.diags.error(
                                "DK-E316",
                                "affine",
                                format!(
                                    "pattern match `is err` on temporary `{}` discards its ok {}",
                                    wrap.display_with(&akind),
                                    akind.label()
                                ),
                                stmt_span,
                            );
                        }
                    }
                    IfCondResult {
                        then_actions,
                        else_states: vec![self.scopes.clone()],
                    }
                }
            },
            _ => {
                let mut then_actions = Vec::new();
                if let Expr::Call { callee, args } = self.env.module.arena.expr(u).clone() {
                    let has_affine_out = args.iter().any(|&arg_id| {
                        matches!(self.env.module.arena.expr(arg_id), Expr::OutVar(_))
                            && self
                                .env
                                .expr_types
                                .get(&arg_id)
                                .and_then(|t| self.env.extract_affine(t))
                                .is_some()
                    });
                    if has_affine_out {
                        self.walk_expr(callee);
                        for arg_id in args {
                            if let Expr::OutVar(sym) = self.env.module.arena.expr(arg_id) {
                                if let Some((akind, wrap)) = self
                                    .env
                                    .expr_types
                                    .get(&arg_id)
                                    .and_then(|t| self.env.extract_affine(t))
                                {
                                    let bname =
                                        self.env.module.arena.text.resolve(*sym).to_string();
                                    then_actions.push(IfCondAction::BindThen {
                                        name: bname,
                                        kind: akind,
                                        wrap,
                                        span: self.env.module.arena.expr_span(arg_id),
                                    });
                                    continue;
                                }
                            }
                            self.walk_expr(arg_id);
                        }
                        return IfCondResult {
                            then_actions,
                            else_states: vec![self.scopes.clone()],
                        };
                    }
                }
                self.walk_expr(u);
                IfCondResult {
                    then_actions,
                    else_states: vec![self.scopes.clone()],
                }
            }
        }
    }

    fn consume_wrapped_scrutinee(&mut self, scrutinee: ExprId) -> Option<(AffineKind, WrapFlags)> {
        let su = unwrap_grouped_or_move_expr(scrutinee, &self.env.module.arena);
        if let Expr::Ident(sym) = self.env.module.arena.expr(su) {
            let name = self.env.module.arena.text.resolve(*sym).to_string();
            let is_wrapped = self
                .lookup_affine(&name)
                .is_some_and(|(_, st)| !st.wrap().is_direct());
            if is_wrapped {
                return self.consume_affine(&name, self.env.module.arena.expr_span(su));
            }
        }
        let prod = self.eval_expr_for_affine(scrutinee, false);
        if let Some((kind, wrap)) = prod {
            if !wrap.is_direct() {
                return Some((kind, wrap));
            }
            if !kind.is_page_flip() {
                self.diags.error(
                    "DK-E316",
                    "affine",
                    format!(
                        "switching on direct {} `{}` discards it",
                        kind.label(),
                        kind.display()
                    ),
                    self.env.module.arena.expr_span(su),
                );
            }
        }
        None
    }

    fn switch_is_exhaustive<'p, I>(
        &self,
        scrutinee: ExprId,
        wrapped: Option<WrapFlags>,
        patterns: I,
    ) -> bool
    where
        I: Iterator<Item = &'p SwitchPattern>,
    {
        let mut has_default = false;
        let mut has_some = false;
        let mut has_none = false;
        let mut has_ok = false;
        let mut has_err = false;
        let mut has_true = false;
        let mut has_false = false;
        for pat in patterns {
            match pat {
                SwitchPattern::Default => has_default = true,
                SwitchPattern::Some(_) => has_some = true,
                SwitchPattern::None => has_none = true,
                SwitchPattern::Ok(_) => has_ok = true,
                SwitchPattern::Err(_) => has_err = true,
                SwitchPattern::Expr(eid) => match self.env.module.arena.expr(*eid) {
                    Expr::BoolLit(true) => has_true = true,
                    Expr::BoolLit(false) => has_false = true,
                    _ => {}
                },
            }
        }
        if has_default {
            return true;
        }
        if let Some(w) = wrapped {
            if w.is_result() && has_ok && has_err {
                return true;
            }
            if w.is_optional_only() && has_some && has_none {
                return true;
            }
        }
        if let Some(ty) = self.env.expr_types.get(&scrutinee) {
            let unwrapped = unwrap_alias_type_ref(ty, self.env.aliases);
            if unwrapped.error_ty.is_some() && has_ok && has_err {
                return true;
            }
            if unwrapped.optional && has_some && has_none {
                return true;
            }
            if unwrapped.name == "bool" && has_true && has_false {
                return true;
            }
            if self.env.enum_names.contains(&unwrapped.name) {
                return true;
            }
        }
        false
    }

    fn bind_switch_pattern(
        &mut self,
        pattern: &SwitchPattern,
        scrut_wrapped: Option<&(AffineKind, WrapFlags)>,
        arm_span: Span,
    ) {
        match pattern {
            SwitchPattern::Some(binding) => {
                if let Some((kind, wrap)) = scrut_wrapped {
                    if wrap.is_optional_only() {
                        if let Some(bsym) = binding {
                            let bname = self.env.module.arena.text.resolve(*bsym).to_string();
                            let auto_drop = kind.default_auto_drop(false);
                            if let AffineKind::OwnedRegion { name: ref rname }
                            | AffineKind::PageFlip { region: ref rname } = kind
                            {
                                self.bind_region_var(bname.clone(), rname.clone());
                            }
                            self.bind_affine(
                                bname,
                                SlotState::Live {
                                    kind: kind.clone(),
                                    wrap: wrap.unwrap_optional(),
                                    auto_drop,
                                    borrowed: false,
                                    span: arm_span,
                                },
                                arm_span,
                            );
                        } else if !kind.is_page_flip() {
                            self.diags.error(
                                "DK-E316",
                                "affine",
                                format!(
                                    "`case some` ignores live {} `{}` without binding `var ...`",
                                    kind.label(),
                                    kind.display()
                                ),
                                arm_span,
                            );
                        }
                        return;
                    }
                }
                if let Some(bsym) = binding {
                    self.bind_non_affine(self.env.module.arena.text.resolve(*bsym).to_string());
                }
            }
            SwitchPattern::Ok(binding) => {
                if let Some((kind, wrap)) = scrut_wrapped {
                    if wrap.is_result() {
                        if let Some(bsym) = binding {
                            let bname = self.env.module.arena.text.resolve(*bsym).to_string();
                            let auto_drop = kind.default_auto_drop(false);
                            if let AffineKind::OwnedRegion { name: ref rname }
                            | AffineKind::PageFlip { region: ref rname } = kind
                            {
                                self.bind_region_var(bname.clone(), rname.clone());
                            }
                            self.bind_affine(
                                bname,
                                SlotState::Live {
                                    kind: kind.clone(),
                                    wrap: wrap.unwrap_result(),
                                    auto_drop,
                                    borrowed: false,
                                    span: arm_span,
                                },
                                arm_span,
                            );
                        } else if !kind.is_page_flip() {
                            self.diags.error(
                                "DK-E316",
                                "affine",
                                format!(
                                    "`case ok` ignores live {} `{}` without binding `var ...`",
                                    kind.label(),
                                    kind.display()
                                ),
                                arm_span,
                            );
                        }
                        return;
                    }
                }
                if let Some(bsym) = binding {
                    self.bind_non_affine(self.env.module.arena.text.resolve(*bsym).to_string());
                }
            }
            SwitchPattern::Err(Some(bsym)) => {
                self.bind_non_affine(self.env.module.arena.text.resolve(*bsym).to_string());
            }
            SwitchPattern::Expr(pat) => self.walk_expr(*pat),
            SwitchPattern::Err(None) | SwitchPattern::None | SwitchPattern::Default => {}
        }
    }

    /// Evaluates an expression in a value-producing position (init, assign RHS, return, move arg,
    /// or statement). When `explicit_move` is `true`, bare `[PageFlip]` identifiers are also moved;
    /// otherwise bare `[PageFlip]` identifiers are only borrowed unless wrapped in `Expr::Move`.
    fn eval_expr_for_affine(
        &mut self,
        expr_id: ExprId,
        explicit_move: bool,
    ) -> Option<(AffineKind, WrapFlags)> {
        let u = unwrap_grouped_expr(expr_id, &self.env.module.arena);
        let span = self.env.module.arena.expr_span(u);
        match self.env.module.arena.expr(u).clone() {
            Expr::Move(inner) => self.eval_expr_for_affine(inner, true),
            Expr::Ident(sym) => {
                let name = self.env.module.arena.text.resolve(sym).to_string();
                let slot_kind = self.lookup_affine(&name).map(|(_, st)| st.kind().clone());
                if let Some(kind) = slot_kind {
                    if kind.is_page_flip() && !explicit_move {
                        return self.borrow_affine(&name, span);
                    }
                    return self.consume_affine(&name, span);
                }
                None
            }
            Expr::OkVal(Some(inner)) => {
                let (kind, wrap) = self.eval_expr_for_affine(inner, explicit_move)?;
                Some((kind, wrap.with_result()))
            }
            Expr::ErrVal(inner) => {
                self.walk_expr(inner);
                None
            }
            Expr::Try(inner) => {
                let prod = self.eval_expr_for_affine(inner, explicit_move);
                self.check_early_return_leaks(span);
                prod.map(|(kind, wrap)| (kind, wrap.unwrap_result()))
            }
            Expr::Binary {
                op: BinaryOp::Coalesce,
                lhs,
                rhs,
            } => {
                let lhs_prod = self.eval_expr_for_affine(lhs, explicit_move);
                let after_lhs = self.scopes.clone();
                let rhs_prod = self.eval_expr_for_affine(rhs, explicit_move);
                let after_rhs = self.scopes.clone();
                self.scopes =
                    self.join_branch_states(&after_lhs, &[after_lhs.clone(), after_rhs], span);
                lhs_prod
                    .map(|(kind, wrap)| (kind, wrap.unwrap_optional()))
                    .or(rhs_prod)
            }
            Expr::Switch { scrutinee, arms } => {
                let scrut_wrapped = self.consume_wrapped_scrutinee(scrutinee);
                let before_scopes = self.scopes.clone();
                let before_regions = self.region_scopes.clone();
                let before_defers = self.defer_scopes.clone();

                let mut arm_states = Vec::with_capacity(arms.len());
                let mut produced: Option<(AffineKind, WrapFlags)> = None;
                for arm in &arms {
                    self.scopes = before_scopes.clone();
                    self.region_scopes = before_regions.clone();
                    self.defer_scopes = before_defers.clone();
                    self.push_scope();
                    self.bind_switch_pattern(&arm.pattern, scrut_wrapped.as_ref(), arm.span);
                    if let Some(p) = self.eval_expr_for_affine(arm.value, explicit_move) {
                        if produced.is_none() {
                            produced = Some(p);
                        }
                    }
                    self.pop_scope(true, arm.span);
                    arm_states.push(self.scopes.clone());
                }
                self.region_scopes = before_regions;
                self.defer_scopes = before_defers;
                if !arm_states.is_empty() {
                    self.scopes = self.join_branch_states(&before_scopes, &arm_states, span);
                }
                produced
            }
            Expr::Call { callee, args } => self.check_call_expr(u, callee, &args, span),
            _ => {
                self.walk_expr(u);
                None
            }
        }
    }

    fn check_call_expr(
        &mut self,
        call_expr_id: ExprId,
        callee: ExprId,
        args: &[ExprId],
        call_span: Span,
    ) -> Option<(AffineKind, WrapFlags)> {
        let cu = unwrap_grouped_expr(callee, &self.env.module.arena);

        if let Expr::Field { base, field } = self.env.module.arena.expr(cu).clone() {
            let method = self.env.module.arena.text.resolve(field).to_string();

            // `OwnedRegion<Schema, Cap>.Init()`, `OwnedRegion__S__C.Init()`, or `[PageFlip] R.Init()`
            if method == "Init" {
                for &a in args {
                    self.walk_expr(a);
                }
                if let Some(kind) = self.resolve_init_affine_kind(base) {
                    return Some((kind, WrapFlags::direct()));
                }
                return self
                    .env
                    .expr_types
                    .get(&call_expr_id)
                    .and_then(|t| self.env.extract_affine(t));
            }

            // `island.Drop()` on `OwnedRegion`
            if method == "Drop" {
                let bu = unwrap_grouped_expr(base, &self.env.module.arena);
                if let Expr::Ident(sym) = self.env.module.arena.expr(bu) {
                    let name = self.env.module.arena.text.resolve(*sym).to_string();
                    if self
                        .lookup_affine(&name)
                        .is_some_and(|(_, st)| st.kind().is_owned_region())
                    {
                        if let Some((kind, wrap)) = self.consume_affine(&name, call_span) {
                            if !wrap.is_direct() {
                                self.diags.error(
                                    "DK-E316",
                                    "affine",
                                    format!(
                                        "cannot call `Drop()` on wrapped {} `{name}` (`{}`); unwrap it first",
                                        kind.label(),
                                        wrap.display_with(&kind)
                                    ),
                                    call_span,
                                );
                            }
                        }
                        for &a in args {
                            self.walk_expr(a);
                        }
                        return None;
                    }
                } else {
                    let base_is_island = self
                        .env
                        .expr_types
                        .get(&bu)
                        .and_then(|t| self.env.extract_affine(t))
                        .is_some_and(|(k, _)| k.is_owned_region())
                        || self.resolve_expr_region(base).is_some_and(|r| {
                            r.starts_with("OwnedRegion")
                                || self.env.owned_island_regions.contains(r.as_str())
                        });
                    if base_is_island {
                        let _ = self.eval_expr_for_affine(base, false);
                        for &a in args {
                            self.walk_expr(a);
                        }
                        return None;
                    }
                }
                // Not an `OwnedRegion`: fall through to normal method resolution below.
            }

            let reg_name = self.resolve_expr_region(base);

            // `r.AcquireOwned()` / `r.TryAcquireOwned()` (and `*Default` variants)
            if matches!(
                method.as_str(),
                "AcquireOwned"
                    | "AcquireOwnedDefault"
                    | "TryAcquireOwned"
                    | "TryAcquireOwnedDefault"
            ) {
                self.walk_expr(base);
                for &a in args {
                    self.walk_expr(a);
                }
                let is_try = matches!(
                    method.as_str(),
                    "TryAcquireOwned" | "TryAcquireOwnedDefault"
                );
                let wrap = if is_try {
                    WrapFlags::optional()
                } else {
                    WrapFlags::direct()
                };
                if let Some(rname) = reg_name {
                    return Some((AffineKind::OwnedId { region: rname }, wrap));
                }
                if let Some((kind, ewrap)) = self
                    .env
                    .expr_types
                    .get(&call_expr_id)
                    .and_then(|t| self.env.extract_affine(t))
                {
                    return Some((kind, ewrap));
                }
                return None;
            }

            // `r.Release(move id)`
            if method == "Release" {
                self.walk_expr(base);
                if let Some(&first_arg) = args.first() {
                    let au = unwrap_grouped_or_move_expr(first_arg, &self.env.module.arena);
                    let arg_span = self.env.module.arena.expr_span(au);
                    if let Expr::Ident(hsym) = self.env.module.arena.expr(au) {
                        let hname = self.env.module.arena.text.resolve(*hsym).to_string();
                        if self.lookup_affine(&hname).is_some() {
                            if let Some((kind, wrap)) = self.consume_affine(&hname, arg_span) {
                                if !wrap.is_direct() {
                                    self.diags.error(
                                        "DK-E316",
                                        "affine",
                                        format!(
                                            "cannot `Release` wrapped {} `{hname}` (`{}`); unwrap it first",
                                            kind.label(),
                                            wrap.display_with(&kind)
                                        ),
                                        call_span,
                                    );
                                }
                                if let (
                                    AffineKind::OwnedId { region: id_reg },
                                    Some(ref recv_reg),
                                ) = (&kind, &reg_name)
                                {
                                    if self.env.region_names.contains(id_reg.as_str())
                                        && self.env.region_names.contains(recv_reg.as_str())
                                        && id_reg != recv_reg
                                    {
                                        self.diags.error(
                                            "DK-E316",
                                            "affine",
                                            format!(
                                                "cannot call `{recv_reg}.Release` with handle `{hname}` belonging to region `{id_reg}`"
                                            ),
                                            call_span,
                                        );
                                    }
                                }
                            }
                        } else {
                            self.walk_expr(first_arg);
                        }
                    } else {
                        let _ = self.eval_expr_for_affine(first_arg, true);
                    }
                }
                for &a in args.iter().skip(1) {
                    self.walk_expr(a);
                }
                return None;
            }

            // `[PageFlip]` zero-copy transfer: `dst.PageFlip(move src)` (dst stays Live, src -> Moved)
            if method == "PageFlip" {
                self.walk_expr(base);
                if let Some(&first_arg) = args.first() {
                    let au = unwrap_grouped_or_move_expr(first_arg, &self.env.module.arena);
                    let arg_span = self.env.module.arena.expr_span(au);
                    if let Expr::Ident(sym) = self.env.module.arena.expr(au) {
                        let sname = self.env.module.arena.text.resolve(*sym).to_string();
                        if self.lookup_affine(&sname).is_some() {
                            let _ = self.consume_affine(&sname, arg_span);
                        } else {
                            self.walk_expr(first_arg);
                        }
                    } else {
                        let _ = self.eval_expr_for_affine(first_arg, true);
                    }
                }
                for &a in args.iter().skip(1) {
                    self.walk_expr(a);
                }
                return None;
            }

            // `[PageFlip]` swap: `dst.PageFlipSwap(ref other)` (both stay Live, reject if either Moved)
            if method == "PageFlipSwap" {
                self.walk_expr(base);
                for &a in args {
                    self.walk_expr(a);
                }
                return None;
            }

            // Built-in region operations that borrow receiver and arguments (`TryGet`, `Get`, `Spawn`, etc.)
            if matches!(
                method.as_str(),
                "TryGet"
                    | "TryGetAt"
                    | "Get"
                    | "Spawn"
                    | "SpawnDefault"
                    | "TrySpawn"
                    | "TrySpawnDefault"
                    | "Destroy"
                    | "Compact"
                    | "SweepOrphans"
                    | "Rollback"
                    | "Intern"
                    | "TryIntern"
                    | "Find"
                    | "FreezeBase"
                    | "FlushDeltas"
                    | "DiscardDeltas"
            ) && reg_name.is_some()
            {
                self.walk_expr(base);
                for &a in args {
                    self.walk_expr(a);
                }
                return None;
            }

            // `Channel<OwnedId<R>, Cap>.Send(move id)` / `.TrySend(move id)`
            // Note: `TrySend(move id)` returns `OwnedId<R>?` (`none` on enqueue success,
            // `some(id)` on full ring), so returning its affine optional type ensures
            // zero-leak ownership transfer when checked with `is some var unsent` or `??`.
            let base_u = unwrap_grouped_expr(base, &self.env.module.arena);
            if matches!(method.as_str(), "Send" | "TrySend")
                && self
                    .env
                    .expr_types
                    .get(&base_u)
                    .or_else(|| self.env.expr_types.get(&base))
                    .is_some_and(|t| unwrap_alias_type_ref(t, self.env.aliases).name == "Channel")
            {
                self.walk_expr(base);
                if let Some(&first_arg) = args.first() {
                    let _ = self.eval_expr_for_affine(first_arg, true);
                }
                for &a in args.iter().skip(1) {
                    self.walk_expr(a);
                }
                return self
                    .env
                    .expr_types
                    .get(&call_expr_id)
                    .and_then(|t| self.env.extract_affine(t));
            }

            // `implement Interface for Target` method call
            let recv_ty = reg_name.or_else(|| {
                self.env
                    .expr_types
                    .get(&base)
                    .map(|t| unwrap_alias_type_ref(t, self.env.aliases).name)
            });
            self.walk_expr(base);
            if let Some(target_ty) = recv_ty {
                if let Some(&meth_decl) = self
                    .env
                    .impl_map
                    .get(&(target_ty.as_str(), method.as_str()))
                {
                    self.check_call_args_against_params(&meth_decl.params, args);
                    return self.env.extract_affine(&meth_decl.ret_ty);
                }
            }
            for &a in args {
                self.walk_expr(a);
            }
            return self
                .env
                .expr_types
                .get(&call_expr_id)
                .and_then(|t| self.env.extract_affine(t));
        }

        // Direct function or pipeline call
        if let Expr::Ident(fn_sym) = self.env.module.arena.expr(cu) {
            let fname = self.env.module.arena.text.resolve(*fn_sym).to_string();
            if let Some(&callee_fn) = self.env.fn_map.get(fname.as_str()) {
                self.check_call_args_against_params(&callee_fn.params, args);
                return self.env.extract_affine(&callee_fn.ret_ty);
            }
            if let Some(&callee_pipe) = self.env.pipe_map.get(fname.as_str()) {
                self.check_call_args_against_params(&callee_pipe.params, args);
                return None;
            }
        }

        self.walk_expr(callee);
        for &a in args {
            self.walk_expr(a);
        }
        self.env
            .expr_types
            .get(&call_expr_id)
            .and_then(|t| self.env.extract_affine(t))
    }

    fn check_call_args_against_params(&mut self, params: &[ParamDecl], args: &[ExprId]) {
        for (idx, &arg_id) in args.iter().enumerate() {
            let param = params.get(idx);
            let param_affine = param.and_then(|p| self.env.extract_affine(&p.ty));
            let param_mode = param.map_or(ParamMode::Default, |p| p.mode);

            let consumes = match param_mode {
                ParamMode::Move => true,
                ParamMode::In | ParamMode::Ref | ParamMode::Out => false,
                ParamMode::Default => matches!(param_affine, Some((AffineKind::OwnedId { .. }, _))),
            };

            if consumes {
                let _ = self.eval_expr_for_affine(arg_id, true);
            } else {
                let au = unwrap_grouped_expr(arg_id, &self.env.module.arena);
                let arg_span = self.env.module.arena.expr_span(au);
                if let Expr::Ident(sym) = self.env.module.arena.expr(au) {
                    let name = self.env.module.arena.text.resolve(*sym).to_string();
                    let _ = self.borrow_affine(&name, arg_span);
                } else {
                    self.walk_expr(arg_id);
                }
            }
        }
    }

    fn walk_expr(&mut self, expr_id: ExprId) {
        let span = self.env.module.arena.expr_span(expr_id);
        match self.env.module.arena.expr(expr_id).clone() {
            Expr::Ident(sym) => {
                let name = self.env.module.arena.text.resolve(sym).to_string();
                let _ = self.borrow_affine(&name, span);
            }
            Expr::Move(inner) => {
                let _ = self.eval_expr_for_affine(inner, true);
            }
            Expr::Call { callee, args } => {
                if let Some((kind, wrap)) = self.check_call_expr(expr_id, callee, &args, span) {
                    if !kind.is_page_flip() {
                        self.diags.error(
                            "DK-E316",
                            "affine",
                            format!(
                                "discarded {} `{}` without releasing/moving it",
                                kind.label(),
                                wrap.display_with(&kind)
                            ),
                            span,
                        );
                    }
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::NumericConversion { receiver: base, .. } => {
                self.walk_expr(base);
            }
            Expr::Grouped(inner)
            | Expr::Ref(inner)
            | Expr::Unary { rhs: inner, .. }
            | Expr::OkVal(Some(inner))
            | Expr::ErrVal(inner) => {
                self.walk_expr(inner);
            }
            Expr::Try(inner) => {
                let prod = self.eval_expr_for_affine(inner, false);
                self.check_early_return_leaks(span);
                if let Some((kind, wrap)) = prod {
                    if !kind.is_page_flip() {
                        self.diags.error(
                            "DK-E316",
                            "affine",
                            format!(
                                "discarded {} `{}` from `?` expression",
                                kind.label(),
                                wrap.display_with(&kind)
                            ),
                            span,
                        );
                    }
                }
            }
            Expr::Binary {
                op: BinaryOp::And | BinaryOp::Or,
                lhs,
                rhs,
            } => {
                self.walk_expr(lhs);
                let after_lhs = self.scopes.clone();
                self.walk_expr(rhs);
                let after_rhs = self.scopes.clone();
                self.scopes =
                    self.join_branch_states(&after_lhs, &[after_lhs.clone(), after_rhs], span);
            }
            Expr::Binary {
                op: BinaryOp::Coalesce,
                ..
            } => {
                if let Some((kind, wrap)) = self.eval_expr_for_affine(expr_id, false) {
                    if !kind.is_page_flip() {
                        self.diags.error(
                            "DK-E316",
                            "affine",
                            format!(
                                "discarded {} `{}` from `??` expression",
                                kind.label(),
                                wrap.display_with(&kind)
                            ),
                            span,
                        );
                    }
                }
            }
            Expr::Binary { lhs, rhs, .. } => {
                self.walk_expr(lhs);
                self.walk_expr(rhs);
            }
            Expr::BitIndex { base, bit } => {
                self.walk_expr(base);
                self.walk_expr(bit);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.walk_expr(base);
                self.walk_expr(hi);
                self.walk_expr(lo);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, val) in &fields {
                    self.walk_expr(val);
                }
            }
            Expr::InterpStr(parts) => {
                for part in parts {
                    if let InterpPart::Expr(e) = part {
                        self.walk_expr(e);
                    }
                }
            }
            Expr::IsPattern {
                scrutinee,
                kind,
                binding,
            } => {
                if matches!(kind, PatternKind::Some | PatternKind::Ok) {
                    if let Some((akind, wrap)) = self.eval_expr_for_affine(scrutinee, false) {
                        let matches_wrap = (matches!(kind, PatternKind::Some)
                            && wrap.is_optional_only())
                            || (matches!(kind, PatternKind::Ok) && wrap.is_result());
                        if matches_wrap && !akind.is_page_flip() {
                            if let Some(bsym) = binding {
                                let bname = self.env.module.arena.text.resolve(bsym);
                                self.diags.error(
                                    "DK-E316",
                                    "affine",
                                    format!(
                                        "pattern binding `var {bname}` for {} `{}` is only allowed in an `if` condition `&&` chain; outside that position the bound value cannot be tracked and may leak",
                                        akind.label(),
                                        wrap.display_with(&akind)
                                    ),
                                    span,
                                );
                            } else {
                                self.diags.error(
                                    "DK-E316",
                                    "affine",
                                    format!(
                                        "pattern match on `{}` discards live {}",
                                        wrap.display_with(&akind),
                                        akind.label()
                                    ),
                                    span,
                                );
                            }
                        }
                        return;
                    }
                } else {
                    let su = unwrap_grouped_expr(scrutinee, &self.env.module.arena);
                    if !matches!(self.env.module.arena.expr(su), Expr::Ident(_)) {
                        if let Some((akind, wrap)) = self.eval_expr_for_affine(scrutinee, false) {
                            if !akind.is_page_flip() {
                                self.diags.error(
                                    "DK-E316",
                                    "affine",
                                    format!(
                                        "pattern match `is err` on temporary `{}` discards its ok {}",
                                        wrap.display_with(&akind),
                                        akind.label()
                                    ),
                                    span,
                                );
                            }
                            return;
                        }
                    }
                }
                self.walk_expr(scrutinee);
            }
            Expr::Switch { .. } => {
                if let Some((kind, wrap)) = self.eval_expr_for_affine(expr_id, false) {
                    if !kind.is_page_flip() {
                        self.diags.error(
                            "DK-E316",
                            "affine",
                            format!(
                                "discarded {} `{}` from `switch` expression",
                                kind.label(),
                                wrap.display_with(&kind)
                            ),
                            span,
                        );
                    }
                }
            }
            Expr::Query { source, stages } => {
                self.walk_expr(source);
                for st in stages {
                    if let Some(rhs) = st.rhs_region {
                        self.walk_expr(rhs);
                    }
                    self.walk_expr(st.lambda_body);
                }
            }
            Expr::Lambda { params, body } => {
                let mut bound = BTreeSet::new();
                for p in &params {
                    bound.insert(self.env.module.arena.text.resolve(p.name).to_string());
                }
                let outer_affine: BTreeSet<String> = self
                    .scopes
                    .iter()
                    .flat_map(|f| {
                        f.iter().filter_map(|(k, v)| match v {
                            LocalSlot::Affine(_) => Some(k.clone()),
                            LocalSlot::NonAffine => None,
                        })
                    })
                    .collect();
                let mut captured = Vec::new();
                let mut captured_moved = Vec::new();
                match body {
                    LambdaBody::Expr(e) => {
                        collect_ident_refs_expr(
                            e,
                            &self.env.module.arena,
                            &bound,
                            &outer_affine,
                            &mut captured,
                            &mut captured_moved,
                        );
                    }
                    LambdaBody::Block(ref stmts) => {
                        collect_ident_refs_stmts(
                            stmts,
                            &self.env.module.arena,
                            &mut bound,
                            &outer_affine,
                            &mut captured,
                            &mut captured_moved,
                        );
                    }
                }
                for cap in captured {
                    if let Some((_, st)) = self.lookup_affine(&cap) {
                        let st_clone = st.clone();
                        if !st_clone.kind().is_page_flip() {
                            self.diags.error(
                                "DK-E316",
                                "affine",
                                format!(
                                    "closure cannot capture {} `{cap}` (`{}`)",
                                    st_clone.kind().label(),
                                    st_clone.wrap().display_with(st_clone.kind())
                                ),
                                span,
                            );
                        } else if let SlotState::Moved { kind, moved_at, .. } = st_clone {
                            self.diags.error(
                                "DK-E315",
                                "affine",
                                format!(
                                    "closure captures moved {} `{cap}` (`{}`; previously moved at line {})",
                                    kind.label(),
                                    kind.display(),
                                    moved_at.line
                                ),
                                span,
                            );
                        } else if captured_moved.iter().any(|m| m == &cap) {
                            self.diags.error(
                                "DK-E315",
                                "affine",
                                format!(
                                    "closure cannot move outer {} `{cap}`",
                                    st_clone.kind().label()
                                ),
                                span,
                            );
                        }
                    }
                }
                let mut sub = FnAffineChecker::new(self.env, self.diags);
                sub.check_lambda(&params, &body, span);
            }
            Expr::OutVar(_) => {
                if let Some((akind, _)) = self
                    .env
                    .expr_types
                    .get(&expr_id)
                    .and_then(|t| self.env.extract_affine(t))
                {
                    self.diags.error(
                        "DK-E316",
                        "affine",
                        format!(
                            "`out var` binding of {} `{}` is only valid in a positive `if` or `while` condition",
                            akind.label(),
                            akind.display()
                        ),
                        span,
                    );
                }
            }
            Expr::IntLit(_)
            | Expr::CharLit(_, _)
            | Expr::FloatLit(_)
            | Expr::StrLit(_)
            | Expr::BoolLit(_)
            | Expr::NoneLit
            | Expr::GenericInst { .. }
            | Expr::OkVal(None) => {}
        }
    }

    fn consume_affine(&mut self, name: &str, span: Span) -> Option<(AffineKind, WrapFlags)> {
        let (depth, st) = self.lookup_affine(name)?;
        let st_clone = st.clone();
        if self
            .parallel_scope_depth
            .is_some_and(|pdepth| depth < pdepth)
        {
            self.diags.error(
                "DK-E315",
                "affine",
                format!(
                    "cannot move outer {} `{name}` inside a `parallel` block",
                    st_clone.kind().label()
                ),
                span,
            );
            return None;
        }
        match st_clone {
            SlotState::Moved { kind, moved_at, .. } => {
                self.diags.error(
                    "DK-E315",
                    "affine",
                    format!(
                        "use of moved {} `{name}` (`{}`; previously moved at line {})",
                        kind.label(),
                        kind.display(),
                        moved_at.line
                    ),
                    span,
                );
                None
            }
            SlotState::Live {
                kind,
                borrowed: true,
                ..
            } => {
                self.diags.error(
                    "DK-E316",
                    "affine",
                    format!(
                        "cannot move or drop borrowed {} `{name}` (`{}`)",
                        kind.label(),
                        kind.display()
                    ),
                    span,
                );
                None
            }
            SlotState::Live {
                kind,
                wrap,
                auto_drop,
                borrowed: false,
                ..
            }
            | SlotState::Empty {
                kind,
                wrap,
                auto_drop,
            } => {
                if let Some((_, slot)) = self.lookup_affine_mut(name) {
                    *slot = SlotState::Moved {
                        kind: kind.clone(),
                        wrap,
                        auto_drop,
                        moved_at: span,
                    };
                }
                Some((kind, wrap))
            }
        }
    }

    fn borrow_affine(&mut self, name: &str, span: Span) -> Option<(AffineKind, WrapFlags)> {
        let (_, st) = self.lookup_affine(name)?;
        match st.clone() {
            SlotState::Live { kind, wrap, .. } | SlotState::Empty { kind, wrap, .. } => {
                Some((kind, wrap))
            }
            SlotState::Moved { kind, moved_at, .. } => {
                self.diags.error(
                    "DK-E315",
                    "affine",
                    format!(
                        "use of moved {} `{name}` (`{}`; previously moved at line {})",
                        kind.label(),
                        kind.display(),
                        moved_at.line
                    ),
                    span,
                );
                None
            }
        }
    }

    fn resolve_init_affine_kind(&self, base: ExprId) -> Option<AffineKind> {
        let bu = unwrap_grouped_expr(base, &self.env.module.arena);
        match self.env.module.arena.expr(bu) {
            Expr::GenericInst { name, type_args } => {
                let raw = self.env.module.arena.text.resolve(*name);
                if raw == "OwnedRegion" && !type_args.is_empty() {
                    let formatted = format!("OwnedRegion<{}>", type_args.join(", "));
                    return Some(AffineKind::OwnedRegion { name: formatted });
                }
                None
            }
            Expr::Ident(sym) => {
                let raw = self.env.module.arena.text.resolve(*sym);
                if self.env.owned_island_regions.contains(raw) {
                    return Some(AffineKind::OwnedRegion {
                        name: raw.to_string(),
                    });
                }
                if self.env.page_flip_regions.contains(raw) {
                    return Some(AffineKind::PageFlip {
                        region: raw.to_string(),
                    });
                }
                if let Some(alias) = self.env.aliases.get(raw) {
                    if let Some((kind, _)) = self.env.extract_affine(&alias.base_ty) {
                        return Some(kind);
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn resolve_expr_region(&self, expr_id: ExprId) -> Option<String> {
        let u = unwrap_grouped_or_move_expr(expr_id, &self.env.module.arena);
        match self.env.module.arena.expr(u) {
            Expr::Ident(sym) => {
                let name = self.env.module.arena.text.resolve(*sym);
                if let Some(r) = self.lookup_region_var(name) {
                    return Some(r);
                }
                if self.env.region_names.contains(name) {
                    return Some(name.to_string());
                }
                if let Some(alias) = self.env.aliases.get(name) {
                    let base = &alias.base_ty;
                    if self.env.region_names.contains(base.name.as_str()) {
                        return Some(base.name.clone());
                    }
                    if let Some((schema, cap)) = base.split_owned_region() {
                        return Some(match cap {
                            Some(c) => format!("OwnedRegion<{schema}, {c}>"),
                            None => format!("OwnedRegion<{schema}>"),
                        });
                    }
                }
            }
            Expr::GenericInst { name, type_args } => {
                let raw = self.env.module.arena.text.resolve(*name);
                if raw == "OwnedRegion" && !type_args.is_empty() {
                    return Some(format!("OwnedRegion<{}>", type_args.join(", ")));
                }
            }
            Expr::Call { callee, .. } => {
                let cu = unwrap_grouped_expr(*callee, &self.env.module.arena);
                match self.env.module.arena.expr(cu) {
                    Expr::Field { base, field } => {
                        let method = self.env.module.arena.text.resolve(*field);
                        if method == "Init" {
                            if let Some(kind) = self.resolve_init_affine_kind(*base) {
                                return match kind {
                                    AffineKind::OwnedRegion { name } => Some(name),
                                    AffineKind::PageFlip { region }
                                    | AffineKind::OwnedId { region } => Some(region),
                                };
                            }
                            if let Expr::Ident(sym) = self
                                .env
                                .module
                                .arena
                                .expr(unwrap_grouped_expr(*base, &self.env.module.arena))
                            {
                                let raw = self.env.module.arena.text.resolve(*sym);
                                let resolved = self
                                    .env
                                    .aliases
                                    .get(raw)
                                    .map_or_else(|| raw.to_string(), |a| a.base_ty.name.clone());
                                if self.env.region_names.contains(resolved.as_str()) {
                                    return Some(resolved);
                                }
                            }
                        } else if let Some(recv_reg) = self.resolve_expr_region(*base) {
                            if let Some(&meth) = self.env.impl_map.get(&(recv_reg.as_str(), method))
                            {
                                let rty = unwrap_alias_type_ref(&meth.ret_ty, self.env.aliases);
                                if self.env.region_names.contains(rty.name.as_str()) {
                                    return Some(rty.name);
                                }
                                if let Some((schema, cap)) = rty.split_owned_region() {
                                    return Some(match cap {
                                        Some(c) => format!("OwnedRegion<{schema}, {c}>"),
                                        None => format!("OwnedRegion<{schema}>"),
                                    });
                                }
                            }
                        }
                    }
                    Expr::Ident(fn_sym) => {
                        let fname = self.env.module.arena.text.resolve(*fn_sym);
                        if let Some(&f) = self.env.fn_map.get(fname) {
                            let rty = unwrap_alias_type_ref(&f.ret_ty, self.env.aliases);
                            if self.env.region_names.contains(rty.name.as_str()) {
                                return Some(rty.name);
                            }
                            if let Some((schema, cap)) = rty.split_owned_region() {
                                return Some(match cap {
                                    Some(c) => format!("OwnedRegion<{schema}, {c}>"),
                                    None => format!("OwnedRegion<{schema}>"),
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if let Some(ty) = self.env.expr_types.get(&u) {
            let unwrapped = unwrap_alias_type_ref(ty, self.env.aliases);
            if self.env.region_names.contains(unwrapped.name.as_str()) {
                return Some(unwrapped.name);
            }
            if let Some((schema, cap)) = unwrapped.split_owned_region() {
                return Some(match cap {
                    Some(c) => format!("OwnedRegion<{schema}, {c}>"),
                    None => format!("OwnedRegion<{schema}>"),
                });
            }
        }
        None
    }
}

fn has_attr(attrs: &[Attr], name: &str) -> bool {
    attrs.iter().any(|a| a.name == name)
}

fn unwrap_grouped_expr(mut id: ExprId, arena: &AstArena) -> ExprId {
    while let Expr::Grouped(inner) = arena.expr(id) {
        id = *inner;
    }
    id
}

fn unwrap_grouped_or_move_expr(mut id: ExprId, arena: &AstArena) -> ExprId {
    loop {
        match arena.expr(id) {
            Expr::Grouped(inner) | Expr::Move(inner) => id = *inner,
            _ => return id,
        }
    }
}

fn is_none_expr(id: ExprId, arena: &AstArena) -> bool {
    matches!(arena.expr(unwrap_grouped_expr(id, arena)), Expr::NoneLit)
}

fn is_err_expr(id: ExprId, arena: &AstArena) -> bool {
    matches!(arena.expr(unwrap_grouped_expr(id, arena)), Expr::ErrVal(_))
}

fn collect_ident_refs_expr(
    id: ExprId,
    arena: &AstArena,
    bound: &BTreeSet<String>,
    targets: &BTreeSet<String>,
    out: &mut Vec<String>,
    moved_out: &mut Vec<String>,
) {
    match arena.expr(id) {
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            if !bound.contains(name) && targets.contains(name) && !out.iter().any(|x| x == name) {
                out.push(name.to_string());
            }
        }
        Expr::Move(inner) => {
            let inner_u = unwrap_grouped_or_move_expr(*inner, arena);
            if let Expr::Ident(sym) = arena.expr(inner_u) {
                let name = arena.text.resolve(*sym);
                if !bound.contains(name)
                    && targets.contains(name)
                    && !moved_out.iter().any(|x| x == name)
                {
                    moved_out.push(name.to_string());
                }
            }
            collect_ident_refs_expr(*inner, arena, bound, targets, out, moved_out);
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. } => {
            collect_ident_refs_expr(*base, arena, bound, targets, out, moved_out);
        }
        Expr::Grouped(e)
        | Expr::Ref(e)
        | Expr::Unary { rhs: e, .. }
        | Expr::Try(e)
        | Expr::OkVal(Some(e))
        | Expr::ErrVal(e) => {
            collect_ident_refs_expr(*e, arena, bound, targets, out, moved_out);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_ident_refs_expr(*lhs, arena, bound, targets, out, moved_out);
            collect_ident_refs_expr(*rhs, arena, bound, targets, out, moved_out);
        }
        Expr::Call { callee, args } => {
            collect_ident_refs_expr(*callee, arena, bound, targets, out, moved_out);
            for &a in args {
                collect_ident_refs_expr(a, arena, bound, targets, out, moved_out);
            }
        }
        Expr::BitIndex { base, bit } => {
            collect_ident_refs_expr(*base, arena, bound, targets, out, moved_out);
            collect_ident_refs_expr(*bit, arena, bound, targets, out, moved_out);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_ident_refs_expr(*base, arena, bound, targets, out, moved_out);
            collect_ident_refs_expr(*hi, arena, bound, targets, out, moved_out);
            collect_ident_refs_expr(*lo, arena, bound, targets, out, moved_out);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                collect_ident_refs_expr(v, arena, bound, targets, out, moved_out);
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    collect_ident_refs_expr(*e, arena, bound, targets, out, moved_out);
                }
            }
        }
        Expr::IsPattern { scrutinee, .. } => {
            collect_ident_refs_expr(*scrutinee, arena, bound, targets, out, moved_out);
        }
        Expr::Switch { scrutinee, arms } => {
            collect_ident_refs_expr(*scrutinee, arena, bound, targets, out, moved_out);
            for arm in arms {
                let mut b = bound.clone();
                if let Some(sym) = arm.pattern.binding() {
                    b.insert(arena.text.resolve(sym).to_string());
                }
                collect_ident_refs_expr(arm.value, arena, &b, targets, out, moved_out);
            }
        }
        Expr::Query { source, stages } => {
            collect_ident_refs_expr(*source, arena, bound, targets, out, moved_out);
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    collect_ident_refs_expr(rhs, arena, bound, targets, out, moved_out);
                }
                let mut b = bound.clone();
                b.insert(arena.text.resolve(st.lambda_param).to_string());
                if let Some(sp) = st.second_param {
                    b.insert(arena.text.resolve(sp).to_string());
                }
                collect_ident_refs_expr(st.lambda_body, arena, &b, targets, out, moved_out);
            }
        }
        Expr::Lambda { params, body } => {
            let mut b = bound.clone();
            for p in params {
                b.insert(arena.text.resolve(p.name).to_string());
            }
            match body {
                LambdaBody::Expr(e) => {
                    collect_ident_refs_expr(*e, arena, &b, targets, out, moved_out);
                }
                LambdaBody::Block(stmts) => {
                    collect_ident_refs_stmts(stmts, arena, &mut b, targets, out, moved_out);
                }
            }
        }
        Expr::IntLit(_)
        | Expr::CharLit(_, _)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::OutVar(_)
        | Expr::GenericInst { .. }
        | Expr::OkVal(None) => {}
    }
}

fn collect_ident_refs_stmts(
    stmts: &[StmtId],
    arena: &AstArena,
    bound: &mut BTreeSet<String>,
    targets: &BTreeSet<String>,
    out: &mut Vec<String>,
    moved_out: &mut Vec<String>,
) {
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { name, init, .. } => {
                collect_ident_refs_expr(*init, arena, bound, targets, out, moved_out);
                bound.insert(arena.text.resolve(*name).to_string());
            }
            Stmt::Assign { target, value, .. } => {
                collect_ident_refs_expr(*target, arena, bound, targets, out, moved_out);
                collect_ident_refs_expr(*value, arena, bound, targets, out, moved_out);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                collect_ident_refs_expr(*e, arena, bound, targets, out, moved_out);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_ident_refs_expr(*cond, arena, bound, targets, out, moved_out);
                let mut b1 = bound.clone();
                collect_ident_refs_stmts(then_body, arena, &mut b1, targets, out, moved_out);
                let mut b2 = bound.clone();
                collect_ident_refs_stmts(else_body, arena, &mut b2, targets, out, moved_out);
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                collect_ident_refs_expr(*init, arena, bound, targets, out, moved_out);
                let mut b1 = bound.clone();
                b1.insert(arena.text.resolve(*var).to_string());
                collect_ident_refs_stmts(body, arena, &mut b1, targets, out, moved_out);
                let mut b2 = bound.clone();
                collect_ident_refs_stmts(else_body, arena, &mut b2, targets, out, moved_out);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_ident_refs_expr(*scrutinee, arena, bound, targets, out, moved_out);
                for arm in arms {
                    let mut b = bound.clone();
                    if let Some(sym) = arm.pattern.binding() {
                        b.insert(arena.text.resolve(sym).to_string());
                    }
                    collect_ident_refs_stmts(&arm.body, arena, &mut b, targets, out, moved_out);
                }
            }
            Stmt::While { cond, body } => {
                collect_ident_refs_expr(*cond, arena, bound, targets, out, moved_out);
                let mut b = bound.clone();
                collect_ident_refs_stmts(body, arena, &mut b, targets, out, moved_out);
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                collect_ident_refs_expr(*start, arena, bound, targets, out, moved_out);
                collect_ident_refs_expr(*end, arena, bound, targets, out, moved_out);
                let mut b = bound.clone();
                b.insert(arena.text.resolve(*var).to_string());
                collect_ident_refs_stmts(body, arena, &mut b, targets, out, moved_out);
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                collect_ident_refs_expr(*region_expr, arena, bound, targets, out, moved_out);
                let mut b = bound.clone();
                b.insert(arena.text.resolve(*var).to_string());
                collect_ident_refs_stmts(body, arena, &mut b, targets, out, moved_out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut b = bound.clone();
                if let Some(i) = init {
                    collect_ident_refs_stmts(&[*i], arena, &mut b, targets, out, moved_out);
                }
                if let Some(c) = cond {
                    collect_ident_refs_expr(*c, arena, &b, targets, out, moved_out);
                }
                collect_ident_refs_stmts(body, arena, &mut b, targets, out, moved_out);
                if let Some(s) = step {
                    collect_ident_refs_stmts(&[*s], arena, &mut b, targets, out, moved_out);
                }
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                let mut b = bound.clone();
                collect_ident_refs_stmts(body, arena, &mut b, targets, out, moved_out);
            }
            Stmt::Snapshot { region_expr, body } => {
                collect_ident_refs_expr(*region_expr, arena, bound, targets, out, moved_out);
                let mut b = bound.clone();
                collect_ident_refs_stmts(body, arena, &mut b, targets, out, moved_out);
            }
            Stmt::GhostBlock(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    fn check(src: &str) -> DiagnosticBag {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let _ = lower_to_dir(&module, &mut diags);
        diags
    }

    fn assert_ok(src: &str) {
        let diags = check(src);
        assert!(
            !diags.has_errors(),
            "expected no errors, got:\n{}",
            diags.to_human("affine_test.dk")
        );
    }

    fn assert_err_code(src: &str, code: &str) {
        let diags = check(src);
        assert!(
            diags.items().iter().any(|d| d.code == code),
            "expected `{code}`, got:\n{}",
            diags.to_human("affine_test.dk")
        );
    }

    const BASE_HEADER: &str = r#"
namespace Affine.Test;

enum AppErr : u8 {
    Failed = 1,
}

columns NodeCols {
    u32 Val;
}

region Nodes[16] {
    u32 Val;
}

[PageFlip]
region SwapBuf[16] {
    u32 Val;
}

u32 ! AppErr MightFail(u32 x) {
    if (x == 0) {
        return err AppErr.Failed;
    }
    return ok x;
}
"#;

    #[test]
    fn valid_owned_id_acquire_borrow_move_defer_and_try_acquire() {
        let src = format!(
            "{BASE_HEADER}\n\
            void Peek(Nodes r, in OwnedId<Nodes> id) {{\n\
                if (r.TryGet(id, out var cur)) {{\n\
                    Print(cur.Val);\n\
                }}\n\
                Print(id.Slot);\n\
            }}\n\
            OwnedId<Nodes> Forward(Nodes r, move OwnedId<Nodes> id) {{\n\
                if (r.TryGet(id, out var cur)) {{\n\
                    cur.Val = 7;\n\
                }}\n\
                return move id;\n\
            }}\n\
            void TakeAndRelease(Nodes r, move OwnedId<Nodes> id) {{\n\
                r.Release(move id);\n\
            }}\n\
            void RunValid(Nodes r) {{\n\
                var id = r.AcquireOwned();\n\
                Peek(r, id);\n\
                r[id].Val = 11;\n\
                var moved = move id;\n\
                var back = Forward(r, move moved);\n\
                TakeAndRelease(r, move back);\n\
                var opt = r.TryAcquireOwned();\n\
                if (opt is some var h) {{\n\
                    r.Release(move h);\n\
                }}\n\
                var opt2 = r.TryAcquireOwned();\n\
                switch (opt2) {{\n\
                    case some var s: {{ r.Release(move s); }}\n\
                    case none: {{ }}\n\
                }}\n\
                with (var w = r.TryAcquireOwned()) {{\n\
                    r.Release(move w);\n\
                }}\n\
            }}\n\
            void ! AppErr RunDefer(Nodes r, u32 x) {{\n\
                var id = r.AcquireOwned();\n\
                defer {{ r.Release(move id); }}\n\
                var v = MightFail(x)?;\n\
                r[id].Val = v;\n\
                return ok;\n\
            }}\n"
        );
        assert_ok(&src);
    }

    #[test]
    fn valid_owned_region_using_drop_move_and_page_flip() {
        let src = format!(
            "{BASE_HEADER}\n\
            void InspectIsland(OwnedRegion<NodeCols, 16> island) {{\n\
                Print(island.LiveCount);\n\
            }}\n\
            OwnedRegion<NodeCols, 16> MakeIsland() {{\n\
                var island = OwnedRegion<NodeCols, 16>.Init();\n\
                var h = island.SpawnDefault();\n\
                if (island.TryGet(h, out var cur)) {{\n\
                    cur.Val = 42;\n\
                }}\n\
                return move island;\n\
            }}\n\
            void RunIslandsAndPageFlip() {{\n\
                using var autoIsland = OwnedRegion<NodeCols, 16>.Init();\n\
                InspectIsland(autoIsland);\n\
                var manual = MakeIsland();\n\
                InspectIsland(manual);\n\
                manual.Drop();\n\
                var deferred = OwnedRegion<NodeCols, 16>.Init();\n\
                defer {{ deferred.Drop(); }}\n\
                Print(deferred.LiveCount);\n\
                using var dst = SwapBuf.Init();\n\
                using var src = SwapBuf.Init();\n\
                using var other = SwapBuf.Init();\n\
                dst.PageFlip(move src);\n\
                Print(dst.LiveCount);\n\
                dst.PageFlipSwap(ref other);\n\
                Print(dst.LiveCount);\n\
                Print(other.LiveCount);\n\
            }}\n"
        );
        assert_ok(&src);
    }

    #[test]
    fn rejects_use_after_move_and_double_release_dk_e315() {
        let use_after_move_id = format!(
            "{BASE_HEADER}\n\
            void Bad(Nodes r) {{\n\
                var id = r.AcquireOwned();\n\
                var id2 = move id;\n\
                Print(id.Slot);\n\
                r.Release(move id2);\n\
            }}\n"
        );
        assert_err_code(&use_after_move_id, "DK-E315");

        let double_release = format!(
            "{BASE_HEADER}\n\
            void Bad(Nodes r) {{\n\
                var id = r.AcquireOwned();\n\
                r.Release(move id);\n\
                r.Release(move id);\n\
            }}\n"
        );
        assert_err_code(&double_release, "DK-E315");

        let use_after_move_island = format!(
            "{BASE_HEADER}\n\
            void Bad() {{\n\
                var a = OwnedRegion<NodeCols, 16>.Init();\n\
                var b = move a;\n\
                Print(a.LiveCount);\n\
                b.Drop();\n\
            }}\n"
        );
        assert_err_code(&use_after_move_island, "DK-E315");

        let use_after_drop_island = format!(
            "{BASE_HEADER}\n\
            void Bad() {{\n\
                var a = OwnedRegion<NodeCols, 16>.Init();\n\
                a.Drop();\n\
                Print(a.LiveCount);\n\
            }}\n"
        );
        assert_err_code(&use_after_drop_island, "DK-E315");

        let use_after_page_flip = format!(
            "{BASE_HEADER}\n\
            void Bad() {{\n\
                using var dst = SwapBuf.Init();\n\
                using var src = SwapBuf.Init();\n\
                dst.PageFlip(move src);\n\
                Print(src.LiveCount);\n\
            }}\n"
        );
        assert_err_code(&use_after_page_flip, "DK-E315");

        let loop_consume_outer = format!(
            "{BASE_HEADER}\n\
            void Bad(Nodes r) {{\n\
                var id = r.AcquireOwned();\n\
                for (var i in 0..4) {{\n\
                    r.Release(move id);\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&loop_consume_outer, "DK-E315");
    }

    #[test]
    fn rejects_leaks_overwrites_branch_mismatch_and_containers_dk_e316() {
        let drop_id_at_exit = format!(
            "{BASE_HEADER}\n\
            void Bad(Nodes r) {{\n\
                var id = r.AcquireOwned();\n\
                Print(id.Slot);\n\
            }}\n"
        );
        assert_err_code(&drop_id_at_exit, "DK-E316");

        let overwrite_live_id = format!(
            "{BASE_HEADER}\n\
            void Bad(Nodes r) {{\n\
                var id = r.AcquireOwned();\n\
                id = r.AcquireOwned();\n\
                r.Release(move id);\n\
            }}\n"
        );
        assert_err_code(&overwrite_live_id, "DK-E316");

        let try_leak = format!(
            "{BASE_HEADER}\n\
            void ! AppErr Bad(Nodes r, u32 x) {{\n\
                var id = r.AcquireOwned();\n\
                var v = MightFail(x)?;\n\
                Print(v);\n\
                r.Release(move id);\n\
                return ok;\n\
            }}\n"
        );
        assert_err_code(&try_leak, "DK-E316");

        let branch_mismatch = format!(
            "{BASE_HEADER}\n\
            void Bad(Nodes r, bool flag) {{\n\
                var id = r.AcquireOwned();\n\
                if (flag) {{\n\
                    r.Release(move id);\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&branch_mismatch, "DK-E316");

        let drop_non_using_island = format!(
            "{BASE_HEADER}\n\
            void Bad() {{\n\
                var island = OwnedRegion<NodeCols, 16>.Init();\n\
                Print(island.LiveCount);\n\
            }}\n"
        );
        assert_err_code(&drop_non_using_island, "DK-E316");

        let struct_owned_id = format!(
            "{BASE_HEADER}\n\
            struct BadHolder {{\n\
                OwnedId<Nodes> Id;\n\
            }}\n"
        );
        assert_err_code(&struct_owned_id, "DK-E316");

        let struct_owned_region = format!(
            "{BASE_HEADER}\n\
            struct BadIslandHolder {{\n\
                OwnedRegion<NodeCols, 16> Island;\n\
            }}\n"
        );
        assert_err_code(&struct_owned_region, "DK-E316");

        let region_col_owned_id = format!(
            "{BASE_HEADER}\n\
            region BadRegion[4] {{\n\
                OwnedId<Nodes> Handle;\n\
            }}\n"
        );
        assert_err_code(&region_col_owned_id, "DK-E316");

        let const_owned_id = format!(
            "{BASE_HEADER}\n\
            const OwnedId<Nodes>? BadConst = none;\n"
        );
        assert_err_code(&const_owned_id, "DK-E316");

        let closure_capture_id = format!(
            "{BASE_HEADER}\n\
            void Bad(Nodes r) {{\n\
                var id = r.AcquireOwned();\n\
                fn() -> u32 f = () => id.Slot;\n\
                Print(f());\n\
                r.Release(move id);\n\
            }}\n"
        );
        assert_err_code(&closure_capture_id, "DK-E316");

        let closure_capture_island = format!(
            "{BASE_HEADER}\n\
            void Bad() {{\n\
                using var island = OwnedRegion<NodeCols, 16>.Init();\n\
                fn() -> u32 f = () => island.LiveCount;\n\
                Print(f());\n\
            }}\n"
        );
        assert_err_code(&closure_capture_island, "DK-E316");
    }

    #[test]
    fn loop_reassignment_and_break_affine_rules_h4() {
        let leak_empty_outer_in_loop = format!(
            "{BASE_HEADER}\n\
            void Bad(Nodes r) {{\n\
                OwnedId<Nodes>? h = none;\n\
                for (var i in 0..4) {{\n\
                    h = r.TryAcquireOwned();\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&leak_empty_outer_in_loop, "DK-E316");

        let leak_moved_outer_in_loop = format!(
            "{BASE_HEADER}\n\
            void Bad(Nodes r) {{\n\
                var h = r.AcquireOwned();\n\
                r.Release(move h);\n\
                for (var i in 0..4) {{\n\
                    h = r.AcquireOwned();\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&leak_moved_outer_in_loop, "DK-E316");

        let leak_after_break_outer = format!(
            "{BASE_HEADER}\n\
            void Bad(Nodes r) {{\n\
                OwnedId<Nodes>? h = none;\n\
                for (var i in 0..4) {{\n\
                    h = r.TryAcquireOwned();\n\
                    break;\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&leak_after_break_outer, "DK-E316");

        let valid_loop_patterns = format!(
            "{BASE_HEADER}\n\
            void ValidLoops(Nodes r) {{\n\
                for (var i in 0..4) {{\n\
                    var localId = r.AcquireOwned();\n\
                    r.Release(move localId);\n\
                }}\n\
                OwnedId<Nodes>? reused = none;\n\
                for (var i in 0..4) {{\n\
                    reused = r.TryAcquireOwned();\n\
                    if (reused is some var id) {{\n\
                        r.Release(move id);\n\
                    }}\n\
                }}\n\
                OwnedId<Nodes>? found = none;\n\
                for (var i in 0..4) {{\n\
                    found = r.TryAcquireOwned();\n\
                    break;\n\
                }}\n\
                if (found is some var outId) {{\n\
                    r.Release(move outId);\n\
                }}\n\
            }}\n"
        );
        assert_ok(&valid_loop_patterns);
    }

    #[test]
    fn and_chained_is_pattern_affine_rules_h5() {
        let valid_chained = format!(
            "{BASE_HEADER}\n\
            void Valid(Nodes r, bool a, bool b) {{\n\
                if (a && (r.TryAcquireOwned() is some var h)) {{\n\
                    r.Release(move h);\n\
                }}\n\
                if (a && b && (r.TryAcquireOwned() is some var h2)) {{\n\
                    r.Release(move h2);\n\
                }}\n\
            }}\n"
        );
        assert_ok(&valid_chained);

        let leak_chained = format!(
            "{BASE_HEADER}\n\
            void BadLeak(Nodes r, bool flag) {{\n\
                if (flag && (r.TryAcquireOwned() is some var h)) {{\n\
                    Print(h.Slot);\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&leak_chained, "DK-E316");

        let uaf_chained = format!(
            "{BASE_HEADER}\n\
            void BadUaf(Nodes r, bool flag) {{\n\
                if (flag && (r.TryAcquireOwned() is some var h)) {{\n\
                    r.Release(move h);\n\
                    Print(h.Slot);\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&uaf_chained, "DK-E315");

        let lhs_binding_leaks_on_rhs_false = format!(
            "{BASE_HEADER}\n\
            void BadLhs(Nodes r, bool flag) {{\n\
                if ((r.TryAcquireOwned() is some var h) && flag) {{\n\
                    r.Release(move h);\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&lhs_binding_leaks_on_rhs_false, "DK-E316");

        let or_untracked_binding = format!(
            "{BASE_HEADER}\n\
            void BadOr(Nodes r, bool flag) {{\n\
                if (flag || (r.TryAcquireOwned() is some var h)) {{\n\
                    Print(1);\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&or_untracked_binding, "DK-E316");

        let negated_untracked_binding = format!(
            "{BASE_HEADER}\n\
            void BadNot(Nodes r) {{\n\
                if (!(r.TryAcquireOwned() is some var h)) {{\n\
                    Print(1);\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&negated_untracked_binding, "DK-E316");
    }

    #[test]
    fn snapshot_scope_enforces_affine_soundness() {
        let header = r#"
namespace Affine.Snapshot;

[Snapshot]
region World[16] {
    u32 Val;
}
"#;
        let ok_src = format!(
            "{header}\n\
            void Ok(World w, bool fail) {{\n\
                snapshot (w) {{\n\
                    OwnedId<World> h = w.AcquireOwned();\n\
                    if (fail) {{\n\
                        w.Rollback();\n\
                    }}\n\
                    w.Release(move h);\n\
                }}\n\
            }}\n"
        );
        assert_ok(&ok_src);

        let leak_src = format!(
            "{header}\n\
            void BadLeak(World w) {{\n\
                snapshot (w) {{\n\
                    OwnedId<World> h = w.AcquireOwned();\n\
                    w.Rollback();\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&leak_src, "DK-E316");

        let uaf_src = format!(
            "{header}\n\
            void BadUaf(World w) {{\n\
                OwnedId<World> h = w.AcquireOwned();\n\
                snapshot (w) {{\n\
                    w.Release(move h);\n\
                }}\n\
                Print(h.Slot);\n\
            }}\n"
        );
        assert_err_code(&uaf_src, "DK-E315");
    }
}
