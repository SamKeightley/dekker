#![forbid(unsafe_code)]

//! Affine typestate `protocol` validation and dataflow verification over
//! `OwnedId<R, Proto.State>` (`P1.7` / `F5` / `DK-E317`).
//!
//! Enforces statically with zero runtime overhead:
//! 1. Well-formed `protocol` state machines (non-empty states, unique initial state,
//!    at least one terminal state, valid transition targets, no duplicate edges).
//! 2. Legal state transitions (`[Transition(Proto.Event)]` must match declared protocol
//!    edges; `Spawn`/`SpawnDefault`/`TrySpawn`/`TrySpawnDefault` enter only the protocol's
//!    initial state).
//! 3. Strict affine ownership over `OwnedId<R, Proto.State>` (including `?` and `! E`
//!    wrappers): no use-after-move, no double-consume, no leaking non-terminal handles
//!    on scope exit/return/overwrite/`?`/`break`/`continue`, branch-consistent consumption
//!    across `if`/`else`/`switch`/`&&`/`||`/`??`, loop-safe consumption, LIFO `defer`
//!    verification, and full coverage across functions, `implement` methods, `pipeline`s,
//!    and `Expr::Lambda` bodies.

use std::collections::{BTreeMap, BTreeSet};

use dekker_front::ast::{
    AstArena, Attr, BinaryOp, Expr, ExprId, FnBody, FnDecl, LambdaBody, LambdaParam, Module,
    ParamDecl, ParamMode, PatternKind, PipelineDecl, RegionMember, Stmt, StmtId, SwitchPattern,
    TypeRef,
};
use dekker_front::diag::{DiagnosticBag, Span};
use dekker_front::parser::parse_standalone_type;

use crate::refinement::{unwrap_alias_type_ref, ResolvedTypeAlias};

/// Validated `protocol` finite-state machine metadata.
#[derive(Debug, Clone)]
pub struct ProtocolInfo {
    pub name: String,
    pub initial_state: String,
    pub states: BTreeSet<String>,
    pub terminal_states: BTreeSet<String>,
    /// `(from_state, event_name) -> target_state`
    pub transitions: BTreeMap<(String, String), String>,
    pub span: Span,
}

impl ProtocolInfo {
    pub fn is_terminal(&self, state: &str) -> bool {
        self.terminal_states.contains(state)
    }
}

/// Concrete protocol-tagged affine handle identity `OwnedId<Region, Proto.State>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtoHandleTy {
    pub region: String,
    pub proto: String,
    pub state: String,
}

impl ProtoHandleTy {
    pub fn display(&self) -> String {
        format!("OwnedId<{}, {}.{}>", self.region, self.proto, self.state)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapKind {
    Direct,
    Optional,
    Result,
}

impl WrapKind {
    fn display_with(self, h: &ProtoHandleTy) -> String {
        match self {
            Self::Direct => h.display(),
            Self::Optional => format!("{}?", h.display()),
            Self::Result => format!("{} ! ...", h.display()),
        }
    }
}

/// Resolves `OwnedId<R, P.S>` (unwrapping any `type` alias on the handle or region)
/// into `(ProtoHandleTy, WrapKind)`.
pub fn extract_proto_handle(
    ty: &TypeRef,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
) -> Option<(ProtoHandleTy, WrapKind)> {
    let unwrapped = unwrap_alias_type_ref(ty, aliases);
    let (region_raw, proto, state) = unwrapped.split_owned_protocol()?;
    let region = aliases
        .get(region_raw)
        .map_or_else(|| region_raw.to_string(), |a| a.base_ty.name.clone());
    let wrap = if unwrapped.error_ty.is_some() {
        WrapKind::Result
    } else if unwrapped.optional {
        WrapKind::Optional
    } else {
        WrapKind::Direct
    };
    Some((
        ProtoHandleTy {
            region,
            proto: proto.to_string(),
            state: state.to_string(),
        },
        wrap,
    ))
}

/// Returns `true` if `ty` directly is or recursively contains an `OwnedId<R, P.S>`
/// (including inside `T ! E` error payloads or `fn(...)` signatures).
fn contains_proto_handle(ty: &TypeRef, aliases: &BTreeMap<String, ResolvedTypeAlias>) -> bool {
    contains_proto_handle_depth(ty, aliases, 0)
}

fn contains_proto_handle_depth(
    ty: &TypeRef,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
    depth: u32,
) -> bool {
    if depth >= 16 {
        return false;
    }
    let unwrapped = unwrap_alias_type_ref(ty, aliases);
    if unwrapped.split_owned_protocol().is_some() {
        return true;
    }
    if let Some(err) = &unwrapped.error_ty {
        if contains_proto_handle_depth(err, aliases, depth + 1) {
            return true;
        }
    }
    if unwrapped.name == "fn" {
        if let Some((params, ret)) = unwrapped.split_fn_sig() {
            for p in params {
                if let Some(pt) = parse_standalone_type(&p, ty.span) {
                    if contains_proto_handle_depth(&pt, aliases, depth + 1) {
                        return true;
                    }
                }
            }
            if let Some(rt) = parse_standalone_type(&ret, ty.span) {
                if contains_proto_handle_depth(&rt, aliases, depth + 1) {
                    return true;
                }
            }
        }
    }
    false
}

/// Validates all `protocol` declarations in `module`, returning a deterministic map
/// of protocol definitions.
pub fn validate_protocols(
    module: &Module,
    diags: &mut DiagnosticBag,
) -> BTreeMap<String, ProtocolInfo> {
    let mut existing = BTreeSet::new();
    for e in &module.enums {
        existing.insert(e.name.clone());
    }
    for s in &module.structs {
        existing.insert(s.name.clone());
    }
    for r in &module.regions {
        existing.insert(r.name.clone());
        if r.is_variant {
            existing.insert(format!("{}Tag", r.name));
        }
    }
    for i in &module.interfaces {
        existing.insert(i.name.clone());
    }
    for ta in &module.type_aliases {
        existing.insert(ta.name.clone());
    }

    let mut out = BTreeMap::new();
    for decl in &module.protocols {
        if existing.contains(&decl.name) || out.contains_key(&decl.name) {
            diags.error(
                "DK-E211",
                "protocol",
                format!("duplicate `protocol` declaration `{}`", decl.name),
                decl.span,
            );
            continue;
        }
        if decl.states.is_empty() {
            diags.error(
                "DK-E317",
                "protocol",
                format!("`protocol {}` must declare at least one `state`", decl.name),
                decl.span,
            );
            continue;
        }

        let mut states = BTreeSet::new();
        let mut initial_candidates = Vec::new();
        let mut terminal_states = BTreeSet::new();
        for st in &decl.states {
            if !states.insert(st.name.clone()) {
                diags.error(
                    "DK-E317",
                    "protocol",
                    format!("duplicate state `{}` in `protocol {}`", st.name, decl.name),
                    st.span,
                );
                continue;
            }
            let is_init = has_attr(&st.attrs, "Initial");
            let is_term = has_attr(&st.attrs, "Terminal");
            if is_init {
                initial_candidates.push((st.name.clone(), st.span));
            }
            if is_term && !st.transitions.is_empty() {
                diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "`[Terminal]` state `{}.{}` cannot declare outgoing transitions",
                        decl.name, st.name
                    ),
                    st.span,
                );
            }
            if is_term || st.transitions.is_empty() {
                terminal_states.insert(st.name.clone());
            }
        }

        let initial_state = if initial_candidates.len() > 1 {
            diags.error(
                "DK-E317",
                "protocol",
                format!(
                    "`protocol {}` declares multiple `[Initial]` states; at most one initial state is allowed",
                    decl.name
                ),
                initial_candidates[1].1,
            );
            initial_candidates[0].0.clone()
        } else if let Some((init, _)) = initial_candidates.first() {
            init.clone()
        } else {
            decl.states[0].name.clone()
        };

        if terminal_states.is_empty() {
            diags.error(
                "DK-E317",
                "protocol",
                format!(
                    "`protocol {}` must declare at least one terminal state (an empty state or `[Terminal]`)",
                    decl.name
                ),
                decl.span,
            );
        }

        let mut transitions: BTreeMap<(String, String), String> = BTreeMap::new();
        for st in &decl.states {
            for tr in &st.transitions {
                if !states.contains(&tr.target) {
                    diags.error(
                        "DK-E317",
                        "protocol",
                        format!(
                            "transition `on {} -> {}` in `{}.{}` targets undeclared state `{}`",
                            tr.event, tr.target, decl.name, st.name, tr.target
                        ),
                        tr.span,
                    );
                    continue;
                }
                if transitions
                    .insert((st.name.clone(), tr.event.clone()), tr.target.clone())
                    .is_some()
                {
                    diags.error(
                        "DK-E317",
                        "protocol",
                        format!(
                            "duplicate transition event `on {}` in `{}.{}`",
                            tr.event, decl.name, st.name
                        ),
                        tr.span,
                    );
                }
            }
        }

        out.insert(
            decl.name.clone(),
            ProtocolInfo {
                name: decl.name.clone(),
                initial_state,
                states,
                terminal_states,
                transitions,
                span: decl.span,
            },
        );
    }

    out
}

/// Verifies all protocol handle annotations, `[Transition(...)]` contracts, and
/// affine typestate control-flow across every function, `implement` method,
/// `pipeline`, and `Expr::Lambda` body.
pub fn verify_protocol_usage(
    module: &Module,
    protocols: &BTreeMap<String, ProtocolInfo>,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &BTreeMap<StmtId, bool>,
    expr_types: &BTreeMap<ExprId, TypeRef>,
    diags: &mut DiagnosticBag,
) {
    // 1. Forbid protocol handles in containers (`const`, `struct`, `columns`, `region`)
    for c in &module.consts {
        if contains_proto_handle(&c.ty, aliases) {
            diags.error(
                "DK-E317",
                "protocol",
                format!(
                    "constant `{}` cannot hold an affine protocol handle `{}`",
                    c.name,
                    c.ty.format_dekker()
                ),
                c.span,
            );
        }
    }
    for st in &module.structs {
        for f in &st.fields {
            if contains_proto_handle(&f.ty, aliases) {
                diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "struct field `{}.{}` cannot store affine protocol handle `{}`",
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
            if contains_proto_handle(&c.ty, aliases) {
                diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "columns schema `{}.{}` cannot store affine protocol handle `{}`",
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
                if contains_proto_handle(&col.ty, aliases) {
                    diags.error(
                        "DK-E317",
                        "protocol",
                        format!(
                            "region column `{}.{}` cannot store affine protocol handle `{}`",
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
                    if contains_proto_handle(&col.ty, aliases) {
                        diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "variant region column `{}.{}.{}` cannot store affine protocol handle `{}`",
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
    for ta in &module.type_aliases {
        validate_proto_type_ref(&ta.base_ty, protocols, aliases, diags);
    }
    for iface in &module.interfaces {
        for m in &iface.methods {
            validate_proto_type_ref(&m.ret_ty, protocols, aliases, diags);
            for p in &m.params {
                validate_proto_type_ref(&p.ty, protocols, aliases, diags);
            }
        }
    }

    // 2. Build callable lookup tables (functions, implement methods, pipelines, regions, enums)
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
    let mut region_names: BTreeSet<&str> = BTreeSet::new();
    for r in &module.regions {
        region_names.insert(r.name.as_str());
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

    let ctx = ProtoEnv {
        module,
        protocols,
        aliases,
        comptime_branches,
        expr_types,
        fn_map: &fn_map,
        impl_map: &impl_map,
        pipe_map: &pipe_map,
        region_names: &region_names,
        enum_names: &enum_names,
    };

    // 3. Verify all free functions, `implement` methods, and `pipeline`s
    for func in &module.functions {
        if func.is_ghost {
            continue;
        }
        let mut checker = FnProtoChecker::new(&ctx, diags);
        checker.check_function(func, None);
    }
    for imp in &module.implements {
        for method in &imp.methods {
            if method.is_ghost {
                continue;
            }
            let mut checker = FnProtoChecker::new(&ctx, diags);
            checker.check_function(method, Some(imp.target_ty.as_str()));
        }
    }
    for pipe in &module.pipelines {
        let mut checker = FnProtoChecker::new(&ctx, diags);
        checker.check_pipeline(pipe);
    }
}

struct ProtoEnv<'a> {
    module: &'a Module,
    protocols: &'a BTreeMap<String, ProtocolInfo>,
    aliases: &'a BTreeMap<String, ResolvedTypeAlias>,
    comptime_branches: &'a BTreeMap<StmtId, bool>,
    expr_types: &'a BTreeMap<ExprId, TypeRef>,
    fn_map: &'a BTreeMap<&'a str, &'a FnDecl>,
    impl_map: &'a BTreeMap<(&'a str, &'a str), &'a FnDecl>,
    pipe_map: &'a BTreeMap<&'a str, &'a PipelineDecl>,
    region_names: &'a BTreeSet<&'a str>,
    enum_names: &'a BTreeSet<String>,
}

#[derive(Debug, Clone)]
enum SlotState {
    Live {
        ty: ProtoHandleTy,
        wrap: WrapKind,
        borrowed: bool,
        span: Span,
    },
    Moved {
        ty: ProtoHandleTy,
        wrap: WrapKind,
        moved_at: Span,
    },
}

#[derive(Debug, Clone)]
enum LocalSlot {
    NonHandle,
    Handle(SlotState),
}

type ScopeMap = BTreeMap<String, LocalSlot>;

#[derive(Debug, Clone)]
struct TransitionSpec {
    proto: String,
    from_state: String,
    to_state: String,
    to_is_terminal: bool,
}

#[derive(Debug, Clone)]
struct LoopCtx {
    scope_depth: usize,
    entry_scopes: Vec<ScopeMap>,
    break_states: Vec<Vec<ScopeMap>>,
}

struct FnProtoChecker<'a, 'd> {
    env: &'a ProtoEnv<'a>,
    diags: &'d mut DiagnosticBag,
    /// Lexical scopes of variable bindings (`NonHandle` shadows outer handles safely).
    scopes: Vec<ScopeMap>,
    /// Lexical scopes mapping variable names -> concrete region name.
    region_scopes: Vec<BTreeMap<String, String>>,
    /// Lexical scopes of deferred statement blocks (executed LIFO on exit).
    defer_scopes: Vec<Vec<(Vec<StmtId>, Span)>>,
    /// Function return handle type (if returning `OwnedId<R, P.S>`, `?`, or `! E`).
    ret_handle: Option<(ProtoHandleTy, WrapKind)>,
    /// Validated `[Transition(Proto.Event)]` spec for this function, if present.
    transition_spec: Option<TransitionSpec>,
    /// Active loop contexts for `break`/`continue` affine verification.
    loop_stack: Vec<LoopCtx>,
    /// Scope depth at which the enclosing `parallel` / `parallel foreach` began.
    parallel_scope_depth: Option<usize>,
    /// Prevents re-entrant defer execution if an invalid `defer` body contains `return`/`break`/`continue`.
    in_defer: bool,
}

impl<'a, 'd> FnProtoChecker<'a, 'd> {
    fn new(env: &'a ProtoEnv<'a>, diags: &'d mut DiagnosticBag) -> Self {
        Self {
            env,
            diags,
            scopes: vec![BTreeMap::new()],
            region_scopes: vec![BTreeMap::new()],
            defer_scopes: vec![Vec::new()],
            ret_handle: None,
            transition_spec: None,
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
                let leaks: Vec<(String, ProtoHandleTy, WrapKind, Span)> = frame
                    .iter()
                    .filter_map(|(name, slot)| match slot {
                        LocalSlot::Handle(SlotState::Live {
                            ty,
                            wrap,
                            borrowed: false,
                            span,
                        }) if !self.is_terminal_handle(ty) => {
                            Some((name.clone(), ty.clone(), *wrap, *span))
                        }
                        _ => None,
                    })
                    .collect();
                for (name, ty, wrap, decl_span) in leaks {
                    self.diags.error(
                        "DK-E317",
                        "protocol",
                        format!(
                            "protocol handle `{name}` (`{}`) in non-terminal state `{}.{}` dropped at scope exit (declared at line {})",
                            wrap.display_with(&ty),
                            ty.proto,
                            ty.state,
                            decl_span.line
                        ),
                        exit_span,
                    );
                }
            }
        }
        self.scopes.pop();
        self.region_scopes.pop();
        self.defer_scopes.pop();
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

    /// Runs deferred bodies and checks handle leaks for all scopes `depth >= from_depth`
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
            let leaks: Vec<(String, ProtoHandleTy, WrapKind, Span)> = self.scopes[depth]
                .iter()
                .filter_map(|(name, slot)| match slot {
                    LocalSlot::Handle(SlotState::Live {
                        ty,
                        wrap,
                        borrowed: false,
                        span,
                    }) if !self.is_terminal_handle(ty) => {
                        Some((name.clone(), ty.clone(), *wrap, *span))
                    }
                    _ => None,
                })
                .collect();
            for (name, ty, wrap, decl_span) in leaks {
                self.diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "protocol handle `{name}` (`{}`) in non-terminal state `{}.{}` leaked before exit (declared at line {})",
                        wrap.display_with(&ty),
                        ty.proto,
                        ty.state,
                        decl_span.line
                    ),
                    exit_span,
                );
            }
        }
    }

    /// Simulates an early-return error path (`?`) on a snapshot so any outer live
    /// handles not cleaned up by active `defer` blocks are flagged without mutating
    /// the happy-path state.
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

    fn lookup_handle(&self, name: &str) -> Option<(usize, &SlotState)> {
        for (idx, frame) in self.scopes.iter().enumerate().rev() {
            if let Some(slot) = frame.get(name) {
                return match slot {
                    LocalSlot::Handle(st) => Some((idx, st)),
                    LocalSlot::NonHandle => None,
                };
            }
        }
        None
    }

    fn lookup_handle_mut(&mut self, name: &str) -> Option<(usize, &mut SlotState)> {
        for (idx, frame) in self.scopes.iter_mut().enumerate().rev() {
            if let Some(slot) = frame.get_mut(name) {
                return match slot {
                    LocalSlot::Handle(st) => Some((idx, st)),
                    LocalSlot::NonHandle => None,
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

    fn bind_non_handle(&mut self, name: String) {
        if let Some(frame) = self.scopes.last_mut() {
            frame.insert(name, LocalSlot::NonHandle);
        }
    }

    fn bind_region_var(&mut self, name: String, region: String) {
        if let Some(frame) = self.region_scopes.last_mut() {
            frame.insert(name, region);
        }
    }

    fn bind_handle(&mut self, name: String, state: SlotState, span: Span) {
        let leaked = self.scopes.last().and_then(|frame| match frame.get(&name) {
            Some(LocalSlot::Handle(SlotState::Live {
                ty: prev_ty,
                borrowed: false,
                ..
            })) => Some(prev_ty.clone()),
            _ => None,
        });
        if let Some(prev_ty) = leaked {
            if !self.is_terminal_handle(&prev_ty) {
                self.diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "redeclaring `{name}` drops live protocol handle `{}` in non-terminal state `{}.{}`",
                        prev_ty.display(),
                        prev_ty.proto,
                        prev_ty.state
                    ),
                    span,
                );
            }
        }
        if let Some(frame) = self.scopes.last_mut() {
            frame.insert(name, LocalSlot::Handle(state));
        }
    }

    fn is_terminal_handle(&self, ty: &ProtoHandleTy) -> bool {
        self.env
            .protocols
            .get(&ty.proto)
            .is_some_and(|p| p.is_terminal(&ty.state))
    }

    fn check_function(&mut self, func: &FnDecl, impl_target: Option<&str>) {
        let subject = match impl_target {
            Some(t) => format!("{t}.{}", func.name),
            None => func.name.clone(),
        };

        validate_proto_type_ref(
            &func.ret_ty,
            self.env.protocols,
            self.env.aliases,
            self.diags,
        );
        self.ret_handle = extract_proto_handle(&func.ret_ty, self.env.aliases);

        if let Some(target) = impl_target {
            if self.env.region_names.contains(target) {
                self.bind_region_var("self".to_string(), target.to_string());
            }
        }

        for p in &func.params {
            self.bind_param(p, &subject);
        }

        self.transition_spec = self.validate_transition_attr(func, &subject);

        if let FnBody::Block(stmts) = &func.body {
            let exited = self.check_stmts(stmts);
            if !exited {
                self.exit_scopes_from(0, func.span);
            }
        }
    }

    fn check_pipeline(&mut self, pipe: &PipelineDecl) {
        for p in &pipe.params {
            self.bind_param(p, &pipe.name);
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
                if contains_proto_handle(ty, self.env.aliases) {
                    self.diags.error(
                        "DK-E317",
                        "protocol",
                        format!(
                            "non-escaping closure parameter `{pname}` cannot take affine protocol handle `{}`",
                            ty.format_dekker()
                        ),
                        lp.span,
                    );
                }
                let unwrapped = unwrap_alias_type_ref(ty, self.env.aliases);
                if self.env.region_names.contains(unwrapped.name.as_str()) {
                    self.bind_region_var(pname.clone(), unwrapped.name);
                }
            }
            self.bind_non_handle(pname);
        }
        match body {
            LambdaBody::Expr(e) => {
                if let Some((prod_h, wrap)) = self.eval_expr_for_handle(*e, None) {
                    if !self.is_terminal_handle(&prod_h) {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "non-escaping closure cannot return affine protocol handle `{}`",
                                wrap.display_with(&prod_h)
                            ),
                            span,
                        );
                    }
                }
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

    fn bind_param(&mut self, p: &ParamDecl, subject: &str) {
        validate_proto_type_ref(&p.ty, self.env.protocols, self.env.aliases, self.diags);
        let unwrapped = unwrap_alias_type_ref(&p.ty, self.env.aliases);
        if self.env.region_names.contains(unwrapped.name.as_str()) {
            self.bind_region_var(p.name.clone(), unwrapped.name);
        }
        if let Some((h, wrap)) = extract_proto_handle(&p.ty, self.env.aliases) {
            if matches!(p.mode, ParamMode::Ref | ParamMode::Out) {
                self.diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "protocol handle parameter `{}` in `{subject}` cannot use `ref` or `out`; use `move` (ownership transfer) or `in` (borrow)",
                        p.name
                    ),
                    p.span,
                );
            }
            let borrowed = matches!(p.mode, ParamMode::In);
            self.bind_handle(
                p.name.clone(),
                SlotState::Live {
                    ty: h,
                    wrap,
                    borrowed,
                    span: p.span,
                },
                p.span,
            );
        } else {
            self.bind_non_handle(p.name.clone());
        }
    }

    fn validate_transition_attr(&mut self, func: &FnDecl, subject: &str) -> Option<TransitionSpec> {
        let attrs: Vec<&Attr> = func
            .attrs
            .iter()
            .filter(|a| a.name == "Transition")
            .collect();
        if attrs.is_empty() {
            return None;
        }
        if attrs.len() > 1 {
            self.diags.error(
                "DK-E317",
                "protocol",
                format!("`{subject}` cannot declare multiple `[Transition(...)]` attributes"),
                attrs[1].span,
            );
            return None;
        }
        let attr = attrs[0];
        if attr.args.len() != 1 || attr.args[0].key.is_some() {
            self.diags.error(
                "DK-E317",
                "protocol",
                format!("`[Transition(...)]` on `{subject}` expects `Proto.Event`"),
                attr.span,
            );
            return None;
        }
        let raw = attr.args[0].value.trim();
        let Some((proto_name, event_name)) = raw.rsplit_once('.') else {
            self.diags.error(
                "DK-E317",
                "protocol",
                format!("`[Transition({raw})]` on `{subject}` must use `Proto.Event` syntax"),
                attr.span,
            );
            return None;
        };
        let proto_name = proto_name.trim();
        let event_name = event_name.trim();
        let Some(proto) = self.env.protocols.get(proto_name) else {
            self.diags.error(
                "DK-E317",
                "protocol",
                format!("unknown protocol `{proto_name}` in `[Transition({raw})]`"),
                attr.span,
            );
            return None;
        };

        let move_params: Vec<(&str, ProtoHandleTy)> = func
            .params
            .iter()
            .filter(|p| !matches!(p.mode, ParamMode::In | ParamMode::Ref | ParamMode::Out))
            .filter_map(|p| {
                let (h, wrap) = extract_proto_handle(&p.ty, self.env.aliases)?;
                if wrap == WrapKind::Direct && h.proto == proto_name {
                    Some((p.name.as_str(), h))
                } else {
                    None
                }
            })
            .collect();
        if move_params.len() != 1 {
            self.diags.error(
                "DK-E317",
                "protocol",
                format!(
                    "`[Transition({raw})]` on `{subject}` requires exactly one `move OwnedId<R, {proto_name}.State>` parameter"
                ),
                attr.span,
            );
            return None;
        }
        let (_, from_handle) = &move_params[0];
        let Some(expected_to) = proto
            .transitions
            .get(&(from_handle.state.clone(), event_name.to_string()))
        else {
            self.diags.error(
                "DK-E317",
                "protocol",
                format!(
                    "protocol `{proto_name}` has no transition `on {event_name}` from state `{}`",
                    from_handle.state
                ),
                attr.span,
            );
            return None;
        };

        let to_is_terminal = proto.is_terminal(expected_to);
        let ret_base = unwrap_alias_type_ref(&func.ret_ty, self.env.aliases);
        if let Some((ret_h, _)) = &self.ret_handle {
            if ret_h.region != from_handle.region || ret_h.proto != proto_name {
                self.diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "`[Transition({raw})]` on `{subject}` must return `OwnedId<{}, {proto_name}.{expected_to}>`, found `{}`",
                        from_handle.region,
                        ret_h.display()
                    ),
                    func.ret_ty.span,
                );
            } else if ret_h.state != *expected_to {
                self.diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "`[Transition({raw})]` transitions `{}.{}` -> `{expected_to}`, but `{subject}` returns `{}.{}`",
                        proto_name, from_handle.state, proto_name, ret_h.state
                    ),
                    func.ret_ty.span,
                );
            }
        } else if ret_base.name == "void" {
            if !to_is_terminal {
                self.diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "`[Transition({raw})]` transitions to non-terminal state `{proto_name}.{expected_to}` and cannot return `void`"
                    ),
                    func.ret_ty.span,
                );
            }
        } else {
            self.diags.error(
                "DK-E317",
                "protocol",
                format!(
                    "`[Transition({raw})]` on `{subject}` must return `OwnedId<{}, {proto_name}.{expected_to}>`{}",
                    from_handle.region,
                    if to_is_terminal { " or `void`" } else { "" }
                ),
                func.ret_ty.span,
            );
        }

        Some(TransitionSpec {
            proto: proto_name.to_string(),
            from_state: from_handle.state.clone(),
            to_state: expected_to.clone(),
            to_is_terminal,
        })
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
            Stmt::VarDecl { ty, name, init, .. } => {
                let vname = self.env.module.arena.text.resolve(name).to_string();
                let mut declared_handle = None;
                let mut declared_region = None;
                if let Some(ref t) = ty {
                    validate_proto_type_ref(t, self.env.protocols, self.env.aliases, self.diags);
                    declared_handle = extract_proto_handle(t, self.env.aliases);
                    let unwrapped = unwrap_alias_type_ref(t, self.env.aliases);
                    if self.env.region_names.contains(unwrapped.name.as_str()) {
                        declared_region = Some(unwrapped.name);
                    }
                }
                if declared_region.is_none() {
                    declared_region = self.resolve_expr_region(init);
                }

                let init_handle = self.eval_expr_for_handle(init, declared_handle.as_ref());
                if let Some(reg) = declared_region {
                    self.bind_region_var(vname.clone(), reg);
                }

                if let Some((decl_h, decl_wrap)) = declared_handle {
                    // Reject `OwnedId<R, P.S>? x = none;` vs live init cleanly
                    if decl_wrap == WrapKind::Optional && is_none_expr(init, &self.env.module.arena)
                    {
                        self.bind_handle(
                            vname,
                            SlotState::Moved {
                                ty: decl_h,
                                wrap: decl_wrap,
                                moved_at: span,
                            },
                            span,
                        );
                    } else {
                        if let Some((ref init_h, _)) = init_handle {
                            self.check_handle_state_conversion(init_h, &decl_h, span, false);
                        }
                        self.bind_handle(
                            vname,
                            SlotState::Live {
                                ty: decl_h,
                                wrap: decl_wrap,
                                borrowed: false,
                                span,
                            },
                            span,
                        );
                    }
                } else if let Some((prod_h, prod_wrap)) = init_handle {
                    self.bind_handle(
                        vname,
                        SlotState::Live {
                            ty: prod_h,
                            wrap: prod_wrap,
                            borrowed: false,
                            span,
                        },
                        span,
                    );
                } else {
                    self.bind_non_handle(vname);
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
                let target_expected: Option<(usize, ProtoHandleTy, WrapKind)> =
                    target_ident.as_deref().and_then(|tname| {
                        self.lookup_handle(tname).map(|(depth, st)| match st {
                            SlotState::Live { ty, wrap, .. }
                            | SlotState::Moved { ty, wrap, .. } => (depth, ty.clone(), *wrap),
                        })
                    });

                // Evaluate RHS first so `h = Send(s, h);` consumes old `h` before rebinding.
                let expected_pair = target_expected
                    .as_ref()
                    .map(|(_, ty, wrap)| (ty.clone(), *wrap));
                let rhs_handle = self.eval_expr_for_handle(value, expected_pair.as_ref());

                if let Some(tname) = target_ident {
                    if let Some(reg) = self.resolve_expr_region(value) {
                        self.bind_region_var(tname.clone(), reg);
                    }
                    if let Some((depth, exp_h, exp_wrap)) = target_expected {
                        if let Some(LocalSlot::Handle(SlotState::Live {
                            ty: prev_ty,
                            borrowed,
                            ..
                        })) = self.scopes[depth].get(&tname)
                        {
                            if *borrowed {
                                self.diags.error(
                                    "DK-E317",
                                    "protocol",
                                    format!(
                                        "cannot overwrite borrowed `in` protocol handle `{tname}`"
                                    ),
                                    span,
                                );
                            } else if !self.is_terminal_handle(prev_ty) {
                                self.diags.error(
                                    "DK-E317",
                                    "protocol",
                                    format!(
                                        "overwriting `{tname}` leaks live protocol handle `{}` in non-terminal state `{}.{}`",
                                        prev_ty.display(),
                                        prev_ty.proto,
                                        prev_ty.state
                                    ),
                                    span,
                                );
                            }
                        }
                        if exp_wrap == WrapKind::Optional
                            && is_none_expr(value, &self.env.module.arena)
                        {
                            self.scopes[depth].insert(
                                tname,
                                LocalSlot::Handle(SlotState::Moved {
                                    ty: exp_h,
                                    wrap: exp_wrap,
                                    moved_at: span,
                                }),
                            );
                        } else if let Some((rhs_h, _)) = rhs_handle {
                            self.check_handle_state_conversion(&rhs_h, &exp_h, span, false);
                            self.scopes[depth].insert(
                                tname,
                                LocalSlot::Handle(SlotState::Live {
                                    ty: exp_h,
                                    wrap: exp_wrap,
                                    borrowed: false,
                                    span,
                                }),
                            );
                        }
                    } else if let Some((rhs_h, rhs_wrap)) = rhs_handle {
                        self.bind_handle(
                            tname,
                            SlotState::Live {
                                ty: rhs_h,
                                wrap: rhs_wrap,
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
                if let Some((prod_h, wrap)) = self.eval_expr_for_handle(expr, None) {
                    if !self.is_terminal_handle(&prod_h) {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "discarded protocol handle `{}` in non-terminal state `{}.{}`",
                                wrap.display_with(&prod_h),
                                prod_h.proto,
                                prod_h.state
                            ),
                            span,
                        );
                    }
                }
                false
            }
            Stmt::Return(opt_expr) => {
                if let Some(e) = opt_expr {
                    let expected = self.ret_handle.clone();
                    let prod = self.eval_expr_for_handle(e, expected.as_ref());
                    if let (Some((ret_h, _)), Some((prod_h, _))) = (&expected, &prod) {
                        self.check_handle_state_conversion(prod_h, ret_h, span, true);
                    }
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

                let pat_bind = self.eval_if_cond_for_pattern(cond, span);

                let before_scopes = self.scopes.clone();
                let before_regions = self.region_scopes.clone();
                let before_defers = self.defer_scopes.clone();

                // Then branch
                self.push_scope();
                if let Some((bname, bty, bspan)) = pat_bind {
                    self.bind_handle(
                        bname,
                        SlotState::Live {
                            ty: bty,
                            wrap: WrapKind::Direct,
                            borrowed: false,
                            span: bspan,
                        },
                        bspan,
                    );
                }
                let then_exits = self.check_stmts(&then_body);
                self.pop_scope(!then_exits, span);
                let after_then = self.scopes.clone();

                // Else branch
                self.scopes = before_scopes.clone();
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
                        self.scopes = before_scopes;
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
                            &before_scopes,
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
                let init_handle = self.eval_expr_for_handle(init, None);
                let vname = self.env.module.arena.text.resolve(var).to_string();

                let before_scopes = self.scopes.clone();
                let before_regions = self.region_scopes.clone();
                let before_defers = self.defer_scopes.clone();

                // With body (when optional init is present)
                self.push_scope();
                if let Some((bty, bwrap)) = init_handle {
                    let bound_wrap = if bwrap == WrapKind::Optional {
                        WrapKind::Direct
                    } else {
                        bwrap
                    };
                    self.bind_handle(
                        vname,
                        SlotState::Live {
                            ty: bty,
                            wrap: bound_wrap,
                            borrowed: false,
                            span,
                        },
                        span,
                    );
                } else {
                    self.bind_non_handle(vname);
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
                self.walk_expr(cond);
                self.check_loop_cond_no_consume(&before, span);
                self.scopes = before;
                self.check_loop_body(&body, None, span);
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
                self.bind_non_handle(vname);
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
                self.bind_non_handle(vname);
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
                if let LocalSlot::Handle(SlotState::Live {
                    ty: prev_ty,
                    borrowed: false,
                    ..
                }) = prev_slot
                {
                    if self.is_terminal_handle(prev_ty) {
                        continue;
                    }
                    let still_live = matches!(
                        self.scopes[depth].get(name),
                        Some(LocalSlot::Handle(SlotState::Live { ty, .. })) if ty == prev_ty
                    );
                    if !still_live {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "loop condition cannot consume outer protocol handle `{name}` (`{}`) across iterations",
                                prev_ty.display()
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
                if let LocalSlot::Handle(SlotState::Live {
                    ty: prev_ty,
                    wrap: prev_wrap,
                    borrowed: false,
                    ..
                }) = prev_slot
                {
                    if self.is_terminal_handle(prev_ty) {
                        continue;
                    }
                    let ok = matches!(
                        self.scopes[depth].get(name),
                        Some(LocalSlot::Handle(SlotState::Live { ty, wrap, .. }))
                            if ty == prev_ty && wrap == prev_wrap
                    );
                    if !ok {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "protocol handle `{name}` (`{}`) is consumed inside a loop without being rebound to the same state before the next iteration",
                                prev_wrap.display_with(prev_ty)
                            ),
                            span,
                        );
                    }
                }
            }
        }
    }

    fn check_loop_body(&mut self, body: &[StmtId], step: Option<StmtId>, span: Span) {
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

        let lctx = self.loop_stack.pop().unwrap();
        self.region_scopes = before_regions;
        self.defer_scopes = before_defers;

        if lctx.break_states.is_empty() {
            self.scopes = before;
        } else {
            let mut states = Vec::with_capacity(1 + lctx.break_states.len());
            states.push(before.clone());
            states.extend(lctx.break_states);
            self.scopes = self.join_branch_states(&before, &states, span);
        }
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
                let LocalSlot::Handle(prev_st) = prev_slot else {
                    continue;
                };
                let mut any_live = false;
                let mut any_moved = false;
                let mut live_info: Option<(ProtoHandleTy, WrapKind)> = None;
                let mut moved_span = span;
                for br in branches {
                    if let Some(LocalSlot::Handle(st)) = br.get(depth).and_then(|f| f.get(name)) {
                        match st {
                            SlotState::Live { ty, wrap, .. } => {
                                any_live = true;
                                live_info = Some((ty.clone(), *wrap));
                            }
                            SlotState::Moved { moved_at, .. } => {
                                any_moved = true;
                                moved_span = *moved_at;
                            }
                        }
                    }
                }
                if any_live && any_moved {
                    if let Some((ref ty, wrap)) = live_info {
                        if !self.is_terminal_handle(ty) {
                            self.diags.error(
                                "DK-E317",
                                "protocol",
                                format!(
                                    "protocol handle `{name}` (`{}`) is consumed on one branch but remains live in non-terminal state on another",
                                    wrap.display_with(ty)
                                ),
                                span,
                            );
                        }
                    }
                    let (SlotState::Live { ty, wrap, .. } | SlotState::Moved { ty, wrap, .. }) =
                        prev_st;
                    joined[depth].insert(
                        name.clone(),
                        LocalSlot::Handle(SlotState::Moved {
                            ty: ty.clone(),
                            wrap: *wrap,
                            moved_at: moved_span,
                        }),
                    );
                } else if any_moved {
                    let (SlotState::Live { ty, wrap, .. } | SlotState::Moved { ty, wrap, .. }) =
                        prev_st;
                    joined[depth].insert(
                        name.clone(),
                        LocalSlot::Handle(SlotState::Moved {
                            ty: ty.clone(),
                            wrap: *wrap,
                            moved_at: moved_span,
                        }),
                    );
                }
            }
        }
        joined
    }

    fn eval_if_cond_for_pattern(
        &mut self,
        cond: ExprId,
        stmt_span: Span,
    ) -> Option<(String, ProtoHandleTy, Span)> {
        let u = unwrap_grouped_expr(cond, &self.env.module.arena);
        if let Expr::IsPattern {
            scrutinee,
            kind,
            binding,
        } = self.env.module.arena.expr(u).clone()
        {
            if matches!(kind, PatternKind::Some | PatternKind::Ok) {
                let want_wrap = if matches!(kind, PatternKind::Some) {
                    WrapKind::Optional
                } else {
                    WrapKind::Result
                };
                if let Some((ty, wrap)) = self.eval_expr_for_handle(scrutinee, None) {
                    if wrap == want_wrap {
                        if let Some(bsym) = binding {
                            let bname = self.env.module.arena.text.resolve(bsym).to_string();
                            return Some((bname, ty, self.env.module.arena.expr_span(u)));
                        }
                        if !self.is_terminal_handle(&ty) {
                            self.diags.error(
                                "DK-E317",
                                "protocol",
                                format!(
                                    "pattern match on `{}` discards live protocol handle without binding `var ...`",
                                    wrap.display_with(&ty)
                                ),
                                stmt_span,
                            );
                        }
                        return None;
                    }
                }
                return None;
            }
        }
        self.walk_expr(cond);
        None
    }

    fn consume_wrapped_scrutinee(
        &mut self,
        scrutinee: ExprId,
    ) -> Option<(ProtoHandleTy, WrapKind)> {
        let su = unwrap_grouped_or_move_expr(scrutinee, &self.env.module.arena);
        if let Expr::Ident(sym) = self.env.module.arena.expr(su) {
            let name = self.env.module.arena.text.resolve(*sym).to_string();
            let is_wrapped = self.lookup_handle(&name).is_some_and(|(_, st)| {
                matches!(
                    st,
                    SlotState::Live {
                        wrap: WrapKind::Optional | WrapKind::Result,
                        ..
                    } | SlotState::Moved {
                        wrap: WrapKind::Optional | WrapKind::Result,
                        ..
                    }
                )
            });
            if is_wrapped {
                return self.consume_handle(&name, self.env.module.arena.expr_span(su));
            }
        }
        let prod = self.eval_expr_for_handle(scrutinee, None);
        if let Some((ty, wrap)) = prod {
            if matches!(wrap, WrapKind::Optional | WrapKind::Result) {
                return Some((ty, wrap));
            }
            if !self.is_terminal_handle(&ty) {
                self.diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "switching on direct protocol handle `{}` discards it",
                        ty.display()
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
        wrapped: Option<WrapKind>,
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
        if wrapped == Some(WrapKind::Optional) && has_some && has_none {
            return true;
        }
        if wrapped == Some(WrapKind::Result) && has_ok && has_err {
            return true;
        }
        if let Some(ty) = self.env.expr_types.get(&scrutinee) {
            let unwrapped = unwrap_alias_type_ref(ty, self.env.aliases);
            if unwrapped.optional && has_some && has_none {
                return true;
            }
            if unwrapped.error_ty.is_some() && has_ok && has_err {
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
        scrut_wrapped: Option<&(ProtoHandleTy, WrapKind)>,
        arm_span: Span,
    ) {
        match pattern {
            SwitchPattern::Some(binding) => {
                if let Some((ty, WrapKind::Optional)) = scrut_wrapped {
                    if let Some(bsym) = binding {
                        let bname = self.env.module.arena.text.resolve(*bsym).to_string();
                        self.bind_handle(
                            bname,
                            SlotState::Live {
                                ty: ty.clone(),
                                wrap: WrapKind::Direct,
                                borrowed: false,
                                span: arm_span,
                            },
                            arm_span,
                        );
                    } else if !self.is_terminal_handle(ty) {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "`case some` ignores live protocol handle `{}` without binding `var ...`",
                                ty.display()
                            ),
                            arm_span,
                        );
                    }
                } else if let Some(bsym) = binding {
                    self.bind_non_handle(self.env.module.arena.text.resolve(*bsym).to_string());
                }
            }
            SwitchPattern::Ok(binding) => {
                if let Some((ty, WrapKind::Result)) = scrut_wrapped {
                    if let Some(bsym) = binding {
                        let bname = self.env.module.arena.text.resolve(*bsym).to_string();
                        self.bind_handle(
                            bname,
                            SlotState::Live {
                                ty: ty.clone(),
                                wrap: WrapKind::Direct,
                                borrowed: false,
                                span: arm_span,
                            },
                            arm_span,
                        );
                    } else if !self.is_terminal_handle(ty) {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "`case ok` ignores live protocol handle `{}` without binding `var ...`",
                                ty.display()
                            ),
                            arm_span,
                        );
                    }
                } else if let Some(bsym) = binding {
                    self.bind_non_handle(self.env.module.arena.text.resolve(*bsym).to_string());
                }
            }
            SwitchPattern::Err(Some(bsym)) => {
                self.bind_non_handle(self.env.module.arena.text.resolve(*bsym).to_string());
            }
            SwitchPattern::Expr(pat) => self.walk_expr(*pat),
            SwitchPattern::Err(None) | SwitchPattern::None | SwitchPattern::Default => {}
        }
    }

    /// Evaluates an expression in a value-producing position (init, assign RHS, return, or statement),
    /// validating any handle moves/spawns/transitions against `expected` and returning any produced
    /// `(ProtoHandleTy, WrapKind)`.
    fn eval_expr_for_handle(
        &mut self,
        expr_id: ExprId,
        expected: Option<&(ProtoHandleTy, WrapKind)>,
    ) -> Option<(ProtoHandleTy, WrapKind)> {
        let u = unwrap_grouped_expr(expr_id, &self.env.module.arena);
        let span = self.env.module.arena.expr_span(u);
        match self.env.module.arena.expr(u).clone() {
            Expr::Move(inner) => self.eval_expr_for_handle(inner, expected),
            Expr::Ident(sym) => {
                let name = self.env.module.arena.text.resolve(sym).to_string();
                if self.lookup_handle(&name).is_some() {
                    return self.consume_handle(&name, span);
                }
                None
            }
            Expr::OkVal(Some(inner)) => {
                let inner_exp = expected.map(|(h, _)| (h.clone(), WrapKind::Direct));
                let (h, _) = self.eval_expr_for_handle(inner, inner_exp.as_ref())?;
                Some((h, WrapKind::Result))
            }
            Expr::Try(inner) => {
                let prod = self.eval_expr_for_handle(inner, None);
                self.check_early_return_leaks(span);
                prod.map(|(h, _)| (h, WrapKind::Direct))
            }
            Expr::Binary {
                op: BinaryOp::Coalesce,
                lhs,
                rhs,
            } => {
                let lhs_exp = expected.map(|(h, _)| (h.clone(), WrapKind::Optional));
                let lhs_prod = self.eval_expr_for_handle(lhs, lhs_exp.as_ref());
                let after_lhs = self.scopes.clone();
                let rhs_exp = expected.map(|(h, _)| (h.clone(), WrapKind::Direct));
                let rhs_prod = self.eval_expr_for_handle(rhs, rhs_exp.as_ref());
                let after_rhs = self.scopes.clone();
                self.scopes =
                    self.join_branch_states(&after_lhs, &[after_lhs.clone(), after_rhs], span);
                lhs_prod.map(|(h, _)| (h, WrapKind::Direct)).or(rhs_prod)
            }
            Expr::Switch { scrutinee, arms } => {
                let scrut_wrapped = self.consume_wrapped_scrutinee(scrutinee);
                let before_scopes = self.scopes.clone();
                let before_regions = self.region_scopes.clone();
                let before_defers = self.defer_scopes.clone();

                let mut arm_states = Vec::with_capacity(arms.len());
                let mut produced: Option<(ProtoHandleTy, WrapKind)> = None;
                for arm in &arms {
                    self.scopes = before_scopes.clone();
                    self.region_scopes = before_regions.clone();
                    self.defer_scopes = before_defers.clone();
                    self.push_scope();
                    self.bind_switch_pattern(&arm.pattern, scrut_wrapped.as_ref(), arm.span);
                    if let Some(p) = self.eval_expr_for_handle(arm.value, expected) {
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
            Expr::Call { callee, args } => self.check_call_expr(callee, &args, expected, span),
            _ => {
                self.walk_expr(u);
                None
            }
        }
    }

    fn check_call_expr(
        &mut self,
        callee: ExprId,
        args: &[ExprId],
        expected: Option<&(ProtoHandleTy, WrapKind)>,
        call_span: Span,
    ) -> Option<(ProtoHandleTy, WrapKind)> {
        let cu = unwrap_grouped_expr(callee, &self.env.module.arena);

        // Method call: `r.Spawn(...)`, `r.SpawnDefault()`, `r.TrySpawn(...)`, `r.TrySpawnDefault()`, `r.TryGet(h, out var c)`, `r.Destroy(h)`, or `implement` method
        if let Expr::Field { base, field } = self.env.module.arena.expr(cu).clone() {
            let method = self.env.module.arena.text.resolve(field).to_string();
            let reg_name = self.resolve_expr_region(base);

            if let (Some(ref rname), "Spawn" | "SpawnDefault" | "TrySpawn" | "TrySpawnDefault") =
                (&reg_name, method.as_str())
            {
                let is_try_spawn = matches!(method.as_str(), "TrySpawn" | "TrySpawnDefault");
                self.walk_expr(base);
                for &a in args {
                    self.walk_expr(a);
                }
                if let Some((exp_h, exp_wrap)) = expected {
                    if exp_h.region != *rname {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "`{rname}.{method}` produces a handle for region `{rname}`, not `{}`",
                                exp_h.region
                            ),
                            call_span,
                        );
                    }
                    if let Some(proto) = self.env.protocols.get(&exp_h.proto) {
                        if exp_h.state != proto.initial_state {
                            self.diags.error(
                                "DK-E317",
                                "protocol",
                                format!(
                                    "`{method}` can only initialize protocol `{}` in its initial state `{}`, not `{}`",
                                    proto.name, proto.initial_state, exp_h.state
                                ),
                                call_span,
                            );
                        }
                    }
                    if is_try_spawn && *exp_wrap != WrapKind::Optional {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "`{method}` returns an optional handle `{}?`, not `{}`",
                                exp_h.display(),
                                exp_wrap.display_with(exp_h)
                            ),
                            call_span,
                        );
                    }
                    let produced_wrap = if is_try_spawn {
                        WrapKind::Optional
                    } else {
                        *exp_wrap
                    };
                    return Some((exp_h.clone(), produced_wrap));
                }
                return None;
            }

            if matches!(method.as_str(), "TryGet" | "TryGetAt" | "Get") {
                self.walk_expr(base);
                if let Some(&first_arg) = args.first() {
                    let au = unwrap_grouped_expr(first_arg, &self.env.module.arena);
                    if let Expr::Ident(hsym) = self.env.module.arena.expr(au) {
                        let hname = self.env.module.arena.text.resolve(*hsym).to_string();
                        if let Some((h_ty, _)) =
                            self.borrow_handle(&hname, self.env.module.arena.expr_span(au))
                        {
                            if let Some(ref rname) = reg_name {
                                if h_ty.region != *rname {
                                    self.diags.error(
                                        "DK-E317",
                                        "protocol",
                                        format!(
                                            "cannot call `{rname}.{method}` with handle `{hname}` belonging to region `{}`",
                                            h_ty.region
                                        ),
                                        call_span,
                                    );
                                }
                            }
                        }
                    } else {
                        self.walk_expr(first_arg);
                    }
                }
                for &a in args.iter().skip(1) {
                    self.walk_expr(a);
                }
                return None;
            }

            if method == "Destroy" {
                self.walk_expr(base);
                if let Some(&first_arg) = args.first() {
                    let au = unwrap_grouped_or_move_expr(first_arg, &self.env.module.arena);
                    if let Expr::Ident(hsym) = self.env.module.arena.expr(au) {
                        let hname = self.env.module.arena.text.resolve(*hsym).to_string();
                        if self.lookup_handle(&hname).is_some() {
                            if let Some((h_ty, wrap)) = self.consume_handle(&hname, call_span) {
                                if wrap != WrapKind::Direct {
                                    self.diags.error(
                                        "DK-E317",
                                        "protocol",
                                        format!(
                                            "cannot `Destroy` wrapped protocol handle `{hname}` (`{}`); unwrap it first",
                                            wrap.display_with(&h_ty)
                                        ),
                                        call_span,
                                    );
                                }
                                if let Some(ref rname) = reg_name {
                                    if h_ty.region != *rname {
                                        self.diags.error(
                                            "DK-E317",
                                            "protocol",
                                            format!(
                                                "cannot call `{rname}.Destroy` with handle `{hname}` belonging to region `{}`",
                                                h_ty.region
                                            ),
                                            call_span,
                                        );
                                    }
                                }
                                let allowed_by_transition =
                                    self.transition_spec.as_ref().is_some_and(|ts| {
                                        ts.proto == h_ty.proto
                                            && ts.from_state == h_ty.state
                                            && ts.to_is_terminal
                                    });
                                if !self.is_terminal_handle(&h_ty) && !allowed_by_transition {
                                    self.diags.error(
                                        "DK-E317",
                                        "protocol",
                                        format!(
                                            "cannot `Destroy` handle `{hname}` in non-terminal state `{}.{}` outside a terminal `[Transition]` function",
                                            h_ty.proto, h_ty.state
                                        ),
                                        call_span,
                                    );
                                }
                            }
                        }
                    } else {
                        self.walk_expr(first_arg);
                    }
                }
                for &a in args.iter().skip(1) {
                    self.walk_expr(a);
                }
                return None;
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
                    let label = format!("{target_ty}.{method}");
                    self.check_call_args_against_params(&label, &meth_decl.params, args);
                    let ret = extract_proto_handle(&meth_decl.ret_ty, self.env.aliases);
                    if let (None, Some((exp_h, exp_wrap))) = (&ret, expected) {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "cannot initialize protocol handle `{}` from non-protocol method `{label}`",
                                exp_wrap.display_with(exp_h)
                            ),
                            call_span,
                        );
                    }
                    return ret;
                }
            }
            for &a in args {
                self.walk_expr(a);
            }
            if let Some((exp_h, exp_wrap)) = expected {
                self.diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "cannot initialize protocol handle `{}` from non-region method `{method}`",
                        exp_wrap.display_with(exp_h)
                    ),
                    call_span,
                );
            }
            return None;
        }

        // Direct function or pipeline call
        if let Expr::Ident(fn_sym) = self.env.module.arena.expr(cu) {
            let fname = self.env.module.arena.text.resolve(*fn_sym).to_string();
            if let Some(&callee_fn) = self.env.fn_map.get(fname.as_str()) {
                self.check_call_args_against_params(&fname, &callee_fn.params, args);
                return extract_proto_handle(&callee_fn.ret_ty, self.env.aliases);
            }
            if let Some(&callee_pipe) = self.env.pipe_map.get(fname.as_str()) {
                self.check_call_args_against_params(&fname, &callee_pipe.params, args);
                return None;
            }
        }

        self.walk_expr(callee);
        for &a in args {
            self.walk_expr(a);
        }
        None
    }

    fn check_call_args_against_params(
        &mut self,
        callee_label: &str,
        params: &[ParamDecl],
        args: &[ExprId],
    ) {
        for (idx, &arg_id) in args.iter().enumerate() {
            let param = params.get(idx);
            let param_proto = param.and_then(|p| extract_proto_handle(&p.ty, self.env.aliases));
            let param_mode = param.map_or(ParamMode::Default, |p| p.mode);
            let au = unwrap_grouped_expr(arg_id, &self.env.module.arena);
            let arg_span = self.env.module.arena.expr_span(au);

            if let Some((exp_h, exp_wrap)) = param_proto {
                if matches!(param_mode, ParamMode::In) {
                    if let Expr::Ident(hsym) = self.env.module.arena.expr(au) {
                        let hname = self.env.module.arena.text.resolve(*hsym).to_string();
                        if let Some((actual_h, actual_wrap)) = self.borrow_handle(&hname, arg_span)
                        {
                            if actual_h != exp_h || actual_wrap != exp_wrap {
                                self.diags.error(
                                    "DK-E317",
                                    "protocol",
                                    format!(
                                        "argument {} of `{callee_label}` expects `{}`, found `{}`",
                                        idx + 1,
                                        exp_wrap.display_with(&exp_h),
                                        actual_wrap.display_with(&actual_h)
                                    ),
                                    arg_span,
                                );
                            }
                        }
                    } else {
                        self.walk_expr(arg_id);
                    }
                } else if let Some((actual_h, actual_wrap)) =
                    self.eval_expr_for_handle(arg_id, Some(&(exp_h.clone(), exp_wrap)))
                {
                    if actual_h != exp_h || actual_wrap != exp_wrap {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "argument {} of `{callee_label}` expects `{}`, found `{}`",
                                idx + 1,
                                exp_wrap.display_with(&exp_h),
                                actual_wrap.display_with(&actual_h)
                            ),
                            arg_span,
                        );
                    }
                }
            } else {
                // Non-protocol parameter: reject passing a protocol handle by value
                let au_move = unwrap_grouped_or_move_expr(arg_id, &self.env.module.arena);
                if let Expr::Ident(hsym) = self.env.module.arena.expr(au_move) {
                    let hname = self.env.module.arena.text.resolve(*hsym).to_string();
                    if let Some((_, SlotState::Live { ty, wrap, .. })) = self.lookup_handle(&hname)
                    {
                        let ty_disp = wrap.display_with(ty);
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "cannot pass affine protocol handle `{hname}` (`{ty_disp}`) to non-protocol parameter {} of `{callee_label}`",
                                idx + 1
                            ),
                            arg_span,
                        );
                        continue;
                    }
                }
                self.walk_expr(arg_id);
            }
        }
    }

    fn walk_expr(&mut self, expr_id: ExprId) {
        let span = self.env.module.arena.expr_span(expr_id);
        match self.env.module.arena.expr(expr_id).clone() {
            Expr::Ident(sym) => {
                let name = self.env.module.arena.text.resolve(sym).to_string();
                let _ = self.borrow_handle(&name, span);
            }
            Expr::Call { callee, args } => {
                if let Some((prod_h, wrap)) = self.check_call_expr(callee, &args, None, span) {
                    if !self.is_terminal_handle(&prod_h) {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "discarded protocol handle `{}` in non-terminal state `{}.{}`",
                                wrap.display_with(&prod_h),
                                prod_h.proto,
                                prod_h.state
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
            Expr::Move(inner) => {
                if let Some((prod_h, wrap)) = self.eval_expr_for_handle(inner, None) {
                    if !self.is_terminal_handle(&prod_h) {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "discarded protocol handle `{}` in non-terminal state `{}.{}`",
                                wrap.display_with(&prod_h),
                                prod_h.proto,
                                prod_h.state
                            ),
                            span,
                        );
                    }
                }
            }
            Expr::Try(inner) => {
                let prod = self.eval_expr_for_handle(inner, None);
                self.check_early_return_leaks(span);
                if let Some((h, _)) = prod {
                    if !self.is_terminal_handle(&h) {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "discarded protocol handle `{}` from `?` expression",
                                h.display()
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
                lhs,
                rhs,
            } => {
                if let Some((prod_h, _)) = self.eval_expr_for_handle(expr_id, None) {
                    if !self.is_terminal_handle(&prod_h) {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "discarded protocol handle `{}` from `??` expression",
                                prod_h.display()
                            ),
                            span,
                        );
                    }
                }
                let _ = (lhs, rhs);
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
                    if let dekker_front::ast::InterpPart::Expr(e) = part {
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
                    let want_wrap = if matches!(kind, PatternKind::Some) {
                        WrapKind::Optional
                    } else {
                        WrapKind::Result
                    };
                    if let Some((ty, wrap)) = self.eval_expr_for_handle(scrutinee, None) {
                        if wrap == want_wrap && binding.is_none() && !self.is_terminal_handle(&ty) {
                            self.diags.error(
                                "DK-E317",
                                "protocol",
                                format!(
                                    "pattern match on `{}` discards live protocol handle",
                                    wrap.display_with(&ty)
                                ),
                                span,
                            );
                        }
                        return;
                    }
                }
                self.walk_expr(scrutinee);
            }
            Expr::Switch { .. } => {
                if let Some((prod_h, wrap)) = self.eval_expr_for_handle(expr_id, None) {
                    if !self.is_terminal_handle(&prod_h) {
                        self.diags.error(
                            "DK-E317",
                            "protocol",
                            format!(
                                "discarded protocol handle `{}` from `switch` expression",
                                wrap.display_with(&prod_h)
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
                let outer_handles: BTreeSet<String> = self
                    .scopes
                    .iter()
                    .flat_map(|f| {
                        f.iter().filter_map(|(k, v)| match v {
                            LocalSlot::Handle(_) => Some(k.clone()),
                            LocalSlot::NonHandle => None,
                        })
                    })
                    .collect();
                let mut captured = Vec::new();
                match body {
                    LambdaBody::Expr(e) => {
                        collect_ident_refs_expr(
                            e,
                            &self.env.module.arena,
                            &bound,
                            &outer_handles,
                            &mut captured,
                        );
                    }
                    LambdaBody::Block(ref stmts) => {
                        collect_ident_refs_stmts(
                            stmts,
                            &self.env.module.arena,
                            &mut bound,
                            &outer_handles,
                            &mut captured,
                        );
                    }
                }
                for cap in captured {
                    self.diags.error(
                        "DK-E317",
                        "protocol",
                        format!("closure cannot capture affine protocol handle `{cap}`"),
                        span,
                    );
                }
                let mut sub = FnProtoChecker::new(self.env, self.diags);
                sub.check_lambda(&params, &body, span);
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

    fn consume_handle(&mut self, name: &str, span: Span) -> Option<(ProtoHandleTy, WrapKind)> {
        let (depth, st) = self.lookup_handle(name)?;
        let st_clone = st.clone();
        if self
            .parallel_scope_depth
            .is_some_and(|pdepth| depth < pdepth)
        {
            self.diags.error(
                "DK-E317",
                "protocol",
                format!("cannot move outer protocol handle `{name}` inside a `parallel` block"),
                span,
            );
            return None;
        }
        match st_clone {
            SlotState::Moved { ty, moved_at, .. } => {
                self.diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "use of moved protocol handle `{name}` (`{}`; previously moved at line {})",
                        ty.display(),
                        moved_at.line
                    ),
                    span,
                );
                None
            }
            SlotState::Live {
                ty, borrowed: true, ..
            } => {
                self.diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "cannot consume borrowed `in` protocol handle `{name}` (`{}`)",
                        ty.display()
                    ),
                    span,
                );
                None
            }
            SlotState::Live {
                ty,
                wrap,
                borrowed: false,
                ..
            } => {
                if let Some((_, slot)) = self.lookup_handle_mut(name) {
                    *slot = SlotState::Moved {
                        ty: ty.clone(),
                        wrap,
                        moved_at: span,
                    };
                }
                Some((ty, wrap))
            }
        }
    }

    fn borrow_handle(&mut self, name: &str, span: Span) -> Option<(ProtoHandleTy, WrapKind)> {
        let (_, st) = self.lookup_handle(name)?;
        match st.clone() {
            SlotState::Live { ty, wrap, .. } => Some((ty, wrap)),
            SlotState::Moved { ty, moved_at, .. } => {
                self.diags.error(
                    "DK-E317",
                    "protocol",
                    format!(
                        "use of moved protocol handle `{name}` (`{}`; previously moved at line {})",
                        ty.display(),
                        moved_at.line
                    ),
                    span,
                );
                None
            }
        }
    }

    fn check_handle_state_conversion(
        &mut self,
        from: &ProtoHandleTy,
        to: &ProtoHandleTy,
        span: Span,
        is_return: bool,
    ) {
        if from == to {
            return;
        }
        if from.region != to.region || from.proto != to.proto {
            self.diags.error(
                "DK-E317",
                "protocol",
                format!(
                    "incompatible protocol handle: expected `{}`, found `{}`",
                    to.display(),
                    from.display()
                ),
                span,
            );
            return;
        }
        // State transition is permitted ONLY on `return` inside a matching `[Transition(Proto.Event)]`
        if is_return {
            if let Some(ref ts) = self.transition_spec {
                if ts.proto == from.proto && ts.from_state == from.state && ts.to_state == to.state
                {
                    return;
                }
            }
        }
        self.diags.error(
            "DK-E317",
            "protocol",
            format!(
                "illegal protocol state transition `{}.{}` -> `{}.{}`{}",
                from.proto,
                from.state,
                to.proto,
                to.state,
                if is_return && self.transition_spec.is_none() {
                    " (annotate the function with `[Transition(Proto.Event)]`)"
                } else {
                    ""
                }
            ),
            span,
        );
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
            }
            Expr::Call { callee, .. } => {
                let cu = unwrap_grouped_expr(*callee, &self.env.module.arena);
                match self.env.module.arena.expr(cu) {
                    Expr::Field { base, field } => {
                        let method = self.env.module.arena.text.resolve(*field);
                        if method == "Init" {
                            if let Expr::Ident(sym) = self.env.module.arena.expr(*base) {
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
        }
        None
    }
}

fn validate_proto_type_ref(
    ty: &TypeRef,
    protocols: &BTreeMap<String, ProtocolInfo>,
    aliases: &BTreeMap<String, ResolvedTypeAlias>,
    diags: &mut DiagnosticBag,
) {
    let unwrapped = unwrap_alias_type_ref(ty, aliases);
    if let Some((h, _)) = extract_proto_handle(ty, aliases) {
        match protocols.get(&h.proto) {
            None => {
                diags.error(
                    "DK-E317",
                    "protocol",
                    format!("unknown protocol `{}` in `{}`", h.proto, h.display()),
                    ty.span,
                );
            }
            Some(pinfo) => {
                if !pinfo.states.contains(&h.state) {
                    diags.error(
                        "DK-E317",
                        "protocol",
                        format!(
                            "unknown state `{}` in `protocol {}` (valid states: {})",
                            h.state,
                            h.proto,
                            pinfo.states.iter().cloned().collect::<Vec<_>>().join(", ")
                        ),
                        ty.span,
                    );
                }
            }
        }
    }
    if let Some(err) = &unwrapped.error_ty {
        if contains_proto_handle(err, aliases) {
            diags.error(
                "DK-E317",
                "protocol",
                format!(
                    "protocol handle `{}` cannot be used as the error type in `T ! E`",
                    err.format_dekker()
                ),
                err.span,
            );
        }
    }
    if unwrapped.name == "fn" && contains_proto_handle(&unwrapped, aliases) {
        diags.error(
            "DK-E317",
            "protocol",
            format!(
                "non-escaping closure type `{}` cannot take or return affine protocol handles",
                ty.format_dekker()
            ),
            ty.span,
        );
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

fn collect_ident_refs_expr(
    id: ExprId,
    arena: &AstArena,
    bound: &BTreeSet<String>,
    targets: &BTreeSet<String>,
    out: &mut Vec<String>,
) {
    match arena.expr(id) {
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            if !bound.contains(name) && targets.contains(name) && !out.iter().any(|x| x == name) {
                out.push(name.to_string());
            }
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. } => {
            collect_ident_refs_expr(*base, arena, bound, targets, out);
        }
        Expr::Grouped(e)
        | Expr::Ref(e)
        | Expr::Move(e)
        | Expr::Unary { rhs: e, .. }
        | Expr::Try(e)
        | Expr::OkVal(Some(e))
        | Expr::ErrVal(e) => {
            collect_ident_refs_expr(*e, arena, bound, targets, out);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_ident_refs_expr(*lhs, arena, bound, targets, out);
            collect_ident_refs_expr(*rhs, arena, bound, targets, out);
        }
        Expr::Call { callee, args } => {
            collect_ident_refs_expr(*callee, arena, bound, targets, out);
            for &a in args {
                collect_ident_refs_expr(a, arena, bound, targets, out);
            }
        }
        Expr::BitIndex { base, bit } => {
            collect_ident_refs_expr(*base, arena, bound, targets, out);
            collect_ident_refs_expr(*bit, arena, bound, targets, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_ident_refs_expr(*base, arena, bound, targets, out);
            collect_ident_refs_expr(*hi, arena, bound, targets, out);
            collect_ident_refs_expr(*lo, arena, bound, targets, out);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                collect_ident_refs_expr(v, arena, bound, targets, out);
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let dekker_front::ast::InterpPart::Expr(e) = part {
                    collect_ident_refs_expr(*e, arena, bound, targets, out);
                }
            }
        }
        Expr::IsPattern { scrutinee, .. } => {
            collect_ident_refs_expr(*scrutinee, arena, bound, targets, out);
        }
        Expr::Switch { scrutinee, arms } => {
            collect_ident_refs_expr(*scrutinee, arena, bound, targets, out);
            for arm in arms {
                let mut b = bound.clone();
                if let Some(sym) = arm.pattern.binding() {
                    b.insert(arena.text.resolve(sym).to_string());
                }
                collect_ident_refs_expr(arm.value, arena, &b, targets, out);
            }
        }
        Expr::Query { source, stages } => {
            collect_ident_refs_expr(*source, arena, bound, targets, out);
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    collect_ident_refs_expr(rhs, arena, bound, targets, out);
                }
                let mut b = bound.clone();
                b.insert(arena.text.resolve(st.lambda_param).to_string());
                if let Some(sp) = st.second_param {
                    b.insert(arena.text.resolve(sp).to_string());
                }
                collect_ident_refs_expr(st.lambda_body, arena, &b, targets, out);
            }
        }
        Expr::Lambda { params, body } => {
            let mut b = bound.clone();
            for p in params {
                b.insert(arena.text.resolve(p.name).to_string());
            }
            match body {
                LambdaBody::Expr(e) => collect_ident_refs_expr(*e, arena, &b, targets, out),
                LambdaBody::Block(stmts) => {
                    collect_ident_refs_stmts(stmts, arena, &mut b, targets, out);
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
) {
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { name, init, .. } => {
                collect_ident_refs_expr(*init, arena, bound, targets, out);
                bound.insert(arena.text.resolve(*name).to_string());
            }
            Stmt::Assign { target, value, .. } => {
                collect_ident_refs_expr(*target, arena, bound, targets, out);
                collect_ident_refs_expr(*value, arena, bound, targets, out);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                collect_ident_refs_expr(*e, arena, bound, targets, out);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_ident_refs_expr(*cond, arena, bound, targets, out);
                let mut b1 = bound.clone();
                collect_ident_refs_stmts(then_body, arena, &mut b1, targets, out);
                let mut b2 = bound.clone();
                collect_ident_refs_stmts(else_body, arena, &mut b2, targets, out);
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                collect_ident_refs_expr(*init, arena, bound, targets, out);
                let mut b1 = bound.clone();
                b1.insert(arena.text.resolve(*var).to_string());
                collect_ident_refs_stmts(body, arena, &mut b1, targets, out);
                let mut b2 = bound.clone();
                collect_ident_refs_stmts(else_body, arena, &mut b2, targets, out);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_ident_refs_expr(*scrutinee, arena, bound, targets, out);
                for arm in arms {
                    let mut b = bound.clone();
                    if let Some(sym) = arm.pattern.binding() {
                        b.insert(arena.text.resolve(sym).to_string());
                    }
                    collect_ident_refs_stmts(&arm.body, arena, &mut b, targets, out);
                }
            }
            Stmt::While { cond, body } => {
                collect_ident_refs_expr(*cond, arena, bound, targets, out);
                let mut b = bound.clone();
                collect_ident_refs_stmts(body, arena, &mut b, targets, out);
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                collect_ident_refs_expr(*start, arena, bound, targets, out);
                collect_ident_refs_expr(*end, arena, bound, targets, out);
                let mut b = bound.clone();
                b.insert(arena.text.resolve(*var).to_string());
                collect_ident_refs_stmts(body, arena, &mut b, targets, out);
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                collect_ident_refs_expr(*region_expr, arena, bound, targets, out);
                let mut b = bound.clone();
                b.insert(arena.text.resolve(*var).to_string());
                collect_ident_refs_stmts(body, arena, &mut b, targets, out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut b = bound.clone();
                if let Some(i) = init {
                    collect_ident_refs_stmts(&[*i], arena, &mut b, targets, out);
                }
                if let Some(c) = cond {
                    collect_ident_refs_expr(*c, arena, &b, targets, out);
                }
                collect_ident_refs_stmts(body, arena, &mut b, targets, out);
                if let Some(s) = step {
                    collect_ident_refs_stmts(&[*s], arena, &mut b, targets, out);
                }
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                let mut b = bound.clone();
                collect_ident_refs_stmts(body, arena, &mut b, targets, out);
            }
            Stmt::Snapshot { region_expr, body } => {
                collect_ident_refs_expr(*region_expr, arena, bound, targets, out);
                let mut b = bound.clone();
                collect_ident_refs_stmts(body, arena, &mut b, targets, out);
            }
            Stmt::GhostBlock(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::doc::{generate_docs, DocSourceModule};
    use crate::fmt::format_source;
    use crate::lower_to_dir;
    use crate::visibility::resolve_package_visibility;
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
            diags.to_human("test.dk")
        );
    }

    fn assert_err_code(src: &str, code: &str) {
        let diags = check(src);
        assert!(
            diags.items().iter().any(|d| d.code == code),
            "expected `{code}`, got:\n{}",
            diags.to_human("test.dk")
        );
    }

    const SOCKET_TYPES: &str = r#"
namespace Proto.Test;

pub protocol SocketProto {
    [Initial]
    state Unbound {
        on Bind -> Bound;
        on Close -> Closed;
    }
    state Bound {
        on Connect -> Connected;
        on Close -> Closed;
    }
    state Connected {
        on Send -> Connected;
        on Close -> Closed;
    }
    [Terminal]
    state Closed;
}

enum NetErr : u8 {
    InvalidPort = 1,
}

region Sockets[8] {
    u32 Port;
    u32 Sent;
}
"#;

    const SOCKET_FNS: &str = r#"
OwnedId<Sockets, SocketProto.Unbound> Open(Sockets s) {
    return s.SpawnDefault();
}

OwnedId<Sockets, SocketProto.Unbound>? MaybeOpen(Sockets s, bool okFlag) {
    if (!okFlag) {
        return none;
    }
    return s.SpawnDefault();
}

OwnedId<Sockets, SocketProto.Unbound> ! NetErr TryOpen(Sockets s, u32 port) {
    if (port == 0) {
        return err NetErr.InvalidPort;
    }
    return ok s.SpawnDefault();
}

[Transition(SocketProto.Bind)]
OwnedId<Sockets, SocketProto.Bound> Bind(Sockets s, move OwnedId<Sockets, SocketProto.Unbound> h, u32 port) {
    if (s.TryGet(h, out var cur)) {
        cur.Port = port;
    }
    return h;
}

[Transition(SocketProto.Connect)]
OwnedId<Sockets, SocketProto.Connected> Connect(move OwnedId<Sockets, SocketProto.Bound> h) {
    return h;
}

[Transition(SocketProto.Send)]
OwnedId<Sockets, SocketProto.Connected> Send(Sockets s, move OwnedId<Sockets, SocketProto.Connected> h) {
    if (s.TryGet(h, out var cur)) {
        cur.Sent += 1;
    }
    return h;
}

[Transition(SocketProto.Close)]
void CloseUnbound(Sockets s, move OwnedId<Sockets, SocketProto.Unbound> h) {
    s.Destroy(h);
}

[Transition(SocketProto.Close)]
void CloseConnected(Sockets s, move OwnedId<Sockets, SocketProto.Connected> h) {
    s.Destroy(h);
}
"#;

    fn with_socket(extra_types: &str, extra_fns: &str) -> String {
        format!("{SOCKET_TYPES}\n{extra_types}\n{SOCKET_FNS}\n{extra_fns}\n")
    }

    const SOCKET_HEADER: &str = r#"
namespace Proto.Test;

pub protocol SocketProto {
    [Initial]
    state Unbound {
        on Bind -> Bound;
        on Close -> Closed;
    }
    state Bound {
        on Connect -> Connected;
        on Close -> Closed;
    }
    state Connected {
        on Send -> Connected;
        on Close -> Closed;
    }
    [Terminal]
    state Closed;
}

enum NetErr : u8 {
    InvalidPort = 1,
}

region Sockets[8] {
    u32 Port;
    u32 Sent;
}

OwnedId<Sockets, SocketProto.Unbound> Open(Sockets s) {
    return s.SpawnDefault();
}

OwnedId<Sockets, SocketProto.Unbound>? MaybeOpen(Sockets s, bool okFlag) {
    if (!okFlag) {
        return none;
    }
    return s.SpawnDefault();
}

OwnedId<Sockets, SocketProto.Unbound> ! NetErr TryOpen(Sockets s, u32 port) {
    if (port == 0) {
        return err NetErr.InvalidPort;
    }
    return ok s.SpawnDefault();
}

[Transition(SocketProto.Bind)]
OwnedId<Sockets, SocketProto.Bound> Bind(Sockets s, move OwnedId<Sockets, SocketProto.Unbound> h, u32 port) {
    if (s.TryGet(h, out var cur)) {
        cur.Port = port;
    }
    return h;
}

[Transition(SocketProto.Connect)]
OwnedId<Sockets, SocketProto.Connected> Connect(move OwnedId<Sockets, SocketProto.Bound> h) {
    return h;
}

[Transition(SocketProto.Send)]
OwnedId<Sockets, SocketProto.Connected> Send(Sockets s, move OwnedId<Sockets, SocketProto.Connected> h) {
    if (s.TryGet(h, out var cur)) {
        cur.Sent += 1;
    }
    return h;
}

[Transition(SocketProto.Close)]
void CloseUnbound(Sockets s, move OwnedId<Sockets, SocketProto.Unbound> h) {
    s.Destroy(h);
}

[Transition(SocketProto.Close)]
void CloseConnected(Sockets s, move OwnedId<Sockets, SocketProto.Connected> h) {
    s.Destroy(h);
}
"#;

    #[test]
    fn valid_socket_lifecycle_loop_and_branches_pass() {
        let src = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s, bool fastClose) {{\n\
                var h0 = Open(s);\n\
                if (fastClose) {{\n\
                    CloseUnbound(s, h0);\n\
                }} else {{\n\
                    var h1 = Bind(s, h0, 443);\n\
                    var h2 = Connect(h1);\n\
                    for (var i in 0..4) {{\n\
                        h2 = Send(s, h2);\n\
                    }}\n\
                    CloseConnected(s, h2);\n\
                }}\n\
            }}\n"
        );
        assert_ok(&src);
    }

    #[test]
    fn rejects_illegal_transition_and_skipping_states() {
        let bad_attr = format!(
            "{SOCKET_HEADER}\n\
            [Transition(SocketProto.Connect)]\n\
            OwnedId<Sockets, SocketProto.Connected> SkipBind(move OwnedId<Sockets, SocketProto.Unbound> h) {{\n\
                return h;\n\
            }}\n"
        );
        assert_err_code(&bad_attr, "DK-E317");

        let wrong_state_call = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{\n\
                var h0 = Open(s);\n\
                var c = Connect(h0);\n\
                CloseConnected(s, c);\n\
            }}\n"
        );
        assert_err_code(&wrong_state_call, "DK-E317");

        // Regression #9: `[Transition(P.Step2)]` cannot authorize an unrelated `P.Skip` edge
        let cheat_edge = with_socket(
            "protocol Tri {\n\
                [Initial] state A { on Step1 -> B; on Skip -> C; }\n\
                state B { on Step2 -> C; }\n\
                [Terminal] state C;\n\
            }",
            "OwnedId<Sockets, Tri.A> OpenA(Sockets s) { return s.SpawnDefault(); }\n\
            [Transition(Tri.Step2)]\n\
            void CloseB(Sockets s, move OwnedId<Sockets, Tri.B> h) { s.Destroy(h); }\n\
            [Transition(Tri.Step2)]\n\
            OwnedId<Sockets, Tri.C> Cheat(Sockets s, move OwnedId<Sockets, Tri.B> h) {\n\
                var a = OpenA(s);\n\
                CloseB(s, h);\n\
                return a;\n\
            }",
        );
        assert_err_code(&cheat_edge, "DK-E317");
    }

    #[test]
    fn rejects_use_after_move_and_double_close() {
        let double_bind = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{\n\
                var h0 = Open(s);\n\
                var h1 = Bind(s, h0, 80);\n\
                var h2 = Bind(s, h0, 81);\n\
                var c1 = Connect(h1);\n\
                var c2 = Connect(h2);\n\
                CloseConnected(s, c1);\n\
                CloseConnected(s, c2);\n\
            }}\n"
        );
        assert_err_code(&double_bind, "DK-E317");

        let double_close = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{\n\
                var h0 = Open(s);\n\
                CloseUnbound(s, h0);\n\
                CloseUnbound(s, h0);\n\
            }}\n"
        );
        assert_err_code(&double_close, "DK-E317");

        let borrow_after_move = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{\n\
                var h0 = Open(s);\n\
                CloseUnbound(s, h0);\n\
                if (s.TryGet(h0, out var cur)) {{ cur.Port = 1; }}\n\
            }}\n"
        );
        assert_err_code(&borrow_after_move, "DK-E317");
    }

    #[test]
    fn rejects_non_terminal_leak_on_exit_return_overwrite_and_try() {
        let leak_exit = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{\n\
                var h0 = Open(s);\n\
                if (s.TryGet(h0, out var cur)) {{ cur.Port = 80; }}\n\
            }}\n"
        );
        assert_err_code(&leak_exit, "DK-E317");

        let leak_return = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s, bool bail) {{\n\
                var h0 = Open(s);\n\
                if (bail) {{ return; }}\n\
                CloseUnbound(s, h0);\n\
            }}\n"
        );
        assert_err_code(&leak_return, "DK-E317");

        let leak_overwrite = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{\n\
                var h0 = Open(s);\n\
                h0 = Open(s);\n\
                CloseUnbound(s, h0);\n\
            }}\n"
        );
        assert_err_code(&leak_overwrite, "DK-E317");

        // Regression #2: `?` early return leaks outer live handle
        let leak_try = format!(
            "{SOCKET_HEADER}\n\
            u32 ! NetErr MightFail(u32 x) {{\n\
                if (x == 0) {{ return err NetErr.InvalidPort; }}\n\
                return ok x;\n\
            }}\n\
            void ! NetErr LeakOnTry(Sockets s, u32 x) {{\n\
                var h = Open(s);\n\
                var v = MightFail(x)?;\n\
                Print(v);\n\
                CloseUnbound(s, h);\n\
                return ok;\n\
            }}\n"
        );
        assert_err_code(&leak_try, "DK-E317");

        // Valid: `var h = TryOpen(s, port)?;` does not leak on err
        let ok_try = format!(
            "{SOCKET_HEADER}\n\
            void ! NetErr OkTry(Sockets s, u32 port) {{\n\
                var res = TryOpen(s, port);\n\
                var h = res?;\n\
                CloseUnbound(s, h);\n\
                return ok;\n\
            }}\n"
        );
        assert_ok(&ok_try);
    }

    #[test]
    fn rejects_break_continue_and_loop_cond_soundness_holes() {
        // Regression #1a: break/continue leaks loop-local handle
        let leak_break = format!(
            "{SOCKET_HEADER}\n\
            void LeakBreak(Sockets s, bool cond) {{\n\
                for (var i in 0..4) {{\n\
                    var h = Open(s);\n\
                    if (cond) {{ break; }}\n\
                    CloseUnbound(s, h);\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&leak_break, "DK-E317");

        let leak_continue = format!(
            "{SOCKET_HEADER}\n\
            void LeakContinue(Sockets s, bool cond) {{\n\
                for (var i in 0..4) {{\n\
                    var h = Open(s);\n\
                    if (cond) {{ continue; }}\n\
                    CloseUnbound(s, h);\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&leak_continue, "DK-E317");

        // Regression #1b: continue double-consumes outer handle
        let double_continue = format!(
            "{SOCKET_HEADER}\n\
            void DoubleContinue(Sockets s) {{\n\
                var h = Open(s);\n\
                for (var i in 0..4) {{\n\
                    CloseUnbound(s, h);\n\
                    continue;\n\
                }}\n\
                CloseUnbound(s, h);\n\
            }}\n"
        );
        assert_err_code(&double_continue, "DK-E317");

        // Regression #1c: while condition consumes outer handle
        let cond_consume = format!(
            "{SOCKET_HEADER}\n\
            bool CloseAndTrue(Sockets s, move OwnedId<Sockets, SocketProto.Unbound> h) {{\n\
                CloseUnbound(s, h);\n\
                return true;\n\
            }}\n\
            void DoubleCond(Sockets s) {{\n\
                var h = Open(s);\n\
                while (CloseAndTrue(s, h)) {{ }}\n\
            }}\n"
        );
        assert_err_code(&cond_consume, "DK-E317");
    }

    #[test]
    fn enforces_affine_rules_on_optional_and_result_wrapped_handles() {
        // Regression #3: discarded, leaked, double-unwrapped, and `var h = res?;` double-closed
        let discarded_opt = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{ MaybeOpen(s, true); }}\n"
        );
        assert_err_code(&discarded_opt, "DK-E317");

        let leaked_res = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{ var leaked = TryOpen(s, 8080); }}\n"
        );
        assert_err_code(&leaked_res, "DK-E317");

        let double_unwrap = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{\n\
                var opt = MaybeOpen(s, true);\n\
                if (opt is some var h1) {{ CloseUnbound(s, h1); }}\n\
                if (opt is some var h2) {{ CloseUnbound(s, h2); }}\n\
            }}\n"
        );
        assert_err_code(&double_unwrap, "DK-E317");

        let try_double_close = format!(
            "{SOCKET_HEADER}\n\
            void ! NetErr Run(Sockets s) {{\n\
                var res = TryOpen(s, 8080);\n\
                var h = res?;\n\
                CloseUnbound(s, h);\n\
                CloseUnbound(s, h);\n\
                return ok;\n\
            }}\n"
        );
        assert_err_code(&try_double_close, "DK-E317");

        let coalesce_ok = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{\n\
                var opt = MaybeOpen(s, false);\n\
                var h = opt ?? Open(s);\n\
                CloseUnbound(s, h);\n\
            }}\n"
        );
        assert_ok(&coalesce_ok);
    }

    #[test]
    fn enforces_implement_methods_lambdas_switch_short_circuit_aliases_and_defer() {
        // Regression #4: unchecked lambda body & implement method checking
        let lambda_leak = format!(
            "{SOCKET_HEADER}\n\
            void LambdaBypass(Sockets s) {{\n\
                fn(Sockets) -> void f = (Sockets r) => {{\n\
                    var h = Open(r);\n\
                    if (r.TryGet(h, out var cur)) {{ cur.Port = 1; }}\n\
                }};\n\
                f(s);\n\
            }}\n"
        );
        assert_err_code(&lambda_leak, "DK-E317");

        let impl_ok = with_socket(
            "interface SockApi {\n\
                OwnedId<Sockets, SocketProto.Bound> DoBind(move OwnedId<Sockets, SocketProto.Unbound> h);\n\
                void DoClose(move OwnedId<Sockets, SocketProto.Bound> h);\n\
            }",
            "implement SockApi for Sockets {\n\
                [Transition(SocketProto.Bind)]\n\
                OwnedId<Sockets, SocketProto.Bound> DoBind(move OwnedId<Sockets, SocketProto.Unbound> h) { return h; }\n\
                [Transition(SocketProto.Close)]\n\
                void DoClose(move OwnedId<Sockets, SocketProto.Bound> h) { self.Destroy(h); }\n\
            }\n\
            void UseImpl(Sockets s) {\n\
                var h0 = Open(s);\n\
                var h1 = s.DoBind(h0);\n\
                s.DoClose(h1);\n\
            }",
        );
        assert_ok(&impl_ok);

        let impl_wrong_state = with_socket(
            "interface SockApi {\n\
                void DoClose(move OwnedId<Sockets, SocketProto.Bound> h);\n\
            }",
            "implement SockApi for Sockets {\n\
                [Transition(SocketProto.Close)]\n\
                void DoClose(move OwnedId<Sockets, SocketProto.Bound> h) { self.Destroy(h); }\n\
            }\n\
            void BadImpl(Sockets s) {\n\
                var h0 = Open(s);\n\
                s.DoClose(h0);\n\
            }",
        );
        assert_err_code(&impl_wrong_state, "DK-E317");

        // Regression #5: non-exhaustive switch over integer leaks handle
        let non_exh_switch = format!(
            "{SOCKET_HEADER}\n\
            void LeakSwitch(Sockets s, u32 code) {{\n\
                var h = Open(s);\n\
                switch (code) {{\n\
                    case 1: {{ CloseUnbound(s, h); return; }}\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&non_exh_switch, "DK-E317");

        // Regression #6: short-circuit && consumes handle conditionally
        let short_circuit = format!(
            "{SOCKET_HEADER}\n\
            bool CloseFlag(Sockets s, move OwnedId<Sockets, SocketProto.Unbound> h) {{\n\
                CloseUnbound(s, h);\n\
                return true;\n\
            }}\n\
            void LeakShort(Sockets s, bool flag) {{\n\
                var h = Open(s);\n\
                if (flag && CloseFlag(s, h)) {{ Print(1); }}\n\
            }}\n"
        );
        assert_err_code(&short_circuit, "DK-E317");

        // Regression #7: region alias & cross-region Destroy
        let alias_bypass = format!(
            "{SOCKET_HEADER}\n\
            void AliasBypass(Sockets s) {{\n\
                var r = s;\n\
                OwnedId<Sockets, SocketProto.Connected> forged = r.SpawnDefault();\n\
                CloseConnected(s, forged);\n\
            }}\n"
        );
        assert_err_code(&alias_bypass, "DK-E317");

        let cross_region_destroy = with_socket(
            "region OtherSockets[4] { u32 Port; }",
            "[Transition(SocketProto.Close)]\n\
            void WrongDestroy(OtherSockets b, move OwnedId<Sockets, SocketProto.Unbound> h) {\n\
                b.Destroy(h);\n\
            }",
        );
        assert_err_code(&cross_region_destroy, "DK-E317");

        // Regression #8: defer borrowing moved handle triggers DK-E317
        let defer_uaf = format!(
            "{SOCKET_HEADER}\n\
            void DeferUaf(Sockets s) {{\n\
                var h = Open(s);\n\
                defer {{\n\
                    if (s.TryGet(h, out var cur)) {{ Print(cur.Port); }}\n\
                }}\n\
                CloseUnbound(s, h);\n\
            }}\n"
        );
        assert_err_code(&defer_uaf, "DK-E317");

        // Regression #10: smuggling OwnedId<R, P.S> in `T ! E` error slot
        let err_smuggle = with_socket(
            "struct Smuggle { u32 ! OwnedId<Sockets, SocketProto.Unbound> Bad; }",
            "",
        );
        assert_err_code(&err_smuggle, "DK-E317");

        // Regression #11: comptime if only checks active branch
        let comptime_ok = with_socket(
            "const bool FastClose = true;",
            "void ComptimeRun(Sockets s) {\n\
                var h = Open(s);\n\
                comptime if (FastClose) {\n\
                    CloseUnbound(s, h);\n\
                }\n\
            }",
        );
        assert_ok(&comptime_ok);

        // Regression #12: inner-scope shadowing and parallel-local handles pass cleanly
        let shadow_and_par_ok = format!(
            "{SOCKET_HEADER}\n\
            void ShadowOk(Sockets s, bool cond) {{\n\
                var h = Open(s);\n\
                if (cond) {{\n\
                    u32 h = 42;\n\
                    Print(h);\n\
                }}\n\
                CloseUnbound(s, h);\n\
            }}\n\
            void ParLocalOk(Sockets s) {{\n\
                parallel {{\n\
                    if (true) {{\n\
                        var h = Open(s);\n\
                        CloseUnbound(s, h);\n\
                    }}\n\
                }}\n\
            }}\n"
        );
        assert_ok(&shadow_and_par_ok);

        // Regression #13: malformed `OwnedId<NonExistent, BadNoDot>` emits DK-E317
        assert_err_code(
            "namespace T;\nvoid BadSig(OwnedId<NonExistent, BadNoDot> h) { }\n",
            "DK-E317",
        );
    }

    #[test]
    fn rejects_non_initial_spawn_branch_mismatch_loop_consume_and_closures() {
        let bad_spawn = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{\n\
                OwnedId<Sockets, SocketProto.Connected> h = s.SpawnDefault();\n\
                CloseConnected(s, h);\n\
            }}\n"
        );
        assert_err_code(&bad_spawn, "DK-E317");

        let branch_mismatch = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s, bool cond) {{\n\
                var h0 = Open(s);\n\
                if (cond) {{ CloseUnbound(s, h0); }}\n\
            }}\n"
        );
        assert_err_code(&branch_mismatch, "DK-E317");

        let loop_consume = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{\n\
                var h0 = Open(s);\n\
                for (var i in 0..2) {{\n\
                    CloseUnbound(s, h0);\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&loop_consume, "DK-E317");

        let closure_capture = format!(
            "{SOCKET_HEADER}\n\
            void Run(Sockets s) {{\n\
                var h0 = Open(s);\n\
                fn() -> u32 f = () => h0.Slot;\n\
                Print(f());\n\
                CloseUnbound(s, h0);\n\
            }}\n"
        );
        assert_err_code(&closure_capture, "DK-E317");
    }

    #[test]
    fn rejects_malformed_protocols_and_handle_storage_in_containers() {
        assert_err_code("namespace T;\nprotocol Empty { }\n", "DK-E317");
        assert_err_code(
            "namespace T;\nprotocol Cycle { [Initial] state A { on Next -> B; } state B { on Back -> A; } }\n",
            "DK-E317",
        );
        assert_err_code(
            "namespace T;\nprotocol Multi { [Initial] state A { on Go -> B; } [Initial] state B; }\n",
            "DK-E317",
        );
        assert_err_code(
            "namespace T;\nprotocol BadTerm { [Initial] state A { on Go -> B; } [Terminal] state B { on Loop -> A; } }\n",
            "DK-E317",
        );
        assert_err_code(
            "namespace T;\nprotocol BadTarget { [Initial] state A { on Go -> Missing; } [Terminal] state B; }\n",
            "DK-E317",
        );
        assert_err_code(
            "namespace T;\nprotocol P { [Initial] state A { on Close -> Z; } [Terminal] state Z; }\nregion R[4] { u32 X; }\nstruct S { OwnedId<R, P.A> H; }\n",
            "DK-E317",
        );
    }

    #[test]
    fn cross_module_pub_protocol_visibility_and_private_enforcement() {
        let lib_src = r#"
namespace Demo.Net;

pub protocol ConnProto {
    [Initial]
    state Open {
        on Close -> Closed;
    }
    [Terminal]
    state Closed;
}

protocol SecretProto {
    [Initial]
    state A {
        on Done -> B;
    }
    [Terminal]
    state B;
}

pub region Conns[4] {
    u32 Id;
}
"#;
        let ok_app = r#"
namespace Demo.App;
using Demo.Net;

[Transition(Net.ConnProto.Close)]
void CloseConn(Net.Conns c, move OwnedId<Net.Conns, Net.ConnProto.Open> h) {
    c.Destroy(h);
}

void Main() {
    using var c = Net.Conns.Init();
    OwnedId<Net.Conns, Net.ConnProto.Open> h = c.SpawnDefault();
    CloseConn(c, h);
}
"#;
        let bad_app = r#"
namespace Demo.App;
using Demo.Net;

void Bad(Net.Conns c) {
    OwnedId<Net.Conns, Net.SecretProto.A> h = c.SpawnDefault();
    c.Destroy(h);
}
"#;
        let mut d1 = DiagnosticBag::new();
        let m_lib = parse_module(lib_src, &mut d1);
        let m_ok = parse_module(ok_app, &mut d1);
        assert!(!d1.has_errors(), "{}", d1.to_human("ok.dk"));
        let resolved = resolve_package_visibility(&[(&m_lib, false), (&m_ok, false)], &mut d1);
        assert!(!d1.has_errors(), "{}", d1.to_human("vis_ok.dk"));
        assert_eq!(resolved.len(), 2);

        let mut d2 = DiagnosticBag::new();
        let m_lib2 = parse_module(lib_src, &mut d2);
        let m_bad = parse_module(bad_app, &mut d2);
        let _ = resolve_package_visibility(&[(&m_lib2, false), (&m_bad, false)], &mut d2);
        assert!(
            d2.items().iter().any(|d| d.code == "DK-E313"),
            "expected DK-E313 for private protocol, got:\n{}",
            d2.to_human("vis_bad.dk")
        );
    }

    #[test]
    fn formatter_idempotency_and_doc_generation_for_protocols() {
        let src = r#"
namespace Proto.FmtDoc;

/// Connection lifecycle protocol.
pub protocol LinkProto {
    [Initial]
    state Idle {
        on Start -> Active;
        on Close -> Closed;
    }
    state Active {
        on Close -> Closed;
    }
    [Terminal]
    state Closed;
}
"#;
        let fmt1 = format_source(src).expect("first format should succeed");
        let fmt2 = format_source(&fmt1).expect("second format should succeed");
        assert_eq!(fmt1, fmt2, "formatter must be strictly idempotent");
        assert!(fmt1.contains("pub protocol LinkProto {"));
        assert!(fmt1.contains("on Start -> Active;"));
        assert!(fmt1.contains("state Closed;"));

        let mut diags = DiagnosticBag::new();
        let module = parse_module(&fmt1, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("doc.dk"));
        let bundle = generate_docs(
            "ProtoTest",
            &[DocSourceModule {
                file_path: "link.dk".to_string(),
                source: &fmt1,
                module: &module,
                dir: &dir,
            }],
        );
        assert!(bundle.markdown.contains("#### `protocol LinkProto`"));
        assert!(bundle.markdown.contains("`on Start -> Active`"));
        assert!(bundle.index_html.contains("LinkProto"));
    }

    #[test]
    fn enforces_affine_protocol_rules_on_try_spawn_and_try_spawn_default() {
        let ok_direct = format!(
            "{SOCKET_HEADER}\n\
            void RunDirect(Sockets s) {{\n\
                OwnedId<Sockets, SocketProto.Unbound>? opt = s.TrySpawn();\n\
                if (opt is some var h) {{\n\
                    var h1 = Bind(s, h, 8080);\n\
                    var h2 = Connect(h1);\n\
                    CloseConnected(s, h2);\n\
                }}\n\
            }}\n\
            OwnedId<Sockets, SocketProto.Unbound>? TryOpenSocket(Sockets s) {{\n\
                return s.TrySpawnDefault();\n\
            }}\n\
            void RunHelper(Sockets s) {{\n\
                if (TryOpenSocket(s) is some var h) {{\n\
                    CloseUnbound(s, h);\n\
                }}\n\
            }}\n"
        );
        assert_ok(&ok_direct);

        let leak_unwrapped = format!(
            "{SOCKET_HEADER}\n\
            void LeakAfterUnwrap(Sockets s) {{\n\
                OwnedId<Sockets, SocketProto.Unbound>? opt = s.TrySpawn();\n\
                if (opt is some var h) {{\n\
                    if (s.TryGet(h, out var cur)) {{ cur.Port = 80; }}\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&leak_unwrapped, "DK-E317");

        let leak_helper = format!(
            "{SOCKET_HEADER}\n\
            OwnedId<Sockets, SocketProto.Unbound>? TryOpenSocket(Sockets s) {{\n\
                return s.TrySpawnDefault();\n\
            }}\n\
            void LeakHelper(Sockets s) {{\n\
                if (TryOpenSocket(s) is some var h) {{\n\
                    if (s.TryGet(h, out var cur)) {{ cur.Port = 80; }}\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&leak_helper, "DK-E317");

        let leak_opt = format!(
            "{SOCKET_HEADER}\n\
            void LeakOpt(Sockets s) {{\n\
                OwnedId<Sockets, SocketProto.Unbound>? opt = s.TrySpawn();\n\
            }}\n"
        );
        assert_err_code(&leak_opt, "DK-E317");

        let non_initial = format!(
            "{SOCKET_HEADER}\n\
            void NonInitial(Sockets s) {{\n\
                OwnedId<Sockets, SocketProto.Connected>? opt = s.TrySpawn();\n\
                if (opt is some var h) {{\n\
                    CloseConnected(s, h);\n\
                }}\n\
            }}\n"
        );
        assert_err_code(&non_initial, "DK-E317");

        let non_optional = format!(
            "{SOCKET_HEADER}\n\
            void NonOptional(Sockets s) {{\n\
                OwnedId<Sockets, SocketProto.Unbound> h = s.TrySpawn();\n\
                CloseUnbound(s, h);\n\
            }}\n"
        );
        assert_err_code(&non_optional, "DK-E317");

        // Regression F4: a struct method named `TrySpawn` must NOT forge an affine protocol handle
        let struct_forge = with_socket(
            "struct FakePool {\n\
                u32 Dummy;\n\
            }\n\
            interface FakePoolApi {\n\
                Id<Sockets>? TrySpawn();\n\
            }",
            "implement FakePoolApi for FakePool {\n\
                Id<Sockets>? TrySpawn() {\n\
                    return none;\n\
                }\n\
            }\n\
            void ForgeFromStruct(FakePool p, Sockets s) {\n\
                OwnedId<Sockets, SocketProto.Unbound>? opt = p.TrySpawn();\n\
                if (opt is some var h) {\n\
                    CloseUnbound(s, h);\n\
                }\n\
            }",
        );
        assert_err_code(&struct_forge, "DK-E317");
    }

    #[test]
    fn explicit_move_expr_works_identically_for_protocol_handles() {
        let valid_move = format!(
            "{SOCKET_HEADER}\n\
            [Transition(SocketProto.Bind)]\n\
            OwnedId<Sockets, SocketProto.Bound> BindMove(Sockets s, move OwnedId<Sockets, SocketProto.Unbound> h, u32 port) {{\n\
                if (s.TryGet(h, out var cur)) {{\n\
                    cur.Port = port;\n\
                }}\n\
                return move h;\n\
            }}\n\
            [Transition(SocketProto.Close)]\n\
            void CloseMove(Sockets s, move OwnedId<Sockets, SocketProto.Bound> h) {{\n\
                s.Destroy(move h);\n\
            }}\n\
            void RunMove(Sockets s) {{\n\
                var h0 = Open(s);\n\
                var h1 = BindMove(s, move h0, 443);\n\
                CloseMove(s, move h1);\n\
            }}\n"
        );
        assert_ok(&valid_move);

        let double_move = format!(
            "{SOCKET_HEADER}\n\
            void DoubleMove(Sockets s) {{\n\
                var h0 = Open(s);\n\
                CloseUnbound(s, move h0);\n\
                CloseUnbound(s, move h0);\n\
            }}\n"
        );
        assert_err_code(&double_move, "DK-E317");
    }
}
