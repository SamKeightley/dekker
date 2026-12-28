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
    AssignOp, BinaryOp, ContractClause, ContractKind, EffectKind, Expr, ExprId, FnBody, FnDecl,
    InterpPart, LambdaBody, LambdaParam, Module, ParamMode, PatternKind, Stmt, StmtId,
    SwitchPattern, TypeRef, UnaryOp,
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
pub(crate) struct UnitDim(pub(crate) BTreeMap<String, i32>);

impl UnitDim {
    pub(crate) fn dimensionless() -> Self {
        Self(BTreeMap::new())
    }

    pub(crate) fn base(name: &str) -> Self {
        let mut m = BTreeMap::new();
        m.insert(name.to_string(), 1);
        Self(m)
    }

    pub(crate) fn is_dimensionless(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn mul(&self, other: &Self) -> Option<Self> {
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

    pub(crate) fn div(&self, other: &Self) -> Option<Self> {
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

    #[allow(dead_code)]
    pub(crate) fn pow(&self, exp: i32) -> Option<Self> {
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

    pub(crate) fn sqrt(&self) -> Option<Self> {
        let mut out = BTreeMap::new();
        for (k, &v) in &self.0 {
            if v % 2 != 0 {
                return None;
            }
            out.insert(k.clone(), v / 2);
        }
        Some(Self(out))
    }

    pub(crate) fn display(&self) -> String {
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
pub(crate) enum Ty {
    Void,
    Bool,
    Int {
        signed: bool,
        bits: u8,
    },
    Float {
        bits: u8,
        unit: UnitDim,
    },
    Str,
    Text,
    Arena,
    TextId,
    Id {
        region: String,
    },
    ProvenId {
        region: String,
    },
    OwnedId {
        region: String,
    },
    OwnedProto {
        region: String,
        proto: String,
        state: String,
    },
    Span {
        elem: Box<Ty>,
        readonly: bool,
    },
    SliceRange {
        region: String,
    },
    ChunkPool(String),
    ChunkRange(String),
    SliceBuilder(String),
    ChunkIter(String),
    Channel {
        region: String,
        cap_raw: String,
    },
    Enum(String),
    Struct(String),
    Region(String),
    Cursor {
        region: String,
    },
    Optional(Box<Ty>),
    Result {
        ok: Box<Ty>,
        err: Box<Ty>,
    },
    Fn {
        params: Vec<Ty>,
        ret: Box<Ty>,
    },
    IntLit,
    FloatLit {
        unit: UnitDim,
    },
    Unknown,
}

impl Ty {
    pub(crate) fn display(&self) -> String {
        match self {
            Self::Void => "void".into(),
            Self::Bool => "bool".into(),
            Self::Int { signed, bits } => {
                format!("{}{}", if *signed { "i" } else { "u" }, bits)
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
            Self::ProvenId { region } => format!("ProvenId<{region}>"),
            Self::OwnedId { region } => format!("OwnedId<{region}>"),
            Self::OwnedProto {
                region,
                proto,
                state,
            } => format!("OwnedId<{region}, {proto}.{state}>"),
            Self::Span { elem, readonly } => {
                if *readonly {
                    format!("ReadOnlySpan<{}>", elem.display())
                } else {
                    format!("Span<{}>", elem.display())
                }
            }
            Self::SliceRange { region } => format!("SliceRange<{region}>"),
            Self::ChunkPool(region) => format!("ChunkPool<{region}>"),
            Self::ChunkRange(region) => format!("ChunkRange<{region}>"),
            Self::SliceBuilder(region) => format!("SliceBuilder<{region}>"),
            Self::ChunkIter(region) => format!("ChunkIter<{region}>"),
            Self::Channel { region, cap_raw } => {
                format!("Channel<OwnedId<{region}>, {cap_raw}>")
            }
            Self::Enum(n) | Self::Struct(n) | Self::Region(n) => n.clone(),
            Self::Cursor { region } => format!("cursor<{region}>"),
            Self::Optional(t) => format!("{}?", t.display()),
            Self::Result { ok, err } => format!("{} ! {}", ok.display(), err.display()),
            Self::Fn { params, ret } => {
                let ps: Vec<String> = params.iter().map(Self::display).collect();
                format!("fn({}) -> {}", ps.join(", "), ret.display())
            }
            Self::IntLit => "integer literal".into(),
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

    pub(crate) fn is_integerish(&self) -> bool {
        matches!(
            self,
            Self::Int { .. } | Self::IntLit | Self::Enum(_) | Self::TextId
        ) || matches!(self, Self::Id { .. } | Self::ProvenId { .. })
    }

    pub(crate) fn is_numeric(&self) -> bool {
        self.is_integerish() || matches!(self, Self::Float { .. } | Self::FloatLit { .. })
    }

    pub(crate) fn float_unit(&self) -> Option<&UnitDim> {
        match self {
            Self::Float { unit, .. } | Self::FloatLit { unit } => Some(unit),
            _ => None,
        }
    }
}

fn is_unit_mismatch(expected: &Ty, found: &Ty) -> bool {
    match (expected, found) {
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

fn owned_id_region_of_ty(ty: &Ty) -> Option<&str> {
    match ty {
        Ty::OwnedId { region } if !region.is_empty() => Some(region.as_str()),
        Ty::Optional(inner) => match inner.as_ref() {
            Ty::OwnedId { region } if !region.is_empty() => Some(region.as_str()),
            _ => None,
        },
        _ => None,
    }
}

fn proven_id_region_of_ty(ty: &Ty) -> Option<&str> {
    match ty {
        Ty::ProvenId { region } if !region.is_empty() => Some(region.as_str()),
        Ty::Optional(inner) => match inner.as_ref() {
            Ty::ProvenId { region } if !region.is_empty() => Some(region.as_str()),
            _ => None,
        },
        _ => None,
    }
}

fn is_same_proto_region(expected: &Ty, found: &Ty) -> bool {
    match (expected, found) {
        (
            Ty::OwnedProto {
                region: ra,
                proto: pa,
                ..
            },
            Ty::OwnedProto {
                region: rb,
                proto: pb,
                ..
            },
        ) => ra == rb && pa == pb,
        (Ty::Optional(a), Ty::Optional(b)) => is_same_proto_region(a, b),
        (Ty::Optional(a), b) => is_same_proto_region(a, b),
        (Ty::Result { ok: aok, err: aerr }, Ty::Result { ok: bok, err: berr }) => {
            is_same_proto_region(aok, bok) && (aerr == berr || matches!(berr.as_ref(), Ty::Unknown))
        }
        _ => false,
    }
}

fn is_proto_mismatch(expected: &Ty, found: &Ty) -> bool {
    match (expected, found) {
        (Ty::OwnedProto { .. }, _) | (_, Ty::OwnedProto { .. }) => expected != found,
        (Ty::Optional(a), Ty::Optional(b)) => is_proto_mismatch(a, b),
        (Ty::Optional(a), b) => is_proto_mismatch(a, b),
        (a, Ty::Optional(b)) => is_proto_mismatch(a, b),
        (Ty::Result { ok: aok, err: aerr }, Ty::Result { ok: bok, err: berr }) => {
            is_proto_mismatch(aok, bok) || is_proto_mismatch(aerr, berr)
        }
        _ => false,
    }
}

fn is_proven_id_mismatch(expected: &Ty, found: &Ty) -> bool {
    match (expected, found) {
        (Ty::ProvenId { region: a }, Ty::Id { region: b }) => {
            a.is_empty() || b.is_empty() || a == b
        }
        (Ty::Optional(a), Ty::Optional(b)) => is_proven_id_mismatch(a, b),
        (Ty::Optional(a), b) => is_proven_id_mismatch(a, b),
        (Ty::Result { ok: aok, err: aerr }, Ty::Result { ok: bok, err: berr }) => {
            is_proven_id_mismatch(aok, bok) || is_proven_id_mismatch(aerr, berr)
        }
        _ => false,
    }
}

fn mismatch_code(expected: &Ty, found: &Ty) -> &'static str {
    if is_proto_mismatch(expected, found) {
        "DK-E317"
    } else if is_proven_id_mismatch(expected, found) {
        "DK-E318"
    } else if is_unit_mismatch(expected, found) {
        "DK-E312"
    } else {
        "DK-E303"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContractMode {
    None,
    Requires,
    Ensures,
    Invariant,
    Decreases,
}

#[derive(Clone)]
pub(crate) struct FnSig {
    pub(crate) params: Vec<(String, Ty, ParamMode)>,
    pub(crate) ret: Ty,
    pub(crate) type_params: Vec<String>,
    pub(crate) is_ghost: bool,
    pub(crate) has_caps: bool,
}

pub(crate) struct Checker<'a> {
    pub(crate) module: &'a Module,
    pub(crate) diags: &'a mut DiagnosticBag,
    pub(crate) units: BTreeMap<String, UnitDim>,
    pub(crate) type_aliases: BTreeMap<String, ResolvedTypeAlias>,
    pub(crate) enums: BTreeSet<String>,
    pub(crate) structs: BTreeMap<String, BTreeMap<String, Ty>>,
    pub(crate) wire_structs: BTreeSet<String>,
    pub(crate) regions: BTreeMap<String, RegionInfo>,
    pub(crate) functions: BTreeMap<String, FnSig>,
    pub(crate) pipelines: BTreeMap<String, FnSig>,
    pub(crate) schemas: BTreeMap<String, BTreeMap<String, Ty>>,
    pub(crate) schema_derived_columns: BTreeMap<String, BTreeSet<String>>,
    pub(crate) schema_ghost_columns: BTreeMap<String, BTreeSet<String>>,
    pub(crate) interfaces: BTreeMap<String, Vec<(String, FnSig)>>,
    pub(crate) protocols: BTreeMap<String, crate::protocol::ProtocolInfo>,
    pub(crate) const_types: BTreeMap<String, Ty>,
    pub(crate) const_values: BTreeMap<String, ConstValue>,
    pub(crate) comptime_branches: BTreeMap<StmtId, bool>,
    pub(crate) local_const_values: BTreeMap<StmtId, (ConstValue, TypeRef)>,
    pub(crate) expr_types: BTreeMap<ExprId, TypeRef>,
    pub(crate) resolved_struct_lits: BTreeMap<ExprId, String>,
    frame_regions: BTreeSet<String>,
    fn_destroys: BTreeMap<String, BTreeSet<String>>,
    impl_destroys: BTreeMap<(String, String), BTreeSet<String>>,
    fn_flips: BTreeMap<String, BTreeSet<String>>,
    impl_flips: BTreeMap<(String, String), BTreeSet<String>>,
    fn_compacts: BTreeMap<String, BTreeSet<String>>,
    impl_compacts: BTreeMap<(String, String), BTreeSet<String>>,
    fn_phase_effects: BTreeMap<String, BTreeMap<usize, PhaseTransition>>,
    impl_phase_effects: BTreeMap<(String, String), ImplPhaseEffect>,
    fn_is_impure: BTreeSet<String>,
    impl_is_impure: BTreeSet<(String, String)>,
}

#[derive(Debug, Clone, Default)]
struct ImplPhaseEffect {
    self_tr: Option<PhaseTransition>,
    params: BTreeMap<usize, PhaseTransition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PhaseTransition {
    MaybeFreeze,
    Freeze,
    MaybeAdvance,
    Advance,
    Reclaim,
}

fn apply_phase_transition(cur: PhaseState, tr: PhaseTransition) -> PhaseState {
    match (cur, tr) {
        (PhaseState::Reclaimed, _) | (_, PhaseTransition::Reclaim) => PhaseState::Reclaimed,
        (PhaseState::Active, PhaseTransition::MaybeFreeze | PhaseTransition::MaybeAdvance) => {
            PhaseState::MaybeFrozen
        }
        (PhaseState::Active, PhaseTransition::Freeze | PhaseTransition::Advance) => {
            PhaseState::Frozen
        }
        (PhaseState::MaybeFrozen, PhaseTransition::MaybeFreeze) => PhaseState::MaybeFrozen,
        (PhaseState::MaybeFrozen, PhaseTransition::Freeze) => PhaseState::Frozen,
        (
            PhaseState::MaybeFrozen | PhaseState::Frozen,
            PhaseTransition::MaybeAdvance | PhaseTransition::Advance,
        ) => PhaseState::Reclaimed,
        (PhaseState::Frozen, PhaseTransition::MaybeFreeze | PhaseTransition::Freeze) => {
            PhaseState::Frozen
        }
    }
}

fn seq_phase_transition(a: PhaseTransition, b: PhaseTransition) -> PhaseTransition {
    use PhaseTransition::*;
    match (a, b) {
        (Reclaim, _) | (_, Reclaim) => Reclaim,
        (Freeze | MaybeFreeze | Advance | MaybeAdvance, Advance | MaybeAdvance)
        | (Advance | MaybeAdvance, Freeze | MaybeFreeze) => Reclaim,
        (Freeze, _) | (_, Freeze) => Freeze,
        (MaybeFreeze, MaybeFreeze) => MaybeFreeze,
    }
}

fn branch_phase_transition(tr: PhaseTransition) -> PhaseTransition {
    match tr {
        PhaseTransition::Freeze => PhaseTransition::MaybeFreeze,
        PhaseTransition::Advance => PhaseTransition::MaybeAdvance,
        other => other,
    }
}

fn loop_backedge_phase_state(cur: PhaseState, tr: PhaseTransition) -> PhaseState {
    let once = join_phase_state(cur, apply_phase_transition(cur, tr));
    join_phase_state(once, apply_phase_transition(once, tr))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanEffectKind {
    Destroy,
    Flip,
    Compact,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum DestroyFnKey {
    Free(String),
    Impl(String, String),
}

type DestroyEdge = (DestroyFnKey, BTreeMap<String, String>);

pub(crate) struct RegionInfo {
    pub(crate) columns: BTreeMap<String, Ty>,
    pub(crate) column_type_refs: Vec<(String, TypeRef)>,
    pub(crate) physical_columns: Vec<(String, Ty)>,
    pub(crate) derived_columns: BTreeSet<String>,
    pub(crate) ghost_columns: BTreeSet<String>,
    pub(crate) cascade_parents: BTreeSet<String>,
    pub(crate) tmr_columns: BTreeSet<String>,
    pub(crate) cold_columns: BTreeSet<String>,
    pub(crate) non_span_columns: BTreeSet<String>,
    pub(crate) is_variant: bool,
    pub(crate) is_monotonic: bool,
    pub(crate) is_frame: bool,
    #[allow(dead_code)]
    pub(crate) is_strict_epoch: bool,
    pub(crate) is_page_flip: bool,
    pub(crate) is_owned_island: bool,
    pub(crate) is_snapshot: bool,
    pub(crate) is_interned: bool,
    pub(crate) is_append_delta: bool,
    #[allow(dead_code)]
    pub(crate) is_resizable: bool,
    pub(crate) is_phased: bool,
    pub(crate) is_persistent: bool,
    pub(crate) is_shared_mem: bool,
    pub(crate) is_shared_cap: bool,
    pub(crate) is_aosoa: bool,
    pub(crate) has_compressed_columns: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PhaseState {
    Active,
    MaybeFrozen,
    Frozen,
    Reclaimed,
}

fn join_phase_state(a: PhaseState, b: PhaseState) -> PhaseState {
    if a == b {
        a
    } else if a == PhaseState::Reclaimed || b == PhaseState::Reclaimed {
        PhaseState::Reclaimed
    } else {
        PhaseState::MaybeFrozen
    }
}

fn join_phase_scopes(
    a: &[BTreeMap<String, PhaseState>],
    b: &[BTreeMap<String, PhaseState>],
) -> Vec<BTreeMap<String, PhaseState>> {
    a.iter()
        .zip(b.iter())
        .map(|(sa, sb)| {
            let mut out = sa.clone();
            for (k, &vb) in sb {
                out.entry(k.clone())
                    .and_modify(|va| *va = join_phase_state(*va, vb))
                    .or_insert(vb);
            }
            out
        })
        .collect()
}

fn join_phase_many(
    states: &[Vec<BTreeMap<String, PhaseState>>],
) -> Option<Vec<BTreeMap<String, PhaseState>>> {
    let first = states.first()?.clone();
    Some(
        states
            .iter()
            .skip(1)
            .fold(first, |acc, next| join_phase_scopes(&acc, next)),
    )
}

#[derive(Clone)]
pub(crate) struct Local {
    pub(crate) ty: Ty,
    pub(crate) mode: ParamMode,
    pub(crate) mutable_region: bool,
    pub(crate) is_constant: bool,
    pub(crate) const_value: Option<ConstValue>,
    pub(crate) is_ghost: bool,
}

type FrameScopeMap = BTreeMap<String, BTreeSet<String>>;

struct LoopExitState {
    scope_depth: usize,
    break_proven: Option<Vec<BTreeMap<String, String>>>,
    break_stale: Option<Vec<FrameScopeMap>>,
    break_compact_stale: Option<Vec<FrameScopeMap>>,
    break_phase: Option<Vec<BTreeMap<String, PhaseState>>>,
    continue_proven: Option<Vec<BTreeMap<String, String>>>,
    continue_frame: Option<Vec<FrameScopeMap>>,
    continue_stale: Option<Vec<FrameScopeMap>>,
    continue_compact: Option<Vec<FrameScopeMap>>,
    continue_compact_stale: Option<Vec<FrameScopeMap>>,
    continue_phase: Option<Vec<BTreeMap<String, PhaseState>>>,
}

#[derive(Clone)]
struct FlowSnapshot {
    proven: Vec<BTreeMap<String, String>>,
    frame: Vec<FrameScopeMap>,
    stale: Vec<FrameScopeMap>,
    compact: Vec<FrameScopeMap>,
    compact_stale: Vec<FrameScopeMap>,
    phase: Vec<BTreeMap<String, PhaseState>>,
}

impl FlowSnapshot {
    fn capture(ctx: &FnCtx<'_>) -> Self {
        Self {
            proven: ctx.proven_handles.clone(),
            frame: ctx.frame_handles.clone(),
            stale: ctx.stale_frame_handles.clone(),
            compact: ctx.compact_handles.clone(),
            compact_stale: ctx.stale_compact_handles.clone(),
            phase: ctx.phase_states.clone(),
        }
    }

    fn capture_prefix(ctx: &FnCtx<'_>, len: usize) -> Self {
        Self {
            proven: ctx.proven_handles[..len].to_vec(),
            frame: ctx.frame_handles[..len].to_vec(),
            stale: ctx.stale_frame_handles[..len].to_vec(),
            compact: ctx.compact_handles[..len].to_vec(),
            compact_stale: ctx.stale_compact_handles[..len].to_vec(),
            phase: ctx.phase_states[..len].to_vec(),
        }
    }

    fn restore(&self, ctx: &mut FnCtx<'_>) {
        ctx.proven_handles = self.proven.clone();
        ctx.frame_handles = self.frame.clone();
        ctx.stale_frame_handles = self.stale.clone();
        ctx.compact_handles = self.compact.clone();
        ctx.stale_compact_handles = self.compact_stale.clone();
        ctx.phase_states = self.phase.clone();
    }
}

pub(crate) struct FnCtx<'a> {
    pub(crate) ret: Ty,
    pub(crate) enclosing_caps: BTreeSet<String>,
    pub(crate) scopes: Vec<BTreeMap<String, Local>>,
    phase_states: Vec<BTreeMap<String, PhaseState>>,
    cursor_source_vars: Vec<BTreeMap<String, String>>,
    proven_handles: Vec<BTreeMap<String, String>>,
    deferred_destroys: Vec<BTreeSet<String>>,
    frame_handles: Vec<FrameScopeMap>,
    stale_frame_handles: Vec<FrameScopeMap>,
    deferred_flips: Vec<BTreeSet<String>>,
    local_frame_regions: Vec<BTreeSet<String>>,
    compact_handles: Vec<FrameScopeMap>,
    stale_compact_handles: Vec<FrameScopeMap>,
    deferred_compacts: Vec<BTreeSet<String>>,
    deferred_compact_uses: Vec<BTreeMap<String, Vec<Span>>>,
    pub(crate) active_foreach_regions: Vec<String>,
    pub(crate) active_snapshots: Vec<(String, String)>,
    pub(crate) in_derived_expr: bool,
    loop_exits: Vec<LoopExitState>,
    out_ref_params: Vec<String>,
    reported_out_ref_escape: BTreeSet<String>,
    reported_out_ref_compact_escape: BTreeSet<String>,
    expr_frame_regions: BTreeMap<ExprId, BTreeSet<String>>,
    expr_stale_frame_regions: BTreeMap<ExprId, BTreeSet<String>>,
    expr_compact_regions: BTreeMap<ExprId, BTreeSet<String>>,
    expr_stale_compact_regions: BTreeMap<ExprId, BTreeSet<String>>,
    expr_lambda_compacts: BTreeMap<ExprId, BTreeSet<String>>,
    var_lambda_compacts: Vec<BTreeMap<String, BTreeSet<String>>>,
    proven_exprs: BTreeMap<ExprId, String>,
    proven_opt_exprs: BTreeMap<ExprId, String>,
    suppress_stale_ident: Option<ExprId>,
    pub(crate) loop_depth: u32,
    defer_base_loop_depth: Option<u32>,
    ghost_base_loop_depth: Option<u32>,
    allow_interp_expr: Option<ExprId>,
    pub(crate) in_parallel: bool,
    pub(crate) in_transition: bool,
    pub(crate) contract_mode: ContractMode,
    pub(crate) in_old: bool,
    pub(crate) in_ghost: bool,
    pub(crate) in_ghost_fn: bool,
    pub(crate) schema_bounds: BTreeMap<String, String>,
    _marker: std::marker::PhantomData<&'a ()>,
}

impl<'a> FnCtx<'a> {
    fn new(ret: Ty, in_transition: bool, schema_bounds: BTreeMap<String, String>) -> Self {
        Self {
            ret,
            enclosing_caps: BTreeSet::new(),
            scopes: vec![BTreeMap::new()],
            phase_states: vec![BTreeMap::new()],
            cursor_source_vars: vec![BTreeMap::new()],
            proven_handles: vec![BTreeMap::new()],
            deferred_destroys: vec![BTreeSet::new()],
            frame_handles: vec![BTreeMap::new()],
            stale_frame_handles: vec![BTreeMap::new()],
            deferred_flips: vec![BTreeSet::new()],
            local_frame_regions: vec![BTreeSet::new()],
            compact_handles: vec![BTreeMap::new()],
            stale_compact_handles: vec![BTreeMap::new()],
            deferred_compacts: vec![BTreeSet::new()],
            deferred_compact_uses: vec![BTreeMap::new()],
            active_foreach_regions: Vec::new(),
            active_snapshots: Vec::new(),
            in_derived_expr: false,
            loop_exits: Vec::new(),
            out_ref_params: Vec::new(),
            reported_out_ref_escape: BTreeSet::new(),
            reported_out_ref_compact_escape: BTreeSet::new(),
            expr_frame_regions: BTreeMap::new(),
            expr_stale_frame_regions: BTreeMap::new(),
            expr_compact_regions: BTreeMap::new(),
            expr_stale_compact_regions: BTreeMap::new(),
            expr_lambda_compacts: BTreeMap::new(),
            var_lambda_compacts: vec![BTreeMap::new()],
            proven_exprs: BTreeMap::new(),
            proven_opt_exprs: BTreeMap::new(),
            suppress_stale_ident: None,
            loop_depth: 0,
            defer_base_loop_depth: None,
            ghost_base_loop_depth: None,
            allow_interp_expr: None,
            in_parallel: false,
            in_transition,
            contract_mode: ContractMode::None,
            in_old: false,
            in_ghost: false,
            in_ghost_fn: false,
            schema_bounds,
            _marker: std::marker::PhantomData,
        }
    }

    pub(crate) fn push_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
        self.phase_states.push(BTreeMap::new());
        self.cursor_source_vars.push(BTreeMap::new());
        self.proven_handles.push(BTreeMap::new());
        self.deferred_destroys.push(BTreeSet::new());
        self.frame_handles.push(BTreeMap::new());
        self.stale_frame_handles.push(BTreeMap::new());
        self.deferred_flips.push(BTreeSet::new());
        self.local_frame_regions.push(BTreeSet::new());
        self.compact_handles.push(BTreeMap::new());
        self.stale_compact_handles.push(BTreeMap::new());
        self.deferred_compacts.push(BTreeSet::new());
        self.deferred_compact_uses.push(BTreeMap::new());
        self.var_lambda_compacts.push(BTreeMap::new());
    }

    pub(crate) fn pop_scope(&mut self) -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) {
        self.scopes.pop();
        self.phase_states.pop();
        self.cursor_source_vars.pop();
        self.proven_handles.pop();
        self.frame_handles.pop();
        self.stale_frame_handles.pop();
        self.compact_handles.pop();
        self.stale_compact_handles.pop();
        self.deferred_compact_uses.pop();
        self.var_lambda_compacts.pop();
        let defers = self.deferred_destroys.pop().unwrap_or_default();
        let mut defer_flips = self.deferred_flips.pop().unwrap_or_default();
        let ended_local_frames = self.local_frame_regions.pop().unwrap_or_default();
        let defer_compacts = self.deferred_compacts.pop().unwrap_or_default();
        for region in &defers {
            self.invalidate_region(region);
        }
        for region in &ended_local_frames {
            defer_flips.insert(region.clone());
        }
        for region in &defer_flips {
            self.flip_frame_region(region);
        }
        for region in &defer_compacts {
            self.compact_region(region);
        }
        (defers, defer_flips, defer_compacts)
    }

    fn has_deferred_destroy(&self, region: &str) -> bool {
        self.deferred_destroys
            .iter()
            .any(|frame| frame.contains(region))
    }

    fn has_deferred_flip(&self, region: &str) -> bool {
        self.deferred_flips
            .iter()
            .any(|frame| frame.contains(region))
    }

    fn has_deferred_compact(&self, region: &str) -> bool {
        self.deferred_compacts
            .iter()
            .any(|frame| frame.contains(region))
    }

    fn is_local_frame_region(&self, region: &str) -> bool {
        self.local_frame_regions
            .iter()
            .any(|frame| frame.contains(region))
    }

    fn reset_current_scope_handle_state(&mut self, handle: &str) {
        if let Some(top) = self.phase_states.last_mut() {
            top.remove(handle);
        }
        if let Some(top) = self.cursor_source_vars.last_mut() {
            top.remove(handle);
        }
        if let Some(top) = self.proven_handles.last_mut() {
            top.remove(handle);
        }
        if let Some(top) = self.frame_handles.last_mut() {
            top.remove(handle);
        }
        if let Some(top) = self.stale_frame_handles.last_mut() {
            top.remove(handle);
        }
        if let Some(top) = self.compact_handles.last_mut() {
            top.remove(handle);
        }
        if let Some(top) = self.stale_compact_handles.last_mut() {
            top.remove(handle);
        }
        if let Some(top) = self.var_lambda_compacts.last_mut() {
            top.remove(handle);
        }
    }

    fn set_phase_state_in_current_scope(&mut self, var: String, state: PhaseState) {
        if let Some(top) = self.phase_states.last_mut() {
            top.insert(var, state);
        }
    }

    fn set_phase_state_at_decl_scope(&mut self, var: &str, state: PhaseState) {
        let decl_idx = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, scope)| scope.contains_key(var).then_some(idx));
        if let Some(idx) = decl_idx {
            self.phase_states[idx].insert(var.to_string(), state);
        } else {
            self.set_phase_state_in_current_scope(var.to_string(), state);
        }
    }

    fn phase_state_of(&self, var: &str) -> Option<PhaseState> {
        for (scope, states) in self.scopes.iter().zip(self.phase_states.iter()).rev() {
            if let Some(&st) = states.get(var) {
                return Some(st);
            }
            if scope.contains_key(var) {
                return None;
            }
        }
        None
    }

    fn region_is_uniquely_frozen(&self, region: &str) -> bool {
        let mut saw_frozen = false;
        let mut seen_vars = BTreeSet::new();
        for (scope, states) in self.scopes.iter().zip(self.phase_states.iter()).rev() {
            for (vname, local) in scope {
                if !seen_vars.insert(vname.as_str()) {
                    continue;
                }
                if matches!(&local.ty, Ty::Region(r) if r == region) {
                    match states.get(vname).copied() {
                        Some(PhaseState::Frozen) => saw_frozen = true,
                        _ => return false,
                    }
                }
            }
        }
        saw_frozen
    }

    fn set_cursor_source_var(&mut self, var: String, region_var: String) {
        if let Some(top) = self.cursor_source_vars.last_mut() {
            top.insert(var, region_var);
        }
    }

    fn cursor_source_var_of(&self, var: &str) -> Option<&str> {
        for (scope, srcs) in self.scopes.iter().zip(self.cursor_source_vars.iter()).rev() {
            if let Some(src) = srcs.get(var) {
                return Some(src.as_str());
            }
            if scope.contains_key(var) {
                return None;
            }
        }
        None
    }

    fn mark_proven_in_current_scope(&mut self, handle: String, region: String) {
        if let Some(top) = self.proven_handles.last_mut() {
            top.insert(handle, region);
        }
    }

    fn mark_proven_at_decl_scope(&mut self, handle: &str, region: String) {
        for (idx, scope) in self.scopes.iter().enumerate().rev() {
            if scope.contains_key(handle) {
                self.proven_handles[idx].insert(handle.to_string(), region);
                return;
            }
        }
        self.mark_proven_in_current_scope(handle.to_string(), region);
    }

    fn clear_proven_handle(&mut self, handle: &str) {
        let decl_idx = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, scope)| scope.contains_key(handle).then_some(idx))
            .unwrap_or(0);
        for scope in self.proven_handles.iter_mut().skip(decl_idx) {
            scope.remove(handle);
        }
    }

    fn invalidate_region(&mut self, region: &str) {
        for scope in &mut self.proven_handles {
            scope.retain(|_, r| r != region);
        }
        self.proven_exprs.retain(|_, r| r != region);
        self.proven_opt_exprs.retain(|_, r| r != region);
    }

    fn is_proven_handle(&self, handle: &str, region: &str) -> bool {
        for (scope, proven) in self.scopes.iter().zip(self.proven_handles.iter()).rev() {
            if proven.get(handle).is_some_and(|r| r == region) {
                return true;
            }
            if scope.contains_key(handle) {
                return false;
            }
        }
        false
    }

    pub(crate) fn mark_frame_handles_in_current_scope(
        &mut self,
        handle: String,
        regions: BTreeSet<String>,
    ) {
        if regions.is_empty() {
            return;
        }
        if let Some(top) = self.frame_handles.last_mut() {
            top.insert(handle.clone(), regions);
        }
        if let Some(top_stale) = self.stale_frame_handles.last_mut() {
            top_stale.remove(&handle);
        }
    }

    fn mark_frame_handles_stale_in_current_scope(
        &mut self,
        handle: String,
        regions: BTreeSet<String>,
    ) {
        if regions.is_empty() {
            return;
        }
        if let Some(top) = self.frame_handles.last_mut() {
            top.insert(handle.clone(), regions.clone());
        }
        if let Some(top_stale) = self.stale_frame_handles.last_mut() {
            top_stale.insert(handle, regions);
        }
    }

    fn mark_frame_handles_fresh_at_decl_scope(&mut self, handle: &str, regions: BTreeSet<String>) {
        if regions.is_empty() {
            self.clear_frame_handle_at_decl_scope(handle);
            return;
        }
        let decl_idx = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, scope)| scope.contains_key(handle).then_some(idx));
        if let Some(idx) = decl_idx {
            self.frame_handles[idx].insert(handle.to_string(), regions);
            for stale_scope in self.stale_frame_handles.iter_mut().skip(idx) {
                stale_scope.remove(handle);
            }
        } else {
            self.mark_frame_handles_in_current_scope(handle.to_string(), regions);
        }
    }

    fn mark_frame_handles_stale_at_decl_scope(&mut self, handle: &str, regions: BTreeSet<String>) {
        if regions.is_empty() {
            return;
        }
        let decl_idx = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, scope)| scope.contains_key(handle).then_some(idx));
        if let Some(idx) = decl_idx {
            self.frame_handles[idx].insert(handle.to_string(), regions.clone());
            self.stale_frame_handles[idx].insert(handle.to_string(), regions);
        } else {
            self.mark_frame_handles_stale_in_current_scope(handle.to_string(), regions);
        }
    }

    fn clear_frame_handle_at_decl_scope(&mut self, handle: &str) {
        let decl_idx = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, scope)| scope.contains_key(handle).then_some(idx))
            .unwrap_or(0);
        for scope in self.frame_handles.iter_mut().skip(decl_idx) {
            scope.remove(handle);
        }
        for scope in self.stale_frame_handles.iter_mut().skip(decl_idx) {
            scope.remove(handle);
        }
    }

    fn flip_frame_region(&mut self, region: &str) {
        self.invalidate_region(region);
        for (active, stale) in self
            .frame_handles
            .iter()
            .zip(self.stale_frame_handles.iter_mut())
        {
            for (handle, regs) in active {
                if regs.contains(region) {
                    stale
                        .entry(handle.clone())
                        .or_default()
                        .insert(region.to_string());
                }
            }
        }
    }

    fn stale_frame_region_of(&self, handle: &str) -> Option<&str> {
        for (scope, stale) in self
            .scopes
            .iter()
            .zip(self.stale_frame_handles.iter())
            .rev()
        {
            if let Some(regs) = stale.get(handle) {
                if let Some(reg) = regs.iter().next() {
                    return Some(reg.as_str());
                }
            }
            if scope.contains_key(handle) {
                return None;
            }
        }
        None
    }

    fn active_frame_regions_of(&self, handle: &str) -> BTreeSet<String> {
        for (scope, active) in self.scopes.iter().zip(self.frame_handles.iter()).rev() {
            if let Some(regs) = active.get(handle) {
                return regs.clone();
            }
            if scope.contains_key(handle) {
                return BTreeSet::new();
            }
        }
        BTreeSet::new()
    }

    pub(crate) fn mark_compact_handles_in_current_scope(
        &mut self,
        handle: String,
        regions: BTreeSet<String>,
    ) {
        if regions.is_empty() {
            return;
        }
        if let Some(top) = self.compact_handles.last_mut() {
            top.insert(handle.clone(), regions);
        }
        if let Some(top_stale) = self.stale_compact_handles.last_mut() {
            top_stale.remove(&handle);
        }
    }

    fn mark_compact_handles_stale_in_current_scope(
        &mut self,
        handle: String,
        regions: BTreeSet<String>,
    ) {
        if regions.is_empty() {
            return;
        }
        if let Some(top) = self.compact_handles.last_mut() {
            top.insert(handle.clone(), regions.clone());
        }
        if let Some(top_stale) = self.stale_compact_handles.last_mut() {
            top_stale.insert(handle, regions);
        }
    }

    fn mark_compact_handles_fresh_at_decl_scope(
        &mut self,
        handle: &str,
        regions: BTreeSet<String>,
    ) {
        if regions.is_empty() {
            self.clear_compact_handle_at_decl_scope(handle);
            return;
        }
        let decl_idx = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, scope)| scope.contains_key(handle).then_some(idx));
        if let Some(idx) = decl_idx {
            self.compact_handles[idx].insert(handle.to_string(), regions);
            for stale_scope in self.stale_compact_handles.iter_mut().skip(idx) {
                stale_scope.remove(handle);
            }
        } else {
            self.mark_compact_handles_in_current_scope(handle.to_string(), regions);
        }
    }

    fn mark_compact_handles_stale_at_decl_scope(
        &mut self,
        handle: &str,
        regions: BTreeSet<String>,
    ) {
        if regions.is_empty() {
            return;
        }
        let decl_idx = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, scope)| scope.contains_key(handle).then_some(idx));
        if let Some(idx) = decl_idx {
            self.compact_handles[idx].insert(handle.to_string(), regions.clone());
            self.stale_compact_handles[idx].insert(handle.to_string(), regions);
        } else {
            self.mark_compact_handles_stale_in_current_scope(handle.to_string(), regions);
        }
    }

    fn clear_compact_handle_at_decl_scope(&mut self, handle: &str) {
        let decl_idx = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, scope)| scope.contains_key(handle).then_some(idx))
            .unwrap_or(0);
        for scope in self.compact_handles.iter_mut().skip(decl_idx) {
            scope.remove(handle);
        }
        for scope in self.stale_compact_handles.iter_mut().skip(decl_idx) {
            scope.remove(handle);
        }
    }

    fn compact_region(&mut self, region: &str) {
        self.invalidate_region(region);
        for (active, stale) in self
            .compact_handles
            .iter()
            .zip(self.stale_compact_handles.iter_mut())
        {
            for (handle, regs) in active {
                if regs.contains(region) {
                    stale
                        .entry(handle.clone())
                        .or_default()
                        .insert(region.to_string());
                }
            }
        }
    }

    fn stale_compact_region_of(&self, handle: &str) -> Option<&str> {
        for (scope, stale) in self
            .scopes
            .iter()
            .zip(self.stale_compact_handles.iter())
            .rev()
        {
            if let Some(regs) = stale.get(handle) {
                if let Some(reg) = regs.iter().next() {
                    return Some(reg.as_str());
                }
            }
            if scope.contains_key(handle) {
                return None;
            }
        }
        None
    }

    fn stale_compact_regions_of(&self, handle: &str) -> BTreeSet<String> {
        for (scope, stale) in self
            .scopes
            .iter()
            .zip(self.stale_compact_handles.iter())
            .rev()
        {
            if let Some(regs) = stale.get(handle) {
                return regs.clone();
            }
            if scope.contains_key(handle) {
                return BTreeSet::new();
            }
        }
        BTreeSet::new()
    }

    fn active_compact_regions_of(&self, handle: &str) -> BTreeSet<String> {
        for (scope, active) in self.scopes.iter().zip(self.compact_handles.iter()).rev() {
            if let Some(regs) = active.get(handle) {
                return regs.clone();
            }
            if scope.contains_key(handle) {
                return BTreeSet::new();
            }
        }
        BTreeSet::new()
    }

    fn lambda_compacts_of(&self, handle: &str) -> BTreeSet<String> {
        for (scope, lambdas) in self
            .scopes
            .iter()
            .zip(self.var_lambda_compacts.iter())
            .rev()
        {
            if let Some(regs) = lambdas.get(handle) {
                return regs.clone();
            }
            if scope.contains_key(handle) {
                return BTreeSet::new();
            }
        }
        BTreeSet::new()
    }

    fn set_lambda_compacts_at_decl_scope(&mut self, handle: &str, regions: BTreeSet<String>) {
        let decl_idx = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(idx, scope)| scope.contains_key(handle).then_some(idx));
        if let Some(idx) = decl_idx {
            if regions.is_empty() {
                self.var_lambda_compacts[idx].remove(handle);
            } else {
                self.var_lambda_compacts[idx].insert(handle.to_string(), regions);
            }
        } else if !regions.is_empty() {
            if let Some(top) = self.var_lambda_compacts.last_mut() {
                top.insert(handle.to_string(), regions);
            }
        }
    }
}

fn union_frame_scopes(a: &[FrameScopeMap], b: &[FrameScopeMap]) -> Vec<FrameScopeMap> {
    a.iter()
        .zip(b.iter())
        .map(|(sa, sb)| {
            let mut out = sa.clone();
            for (k, vb) in sb {
                out.entry(k.clone()).or_default().extend(vb.iter().cloned());
            }
            out
        })
        .collect()
}

fn union_frame_many(states: &[Vec<FrameScopeMap>]) -> Option<Vec<FrameScopeMap>> {
    let first = states.first()?.clone();
    Some(
        states
            .iter()
            .skip(1)
            .fold(first, |acc, next| union_frame_scopes(&acc, next)),
    )
}

fn collect_frame_handle_regions(
    ty: &Ty,
    frame_regions: &BTreeSet<String>,
    out: &mut BTreeSet<String>,
) {
    match ty {
        Ty::Id { region }
        | Ty::ProvenId { region }
        | Ty::OwnedId { region }
        | Ty::OwnedProto { region, .. }
        | Ty::Cursor { region } => {
            if frame_regions.contains(region) {
                out.insert(region.clone());
            }
        }
        Ty::Span { elem, .. } => collect_frame_handle_regions(elem, frame_regions, out),
        Ty::Optional(inner) => collect_frame_handle_regions(inner, frame_regions, out),
        Ty::Result { ok, err } => {
            collect_frame_handle_regions(ok, frame_regions, out);
            collect_frame_handle_regions(err, frame_regions, out);
        }
        Ty::Fn { params, ret } => {
            for p in params {
                collect_frame_handle_regions(p, frame_regions, out);
            }
            collect_frame_handle_regions(ret, frame_regions, out);
        }
        _ => {}
    }
}

fn extract_ident_var_name(module: &Module, mut expr: ExprId) -> Option<String> {
    while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) = module.arena.expr(expr)
    {
        expr = *inner;
    }
    if let Expr::Ident(sym) = module.arena.expr(expr) {
        Some(module.arena.text.resolve(*sym).to_string())
    } else {
        None
    }
}

fn extract_region_method_receiver_var(module: &Module, mut expr: ExprId) -> Option<String> {
    while let Expr::Grouped(inner) = module.arena.expr(expr) {
        expr = *inner;
    }
    let Expr::Call { callee, .. } = module.arena.expr(expr) else {
        return None;
    };
    let mut cu = *callee;
    while let Expr::Grouped(inner) = module.arena.expr(cu) {
        cu = *inner;
    }
    let Expr::Field { base, field } = module.arena.expr(cu) else {
        return None;
    };
    if matches!(
        module.arena.text.resolve(*field),
        "Spawn"
            | "TrySpawn"
            | "SpawnDefault"
            | "TrySpawnDefault"
            | "AcquireOwned"
            | "TryAcquireOwned"
            | "Intern"
            | "TryIntern"
            | "Get"
    ) {
        extract_ident_var_name(module, *base)
    } else {
        None
    }
}

fn is_region_init_expr(module: &Module, mut expr: ExprId) -> bool {
    while let Expr::Grouped(inner) = module.arena.expr(expr) {
        expr = *inner;
    }
    if let Expr::Call { callee, .. } = module.arena.expr(expr) {
        if let Expr::Field { field, .. } = module.arena.expr(*callee) {
            return module.arena.text.resolve(*field) == "Init";
        }
    }
    false
}

fn parse_positive_u32_literal(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.starts_with('+') {
        return None;
    }
    let clean = trimmed.replace('_', "");
    let parsed = if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).ok()?
    } else if let Some(bin) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        u32::from_str_radix(bin, 2).ok()?
    } else {
        clean.parse::<u32>().ok()?
    };
    (parsed > 0).then_some(parsed)
}

fn parse_positive_u32_attr_value(
    raw: &str,
    const_values: &BTreeMap<String, ConstValue>,
) -> Option<u32> {
    let trimmed = raw.trim();
    if let Some(val) = const_values.get(trimmed) {
        return match val {
            ConstValue::Int(n) => u32::try_from(*n).ok().filter(|&v| v > 0),
            ConstValue::Bool(_) => None,
        };
    }
    parse_positive_u32_literal(trimmed)
}

fn intersect_proven_scopes(
    a: &[BTreeMap<String, String>],
    b: &[BTreeMap<String, String>],
) -> Vec<BTreeMap<String, String>> {
    a.iter()
        .zip(b.iter())
        .map(|(sa, sb)| {
            let mut out = BTreeMap::new();
            for (k, va) in sa {
                if sb.get(k) == Some(va) {
                    out.insert(k.clone(), va.clone());
                }
            }
            out
        })
        .collect()
}

fn intersect_proven_many(
    states: &[Vec<BTreeMap<String, String>>],
) -> Option<Vec<BTreeMap<String, String>>> {
    let first = states.first()?.clone();
    Some(
        states
            .iter()
            .skip(1)
            .fold(first, |acc, next| intersect_proven_scopes(&acc, next)),
    )
}

fn contains_fn_ty(ty: &Ty) -> bool {
    match ty {
        Ty::Fn { .. } => true,
        Ty::Optional(inner) => contains_fn_ty(inner),
        Ty::Span { elem, .. } => contains_fn_ty(elem),
        Ty::Result { ok, err } => contains_fn_ty(ok) || contains_fn_ty(err),
        _ => false,
    }
}

fn contains_proven_id_ty(ty: &Ty) -> bool {
    match ty {
        Ty::ProvenId { .. } => true,
        Ty::Optional(inner) => contains_proven_id_ty(inner),
        Ty::Span { elem, .. } => contains_proven_id_ty(elem),
        Ty::Result { ok, err } => contains_proven_id_ty(ok) || contains_proven_id_ty(err),
        Ty::Fn { params, ret } => {
            params.iter().any(contains_proven_id_ty) || contains_proven_id_ty(ret)
        }
        _ => false,
    }
}

fn contains_non_storable_resource_ty(ty: &Ty) -> bool {
    match ty {
        Ty::ChunkPool(_) | Ty::SliceBuilder(_) | Ty::Channel { .. } => true,
        Ty::Optional(inner) => contains_non_storable_resource_ty(inner),
        Ty::Span { elem, .. } => contains_non_storable_resource_ty(elem),
        Ty::Result { ok, err } => {
            contains_non_storable_resource_ty(ok) || contains_non_storable_resource_ty(err)
        }
        _ => false,
    }
}

fn collect_proven_id_regions(ty: &Ty, out: &mut BTreeSet<String>) {
    match ty {
        Ty::ProvenId { region } if !region.is_empty() => {
            out.insert(region.clone());
        }
        Ty::Optional(inner) => collect_proven_id_regions(inner, out),
        Ty::Result { ok, err } => {
            collect_proven_id_regions(ok, out);
            collect_proven_id_regions(err, out);
        }
        _ => {}
    }
}

fn is_builtin_fn_name(name: &str) -> bool {
    AGENT_BUILTINS.iter().any(|(b, _, _)| *b == name)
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
        schema_derived_columns: BTreeMap::new(),
        schema_ghost_columns: BTreeMap::new(),
        interfaces: BTreeMap::new(),
        protocols: BTreeMap::new(),
        const_types: BTreeMap::new(),
        const_values: BTreeMap::new(),
        comptime_branches: BTreeMap::new(),
        local_const_values: BTreeMap::new(),
        expr_types: BTreeMap::new(),
        resolved_struct_lits: BTreeMap::new(),
        frame_regions: BTreeSet::new(),
        fn_destroys: BTreeMap::new(),
        impl_destroys: BTreeMap::new(),
        fn_flips: BTreeMap::new(),
        impl_flips: BTreeMap::new(),
        fn_compacts: BTreeMap::new(),
        impl_compacts: BTreeMap::new(),
        fn_phase_effects: BTreeMap::new(),
        impl_phase_effects: BTreeMap::new(),
        fn_is_impure: BTreeSet::new(),
        impl_is_impure: BTreeSet::new(),
    };
    cx.collect_decls();
    cx.check_type_aliases();
    cx.check_module_constants();
    cx.check_resizable_regions();
    cx.check_relational_regions();
    cx.check_interfaces();
    cx.check_implements();
    cx.check_functions();
    cx.check_pipelines();
    cx.check_migrations();
    crate::crdt_perf::check_lattices_in_typechecker(&mut cx);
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
            if contains_proven_id_ty(&ty) {
                self.err(
                    "DK-E318",
                    format!(
                        "`ProvenId<R>` is a lexical proof token and cannot be stored in structs, columns, or constants (`{}`); store `Id<R>` instead",
                        decl.name
                    ),
                    decl.span,
                );
            }
            if contains_non_storable_resource_ty(&ty) {
                self.err(
                    "DK-E303",
                    format!(
                        "resource handle `{}` cannot be stored in constant `{}`",
                        ty.display(),
                        decl.name
                    ),
                    decl.span,
                );
            }
            self.check_no_stored_frame_handle(&ty, &format!("constant `{}`", decl.name), decl.span);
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
        let mut ctx = FnCtx::new(Ty::Void, false, BTreeMap::new());
        for decl in &decls {
            let found = self.check_expr(&mut ctx, decl.init);
            let expected = self.resolve_type(&decl.ty);
            if !self.compatible_expr_in_ctx(&ctx, &expected, &found, decl.init) {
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

    pub(crate) fn is_frame_region(&self, region: &str) -> bool {
        self.frame_regions.contains(region)
    }

    pub(crate) fn is_compactable_region(&self, region: &str) -> bool {
        !region.is_empty()
            && !self.regions.get(region).is_some_and(|info| {
                info.is_monotonic || info.is_frame || info.is_interned || info.is_append_delta
            })
    }

    fn frame_handle_regions_of_ty(&self, ty: &Ty) -> BTreeSet<String> {
        let mut regs = BTreeSet::new();
        collect_frame_handle_regions(ty, &self.frame_regions, &mut regs);
        regs
    }

    fn compact_handle_regions_of_ty(&self, ty: &Ty) -> BTreeSet<String> {
        let mut regs = BTreeSet::new();
        let mut visited_structs = BTreeSet::new();
        self.collect_compact_handle_regions(ty, &mut visited_structs, &mut regs);
        regs
    }

    fn collect_compact_handle_regions(
        &self,
        ty: &Ty,
        visited_structs: &mut BTreeSet<String>,
        out: &mut BTreeSet<String>,
    ) {
        match ty {
            Ty::Id { region }
            | Ty::ProvenId { region }
            | Ty::OwnedId { region }
            | Ty::OwnedProto { region, .. }
            | Ty::Cursor { region } => {
                if self.is_compactable_region(region) {
                    out.insert(region.clone());
                }
            }
            Ty::Span { elem, .. } => {
                self.collect_compact_handle_regions(elem, visited_structs, out);
            }
            Ty::Struct(sname) => {
                if visited_structs.insert(sname.clone()) {
                    if let Some(fields) = self.structs.get(sname) {
                        for fty in fields.values() {
                            self.collect_compact_handle_regions(fty, visited_structs, out);
                        }
                    }
                    visited_structs.remove(sname);
                }
            }
            Ty::Optional(inner) => {
                self.collect_compact_handle_regions(inner, visited_structs, out);
            }
            Ty::Result { ok, err } => {
                self.collect_compact_handle_regions(ok, visited_structs, out);
                self.collect_compact_handle_regions(err, visited_structs, out);
            }
            _ => {}
        }
    }

    fn check_no_stored_frame_handle(&mut self, ty: &Ty, location: &str, span: Span) {
        let regs = self.frame_handle_regions_of_ty(ty);
        for reg in regs {
            self.err_fix(
                "DK-E319",
                format!(
                    "`[Frame]` handle for region `{reg}` (`{}`) cannot be stored in {location}",
                    ty.display()
                ),
                span,
                format!(
                    "handles to `[Frame]` region `{reg}` are invalidated on every `FlipFrame()` and cannot outlive a frame in structs, columns, or constants"
                ),
                "store plain copied data or use a non-`[Frame]` region instead",
            );
        }
    }

    fn expr_carried_frame_regions(
        &self,
        ctx: &FnCtx<'_>,
        mut expr: ExprId,
        ty: &Ty,
    ) -> BTreeSet<String> {
        while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) =
            self.module.arena.expr(expr)
        {
            expr = *inner;
        }
        if let Some(captured) = ctx.expr_frame_regions.get(&expr) {
            let mut out = captured.clone();
            out.extend(self.frame_handle_regions_of_ty(ty));
            return out;
        }
        match self.module.arena.expr(expr) {
            Expr::NoneLit | Expr::OkVal(None) => BTreeSet::new(),
            Expr::OkVal(Some(inner)) => {
                if let Ty::Result { ok, .. } = ty {
                    self.expr_carried_frame_regions(ctx, *inner, ok)
                } else {
                    self.expr_carried_frame_regions(ctx, *inner, ty)
                }
            }
            Expr::ErrVal(inner) => {
                if let Ty::Result { err, .. } = ty {
                    self.expr_carried_frame_regions(ctx, *inner, err)
                } else {
                    BTreeSet::new()
                }
            }
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(*sym);
                let mut out = ctx.active_frame_regions_of(name);
                if matches!(
                    ty,
                    Ty::Id { .. }
                        | Ty::ProvenId { .. }
                        | Ty::OwnedId { .. }
                        | Ty::OwnedProto { .. }
                        | Ty::Cursor { .. }
                ) {
                    out.extend(self.frame_handle_regions_of_ty(ty));
                }
                out
            }
            Expr::Binary {
                op: BinaryOp::Coalesce,
                lhs,
                rhs,
            } => {
                let mut out = self.expr_carried_frame_regions(ctx, *lhs, ty);
                out.extend(self.expr_carried_frame_regions(ctx, *rhs, ty));
                out
            }
            Expr::Switch { arms, .. } => {
                let mut out = BTreeSet::new();
                for arm in arms {
                    out.extend(self.expr_carried_frame_regions(ctx, arm.value, ty));
                }
                out
            }
            _ => self.frame_handle_regions_of_ty(ty),
        }
    }

    fn expr_uses_stale_frame_handle(&self, ctx: &FnCtx<'_>, mut expr: ExprId) -> bool {
        loop {
            if ctx
                .expr_stale_frame_regions
                .get(&expr)
                .is_some_and(|s| !s.is_empty())
            {
                return true;
            }
            match self.module.arena.expr(expr) {
                Expr::Grouped(inner)
                | Expr::Ref(inner)
                | Expr::Move(inner)
                | Expr::OkVal(Some(inner))
                | Expr::ErrVal(inner) => {
                    expr = *inner;
                }
                Expr::Ident(sym) => {
                    let name = self.module.arena.text.resolve(*sym);
                    return ctx.stale_frame_region_of(name).is_some();
                }
                Expr::Binary {
                    op: BinaryOp::Coalesce,
                    lhs,
                    rhs,
                } => {
                    return self.expr_uses_stale_frame_handle(ctx, *lhs)
                        || self.expr_uses_stale_frame_handle(ctx, *rhs);
                }
                Expr::Switch { arms, .. } => {
                    return arms
                        .iter()
                        .any(|a| self.expr_uses_stale_frame_handle(ctx, a.value));
                }
                _ => return false,
            }
        }
    }

    fn collect_lambda_captured_frame_regions(
        &self,
        ctx: &FnCtx<'_>,
        params: &[LambdaParam],
        body: &LambdaBody,
    ) -> (BTreeSet<String>, BTreeSet<String>) {
        let mut shadowed = BTreeSet::new();
        for lp in params {
            shadowed.insert(self.module.arena.text.resolve(lp.name).to_string());
        }
        let mut active = BTreeSet::new();
        let mut stale = BTreeSet::new();
        match body {
            LambdaBody::Expr(e) => {
                self.collect_expr_captured_frame_regions(
                    ctx,
                    *e,
                    &mut shadowed,
                    &mut active,
                    &mut stale,
                );
            }
            LambdaBody::Block(stmts) => {
                self.collect_stmts_captured_frame_regions(
                    ctx,
                    stmts,
                    &shadowed,
                    &mut active,
                    &mut stale,
                );
            }
        }
        (active, stale)
    }

    fn collect_stmts_captured_frame_regions(
        &self,
        ctx: &FnCtx<'_>,
        stmts: &[StmtId],
        shadowed: &BTreeSet<String>,
        active: &mut BTreeSet<String>,
        stale: &mut BTreeSet<String>,
    ) {
        let mut inner = shadowed.clone();
        for &sid in stmts {
            self.collect_stmt_captured_frame_regions(ctx, sid, &mut inner, active, stale);
        }
    }

    fn collect_stmt_captured_frame_regions(
        &self,
        ctx: &FnCtx<'_>,
        sid: StmtId,
        shadowed: &mut BTreeSet<String>,
        active: &mut BTreeSet<String>,
        stale: &mut BTreeSet<String>,
    ) {
        if self.module.arena.ghost_stmts.contains(&sid) {
            return;
        }
        match self.module.arena.stmt(sid) {
            Stmt::VarDecl { name, init, .. } => {
                self.collect_expr_captured_frame_regions(ctx, *init, shadowed, active, stale);
                shadowed.insert(self.module.arena.text.resolve(*name).to_string());
            }
            Stmt::Assign { target, value, .. } => {
                self.collect_expr_captured_frame_regions(ctx, *target, shadowed, active, stale);
                self.collect_expr_captured_frame_regions(ctx, *value, shadowed, active, stale);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                self.collect_expr_captured_frame_regions(ctx, *e, shadowed, active, stale);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let mut cond_shadowed = shadowed.clone();
                self.collect_expr_captured_frame_regions(
                    ctx,
                    *cond,
                    &mut cond_shadowed,
                    active,
                    stale,
                );
                self.collect_stmts_captured_frame_regions(
                    ctx,
                    then_body,
                    &cond_shadowed,
                    active,
                    stale,
                );
                self.collect_stmts_captured_frame_regions(
                    ctx,
                    else_body,
                    &cond_shadowed,
                    active,
                    stale,
                );
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                self.collect_expr_captured_frame_regions(ctx, *init, shadowed, active, stale);
                let mut body_shadowed = shadowed.clone();
                body_shadowed.insert(self.module.arena.text.resolve(*var).to_string());
                self.collect_stmts_captured_frame_regions(ctx, body, &body_shadowed, active, stale);
                self.collect_stmts_captured_frame_regions(ctx, else_body, shadowed, active, stale);
            }
            Stmt::Switch { scrutinee, arms } => {
                self.collect_expr_captured_frame_regions(ctx, *scrutinee, shadowed, active, stale);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = &arm.pattern {
                        self.collect_expr_captured_frame_regions(ctx, *pe, shadowed, active, stale);
                    }
                    let mut arm_shadowed = shadowed.clone();
                    if let Some(sym) = arm.pattern.binding() {
                        arm_shadowed.insert(self.module.arena.text.resolve(sym).to_string());
                    }
                    self.collect_stmts_captured_frame_regions(
                        ctx,
                        &arm.body,
                        &arm_shadowed,
                        active,
                        stale,
                    );
                }
            }
            Stmt::While { cond, body } => {
                self.collect_expr_captured_frame_regions(ctx, *cond, shadowed, active, stale);
                self.collect_stmts_captured_frame_regions(ctx, body, shadowed, active, stale);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut loop_shadowed = shadowed.clone();
                if let Some(i) = init {
                    self.collect_stmt_captured_frame_regions(
                        ctx,
                        *i,
                        &mut loop_shadowed,
                        active,
                        stale,
                    );
                }
                if let Some(c) = cond {
                    self.collect_expr_captured_frame_regions(
                        ctx,
                        *c,
                        &mut loop_shadowed,
                        active,
                        stale,
                    );
                }
                if let Some(s) = step {
                    self.collect_stmt_captured_frame_regions(
                        ctx,
                        *s,
                        &mut loop_shadowed,
                        active,
                        stale,
                    );
                }
                self.collect_stmts_captured_frame_regions(ctx, body, &loop_shadowed, active, stale);
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                self.collect_expr_captured_frame_regions(ctx, *start, shadowed, active, stale);
                self.collect_expr_captured_frame_regions(ctx, *end, shadowed, active, stale);
                let mut loop_shadowed = shadowed.clone();
                loop_shadowed.insert(self.module.arena.text.resolve(*var).to_string());
                self.collect_stmts_captured_frame_regions(ctx, body, &loop_shadowed, active, stale);
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                self.collect_expr_captured_frame_regions(
                    ctx,
                    *region_expr,
                    shadowed,
                    active,
                    stale,
                );
                let mut loop_shadowed = shadowed.clone();
                loop_shadowed.insert(self.module.arena.text.resolve(*var).to_string());
                self.collect_stmts_captured_frame_regions(ctx, body, &loop_shadowed, active, stale);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                self.collect_stmts_captured_frame_regions(ctx, body, shadowed, active, stale);
            }
            Stmt::Snapshot { region_expr, body } => {
                self.collect_expr_captured_frame_regions(
                    ctx,
                    *region_expr,
                    shadowed,
                    active,
                    stale,
                );
                self.collect_stmts_captured_frame_regions(ctx, body, shadowed, active, stale);
            }
            Stmt::GhostBlock(_) | Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
        }
    }

    fn collect_expr_captured_frame_regions(
        &self,
        ctx: &FnCtx<'_>,
        eid: ExprId,
        shadowed: &mut BTreeSet<String>,
        active: &mut BTreeSet<String>,
        stale: &mut BTreeSet<String>,
    ) {
        match self.module.arena.expr(eid) {
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(*sym);
                if !shadowed.contains(name) {
                    active.extend(ctx.active_frame_regions_of(name));
                    if let Some(reg) = ctx.stale_frame_region_of(name) {
                        stale.insert(reg.to_string());
                    }
                    if let Some(local) = self.lookup(ctx, name) {
                        collect_frame_handle_regions(&local.ty, &self.frame_regions, active);
                    }
                }
            }
            Expr::OutVar(sym) => {
                shadowed.insert(self.module.arena.text.resolve(*sym).to_string());
            }
            Expr::Call { callee, args } => {
                self.collect_expr_captured_frame_regions(ctx, *callee, shadowed, active, stale);
                for &a in args {
                    self.collect_expr_captured_frame_regions(ctx, a, shadowed, active, stale);
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::Grouped(base)
            | Expr::Ref(base)
            | Expr::Move(base)
            | Expr::Unary { rhs: base, .. }
            | Expr::Try(base)
            | Expr::OkVal(Some(base))
            | Expr::ErrVal(base)
            | Expr::NumericConversion { receiver: base, .. } => {
                self.collect_expr_captured_frame_regions(ctx, *base, shadowed, active, stale);
            }
            Expr::IsPattern {
                scrutinee, binding, ..
            } => {
                self.collect_expr_captured_frame_regions(ctx, *scrutinee, shadowed, active, stale);
                if let Some(b) = binding {
                    shadowed.insert(self.module.arena.text.resolve(*b).to_string());
                }
            }
            Expr::Binary { lhs, rhs, .. }
            | Expr::BitIndex {
                base: lhs,
                bit: rhs,
            } => {
                self.collect_expr_captured_frame_regions(ctx, *lhs, shadowed, active, stale);
                self.collect_expr_captured_frame_regions(ctx, *rhs, shadowed, active, stale);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.collect_expr_captured_frame_regions(ctx, *base, shadowed, active, stale);
                self.collect_expr_captured_frame_regions(ctx, *hi, shadowed, active, stale);
                self.collect_expr_captured_frame_regions(ctx, *lo, shadowed, active, stale);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, v) in fields {
                    self.collect_expr_captured_frame_regions(ctx, v, shadowed, active, stale);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.collect_expr_captured_frame_regions(ctx, *scrutinee, shadowed, active, stale);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = &arm.pattern {
                        self.collect_expr_captured_frame_regions(ctx, *pe, shadowed, active, stale);
                    }
                    let mut arm_shadowed = shadowed.clone();
                    if let Some(sym) = arm.pattern.binding() {
                        arm_shadowed.insert(self.module.arena.text.resolve(sym).to_string());
                    }
                    self.collect_expr_captured_frame_regions(
                        ctx,
                        arm.value,
                        &mut arm_shadowed,
                        active,
                        stale,
                    );
                }
            }
            Expr::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        self.collect_expr_captured_frame_regions(ctx, *e, shadowed, active, stale);
                    }
                }
            }
            Expr::Query { source, stages } => {
                self.collect_expr_captured_frame_regions(ctx, *source, shadowed, active, stale);
                for s in stages {
                    if let Some(rhs) = s.rhs_region {
                        self.collect_expr_captured_frame_regions(ctx, rhs, shadowed, active, stale);
                    }
                    let mut stage_shadowed = shadowed.clone();
                    stage_shadowed
                        .insert(self.module.arena.text.resolve(s.lambda_param).to_string());
                    if let Some(sp) = s.second_param {
                        stage_shadowed.insert(self.module.arena.text.resolve(sp).to_string());
                    }
                    self.collect_expr_captured_frame_regions(
                        ctx,
                        s.lambda_body,
                        &mut stage_shadowed,
                        active,
                        stale,
                    );
                }
            }
            Expr::Lambda { params, body } => {
                let mut inner_shadowed = shadowed.clone();
                for lp in params {
                    inner_shadowed.insert(self.module.arena.text.resolve(lp.name).to_string());
                }
                match body {
                    LambdaBody::Expr(e) => {
                        self.collect_expr_captured_frame_regions(
                            ctx,
                            *e,
                            &mut inner_shadowed,
                            active,
                            stale,
                        );
                    }
                    LambdaBody::Block(stmts) => {
                        self.collect_stmts_captured_frame_regions(
                            ctx,
                            stmts,
                            &inner_shadowed,
                            active,
                            stale,
                        );
                    }
                }
            }
            Expr::IntLit(_)
            | Expr::FloatLit(_)
            | Expr::StrLit(_)
            | Expr::CharLit(_, _)
            | Expr::BoolLit(_)
            | Expr::NoneLit
            | Expr::GenericInst { .. }
            | Expr::OkVal(None) => {}
        }
    }

    fn expr_carried_compact_regions(
        &self,
        ctx: &FnCtx<'_>,
        mut expr: ExprId,
        ty: &Ty,
    ) -> BTreeSet<String> {
        while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) =
            self.module.arena.expr(expr)
        {
            expr = *inner;
        }
        if let Some(captured) = ctx.expr_compact_regions.get(&expr) {
            let mut out = captured.clone();
            out.extend(self.compact_handle_regions_of_ty(ty));
            return out;
        }
        match self.module.arena.expr(expr) {
            Expr::NoneLit | Expr::OkVal(None) => BTreeSet::new(),
            Expr::OkVal(Some(inner)) => {
                if let Ty::Result { ok, .. } = ty {
                    self.expr_carried_compact_regions(ctx, *inner, ok)
                } else {
                    self.expr_carried_compact_regions(ctx, *inner, ty)
                }
            }
            Expr::ErrVal(inner) => {
                if let Ty::Result { err, .. } = ty {
                    self.expr_carried_compact_regions(ctx, *inner, err)
                } else {
                    BTreeSet::new()
                }
            }
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(*sym);
                let mut out = ctx.active_compact_regions_of(name);
                if matches!(
                    ty,
                    Ty::Id { .. }
                        | Ty::ProvenId { .. }
                        | Ty::OwnedId { .. }
                        | Ty::OwnedProto { .. }
                        | Ty::Cursor { .. }
                        | Ty::Struct(_)
                ) {
                    out.extend(self.compact_handle_regions_of_ty(ty));
                }
                out
            }
            Expr::Binary {
                op: BinaryOp::Coalesce,
                lhs,
                rhs,
            } => {
                let mut out = self.expr_carried_compact_regions(ctx, *lhs, ty);
                out.extend(self.expr_carried_compact_regions(ctx, *rhs, ty));
                out
            }
            Expr::Switch { arms, .. } => {
                let mut out = BTreeSet::new();
                for arm in arms {
                    out.extend(self.expr_carried_compact_regions(ctx, arm.value, ty));
                }
                out
            }
            _ => self.compact_handle_regions_of_ty(ty),
        }
    }

    fn expr_uses_stale_compact_handle(&self, ctx: &FnCtx<'_>, mut expr: ExprId) -> bool {
        loop {
            if ctx
                .expr_stale_compact_regions
                .get(&expr)
                .is_some_and(|s| !s.is_empty())
            {
                return true;
            }
            match self.module.arena.expr(expr) {
                Expr::Grouped(inner)
                | Expr::Ref(inner)
                | Expr::Move(inner)
                | Expr::OkVal(Some(inner))
                | Expr::ErrVal(inner)
                | Expr::Field { base: inner, .. }
                | Expr::OptionalField { base: inner, .. } => {
                    expr = *inner;
                }
                Expr::Ident(sym) => {
                    let name = self.module.arena.text.resolve(*sym);
                    return ctx.stale_compact_region_of(name).is_some();
                }
                Expr::StructLit { fields, .. } => {
                    return fields
                        .iter()
                        .any(|&(_, v)| self.expr_uses_stale_compact_handle(ctx, v));
                }
                Expr::Binary {
                    op: BinaryOp::Coalesce,
                    lhs,
                    rhs,
                } => {
                    return self.expr_uses_stale_compact_handle(ctx, *lhs)
                        || self.expr_uses_stale_compact_handle(ctx, *rhs);
                }
                Expr::Switch { arms, .. } => {
                    return arms
                        .iter()
                        .any(|a| self.expr_uses_stale_compact_handle(ctx, a.value));
                }
                _ => return false,
            }
        }
    }

    fn collect_lambda_captured_compact_regions(
        &self,
        ctx: &FnCtx<'_>,
        params: &[LambdaParam],
        body: &LambdaBody,
    ) -> (BTreeSet<String>, BTreeSet<String>) {
        let mut shadowed = BTreeSet::new();
        for lp in params {
            shadowed.insert(self.module.arena.text.resolve(lp.name).to_string());
        }
        let mut active = BTreeSet::new();
        let mut stale = BTreeSet::new();
        match body {
            LambdaBody::Expr(e) => {
                self.collect_expr_captured_compact_regions(
                    ctx,
                    *e,
                    &mut shadowed,
                    &mut active,
                    &mut stale,
                );
            }
            LambdaBody::Block(stmts) => {
                self.collect_stmts_captured_compact_regions(
                    ctx,
                    stmts,
                    &shadowed,
                    &mut active,
                    &mut stale,
                );
            }
        }
        (active, stale)
    }

    fn collect_stmts_captured_compact_regions(
        &self,
        ctx: &FnCtx<'_>,
        stmts: &[StmtId],
        shadowed: &BTreeSet<String>,
        active: &mut BTreeSet<String>,
        stale: &mut BTreeSet<String>,
    ) {
        let mut inner = shadowed.clone();
        for &sid in stmts {
            self.collect_stmt_captured_compact_regions(ctx, sid, &mut inner, active, stale);
        }
    }

    fn collect_stmt_captured_compact_regions(
        &self,
        ctx: &FnCtx<'_>,
        sid: StmtId,
        shadowed: &mut BTreeSet<String>,
        active: &mut BTreeSet<String>,
        stale: &mut BTreeSet<String>,
    ) {
        if self.module.arena.ghost_stmts.contains(&sid) {
            return;
        }
        match self.module.arena.stmt(sid) {
            Stmt::VarDecl { name, init, .. } => {
                self.collect_expr_captured_compact_regions(ctx, *init, shadowed, active, stale);
                shadowed.insert(self.module.arena.text.resolve(*name).to_string());
            }
            Stmt::Assign { target, value, .. } => {
                self.collect_expr_captured_compact_regions(ctx, *target, shadowed, active, stale);
                self.collect_expr_captured_compact_regions(ctx, *value, shadowed, active, stale);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                self.collect_expr_captured_compact_regions(ctx, *e, shadowed, active, stale);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let mut cond_shadowed = shadowed.clone();
                self.collect_expr_captured_compact_regions(
                    ctx,
                    *cond,
                    &mut cond_shadowed,
                    active,
                    stale,
                );
                self.collect_stmts_captured_compact_regions(
                    ctx,
                    then_body,
                    &cond_shadowed,
                    active,
                    stale,
                );
                self.collect_stmts_captured_compact_regions(
                    ctx,
                    else_body,
                    &cond_shadowed,
                    active,
                    stale,
                );
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                self.collect_expr_captured_compact_regions(ctx, *init, shadowed, active, stale);
                let mut body_shadowed = shadowed.clone();
                body_shadowed.insert(self.module.arena.text.resolve(*var).to_string());
                self.collect_stmts_captured_compact_regions(
                    ctx,
                    body,
                    &body_shadowed,
                    active,
                    stale,
                );
                self.collect_stmts_captured_compact_regions(
                    ctx, else_body, shadowed, active, stale,
                );
            }
            Stmt::Switch { scrutinee, arms } => {
                self.collect_expr_captured_compact_regions(
                    ctx, *scrutinee, shadowed, active, stale,
                );
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = &arm.pattern {
                        self.collect_expr_captured_compact_regions(
                            ctx, *pe, shadowed, active, stale,
                        );
                    }
                    let mut arm_shadowed = shadowed.clone();
                    if let Some(sym) = arm.pattern.binding() {
                        arm_shadowed.insert(self.module.arena.text.resolve(sym).to_string());
                    }
                    self.collect_stmts_captured_compact_regions(
                        ctx,
                        &arm.body,
                        &arm_shadowed,
                        active,
                        stale,
                    );
                }
            }
            Stmt::While { cond, body } => {
                self.collect_expr_captured_compact_regions(ctx, *cond, shadowed, active, stale);
                self.collect_stmts_captured_compact_regions(ctx, body, shadowed, active, stale);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut loop_shadowed = shadowed.clone();
                if let Some(i) = init {
                    self.collect_stmt_captured_compact_regions(
                        ctx,
                        *i,
                        &mut loop_shadowed,
                        active,
                        stale,
                    );
                }
                if let Some(c) = cond {
                    self.collect_expr_captured_compact_regions(
                        ctx,
                        *c,
                        &mut loop_shadowed,
                        active,
                        stale,
                    );
                }
                if let Some(s) = step {
                    self.collect_stmt_captured_compact_regions(
                        ctx,
                        *s,
                        &mut loop_shadowed,
                        active,
                        stale,
                    );
                }
                self.collect_stmts_captured_compact_regions(
                    ctx,
                    body,
                    &loop_shadowed,
                    active,
                    stale,
                );
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                self.collect_expr_captured_compact_regions(ctx, *start, shadowed, active, stale);
                self.collect_expr_captured_compact_regions(ctx, *end, shadowed, active, stale);
                let mut loop_shadowed = shadowed.clone();
                loop_shadowed.insert(self.module.arena.text.resolve(*var).to_string());
                self.collect_stmts_captured_compact_regions(
                    ctx,
                    body,
                    &loop_shadowed,
                    active,
                    stale,
                );
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                self.collect_expr_captured_compact_regions(
                    ctx,
                    *region_expr,
                    shadowed,
                    active,
                    stale,
                );
                let mut loop_shadowed = shadowed.clone();
                loop_shadowed.insert(self.module.arena.text.resolve(*var).to_string());
                self.collect_stmts_captured_compact_regions(
                    ctx,
                    body,
                    &loop_shadowed,
                    active,
                    stale,
                );
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                self.collect_stmts_captured_compact_regions(ctx, body, shadowed, active, stale);
            }
            Stmt::Snapshot { region_expr, body } => {
                self.collect_expr_captured_compact_regions(
                    ctx,
                    *region_expr,
                    shadowed,
                    active,
                    stale,
                );
                self.collect_stmts_captured_compact_regions(ctx, body, shadowed, active, stale);
            }
            Stmt::GhostBlock(_) | Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
        }
    }

    fn collect_expr_captured_compact_regions(
        &self,
        ctx: &FnCtx<'_>,
        eid: ExprId,
        shadowed: &mut BTreeSet<String>,
        active: &mut BTreeSet<String>,
        stale: &mut BTreeSet<String>,
    ) {
        match self.module.arena.expr(eid) {
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(*sym);
                if !shadowed.contains(name) {
                    active.extend(ctx.active_compact_regions_of(name));
                    stale.extend(ctx.stale_compact_regions_of(name));
                    if let Some(local) = self.lookup(ctx, name) {
                        if matches!(
                            local.ty,
                            Ty::Id { .. }
                                | Ty::ProvenId { .. }
                                | Ty::OwnedId { .. }
                                | Ty::OwnedProto { .. }
                                | Ty::Cursor { .. }
                                | Ty::Struct(_)
                        ) {
                            active.extend(self.compact_handle_regions_of_ty(&local.ty));
                        }
                    }
                }
            }
            Expr::OutVar(sym) => {
                shadowed.insert(self.module.arena.text.resolve(*sym).to_string());
            }
            Expr::Call { callee, args } => {
                self.collect_expr_captured_compact_regions(ctx, *callee, shadowed, active, stale);
                for &a in args {
                    self.collect_expr_captured_compact_regions(ctx, a, shadowed, active, stale);
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::Grouped(base)
            | Expr::Ref(base)
            | Expr::Move(base)
            | Expr::Unary { rhs: base, .. }
            | Expr::Try(base)
            | Expr::OkVal(Some(base))
            | Expr::ErrVal(base)
            | Expr::NumericConversion { receiver: base, .. } => {
                self.collect_expr_captured_compact_regions(ctx, *base, shadowed, active, stale);
            }
            Expr::IsPattern {
                scrutinee, binding, ..
            } => {
                self.collect_expr_captured_compact_regions(
                    ctx, *scrutinee, shadowed, active, stale,
                );
                if let Some(b) = binding {
                    shadowed.insert(self.module.arena.text.resolve(*b).to_string());
                }
            }
            Expr::Binary { lhs, rhs, .. }
            | Expr::BitIndex {
                base: lhs,
                bit: rhs,
            } => {
                self.collect_expr_captured_compact_regions(ctx, *lhs, shadowed, active, stale);
                self.collect_expr_captured_compact_regions(ctx, *rhs, shadowed, active, stale);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.collect_expr_captured_compact_regions(ctx, *base, shadowed, active, stale);
                self.collect_expr_captured_compact_regions(ctx, *hi, shadowed, active, stale);
                self.collect_expr_captured_compact_regions(ctx, *lo, shadowed, active, stale);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, v) in fields {
                    self.collect_expr_captured_compact_regions(ctx, v, shadowed, active, stale);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.collect_expr_captured_compact_regions(
                    ctx, *scrutinee, shadowed, active, stale,
                );
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = &arm.pattern {
                        self.collect_expr_captured_compact_regions(
                            ctx, *pe, shadowed, active, stale,
                        );
                    }
                    let mut arm_shadowed = shadowed.clone();
                    if let Some(sym) = arm.pattern.binding() {
                        arm_shadowed.insert(self.module.arena.text.resolve(sym).to_string());
                    }
                    self.collect_expr_captured_compact_regions(
                        ctx,
                        arm.value,
                        &mut arm_shadowed,
                        active,
                        stale,
                    );
                }
            }
            Expr::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        self.collect_expr_captured_compact_regions(
                            ctx, *e, shadowed, active, stale,
                        );
                    }
                }
            }
            Expr::Query { source, stages } => {
                self.collect_expr_captured_compact_regions(ctx, *source, shadowed, active, stale);
                for s in stages {
                    if let Some(rhs) = s.rhs_region {
                        self.collect_expr_captured_compact_regions(
                            ctx, rhs, shadowed, active, stale,
                        );
                    }
                    let mut stage_shadowed = shadowed.clone();
                    stage_shadowed
                        .insert(self.module.arena.text.resolve(s.lambda_param).to_string());
                    if let Some(sp) = s.second_param {
                        stage_shadowed.insert(self.module.arena.text.resolve(sp).to_string());
                    }
                    self.collect_expr_captured_compact_regions(
                        ctx,
                        s.lambda_body,
                        &mut stage_shadowed,
                        active,
                        stale,
                    );
                }
            }
            Expr::Lambda { params, body } => {
                let mut inner_shadowed = shadowed.clone();
                for lp in params {
                    inner_shadowed.insert(self.module.arena.text.resolve(lp.name).to_string());
                }
                match body {
                    LambdaBody::Expr(e) => {
                        self.collect_expr_captured_compact_regions(
                            ctx,
                            *e,
                            &mut inner_shadowed,
                            active,
                            stale,
                        );
                    }
                    LambdaBody::Block(stmts) => {
                        self.collect_stmts_captured_compact_regions(
                            ctx,
                            stmts,
                            &inner_shadowed,
                            active,
                            stale,
                        );
                    }
                }
            }
            Expr::IntLit(_)
            | Expr::FloatLit(_)
            | Expr::StrLit(_)
            | Expr::CharLit(_, _)
            | Expr::BoolLit(_)
            | Expr::NoneLit
            | Expr::GenericInst { .. }
            | Expr::OkVal(None) => {}
        }
    }

    fn check_out_ref_params_on_exit(&mut self, ctx: &FnCtx<'_>, span: Span) {
        let params = ctx.out_ref_params.clone();
        for pname in params {
            if ctx.reported_out_ref_escape.contains(&pname) {
                continue;
            }
            if let Some(reg) = ctx.stale_frame_region_of(&pname) {
                let reg = reg.to_string();
                self.err_fix(
                    "DK-E319",
                    format!(
                        "`out`/`ref` parameter `{pname}` holds a stale `[Frame]` handle for `{reg}` on function exit"
                    ),
                    span,
                    format!(
                        "`{reg}` was flipped or destroyed before returning, invalidating the handle stored in `{pname}`"
                    ),
                    format!(
                        "assign a fresh handle to `{pname}` after `FlipFrame()` or remove the deferred/local flip on `{reg}`"
                    ),
                );
                continue;
            }
            for reg in ctx.active_frame_regions_of(&pname) {
                if ctx.is_local_frame_region(&reg) {
                    self.err_fix(
                        "DK-E319",
                        format!(
                            "`out`/`ref` parameter `{pname}` escapes a `[Frame]` handle for local region `{reg}` on function exit"
                        ),
                        span,
                        format!(
                            "local `[Frame]` region `{reg}` is destroyed when the function exits"
                        ),
                        "pass a caller-owned region or write copied data instead of a local `[Frame]` handle",
                    );
                } else if ctx.has_deferred_flip(&reg) {
                    self.err_fix(
                        "DK-E319",
                        format!(
                            "`out`/`ref` parameter `{pname}` escapes a `[Frame]` handle for `{reg}` while an active `defer` block calls `FlipFrame()` on `{reg}`"
                        ),
                        span,
                        format!(
                            "the deferred `{reg}.FlipFrame()` invalidates `{pname}` on function exit"
                        ),
                        "remove `defer { r.FlipFrame(); }` or write copied data instead of a `[Frame]` handle",
                    );
                }
            }
            if !ctx.reported_out_ref_compact_escape.contains(&pname) {
                if let Some(reg) = ctx.stale_compact_region_of(&pname) {
                    let reg = reg.to_string();
                    self.err_fix(
                        "DK-E503",
                        format!(
                            "`out`/`ref` parameter `{pname}` holds a stale handle to `{reg}` invalidated by `Compact()` on function exit"
                        ),
                        span,
                        format!(
                            "`{reg}` was compacted before returning, invalidating the handle stored in `{pname}`"
                        ),
                        format!(
                            "assign a fresh handle to `{pname}` after `{reg}.Compact()` or avoid compacting `{reg}` before returning"
                        ),
                    );
                } else {
                    for reg in ctx.active_compact_regions_of(&pname) {
                        if ctx.has_deferred_compact(&reg) {
                            self.err_fix(
                                "DK-E503",
                                format!(
                                    "`out`/`ref` parameter `{pname}` escapes a handle to `{reg}` while an active `defer` block calls `Compact()` on `{reg}`"
                                ),
                                span,
                                format!(
                                    "the deferred `{reg}.Compact()` invalidates `{pname}` on function exit"
                                ),
                                "remove `defer { r.Compact(...); }` or write copied data instead of a handle",
                            );
                        }
                    }
                }
            }
        }
    }

    fn check_resizable_regions(&mut self) {
        let no_dynamic_growth =
            self.module.policy.iter().any(|arg| {
                arg.key.as_deref() == Some("NoDynamicGrowth") && arg.value.trim() == "true"
            });
        for region in &self.module.regions {
            let is_static = region.attrs.iter().any(|a| a.name == "Static");
            let initial_cap = if let Some(cap_const) = &region.capacity_const {
                match self.const_values.get(cap_const) {
                    Some(ConstValue::Int(val)) => u32::try_from(*val).ok().filter(|&v| v > 0),
                    _ => None,
                }
            } else {
                (region.capacity > 0).then_some(region.capacity)
            };
            for rattr in region.attrs.iter().filter(|a| a.name == "Resizable") {
                match rattr.args.as_slice() {
                    [] => {}
                    [arg] => {
                        let key_ok = matches!(arg.key.as_deref(), None | Some("Max"));
                        let max_cap = parse_positive_u32_attr_value(&arg.value, &self.const_values);
                        if !key_ok || max_cap.is_none() {
                            self.err(
                                "DK-E303",
                                format!(
                                    "`[Resizable]` on region `{}` expects a positive integer literal, positive `const` integer, or `Max = <positive int>`, found `{}`",
                                    region.name,
                                    match &arg.key {
                                        Some(k) => format!("{k} = {}", arg.value),
                                        None => arg.value.clone(),
                                    }
                                ),
                                rattr.span,
                            );
                        } else if let (Some(max_v), Some(init_v)) = (max_cap, initial_cap) {
                            if max_v < init_v {
                                self.err(
                                    "DK-E303",
                                    format!(
                                        "`[Resizable]` max capacity ({max_v}) on region `{}` cannot be smaller than initial capacity ({init_v})",
                                        region.name
                                    ),
                                    rattr.span,
                                );
                            }
                        }
                    }
                    _ => {
                        self.err(
                            "DK-E303",
                            format!(
                                "`[Resizable]` on region `{}` accepts at most 1 argument (`[Resizable]` or `[Resizable(Max = <positive int>)]`)",
                                region.name
                            ),
                            rattr.span,
                        );
                    }
                }
                if no_dynamic_growth {
                    self.diags.error_with_repair(
                        "DK-E707",
                        "policy",
                        format!(
                            "`[Resizable]` region `{}` is forbidden when `[ModulePolicy(NoDynamicGrowth = true)]` is active",
                            region.name
                        ),
                        rattr.span,
                        "remove `[Resizable]` for fixed-capacity regions, or allow dynamic growth (`NoDynamicGrowth = false`)",
                        format!("remove `[Resizable]` from `region {}`", region.name),
                    );
                }
                if is_static {
                    self.diags.error_with_repair(
                        "DK-E707",
                        "policy",
                        format!(
                            "`[Resizable]` region `{}` cannot also be marked `[Static]`",
                            region.name
                        ),
                        rattr.span,
                        "`[Static]` regions have compile-time fixed storage and cannot grow dynamically",
                        format!("remove `[Resizable]` or `[Static]` from `region {}`", region.name),
                    );
                }
            }
        }
    }

    fn check_relational_regions(&mut self) {
        let schemas = self.module.columns.clone();
        for schema in &schemas {
            let mut all_cols = self.schemas.get(&schema.name).cloned().unwrap_or_default();
            let all_col_names: BTreeSet<String> = all_cols.keys().cloned().collect();
            let mut derived_map: BTreeMap<String, (ExprId, Span)> = BTreeMap::new();
            for col in &schema.columns {
                if let Some(expr_id) = col.derived_expr {
                    if col.attrs.iter().any(|a| a.name == "Tmr") {
                        self.err(
                            "DK-E303",
                            format!(
                                "`[Tmr]` cannot be applied to `derived` column `{}.{}` (derived columns have no physical storage)",
                                schema.name, col.name
                            ),
                            col.span,
                        );
                    }
                    derived_map.insert(col.name.clone(), (expr_id, col.span));
                }
                let _ = self.validate_cascade_from_col(&schema.name, None, col);
                all_cols
                    .entry(col.name.clone())
                    .or_insert_with(|| self.resolve_type(&col.ty));
            }
            let cyclic = self.check_derived_cycles(&schema.name, &derived_map, &all_col_names);
            let ghost_cols = self
                .schema_ghost_columns
                .get(&schema.name)
                .cloned()
                .unwrap_or_default();
            for col in &schema.columns {
                if let Some(expr_id) = col.derived_expr {
                    if !cyclic.contains(&col.name) {
                        if let Some(col_ty) = all_cols.get(&col.name) {
                            self.check_derived_column_expr(
                                &schema.name,
                                &col.name,
                                col_ty,
                                expr_id,
                                &all_cols,
                                &ghost_cols,
                            );
                        }
                    }
                }
            }
        }

        let regions = self.module.regions.clone();
        for region in &regions {
            let is_static = region.attrs.iter().any(|a| a.name == "Static");
            let is_monotonic = region.attrs.iter().any(|a| a.name == "Monotonic");
            let is_frame = region.attrs.iter().any(|a| a.name == "Frame");
            let is_strict_epoch = region.attrs.iter().any(|a| a.name == "StrictEpoch");
            let is_page_flip = region.attrs.iter().any(|a| a.name == "PageFlip");
            let is_resizable = region.attrs.iter().any(|a| a.name == "Resizable");
            let snapshot_attr = region.attrs.iter().find(|a| a.name == "Snapshot");
            let interned_attr = region.attrs.iter().find(|a| a.name == "Interned");
            let is_interned = interned_attr.is_some();
            let append_delta_attr = region.attrs.iter().find(|a| a.name == "AppendDelta");
            let is_append_delta = append_delta_attr.is_some();

            // `[Snapshot]` attribute validation (M4)
            for sattr in region.attrs.iter().filter(|a| a.name == "Snapshot") {
                if !sattr.args.is_empty() {
                    self.err(
                        "DK-E303",
                        format!(
                            "`[Snapshot]` on region `{}` does not accept arguments",
                            region.name
                        ),
                        sattr.span,
                    );
                }
            }
            if let Some(sattr) = snapshot_attr {
                if is_frame {
                    self.err(
                        "DK-E319",
                        format!(
                            "region `{}` cannot combine `[Snapshot]` and `[Frame]`",
                            region.name
                        ),
                        sattr.span,
                    );
                }
                for (flag, other) in [
                    (is_monotonic, "Monotonic"),
                    (is_interned, "Interned"),
                    (is_append_delta, "AppendDelta"),
                    (is_resizable, "Resizable"),
                    (is_static, "Static"),
                ] {
                    if flag {
                        self.err(
                            "DK-E303",
                            format!(
                                "region `{}` cannot combine `[Snapshot]` and `[{other}]`",
                                region.name
                            ),
                            sattr.span,
                        );
                    }
                }
            }

            // `[Interned]` attribute validation (M14)
            for iattr in region.attrs.iter().filter(|a| a.name == "Interned") {
                if !iattr.args.is_empty() {
                    self.err(
                        "DK-E303",
                        format!(
                            "`[Interned]` on region `{}` does not accept arguments",
                            region.name
                        ),
                        iattr.span,
                    );
                }
            }
            if let Some(iattr) = interned_attr {
                if is_frame {
                    self.err(
                        "DK-E319",
                        format!(
                            "region `{}` cannot combine `[Interned]` and `[Frame]`",
                            region.name
                        ),
                        iattr.span,
                    );
                }
                for (flag, other) in [
                    (is_page_flip, "PageFlip"),
                    (is_append_delta, "AppendDelta"),
                    (is_resizable, "Resizable"),
                    (is_strict_epoch, "StrictEpoch"),
                ] {
                    if flag {
                        self.err(
                            "DK-E303",
                            format!(
                                "region `{}` cannot combine `[Interned]` and `[{other}]`",
                                region.name
                            ),
                            iattr.span,
                        );
                    }
                }
            }

            // `[AppendDelta]` / `[AppendDelta(Cap)]` attribute validation (M18)
            for adattr in region.attrs.iter().filter(|a| a.name == "AppendDelta") {
                match adattr.args.as_slice() {
                    [] => {}
                    [arg] => {
                        let key_ok = matches!(arg.key.as_deref(), None | Some("Capacity"));
                        let cap_ok =
                            parse_positive_u32_attr_value(&arg.value, &self.const_values).is_some();
                        if !key_ok || !cap_ok {
                            self.err(
                                "DK-E303",
                                format!(
                                    "`[AppendDelta]` on region `{}` expects a positive `u32` capacity literal or `const`, found `{}`",
                                    region.name,
                                    match &arg.key {
                                        Some(k) => format!("{k} = {}", arg.value),
                                        None => arg.value.clone(),
                                    }
                                ),
                                adattr.span,
                            );
                        }
                    }
                    _ => {
                        self.err(
                            "DK-E303",
                            format!(
                                "`[AppendDelta]` on region `{}` accepts at most 1 positive `u32` capacity argument",
                                region.name
                            ),
                            adattr.span,
                        );
                    }
                }
            }
            if let Some(adattr) = append_delta_attr {
                if is_frame {
                    self.err(
                        "DK-E319",
                        format!(
                            "region `{}` cannot combine `[AppendDelta]` and `[Frame]`",
                            region.name
                        ),
                        adattr.span,
                    );
                }
                for (flag, other) in [
                    (is_static, "Static"),
                    (is_monotonic, "Monotonic"),
                    (is_page_flip, "PageFlip"),
                    (is_resizable, "Resizable"),
                ] {
                    if flag {
                        self.err(
                            "DK-E303",
                            format!(
                                "region `{}` cannot combine `[AppendDelta]` and `[{other}]`",
                                region.name
                            ),
                            adattr.span,
                        );
                    }
                }
            }

            // Column-level `[CascadeFrom(Parent)]` and `derived` validation
            let mut has_unknown_include = false;
            let mut has_cascade = false;
            let mut first_cascade_span = region.span;
            let mut own_derived: Vec<(String, ExprId)> = Vec::new();
            let mut all_derived: BTreeMap<String, (ExprId, Span)> = BTreeMap::new();
            let mut resolved_cascade_parents: BTreeSet<String> = BTreeSet::new();

            let mut all_members: Vec<dekker_front::ast::RegionMember> = region.members.clone();
            for case in &region.cases {
                all_members.extend(case.members.iter().cloned());
            }
            for member in &all_members {
                match member {
                    dekker_front::ast::RegionMember::Column(col) => {
                        if let Some(expr_id) = col.derived_expr {
                            if col.attrs.iter().any(|a| a.name == "Tmr") {
                                self.err(
                                    "DK-E303",
                                    format!(
                                        "`[Tmr]` cannot be applied to `derived` column `{}.{}` (derived columns have no physical storage)",
                                        region.name, col.name
                                    ),
                                    col.span,
                                );
                            }
                            own_derived.push((col.name.clone(), expr_id));
                            all_derived.insert(col.name.clone(), (expr_id, col.span));
                        }
                        if col.attrs.iter().any(|a| a.name == "CascadeFrom") {
                            if col.derived_expr.is_none() {
                                if !has_cascade {
                                    first_cascade_span = col.span;
                                }
                                has_cascade = true;
                            }
                            if let Some(parent) = self.validate_cascade_from_col(
                                &region.name,
                                Some(&region.name),
                                col,
                            ) {
                                resolved_cascade_parents.insert(parent);
                            }
                        }
                    }
                    dekker_front::ast::RegionMember::Include { schema, span } => {
                        if let Some(schema_decl) = self
                            .module
                            .columns
                            .iter()
                            .find(|s| s.name == *schema)
                            .cloned()
                        {
                            for col in &schema_decl.columns {
                                if let Some(expr_id) = col.derived_expr {
                                    all_derived.insert(col.name.clone(), (expr_id, col.span));
                                }
                                if let Some(cf_attr) =
                                    col.attrs.iter().find(|a| a.name == "CascadeFrom")
                                {
                                    if !has_cascade {
                                        first_cascade_span = *span;
                                    }
                                    has_cascade = true;
                                    if cf_attr.args.len() == 1 && cf_attr.args[0].key.is_none() {
                                        let parent_raw = cf_attr.args[0].value.trim();
                                        let parent_name = self
                                            .type_aliases
                                            .get(parent_raw)
                                            .map_or(parent_raw, |a| a.base_ty.name.as_str())
                                            .to_string();
                                        if parent_name == region.name {
                                            self.err(
                                                "DK-E303",
                                                format!(
                                                    "`[CascadeFrom({parent_raw})]` included via `{schema}` into region `{}` cannot self-cascade to `{}`",
                                                    region.name, region.name
                                                ),
                                                *span,
                                            );
                                        } else if self.regions.contains_key(&parent_name)
                                            && col.derived_expr.is_none()
                                        {
                                            resolved_cascade_parents.insert(parent_name);
                                        }
                                    }
                                }
                            }
                        } else {
                            has_unknown_include = true;
                        }
                    }
                }
            }

            if let Some(info) = self.regions.get_mut(&region.name) {
                info.cascade_parents = resolved_cascade_parents;
            }

            if has_cascade {
                if is_frame {
                    self.err(
                        "DK-E319",
                        format!(
                            "region `{}` with `[CascadeFrom]` column cannot be marked `[Frame]`",
                            region.name
                        ),
                        first_cascade_span,
                    );
                }
                for (flag, attr_name) in [
                    (is_monotonic, "Monotonic"),
                    (is_interned, "Interned"),
                    (is_append_delta, "AppendDelta"),
                ] {
                    if flag {
                        self.err(
                            "DK-E303",
                            format!(
                                "region `{}` with `[CascadeFrom]` column cannot be marked `[{attr_name}]`",
                                region.name
                            ),
                            first_cascade_span,
                        );
                    }
                }
            }

            if !has_unknown_include
                && self
                    .regions
                    .get(&region.name)
                    .is_some_and(|info| info.physical_columns.is_empty())
            {
                self.err(
                    "DK-E303",
                    format!(
                        "region `{}` must declare at least one physical (non-derived, non-ghost) column",
                        region.name
                    ),
                    region.span,
                );
            }

            if !all_derived.is_empty() {
                let all_cols = self
                    .regions
                    .get(&region.name)
                    .map(|info| info.columns.clone())
                    .unwrap_or_default();
                let ghost_cols = self
                    .regions
                    .get(&region.name)
                    .map(|info| info.ghost_columns.clone())
                    .unwrap_or_default();
                let all_col_names: BTreeSet<String> = all_cols.keys().cloned().collect();
                let cyclic = self.check_derived_cycles(&region.name, &all_derived, &all_col_names);
                for (cname, expr_id) in own_derived {
                    if !cyclic.contains(&cname) {
                        if let Some(col_ty) = all_cols.get(&cname) {
                            self.check_derived_column_expr(
                                &region.name,
                                &cname,
                                col_ty,
                                expr_id,
                                &all_cols,
                                &ghost_cols,
                            );
                        }
                    }
                }
            }
        }
    }

    fn validate_cascade_from_col(
        &mut self,
        owner_label: &str,
        owning_region: Option<&str>,
        col: &dekker_front::ast::ColumnDecl,
    ) -> Option<String> {
        let cf_attrs: Vec<&dekker_front::ast::Attr> = col
            .attrs
            .iter()
            .filter(|a| a.name == "CascadeFrom")
            .collect();
        if cf_attrs.is_empty() {
            return None;
        }
        if cf_attrs.len() > 1 {
            self.err(
                "DK-E303",
                format!(
                    "duplicate `[CascadeFrom]` attribute on column `{owner_label}.{}`",
                    col.name
                ),
                cf_attrs[1].span,
            );
        }
        let attr = cf_attrs[0];
        if col.derived_expr.is_some() {
            self.err(
                "DK-E303",
                format!(
                    "`[CascadeFrom]` cannot be applied to `derived` column `{owner_label}.{}`",
                    col.name
                ),
                attr.span,
            );
            return None;
        }
        if attr.args.len() != 1 || attr.args[0].key.is_some() {
            self.err(
                "DK-E303",
                format!(
                    "`[CascadeFrom]` on `{owner_label}.{}` expects 1 parent region name (e.g. `[CascadeFrom(Parent)]`)",
                    col.name
                ),
                attr.span,
            );
            return None;
        }
        let parent_raw = attr.args[0].value.trim();
        let parent_name = self
            .type_aliases
            .get(parent_raw)
            .map_or(parent_raw, |a| a.base_ty.name.as_str())
            .to_string();
        if parent_raw == "Self" || owning_region == Some(parent_name.as_str()) {
            self.err(
                "DK-E303",
                format!(
                    "`[CascadeFrom({parent_raw})]` on `{owner_label}.{}` cannot self-cascade to its own region",
                    col.name
                ),
                attr.span,
            );
            return None;
        }
        if !self.regions.contains_key(&parent_name) {
            self.err(
                "DK-E303",
                format!(
                    "`[CascadeFrom({parent_raw})]` on `{owner_label}.{}` must reference a declared `region`",
                    col.name
                ),
                attr.span,
            );
            return None;
        }
        let unwrapped = unwrap_alias_type_ref(&col.ty, &self.type_aliases);
        let unit_target = unwrapped.unit.as_deref().map(|u| {
            let t = u.trim();
            self.type_aliases
                .get(t)
                .map_or(t, |a| a.base_ty.name.as_str())
        });
        let valid_fk = !unwrapped.optional
            && unwrapped.error_ty.is_none()
            && unwrapped.name == "Id"
            && unit_target == Some(parent_name.as_str());
        if !valid_fk {
            self.err(
                "DK-E303",
                format!(
                    "`[CascadeFrom({parent_name})]` column `{owner_label}.{}` must have non-optional type `Id<{parent_name}>`, found `{}`",
                    col.name,
                    col.ty.format_dekker()
                ),
                col.span,
            );
            return None;
        }
        Some(parent_name)
    }

    fn check_derived_cycles(
        &mut self,
        owner_label: &str,
        derived_map: &BTreeMap<String, (ExprId, Span)>,
        all_col_names: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        let mut deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (cname, &(expr_id, _)) in derived_map {
            let mut refs = BTreeSet::new();
            collect_derived_col_refs(self.module, expr_id, all_col_names, &mut refs);
            deps.insert(cname.clone(), refs);
        }
        let mut color: BTreeMap<String, u8> = BTreeMap::new();
        let mut cyclic: BTreeSet<String> = BTreeSet::new();
        let names: Vec<String> = derived_map.keys().cloned().collect();
        for name in names {
            if color.get(&name).copied().unwrap_or(0) == 0 {
                let mut stack = Vec::new();
                self.dfs_derived_cycle(
                    owner_label,
                    &name,
                    derived_map,
                    &deps,
                    &mut color,
                    &mut stack,
                    &mut cyclic,
                );
            }
        }
        cyclic
    }

    #[allow(clippy::too_many_arguments)]
    fn dfs_derived_cycle(
        &mut self,
        owner_label: &str,
        node: &str,
        derived_map: &BTreeMap<String, (ExprId, Span)>,
        deps: &BTreeMap<String, BTreeSet<String>>,
        color: &mut BTreeMap<String, u8>,
        stack: &mut Vec<String>,
        cyclic: &mut BTreeSet<String>,
    ) {
        color.insert(node.to_string(), 1);
        stack.push(node.to_string());
        if let Some(neighbors) = deps.get(node) {
            for next in neighbors {
                if !derived_map.contains_key(next) {
                    continue;
                }
                match color.get(next).copied().unwrap_or(0) {
                    1 => {
                        if let Some(pos) = stack.iter().position(|s| s == next) {
                            for cyc_node in &stack[pos..] {
                                if cyclic.insert(cyc_node.clone()) {
                                    let span = derived_map
                                        .get(cyc_node)
                                        .map_or(Span::default(), |&(_, s)| s);
                                    self.err(
                                        "DK-E303",
                                        format!(
                                            "cyclic `derived` column dependency involving `{owner_label}.{cyc_node}`"
                                        ),
                                        span,
                                    );
                                }
                            }
                        }
                    }
                    0 => {
                        self.dfs_derived_cycle(
                            owner_label,
                            next,
                            derived_map,
                            deps,
                            color,
                            stack,
                            cyclic,
                        );
                    }
                    _ => {}
                }
            }
        }
        stack.pop();
        color.insert(node.to_string(), 2);
    }

    fn check_derived_column_expr(
        &mut self,
        owner_label: &str,
        col_name: &str,
        col_ty: &Ty,
        expr_id: ExprId,
        all_cols: &BTreeMap<String, Ty>,
        ghost_cols: &BTreeSet<String>,
    ) {
        let mut ctx = FnCtx::new(col_ty.clone(), false, BTreeMap::new());
        ctx.in_derived_expr = true;
        for (name, ty) in all_cols {
            if name == col_name {
                continue;
            }
            ctx.scopes[0].insert(
                name.clone(),
                Local {
                    ty: ty.clone(),
                    mode: ParamMode::In,
                    mutable_region: false,
                    is_constant: true,
                    const_value: None,
                    is_ghost: ghost_cols.contains(name),
                },
            );
        }
        let found = self.check_expr_expected(&mut ctx, expr_id, Some(col_ty));
        if !self.compatible_expr_in_ctx(&ctx, col_ty, &found, expr_id) {
            let code = self.mismatch_code_expr(&ctx, col_ty, &found, expr_id);
            self.err(
                code,
                format!(
                    "`derived` column `{owner_label}.{col_name}` expression has type `{}`, expected `{}`",
                    found.display(),
                    col_ty.display()
                ),
                self.module.arena.expr_span(expr_id),
            );
        }
    }

    fn collect_decls(&mut self) {
        self.collect_units();
        self.type_aliases = resolve_type_aliases(self.module, self.diags);
        self.protocols =
            crate::protocol::validate_protocols(self.module, &mut DiagnosticBag::new());
        for region in &self.module.regions {
            if region.attrs.iter().any(|a| a.name == "Frame") {
                self.frame_regions.insert(region.name.clone());
            }
        }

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
                if contains_proven_id_ty(&ty) {
                    self.err(
                        "DK-E318",
                        format!(
                            "`ProvenId<R>` is a lexical proof token and cannot be stored in structs, columns, or constants (`{}.{}`); store `Id<R>` instead",
                            st.name, f.name
                        ),
                        f.span,
                    );
                }
                if contains_non_storable_resource_ty(&ty) {
                    self.err(
                        "DK-E303",
                        format!(
                            "resource handle `{}` cannot be stored in struct field `{}.{}`",
                            ty.display(),
                            st.name,
                            f.name
                        ),
                        f.span,
                    );
                }
                self.check_no_stored_frame_handle(
                    &ty,
                    &format!("struct field `{}.{}`", st.name, f.name),
                    f.span,
                );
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
            let mut derived_set = BTreeSet::new();
            let mut ghost_set = BTreeSet::new();
            for c in &schema.columns {
                if c.is_ghost {
                    self.validate_ghost_column_decl(&schema.name, c);
                    ghost_set.insert(c.name.clone());
                }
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
                if contains_proven_id_ty(&cty) {
                    self.err(
                        "DK-E318",
                        format!(
                            "`ProvenId<R>` is a lexical proof token and cannot be stored in structs, columns, or constants (`{}.{}`); store `Id<R>` instead",
                            schema.name, c.name
                        ),
                        c.span,
                    );
                }
                if contains_non_storable_resource_ty(&cty) {
                    self.err(
                        "DK-E303",
                        format!(
                            "resource handle `{}` cannot be stored in columns schema `{}.{}`",
                            cty.display(),
                            schema.name,
                            c.name
                        ),
                        c.span,
                    );
                }
                self.check_no_stored_frame_handle(
                    &cty,
                    &format!("columns schema `{}.{}`", schema.name, c.name),
                    c.span,
                );
                if c.derived_expr.is_some() {
                    derived_set.insert(c.name.clone());
                }
                cols.insert(c.name.clone(), cty);
            }
            self.schemas.insert(schema.name.clone(), cols);
            if !derived_set.is_empty() {
                self.schema_derived_columns
                    .insert(schema.name.clone(), derived_set);
            }
            if !ghost_set.is_empty() {
                self.schema_ghost_columns
                    .insert(schema.name.clone(), ghost_set);
            }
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
            let mut column_type_refs = Vec::new();
            let mut physical_columns = Vec::new();
            let mut derived_columns = BTreeSet::new();
            let mut ghost_columns = BTreeSet::new();
            let mut tmr_columns = BTreeSet::new();
            let mut cold_columns = BTreeSet::new();
            let mut non_span_columns = BTreeSet::new();
            let mut has_compressed_columns = false;
            let region_is_tmr = region.attrs.iter().any(|a| a.name == "Tmr");
            let region_is_bitpacked = region.attrs.iter().any(|a| a.name == "BitPacked");
            let region_is_aosoa = region.attrs.iter().any(|a| a.name == "AoSoA");
            if region.is_variant {
                let tag_ty = Ty::Enum(format!("{}Tag", region.name));
                columns.insert("Tag".into(), tag_ty.clone());
                physical_columns.push(("Tag".into(), tag_ty));
                self.enums.insert(format!("{}Tag", region.name));
                if region_is_tmr {
                    tmr_columns.insert("Tag".into());
                }
            }
            let mut record_col_silicon_flags =
                |col: &dekker_front::ast::ColumnDecl, col_ty: &Ty| {
                    if col.derived_expr.is_some() || col.is_ghost {
                        return;
                    }
                    if col.attrs.iter().any(|a| a.name == "Cold") {
                        cold_columns.insert(col.name.clone());
                    }
                    if col.attrs.iter().any(|a| a.name == "Compressed") {
                        has_compressed_columns = true;
                    }
                    let has_non_span_attr = col.attrs.iter().any(|a| {
                        matches!(
                            a.name.as_str(),
                            "BitPacked" | "PackedBits" | "Compressed" | "FuseBits"
                        )
                    });
                    if has_non_span_attr
                        || region_is_aosoa
                        || (region_is_bitpacked && matches!(col_ty, Ty::Bool))
                    {
                        non_span_columns.insert(col.name.clone());
                    }
                };
            for member in &region.members {
                match member {
                    dekker_front::ast::RegionMember::Column(col) => {
                        if col.is_ghost {
                            self.validate_ghost_column_decl(&region.name, col);
                        }
                        if col.derived_expr.is_none()
                            && !col.is_ghost
                            && (region_is_tmr || col.attrs.iter().any(|a| a.name == "Tmr"))
                        {
                            tmr_columns.insert(col.name.clone());
                        }
                        let cty = self.resolve_type(&col.ty);
                        record_col_silicon_flags(col, &cty);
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
                        if contains_proven_id_ty(&cty) {
                            self.err(
                                "DK-E318",
                                format!(
                                    "`ProvenId<R>` is a lexical proof token and cannot be stored in structs, columns, or constants (`{}.{}`); store `Id<R>` instead",
                                    region.name, col.name
                                ),
                                col.span,
                            );
                        }
                        if contains_non_storable_resource_ty(&cty) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "resource handle `{}` cannot be stored in region column `{}.{}`",
                                    cty.display(),
                                    region.name,
                                    col.name
                                ),
                                col.span,
                            );
                        }
                        self.check_no_stored_frame_handle(
                            &cty,
                            &format!("region column `{}.{}`", region.name, col.name),
                            col.span,
                        );
                    }
                    dekker_front::ast::RegionMember::Include { schema, .. } => {
                        if let Some(schema_decl) =
                            self.module.columns.iter().find(|s| s.name == *schema)
                        {
                            for col in &schema_decl.columns {
                                if col.derived_expr.is_none()
                                    && !col.is_ghost
                                    && (region_is_tmr || col.attrs.iter().any(|a| a.name == "Tmr"))
                                {
                                    tmr_columns.insert(col.name.clone());
                                }
                                let cty = self.resolve_type(&col.ty);
                                record_col_silicon_flags(col, &cty);
                            }
                        }
                    }
                }
                self.collect_region_member(
                    member,
                    &mut columns,
                    &mut column_type_refs,
                    &mut physical_columns,
                    &mut derived_columns,
                    &mut ghost_columns,
                    region.span,
                );
            }
            for case in &region.cases {
                for member in &case.members {
                    match member {
                        dekker_front::ast::RegionMember::Column(col) => {
                            if col.is_ghost {
                                self.validate_ghost_column_decl(&region.name, col);
                            }
                            if col.derived_expr.is_none()
                                && !col.is_ghost
                                && (region_is_tmr || col.attrs.iter().any(|a| a.name == "Tmr"))
                            {
                                tmr_columns.insert(col.name.clone());
                            }
                            let cty = self.resolve_type(&col.ty);
                            record_col_silicon_flags(col, &cty);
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
                            if contains_proven_id_ty(&cty) {
                                self.err(
                                    "DK-E318",
                                    format!(
                                        "`ProvenId<R>` is a lexical proof token and cannot be stored in structs, columns, or constants (`{}.{}`); store `Id<R>` instead",
                                        region.name, col.name
                                    ),
                                    col.span,
                                );
                            }
                            if contains_non_storable_resource_ty(&cty) {
                                self.err(
                                    "DK-E303",
                                    format!(
                                        "resource handle `{}` cannot be stored in variant region column `{}.{}`",
                                        cty.display(),
                                        region.name,
                                        col.name
                                    ),
                                    col.span,
                                );
                            }
                            self.check_no_stored_frame_handle(
                                &cty,
                                &format!("variant region column `{}.{}`", region.name, col.name),
                                col.span,
                            );
                        }
                        dekker_front::ast::RegionMember::Include { schema, .. } => {
                            if let Some(schema_decl) =
                                self.module.columns.iter().find(|s| s.name == *schema)
                            {
                                for col in &schema_decl.columns {
                                    if col.derived_expr.is_none()
                                        && !col.is_ghost
                                        && (region_is_tmr
                                            || col.attrs.iter().any(|a| a.name == "Tmr"))
                                    {
                                        tmr_columns.insert(col.name.clone());
                                    }
                                }
                            }
                        }
                    }
                    self.collect_region_member(
                        member,
                        &mut columns,
                        &mut column_type_refs,
                        &mut physical_columns,
                        &mut derived_columns,
                        &mut ghost_columns,
                        case.span,
                    );
                }
            }
            let is_static = region.attrs.iter().any(|a| a.name == "Static");
            let is_monotonic = region.attrs.iter().any(|a| a.name == "Monotonic");
            let frame_attr = region.attrs.iter().find(|a| a.name == "Frame");
            let is_frame = frame_attr.is_some();
            let strict_epoch_attr = region.attrs.iter().find(|a| a.name == "StrictEpoch");
            let is_strict_epoch = strict_epoch_attr.is_some();
            let page_flip_attr = region.attrs.iter().find(|a| a.name == "PageFlip");
            let is_page_flip = page_flip_attr.is_some();
            let is_owned_island = region.attrs.iter().any(|a| a.name == "OwnedIsland");
            let is_snapshot = region.attrs.iter().any(|a| a.name == "Snapshot");
            let is_interned = region.attrs.iter().any(|a| a.name == "Interned");
            let is_append_delta = region.attrs.iter().any(|a| a.name == "AppendDelta");
            let is_resizable = region.attrs.iter().any(|a| a.name == "Resizable");
            let is_phased = region.phase.is_some();
            let is_persistent = region.attrs.iter().any(|a| a.name == "Persistent");
            let is_shared_cap = region.attrs.iter().any(|a| a.name == "SharedCap");
            let is_shared_mem = region.attrs.iter().any(|a| a.name == "SharedMem") || is_shared_cap;
            for se_attr in region.attrs.iter().filter(|a| a.name == "StrictEpoch") {
                if !se_attr.args.is_empty() {
                    self.err(
                        "DK-E303",
                        format!(
                            "`[StrictEpoch]` on region `{}` does not accept arguments",
                            region.name
                        ),
                        se_attr.span,
                    );
                }
            }
            for pf_attr in region.attrs.iter().filter(|a| a.name == "PageFlip") {
                if !pf_attr.args.is_empty() {
                    self.err(
                        "DK-E303",
                        format!(
                            "`[PageFlip]` on region `{}` does not accept arguments",
                            region.name
                        ),
                        pf_attr.span,
                    );
                }
            }
            if is_page_flip && is_static {
                self.err_fix(
                    "DK-E303",
                    format!(
                        "`[PageFlip]` cannot be combined with `[Static]` on region `{}`",
                        region.name
                    ),
                    page_flip_attr.map_or(region.span, |a| a.span),
                    "`[Static]` regions have compile-time fixed storage and cannot transfer slab ownership via `PageFlip`",
                    format!(
                        "remove either `[PageFlip]` or `[Static]` from `region {}`",
                        region.name
                    ),
                );
            }
            if is_page_flip && is_frame {
                self.err_fix(
                    "DK-E319",
                    format!(
                        "region `{}` cannot combine `[PageFlip]` and `[Frame]`",
                        region.name
                    ),
                    page_flip_attr.map_or(region.span, |a| a.span),
                    "`[Frame]` regions bulk-reset via `FlipFrame()` and cannot transfer ownership via `PageFlip`",
                    format!(
                        "remove either `[PageFlip]` or `[Frame]` from `region {}`",
                        region.name
                    ),
                );
            }
            if is_page_flip && is_monotonic {
                self.err_fix(
                    "DK-E306",
                    format!(
                        "region `{}` cannot combine `[PageFlip]` and `[Monotonic]`",
                        region.name
                    ),
                    page_flip_attr.map_or(region.span, |a| a.span),
                    "`[Monotonic]` regions are append-only and cannot replace their backing slab via `PageFlip`",
                    format!(
                        "remove either `[PageFlip]` or `[Monotonic]` from `region {}`",
                        region.name
                    ),
                );
            }
            if is_frame && is_monotonic {
                self.err_fix(
                    "DK-E319",
                    format!(
                        "region `{}` cannot combine `[Frame]` and `[Monotonic]`",
                        region.name
                    ),
                    frame_attr.map_or(region.span, |a| a.span),
                    "`[Frame]` regions bulk-reset every frame via `FlipFrame()`, which conflicts with append-only `[Monotonic]` lifetime guarantees",
                    format!("remove either `[Frame]` or `[Monotonic]` from `region {}`", region.name),
                );
            }
            if is_strict_epoch && is_frame {
                self.err_fix(
                    "DK-E319",
                    format!(
                        "region `{}` cannot combine `[StrictEpoch]` and `[Frame]`",
                        region.name
                    ),
                    strict_epoch_attr.map_or(region.span, |a| a.span),
                    "`[Frame]` regions bulk-reset every frame via `FlipFrame()` and do not use per-slot epochs",
                    format!(
                        "remove either `[StrictEpoch]` or `[Frame]` from `region {}`",
                        region.name
                    ),
                );
            }
            if is_strict_epoch && is_monotonic {
                self.err_fix(
                    "DK-E303",
                    format!(
                        "`[StrictEpoch]` cannot be combined with `[Monotonic]` on region `{}` because monotonic regions are epoch-free",
                        region.name
                    ),
                    strict_epoch_attr.map_or(region.span, |a| a.span),
                    "`[Monotonic]` regions never destroy or recycle slots and therefore have no epochs to retire",
                    format!(
                        "remove either `[StrictEpoch]` or `[Monotonic]` from `region {}`",
                        region.name
                    ),
                );
            }
            self.regions.insert(
                region.name.clone(),
                RegionInfo {
                    columns,
                    column_type_refs,
                    physical_columns,
                    derived_columns,
                    ghost_columns,
                    cascade_parents: BTreeSet::new(),
                    tmr_columns,
                    cold_columns,
                    non_span_columns,
                    is_variant: region.is_variant,
                    is_monotonic,
                    is_frame,
                    is_strict_epoch,
                    is_page_flip,
                    is_owned_island,
                    is_snapshot,
                    is_interned,
                    is_append_delta,
                    is_resizable,
                    is_phased,
                    is_persistent,
                    is_shared_mem,
                    is_shared_cap,
                    is_aosoa: region_is_aosoa,
                    has_compressed_columns,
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
                        is_ghost: false,
                        has_caps: !crate::extract_capabilities(&m.attrs).is_empty(),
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

        for lat in &self.module.lattices {
            if self.functions.contains_key(&lat.name) || self.pipelines.contains_key(&lat.name) {
                self.err(
                    "DK-E211",
                    format!("duplicate lattice function `{}`", lat.name),
                    lat.span,
                );
            }
            let sig = self.sig_of(lat);
            self.functions.insert(lat.name.clone(), sig);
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
                    is_ghost: false,
                    has_caps: !crate::extract_capabilities(&pipe.attrs).is_empty(),
                },
            );
        }

        self.compute_fn_effects(ScanEffectKind::Destroy);
        self.compute_fn_effects(ScanEffectKind::Flip);
        self.compute_fn_effects(ScanEffectKind::Compact);
        self.compute_phase_summaries();
        self.compute_fn_impurities();
    }

    fn validate_ghost_column_decl(&mut self, owner: &str, col: &dekker_front::ast::ColumnDecl) {
        if col.derived_expr.is_some() {
            self.err(
                "DK-E326",
                format!(
                    "`ghost` column `{owner}.{}` cannot also be a `derived` column",
                    col.name
                ),
                col.span,
            );
        }
        if col.lattice_spec.is_some() {
            self.err(
                "DK-E326",
                format!(
                    "`ghost` column `{owner}.{}` cannot declare `lattice(...)`",
                    col.name
                ),
                col.span,
            );
        }
        for attr in &col.attrs {
            if matches!(
                attr.name.as_str(),
                "Tmr"
                    | "Cold"
                    | "BitPacked"
                    | "PackedBits"
                    | "Compressed"
                    | "FuseBits"
                    | "AoSoA"
                    | "Scratch"
                    | "PinL2"
                    | "Tcm"
                    | "Mpk"
                    | "Mte"
                    | "Diff"
                    | "CascadeFrom"
            ) {
                self.err(
                    "DK-E326",
                    format!(
                        "`ghost` column `{owner}.{}` cannot carry physical layout/hardware attribute `[{}]`",
                        col.name, attr.name
                    ),
                    attr.span,
                );
            }
        }
    }

    fn compute_fn_impurities(&mut self) {
        let mut fn_edges: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
        let mut impl_edges: BTreeMap<(String, String), (BTreeSet<String>, BTreeSet<String>)> =
            BTreeMap::new();

        for func in &self.module.functions {
            if func.is_ghost {
                continue;
            }
            let mut impure = !crate::extract_capabilities(&func.attrs).is_empty()
                || func
                    .attrs
                    .iter()
                    .any(|a| matches!(a.name.as_str(), "Extern" | "Transition"))
                || func
                    .effects
                    .iter()
                    .any(|e| matches!(e.kind, EffectKind::Writes | EffectKind::MutatesLayout));
            if matches!(func.body, FnBody::Todo)
                && func.params.iter().any(|p| {
                    matches!(p.mode, ParamMode::Ref | ParamMode::Out | ParamMode::Move)
                        || (!matches!(p.mode, ParamMode::In)
                            && self.regions.contains_key(&p.ty.name))
                })
            {
                impure = true;
            }
            let mut callees = BTreeSet::new();
            let mut called_methods = BTreeSet::new();
            if let FnBody::Block(stmts) = &func.body {
                if self.stmts_have_direct_impurity(stmts, &mut callees, &mut called_methods) {
                    impure = true;
                }
            }
            if impure {
                self.fn_is_impure.insert(func.name.clone());
            }
            fn_edges.insert(func.name.clone(), (callees, called_methods));
        }

        for imp in &self.module.implements {
            for method in &imp.methods {
                let key = (imp.target_ty.clone(), method.name.clone());
                if method.is_ghost {
                    continue;
                }
                let mut impure = !crate::extract_capabilities(&method.attrs).is_empty()
                    || method
                        .attrs
                        .iter()
                        .any(|a| matches!(a.name.as_str(), "Extern" | "Transition"))
                    || method
                        .effects
                        .iter()
                        .any(|e| matches!(e.kind, EffectKind::Writes | EffectKind::MutatesLayout));
                if matches!(method.body, FnBody::Todo) && self.regions.contains_key(&imp.target_ty)
                {
                    impure = true;
                }
                let mut callees = BTreeSet::new();
                let mut called_methods = BTreeSet::new();
                if let FnBody::Block(stmts) = &method.body {
                    if self.stmts_have_direct_impurity(stmts, &mut callees, &mut called_methods) {
                        impure = true;
                    }
                }
                if impure {
                    self.impl_is_impure.insert(key.clone());
                }
                impl_edges.insert(key, (callees, called_methods));
            }
        }

        loop {
            let mut changed = false;
            let impure_method_names: BTreeSet<String> =
                self.impl_is_impure.iter().map(|(_, m)| m.clone()).collect();
            for (fname, (callees, called_methods)) in &fn_edges {
                if !self.fn_is_impure.contains(fname)
                    && (callees
                        .iter()
                        .any(|c| self.fn_is_impure.contains(c) || self.pipelines.contains_key(c))
                        || called_methods
                            .iter()
                            .any(|m| impure_method_names.contains(m)))
                {
                    self.fn_is_impure.insert(fname.clone());
                    changed = true;
                }
            }
            for (mkey, (callees, called_methods)) in &impl_edges {
                if !self.impl_is_impure.contains(mkey)
                    && (callees
                        .iter()
                        .any(|c| self.fn_is_impure.contains(c) || self.pipelines.contains_key(c))
                        || called_methods
                            .iter()
                            .any(|m| impure_method_names.contains(m)))
                {
                    self.impl_is_impure.insert(mkey.clone());
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn stmts_have_direct_impurity(
        &self,
        stmts: &[StmtId],
        callees: &mut BTreeSet<String>,
        called_methods: &mut BTreeSet<String>,
    ) -> bool {
        let mut impure = false;
        let arena = &self.module.arena;
        for &sid in stmts {
            if arena.ghost_stmts.contains(&sid) {
                continue;
            }
            match arena.stmt(sid) {
                Stmt::GhostBlock(_) | Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
                Stmt::VarDecl { init, .. } | Stmt::ExprStmt(init) | Stmt::Return(Some(init)) => {
                    if self.expr_has_direct_impurity(*init, callees, called_methods) {
                        impure = true;
                    }
                }
                Stmt::Assign { target, value, .. } => {
                    let mut u = *target;
                    while let Expr::Grouped(inner) = arena.expr(u) {
                        u = *inner;
                    }
                    if !matches!(arena.expr(u), Expr::Ident(_)) {
                        // Writing to a column/field/index may mutate region or reference state.
                        impure = true;
                    }
                    if self.expr_has_direct_impurity(*target, callees, called_methods)
                        || self.expr_has_direct_impurity(*value, callees, called_methods)
                    {
                        impure = true;
                    }
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    if self.expr_has_direct_impurity(*cond, callees, called_methods)
                        || self.stmts_have_direct_impurity(then_body, callees, called_methods)
                        || self.stmts_have_direct_impurity(else_body, callees, called_methods)
                    {
                        impure = true;
                    }
                }
                Stmt::With {
                    init,
                    body,
                    else_body,
                    ..
                } => {
                    if self.expr_has_direct_impurity(*init, callees, called_methods)
                        || self.stmts_have_direct_impurity(body, callees, called_methods)
                        || self.stmts_have_direct_impurity(else_body, callees, called_methods)
                    {
                        impure = true;
                    }
                }
                Stmt::Switch { scrutinee, arms } => {
                    if self.expr_has_direct_impurity(*scrutinee, callees, called_methods) {
                        impure = true;
                    }
                    for arm in arms {
                        if let SwitchPattern::Expr(pe) = arm.pattern {
                            if self.expr_has_direct_impurity(pe, callees, called_methods) {
                                impure = true;
                            }
                        }
                        if self.stmts_have_direct_impurity(&arm.body, callees, called_methods) {
                            impure = true;
                        }
                    }
                }
                Stmt::While { cond, body } => {
                    if self.expr_has_direct_impurity(*cond, callees, called_methods)
                        || self.stmts_have_direct_impurity(body, callees, called_methods)
                    {
                        impure = true;
                    }
                }
                Stmt::For {
                    init,
                    cond,
                    step,
                    body,
                } => {
                    if init.is_some_and(|i| {
                        self.stmts_have_direct_impurity(&[i], callees, called_methods)
                    }) || cond
                        .is_some_and(|c| self.expr_has_direct_impurity(c, callees, called_methods))
                        || step.is_some_and(|s| {
                            self.stmts_have_direct_impurity(&[s], callees, called_methods)
                        })
                        || self.stmts_have_direct_impurity(body, callees, called_methods)
                    {
                        impure = true;
                    }
                }
                Stmt::ForRange {
                    start, end, body, ..
                } => {
                    if self.expr_has_direct_impurity(*start, callees, called_methods)
                        || self.expr_has_direct_impurity(*end, callees, called_methods)
                        || self.stmts_have_direct_impurity(body, callees, called_methods)
                    {
                        impure = true;
                    }
                }
                Stmt::Foreach {
                    region_expr, body, ..
                } => {
                    if self.expr_has_direct_impurity(*region_expr, callees, called_methods)
                        || self.stmts_have_direct_impurity(body, callees, called_methods)
                    {
                        impure = true;
                    }
                }
                Stmt::Defer { body } | Stmt::Parallel(body) => {
                    if self.stmts_have_direct_impurity(body, callees, called_methods) {
                        impure = true;
                    }
                }
                Stmt::Snapshot { region_expr, body } => {
                    impure = true;
                    let _ = self.expr_has_direct_impurity(*region_expr, callees, called_methods);
                    let _ = self.stmts_have_direct_impurity(body, callees, called_methods);
                }
            }
        }
        impure
    }

    fn expr_has_direct_impurity(
        &self,
        eid: ExprId,
        callees: &mut BTreeSet<String>,
        called_methods: &mut BTreeSet<String>,
    ) -> bool {
        let arena = &self.module.arena;
        match arena.expr(eid) {
            Expr::Call { callee, args } => {
                let mut impure = false;
                let mut cu = *callee;
                while let Expr::Grouped(inner) = arena.expr(cu) {
                    cu = *inner;
                }
                match arena.expr(cu) {
                    Expr::Ident(sym) => {
                        let name = arena.text.resolve(*sym);
                        if is_impure_builtin(name)
                            || (name == "einsum" && einsum_writes_output(arena, args))
                            || self.pipelines.contains_key(name)
                        {
                            impure = true;
                        } else if self.functions.contains_key(name) {
                            callees.insert(name.to_string());
                        } else if !is_known_pure_builtin(name) {
                            // Indirect call through a `fn(...)` parameter or local closure variable:
                            // conservatively treat as impure.
                            impure = true;
                        }
                    }
                    Expr::Field { base, field } => {
                        let mname = arena.text.resolve(*field);
                        let has_impl_method = self
                            .module
                            .implements
                            .iter()
                            .any(|imp| imp.methods.iter().any(|m| m.name == mname));
                        let iface_declares_write = self.module.interfaces.iter().any(|iface| {
                            iface.methods.iter().any(|m| {
                                m.name == mname
                                    && m.effects.iter().any(|e| {
                                        matches!(
                                            e.kind,
                                            EffectKind::Writes | EffectKind::MutatesLayout
                                        )
                                    })
                            })
                        });
                        if is_mutating_region_method(mname)
                            || matches!(
                                mname,
                                "OpenPersistent"
                                    | "OpenShared"
                                    | "Encode"
                                    | "Append"
                                    | "AppendStr"
                                    | "Format"
                                    | "Reset"
                                    | "Restore"
                                    | "ColumnSpan"
                            )
                            || iface_declares_write
                        {
                            impure = true;
                        } else if has_impl_method {
                            called_methods.insert(mname.to_string());
                        } else if !is_known_pure_builtin_method(mname) {
                            // Unknown or unimplemented interface method: fail closed as impure.
                            impure = true;
                        }
                        if self.expr_has_direct_impurity(*base, callees, called_methods) {
                            impure = true;
                        }
                    }
                    _ => {
                        // Arbitrary indirect call expression: fail closed as impure.
                        impure = true;
                        let _ = self.expr_has_direct_impurity(cu, callees, called_methods);
                    }
                }
                for &a in args {
                    if self.expr_has_direct_impurity(a, callees, called_methods) {
                        impure = true;
                    }
                }
                impure
            }
            Expr::Ref(inner) | Expr::Move(inner) => {
                let _ = self.expr_has_direct_impurity(*inner, callees, called_methods);
                true
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::Grouped(base)
            | Expr::Unary { rhs: base, .. }
            | Expr::Try(base)
            | Expr::IsPattern {
                scrutinee: base, ..
            }
            | Expr::OkVal(Some(base))
            | Expr::ErrVal(base)
            | Expr::NumericConversion { receiver: base, .. } => {
                self.expr_has_direct_impurity(*base, callees, called_methods)
            }
            Expr::Binary { lhs, rhs, .. }
            | Expr::BitIndex {
                base: lhs,
                bit: rhs,
            } => {
                self.expr_has_direct_impurity(*lhs, callees, called_methods)
                    || self.expr_has_direct_impurity(*rhs, callees, called_methods)
            }
            Expr::BitSlice { base, hi, lo } => {
                self.expr_has_direct_impurity(*base, callees, called_methods)
                    || self.expr_has_direct_impurity(*hi, callees, called_methods)
                    || self.expr_has_direct_impurity(*lo, callees, called_methods)
            }
            Expr::StructLit { fields, .. } => fields
                .iter()
                .any(|&(_, v)| self.expr_has_direct_impurity(v, callees, called_methods)),
            Expr::Switch { scrutinee, arms } => {
                self.expr_has_direct_impurity(*scrutinee, callees, called_methods)
                    || arms.iter().any(|a| {
                        let pat = match a.pattern {
                            SwitchPattern::Expr(pe) => {
                                self.expr_has_direct_impurity(pe, callees, called_methods)
                            }
                            _ => false,
                        };
                        pat || self.expr_has_direct_impurity(a.value, callees, called_methods)
                    })
            }
            Expr::InterpStr(parts) => parts.iter().any(|p| match p {
                InterpPart::Expr(e) => self.expr_has_direct_impurity(*e, callees, called_methods),
                InterpPart::Literal(_) => false,
            }),
            Expr::Query { source, stages } => {
                self.expr_has_direct_impurity(*source, callees, called_methods)
                    || stages.iter().any(|st| {
                        st.rhs_region.is_some_and(|r| {
                            self.expr_has_direct_impurity(r, callees, called_methods)
                        }) || self.expr_has_direct_impurity(st.lambda_body, callees, called_methods)
                    })
            }
            Expr::Lambda { body, .. } => match body {
                LambdaBody::Expr(e) => self.expr_has_direct_impurity(*e, callees, called_methods),
                LambdaBody::Block(stmts) => {
                    self.stmts_have_direct_impurity(stmts, callees, called_methods)
                }
            },
            _ => false,
        }
    }

    fn compute_phase_summaries(&mut self) {
        type ParamSlot = Option<usize>; // None => `self`, Some(i) => param index i
        type SummaryMap = BTreeMap<ParamSlot, PhaseTransition>;
        type CallEdge = (DestroyFnKey, BTreeMap<ParamSlot, ParamSlot>);

        let mut effects: BTreeMap<DestroyFnKey, SummaryMap> = BTreeMap::new();
        let mut all_edges: BTreeMap<DestroyFnKey, Vec<(CallEdge, bool)>> = BTreeMap::new();

        for func in &self.module.functions {
            let key = DestroyFnKey::Free(func.name.clone());
            let mut origins: Vec<BTreeMap<String, ParamSlot>> = vec![BTreeMap::new()];
            let mut var_regions: Vec<BTreeMap<String, String>> = vec![BTreeMap::new()];
            for (idx, p) in func.params.iter().enumerate() {
                if let Some(reg) = self.resolve_region_name_from_type_ref(&p.ty) {
                    origins[0].insert(p.name.clone(), Some(idx));
                    var_regions[0].insert(p.name.clone(), reg);
                }
            }
            let mut direct = BTreeMap::new();
            let mut edges = Vec::new();
            if let FnBody::Block(stmts) = &func.body {
                self.scan_stmts_phase_summary(
                    stmts,
                    false,
                    &mut origins,
                    &mut var_regions,
                    &mut direct,
                    &mut edges,
                );
            }
            if !direct.is_empty() {
                effects.insert(key.clone(), direct);
            }
            if !edges.is_empty() {
                all_edges.insert(key, edges);
            }
        }

        for pipe in &self.module.pipelines {
            let key = DestroyFnKey::Free(pipe.name.clone());
            let mut origins: Vec<BTreeMap<String, ParamSlot>> = vec![BTreeMap::new()];
            let mut var_regions: Vec<BTreeMap<String, String>> = vec![BTreeMap::new()];
            for (idx, p) in pipe.params.iter().enumerate() {
                if let Some(reg) = self.resolve_region_name_from_type_ref(&p.ty) {
                    origins[0].insert(p.name.clone(), Some(idx));
                    var_regions[0].insert(p.name.clone(), reg);
                }
            }
            let mut direct = BTreeMap::new();
            let mut edges = Vec::new();
            self.scan_stmts_phase_summary(
                &pipe.steps,
                false,
                &mut origins,
                &mut var_regions,
                &mut direct,
                &mut edges,
            );
            if !direct.is_empty() {
                effects.insert(key.clone(), direct);
            }
            if !edges.is_empty() {
                all_edges.insert(key, edges);
            }
        }

        for imp in &self.module.implements {
            for method in &imp.methods {
                let key = DestroyFnKey::Impl(imp.target_ty.clone(), method.name.clone());
                let mut origins: Vec<BTreeMap<String, ParamSlot>> = vec![BTreeMap::new()];
                let mut var_regions: Vec<BTreeMap<String, String>> = vec![BTreeMap::new()];
                origins[0].insert("self".to_string(), None);
                var_regions[0].insert("self".to_string(), imp.target_ty.clone());
                for (idx, p) in method.params.iter().enumerate() {
                    if let Some(reg) = self.resolve_region_name_from_type_ref(&p.ty) {
                        origins[0].insert(p.name.clone(), Some(idx));
                        var_regions[0].insert(p.name.clone(), reg);
                    }
                }
                let mut direct = BTreeMap::new();
                let mut edges = Vec::new();
                if let FnBody::Block(stmts) = &method.body {
                    self.scan_stmts_phase_summary(
                        stmts,
                        false,
                        &mut origins,
                        &mut var_regions,
                        &mut direct,
                        &mut edges,
                    );
                }
                if !direct.is_empty() {
                    effects.insert(key.clone(), direct);
                }
                if !edges.is_empty() {
                    all_edges.insert(key, edges);
                }
            }
        }

        let mut changed = true;
        while changed {
            changed = false;
            for (caller, edges) in &all_edges {
                for ((callee, arg_map), in_branch) in edges {
                    if let Some(callee_map) = effects.get(callee).cloned() {
                        let entry = effects.entry(caller.clone()).or_default();
                        for (callee_slot, tr) in callee_map {
                            if let Some(&caller_slot) = arg_map.get(&callee_slot) {
                                let eff_tr = if *in_branch {
                                    branch_phase_transition(tr)
                                } else {
                                    tr
                                };
                                let prev = entry.get(&caller_slot).copied();
                                let next = match prev {
                                    Some(p) => seq_phase_transition(p, eff_tr),
                                    None => eff_tr,
                                };
                                if prev != Some(next) {
                                    entry.insert(caller_slot, next);
                                    changed = true;
                                }
                            }
                        }
                    }
                }
            }
        }

        for (key, map) in effects {
            if map.is_empty() {
                continue;
            }
            match key {
                DestroyFnKey::Free(name) => {
                    let params: BTreeMap<usize, PhaseTransition> = map
                        .into_iter()
                        .filter_map(|(slot, tr)| slot.map(|idx| (idx, tr)))
                        .collect();
                    if !params.is_empty() {
                        self.fn_phase_effects.insert(name, params);
                    }
                }
                DestroyFnKey::Impl(target, method) => {
                    let self_tr = map.get(&None).copied();
                    let params: BTreeMap<usize, PhaseTransition> = map
                        .into_iter()
                        .filter_map(|(slot, tr)| slot.map(|idx| (idx, tr)))
                        .collect();
                    if self_tr.is_some() || !params.is_empty() {
                        self.impl_phase_effects
                            .insert((target, method), ImplPhaseEffect { self_tr, params });
                    }
                }
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn scan_stmts_phase_summary(
        &self,
        stmts: &[StmtId],
        in_branch: bool,
        origins: &mut Vec<BTreeMap<String, Option<usize>>>,
        var_regions: &mut Vec<BTreeMap<String, String>>,
        direct: &mut BTreeMap<Option<usize>, PhaseTransition>,
        edges: &mut Vec<((DestroyFnKey, BTreeMap<Option<usize>, Option<usize>>), bool)>,
    ) {
        origins.push(BTreeMap::new());
        var_regions.push(BTreeMap::new());
        for &sid in stmts {
            if self.module.arena.ghost_stmts.contains(&sid) {
                continue;
            }
            match self.module.arena.stmt(sid) {
                Stmt::VarDecl { name, init, ty, .. } => {
                    self.scan_expr_phase_summary(
                        *init,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                    let vname = self.module.arena.text.resolve(*name).to_string();
                    if let Some(src_var) = extract_ident_var_name(self.module, *init) {
                        if let Some(slot) = Self::lookup_param_origin(origins, &src_var) {
                            origins.last_mut().unwrap().insert(vname.clone(), slot);
                        }
                        if let Some(reg) = Self::lookup_var_region(var_regions, &src_var) {
                            var_regions.last_mut().unwrap().insert(vname, reg);
                        }
                    } else if let Some(t) = ty {
                        if let Some(reg) = self.resolve_region_name_from_type_ref(t) {
                            var_regions.last_mut().unwrap().insert(vname, reg);
                        }
                    } else if let Some(reg) = self.resolve_expr_region(*init, var_regions) {
                        var_regions.last_mut().unwrap().insert(vname, reg);
                    }
                }
                Stmt::Assign { target, value, .. } => {
                    self.scan_expr_phase_summary(
                        *target,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                    self.scan_expr_phase_summary(
                        *value,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                }
                Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                    self.scan_expr_phase_summary(
                        *e,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    self.scan_expr_phase_summary(
                        *cond,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                    self.scan_stmts_phase_summary(
                        then_body,
                        true,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                    self.scan_stmts_phase_summary(
                        else_body,
                        true,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                }
                Stmt::With {
                    init,
                    body,
                    else_body,
                    ..
                } => {
                    self.scan_expr_phase_summary(
                        *init,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                    self.scan_stmts_phase_summary(body, true, origins, var_regions, direct, edges);
                    self.scan_stmts_phase_summary(
                        else_body,
                        true,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                }
                Stmt::Switch { scrutinee, arms } => {
                    self.scan_expr_phase_summary(
                        *scrutinee,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                    for arm in arms {
                        if let SwitchPattern::Expr(pe) = arm.pattern {
                            self.scan_expr_phase_summary(
                                pe,
                                true,
                                origins,
                                var_regions,
                                direct,
                                edges,
                            );
                        }
                        self.scan_stmts_phase_summary(
                            &arm.body,
                            true,
                            origins,
                            var_regions,
                            direct,
                            edges,
                        );
                    }
                }
                Stmt::While { cond, body } => {
                    self.scan_expr_phase_summary(*cond, true, origins, var_regions, direct, edges);
                    self.scan_stmts_phase_summary(body, true, origins, var_regions, direct, edges);
                }
                Stmt::For {
                    init,
                    cond,
                    step,
                    body,
                } => {
                    if let Some(i) = init {
                        self.scan_stmts_phase_summary(
                            &[*i],
                            in_branch,
                            origins,
                            var_regions,
                            direct,
                            edges,
                        );
                    }
                    if let Some(c) = cond {
                        self.scan_expr_phase_summary(*c, true, origins, var_regions, direct, edges);
                    }
                    if let Some(s) = step {
                        self.scan_stmts_phase_summary(
                            &[*s],
                            true,
                            origins,
                            var_regions,
                            direct,
                            edges,
                        );
                    }
                    self.scan_stmts_phase_summary(body, true, origins, var_regions, direct, edges);
                }
                Stmt::ForRange {
                    start, end, body, ..
                } => {
                    self.scan_expr_phase_summary(
                        *start,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                    self.scan_expr_phase_summary(
                        *end,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                    self.scan_stmts_phase_summary(body, true, origins, var_regions, direct, edges);
                }
                Stmt::Foreach {
                    region_expr, body, ..
                } => {
                    self.scan_expr_phase_summary(
                        *region_expr,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                    self.scan_stmts_phase_summary(body, true, origins, var_regions, direct, edges);
                }
                Stmt::Defer { body } | Stmt::Parallel(body) => {
                    self.scan_stmts_phase_summary(
                        body,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                }
                Stmt::Snapshot { region_expr, body } => {
                    self.scan_expr_phase_summary(
                        *region_expr,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                    self.scan_stmts_phase_summary(
                        body,
                        in_branch,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                }
                Stmt::GhostBlock(_) | Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
            }
        }
        origins.pop();
        var_regions.pop();
    }

    #[allow(clippy::type_complexity)]
    fn scan_expr_phase_summary(
        &self,
        eid: ExprId,
        in_branch: bool,
        origins: &[BTreeMap<String, Option<usize>>],
        var_regions: &[BTreeMap<String, String>],
        direct: &mut BTreeMap<Option<usize>, PhaseTransition>,
        edges: &mut Vec<((DestroyFnKey, BTreeMap<Option<usize>, Option<usize>>), bool)>,
    ) {
        match self.module.arena.expr(eid) {
            Expr::Call { callee, args } => {
                let mut cu = *callee;
                while let Expr::Grouped(inner) = self.module.arena.expr(cu) {
                    cu = *inner;
                }
                match self.module.arena.expr(cu) {
                    Expr::Field { base, field } => {
                        let method = self.module.arena.text.resolve(*field);
                        if matches!(method, "Freeze" | "AdvancePhase" | "Reclaim") {
                            if let Some(vname) = extract_ident_var_name(self.module, *base) {
                                if let Some(slot) = Self::lookup_param_origin(origins, &vname) {
                                    let raw_tr = match method {
                                        "Freeze" => PhaseTransition::Freeze,
                                        "AdvancePhase" => PhaseTransition::Advance,
                                        _ => PhaseTransition::Reclaim,
                                    };
                                    let tr = if in_branch {
                                        branch_phase_transition(raw_tr)
                                    } else {
                                        raw_tr
                                    };
                                    direct
                                        .entry(slot)
                                        .and_modify(|prev| *prev = seq_phase_transition(*prev, tr))
                                        .or_insert(tr);
                                }
                            }
                        } else if let Some(target_reg) =
                            self.resolve_expr_region(*base, var_regions)
                        {
                            let mut arg_map = BTreeMap::new();
                            if let Some(vname) = extract_ident_var_name(self.module, *base) {
                                if let Some(slot) = Self::lookup_param_origin(origins, &vname) {
                                    arg_map.insert(None, slot);
                                }
                            }
                            for (idx, &arg) in args.iter().enumerate() {
                                if let Some(vname) = extract_ident_var_name(self.module, arg) {
                                    if let Some(slot) = Self::lookup_param_origin(origins, &vname) {
                                        arg_map.insert(Some(idx), slot);
                                    }
                                }
                            }
                            if !arg_map.is_empty() {
                                edges.push((
                                    (DestroyFnKey::Impl(target_reg, method.to_string()), arg_map),
                                    in_branch,
                                ));
                            }
                        }
                    }
                    Expr::Ident(sym) => {
                        let fname = self.module.arena.text.resolve(*sym);
                        if self.functions.contains_key(fname) || self.pipelines.contains_key(fname)
                        {
                            let mut arg_map = BTreeMap::new();
                            for (idx, &arg) in args.iter().enumerate() {
                                if let Some(vname) = extract_ident_var_name(self.module, arg) {
                                    if let Some(slot) = Self::lookup_param_origin(origins, &vname) {
                                        arg_map.insert(Some(idx), slot);
                                    }
                                }
                            }
                            if !arg_map.is_empty() {
                                edges.push((
                                    (DestroyFnKey::Free(fname.to_string()), arg_map),
                                    in_branch,
                                ));
                            }
                        }
                    }
                    _ => {}
                }
                self.scan_expr_phase_summary(
                    *callee,
                    in_branch,
                    origins,
                    var_regions,
                    direct,
                    edges,
                );
                for &a in args {
                    self.scan_expr_phase_summary(a, in_branch, origins, var_regions, direct, edges);
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::Grouped(base)
            | Expr::Ref(base)
            | Expr::Move(base)
            | Expr::Unary { rhs: base, .. }
            | Expr::Try(base)
            | Expr::OkVal(Some(base))
            | Expr::ErrVal(base)
            | Expr::IsPattern {
                scrutinee: base, ..
            }
            | Expr::NumericConversion { receiver: base, .. } => {
                self.scan_expr_phase_summary(*base, in_branch, origins, var_regions, direct, edges);
            }
            Expr::Binary { lhs, rhs, .. }
            | Expr::BitIndex {
                base: lhs,
                bit: rhs,
            } => {
                self.scan_expr_phase_summary(*lhs, in_branch, origins, var_regions, direct, edges);
                self.scan_expr_phase_summary(*rhs, in_branch, origins, var_regions, direct, edges);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.scan_expr_phase_summary(*base, in_branch, origins, var_regions, direct, edges);
                self.scan_expr_phase_summary(*hi, in_branch, origins, var_regions, direct, edges);
                self.scan_expr_phase_summary(*lo, in_branch, origins, var_regions, direct, edges);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, v) in fields {
                    self.scan_expr_phase_summary(v, in_branch, origins, var_regions, direct, edges);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.scan_expr_phase_summary(
                    *scrutinee,
                    in_branch,
                    origins,
                    var_regions,
                    direct,
                    edges,
                );
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        self.scan_expr_phase_summary(pe, true, origins, var_regions, direct, edges);
                    }
                    self.scan_expr_phase_summary(
                        arm.value,
                        true,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
                }
            }
            Expr::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        self.scan_expr_phase_summary(
                            *e,
                            in_branch,
                            origins,
                            var_regions,
                            direct,
                            edges,
                        );
                    }
                }
            }
            Expr::Query { source, stages } => {
                self.scan_expr_phase_summary(
                    *source,
                    in_branch,
                    origins,
                    var_regions,
                    direct,
                    edges,
                );
                for st in stages {
                    if let Some(rhs) = st.rhs_region {
                        self.scan_expr_phase_summary(
                            rhs,
                            in_branch,
                            origins,
                            var_regions,
                            direct,
                            edges,
                        );
                    }
                    self.scan_expr_phase_summary(
                        st.lambda_body,
                        true,
                        origins,
                        var_regions,
                        direct,
                        edges,
                    );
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
            | Expr::GenericInst { .. }
            | Expr::OutVar(_)
            | Expr::OkVal(None) => {}
        }
    }

    fn lookup_param_origin(
        origins: &[BTreeMap<String, Option<usize>>],
        name: &str,
    ) -> Option<Option<usize>> {
        for scope in origins.iter().rev() {
            if let Some(&slot) = scope.get(name) {
                return Some(slot);
            }
        }
        None
    }

    fn compute_fn_effects(&mut self, kind: ScanEffectKind) {
        let mut effects: BTreeMap<DestroyFnKey, BTreeSet<String>> = BTreeMap::new();
        let mut all_edges: BTreeMap<DestroyFnKey, Vec<DestroyEdge>> = BTreeMap::new();

        for func in &self.module.functions {
            let key = DestroyFnKey::Free(func.name.clone());
            let mut var_regions = vec![BTreeMap::new()];
            for p in &func.params {
                if let Some(reg) = self.resolve_region_name_from_type_ref(&p.ty) {
                    var_regions[0].insert(p.name.clone(), reg);
                }
            }
            let mut direct = BTreeSet::new();
            let mut edges = Vec::new();
            if let FnBody::Block(stmts) = &func.body {
                self.scan_stmts_effects(
                    kind,
                    stmts,
                    &mut var_regions,
                    None,
                    &mut direct,
                    &mut edges,
                );
            }
            if !direct.is_empty() {
                effects.insert(key.clone(), direct);
            }
            if !edges.is_empty() {
                all_edges.insert(key, edges);
            }
        }

        for pipe in &self.module.pipelines {
            let key = DestroyFnKey::Free(pipe.name.clone());
            let mut var_regions = vec![BTreeMap::new()];
            for p in &pipe.params {
                if let Some(reg) = self.resolve_region_name_from_type_ref(&p.ty) {
                    var_regions[0].insert(p.name.clone(), reg);
                }
            }
            let mut direct = BTreeSet::new();
            let mut edges = Vec::new();
            self.scan_stmts_effects(
                kind,
                &pipe.steps,
                &mut var_regions,
                None,
                &mut direct,
                &mut edges,
            );
            if !direct.is_empty() {
                effects.insert(key.clone(), direct);
            }
            if !edges.is_empty() {
                all_edges.insert(key, edges);
            }
        }

        for imp in &self.module.implements {
            for method in &imp.methods {
                let key = DestroyFnKey::Impl(imp.target_ty.clone(), method.name.clone());
                let mut var_regions = vec![BTreeMap::new()];
                var_regions[0].insert("self".to_string(), imp.target_ty.clone());
                for p in &method.params {
                    if let Some(reg) = self.resolve_region_name_from_type_ref(&p.ty) {
                        var_regions[0].insert(p.name.clone(), reg);
                    }
                }
                let mut direct = BTreeSet::new();
                let mut edges = Vec::new();
                if let FnBody::Block(stmts) = &method.body {
                    self.scan_stmts_effects(
                        kind,
                        stmts,
                        &mut var_regions,
                        None,
                        &mut direct,
                        &mut edges,
                    );
                }
                if !direct.is_empty() {
                    effects.insert(key.clone(), direct);
                }
                if !edges.is_empty() {
                    all_edges.insert(key, edges);
                }
            }
        }

        let mut changed = true;
        while changed {
            changed = false;
            for (caller, edges) in &all_edges {
                for (callee, remap) in edges {
                    if let Some(callee_set) = effects.get(callee).cloned() {
                        let entry = effects.entry(caller.clone()).or_default();
                        for reg in callee_set {
                            let mapped = remap.get(&reg).cloned().unwrap_or(reg);
                            if entry.insert(mapped) {
                                changed = true;
                            }
                        }
                    }
                }
            }
        }

        for (key, set) in effects {
            if set.is_empty() {
                continue;
            }
            match (kind, key) {
                (ScanEffectKind::Destroy, DestroyFnKey::Free(name)) => {
                    self.fn_destroys.insert(name, set);
                }
                (ScanEffectKind::Destroy, DestroyFnKey::Impl(target, method)) => {
                    self.impl_destroys.insert((target, method), set);
                }
                (ScanEffectKind::Flip, DestroyFnKey::Free(name)) => {
                    self.fn_flips.insert(name, set);
                }
                (ScanEffectKind::Flip, DestroyFnKey::Impl(target, method)) => {
                    self.impl_flips.insert((target, method), set);
                }
                (ScanEffectKind::Compact, DestroyFnKey::Free(name)) => {
                    self.fn_compacts.insert(name, set);
                }
                (ScanEffectKind::Compact, DestroyFnKey::Impl(target, method)) => {
                    self.impl_compacts.insert((target, method), set);
                }
            }
        }
    }

    fn resolve_region_name_from_type_ref(&self, ty: &TypeRef) -> Option<String> {
        if ty.optional || ty.error_ty.is_some() {
            return None;
        }
        let unwrapped = unwrap_alias_type_ref(ty, &self.type_aliases);
        if unwrapped.optional || unwrapped.error_ty.is_some() {
            return None;
        }
        let name = unwrapped.name.as_str();
        if self.regions.contains_key(name) {
            return Some(name.to_string());
        }
        if !is_builtin_type_name(name)
            && !self.enums.contains(name)
            && !self.structs.contains_key(name)
            && !name.ends_with("Tag")
        {
            return Some(name.to_string());
        }
        None
    }

    fn lookup_var_region(var_regions: &[BTreeMap<String, String>], name: &str) -> Option<String> {
        for scope in var_regions.iter().rev() {
            if let Some(r) = scope.get(name) {
                return (!r.is_empty()).then(|| r.clone());
            }
        }
        None
    }

    fn resolve_expr_region(
        &self,
        mut expr: ExprId,
        var_regions: &[BTreeMap<String, String>],
    ) -> Option<String> {
        while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) =
            self.module.arena.expr(expr)
        {
            expr = *inner;
        }
        match self.module.arena.expr(expr) {
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(*sym);
                for scope in var_regions.iter().rev() {
                    if let Some(r) = scope.get(name) {
                        return (!r.is_empty()).then(|| r.clone());
                    }
                }
                self.regions.contains_key(name).then(|| name.to_string())
            }
            Expr::Call { callee, .. } => {
                if let Expr::Field { base, field } = self.module.arena.expr(*callee) {
                    if self.module.arena.text.resolve(*field) == "Init" {
                        if let Expr::Ident(sym) = self.module.arena.expr(*base) {
                            let name = self.module.arena.text.resolve(*sym);
                            if self.regions.contains_key(name) {
                                return Some(name.to_string());
                            }
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn scan_stmts_effects(
        &self,
        kind: ScanEffectKind,
        stmts: &[StmtId],
        var_regions: &mut Vec<BTreeMap<String, String>>,
        lambda_compacts: Option<&[BTreeMap<String, BTreeSet<String>>]>,
        direct: &mut BTreeSet<String>,
        edges: &mut Vec<DestroyEdge>,
    ) {
        var_regions.push(BTreeMap::new());
        for &sid in stmts {
            self.scan_stmt_effects(kind, sid, var_regions, lambda_compacts, direct, edges);
        }
        var_regions.pop();
    }

    fn scan_stmt_effects(
        &self,
        kind: ScanEffectKind,
        sid: StmtId,
        var_regions: &mut Vec<BTreeMap<String, String>>,
        lambda_compacts: Option<&[BTreeMap<String, BTreeSet<String>>]>,
        direct: &mut BTreeSet<String>,
        edges: &mut Vec<DestroyEdge>,
    ) {
        if self.module.arena.ghost_stmts.contains(&sid) {
            return;
        }
        match self.module.arena.stmt(sid) {
            Stmt::VarDecl { ty, name, init, .. } => {
                self.scan_expr_effects(kind, *init, var_regions, lambda_compacts, direct, edges);
                let vname = self.module.arena.text.resolve(*name).to_string();
                let reg = ty
                    .as_ref()
                    .and_then(|tr| self.resolve_region_name_from_type_ref(tr))
                    .or_else(|| self.resolve_expr_region(*init, var_regions));
                if let Some(r) = reg {
                    if let Some(top) = var_regions.last_mut() {
                        top.insert(vname, r);
                    }
                }
            }
            Stmt::Assign { target, value, .. } => {
                self.scan_expr_effects(kind, *target, var_regions, lambda_compacts, direct, edges);
                self.scan_expr_effects(kind, *value, var_regions, lambda_compacts, direct, edges);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                self.scan_expr_effects(kind, *e, var_regions, lambda_compacts, direct, edges);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                self.scan_expr_effects(kind, *cond, var_regions, lambda_compacts, direct, edges);
                self.scan_stmts_effects(
                    kind,
                    then_body,
                    var_regions,
                    lambda_compacts,
                    direct,
                    edges,
                );
                self.scan_stmts_effects(
                    kind,
                    else_body,
                    var_regions,
                    lambda_compacts,
                    direct,
                    edges,
                );
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                self.scan_expr_effects(kind, *init, var_regions, lambda_compacts, direct, edges);
                self.scan_stmts_effects(kind, body, var_regions, lambda_compacts, direct, edges);
                self.scan_stmts_effects(
                    kind,
                    else_body,
                    var_regions,
                    lambda_compacts,
                    direct,
                    edges,
                );
            }
            Stmt::Switch { scrutinee, arms } => {
                self.scan_expr_effects(
                    kind,
                    *scrutinee,
                    var_regions,
                    lambda_compacts,
                    direct,
                    edges,
                );
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = &arm.pattern {
                        self.scan_expr_effects(
                            kind,
                            *pe,
                            var_regions,
                            lambda_compacts,
                            direct,
                            edges,
                        );
                    }
                    self.scan_stmts_effects(
                        kind,
                        &arm.body,
                        var_regions,
                        lambda_compacts,
                        direct,
                        edges,
                    );
                }
            }
            Stmt::While { cond, body } => {
                self.scan_expr_effects(kind, *cond, var_regions, lambda_compacts, direct, edges);
                self.scan_stmts_effects(kind, body, var_regions, lambda_compacts, direct, edges);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                var_regions.push(BTreeMap::new());
                if let Some(i) = init {
                    self.scan_stmt_effects(kind, *i, var_regions, lambda_compacts, direct, edges);
                }
                if let Some(c) = cond {
                    self.scan_expr_effects(kind, *c, var_regions, lambda_compacts, direct, edges);
                }
                if let Some(s) = step {
                    self.scan_stmt_effects(kind, *s, var_regions, lambda_compacts, direct, edges);
                }
                self.scan_stmts_effects(kind, body, var_regions, lambda_compacts, direct, edges);
                var_regions.pop();
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                self.scan_expr_effects(kind, *start, var_regions, lambda_compacts, direct, edges);
                self.scan_expr_effects(kind, *end, var_regions, lambda_compacts, direct, edges);
                self.scan_stmts_effects(kind, body, var_regions, lambda_compacts, direct, edges);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                self.scan_stmts_effects(kind, body, var_regions, lambda_compacts, direct, edges);
            }
            Stmt::Snapshot { region_expr, body } => {
                self.scan_expr_effects(
                    kind,
                    *region_expr,
                    var_regions,
                    lambda_compacts,
                    direct,
                    edges,
                );
                self.scan_stmts_effects(kind, body, var_regions, lambda_compacts, direct, edges);
            }
            Stmt::GhostBlock(_) => {}
            Stmt::Foreach {
                region_expr, body, ..
            } => {
                self.scan_expr_effects(
                    kind,
                    *region_expr,
                    var_regions,
                    lambda_compacts,
                    direct,
                    edges,
                );
                self.scan_stmts_effects(kind, body, var_regions, lambda_compacts, direct, edges);
            }
            Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
        }
    }

    fn scan_expr_effects(
        &self,
        kind: ScanEffectKind,
        eid: ExprId,
        var_regions: &mut Vec<BTreeMap<String, String>>,
        lambda_compacts: Option<&[BTreeMap<String, BTreeSet<String>>]>,
        direct: &mut BTreeSet<String>,
        edges: &mut Vec<DestroyEdge>,
    ) {
        match self.module.arena.expr(eid) {
            Expr::Call { callee, args } => {
                for &a in args {
                    self.scan_expr_effects(kind, a, var_regions, lambda_compacts, direct, edges);
                }
                let mut callee_expr = *callee;
                while let Expr::Grouped(inner) = self.module.arena.expr(callee_expr) {
                    callee_expr = *inner;
                }
                match self.module.arena.expr(callee_expr) {
                    Expr::Field { base, field } => {
                        self.scan_expr_effects(
                            kind,
                            *base,
                            var_regions,
                            lambda_compacts,
                            direct,
                            edges,
                        );
                        let method = self.module.arena.text.resolve(*field);
                        let direct_match = match kind {
                            ScanEffectKind::Destroy => matches!(
                                method,
                                "Destroy"
                                    | "Compact"
                                    | "Release"
                                    | "Drop"
                                    | "PageFlip"
                                    | "PageFlipSwap"
                                    | "SweepOrphans"
                                    | "Rollback"
                            ),
                            ScanEffectKind::Flip => method == "FlipFrame",
                            ScanEffectKind::Compact => method == "Compact",
                        };
                        if let Some(reg) = self.resolve_expr_region(*base, var_regions) {
                            if direct_match {
                                if kind != ScanEffectKind::Compact
                                    || self.is_compactable_region(&reg)
                                {
                                    direct.insert(reg);
                                }
                            } else {
                                edges.push((
                                    DestroyFnKey::Impl(reg, method.to_string()),
                                    BTreeMap::new(),
                                ));
                            }
                        }
                    }
                    Expr::Ident(sym) => {
                        let fname = self.module.arena.text.resolve(*sym);
                        if let Some(sig) = self
                            .functions
                            .get(fname)
                            .or_else(|| self.pipelines.get(fname))
                        {
                            let mut remap = BTreeMap::new();
                            for (i, &arg) in args.iter().enumerate() {
                                if let Some((_, Ty::Region(preg), _)) = sig.params.get(i) {
                                    if let Some(areg) = self.resolve_expr_region(arg, var_regions) {
                                        if preg != &areg {
                                            remap.insert(preg.clone(), areg);
                                        }
                                    }
                                }
                            }
                            edges.push((DestroyFnKey::Free(fname.to_string()), remap));
                        } else if !is_builtin_fn_name(fname) {
                            // Opaque closure variable call: fail closed for Destroy/Flip,
                            // and propagate known local-lambda Compact effects.
                            match kind {
                                ScanEffectKind::Destroy => {
                                    for (rname, info) in &self.regions {
                                        if !info.is_monotonic {
                                            direct.insert(rname.clone());
                                        }
                                    }
                                    for scope in var_regions.iter() {
                                        for reg in scope.values() {
                                            if !reg.is_empty()
                                                && !self
                                                    .regions
                                                    .get(reg)
                                                    .is_some_and(|r| r.is_monotonic)
                                            {
                                                direct.insert(reg.clone());
                                            }
                                        }
                                    }
                                }
                                ScanEffectKind::Flip => {
                                    for rname in &self.frame_regions {
                                        direct.insert(rname.clone());
                                    }
                                    for scope in var_regions.iter() {
                                        for reg in scope.values() {
                                            if !reg.is_empty() && self.frame_regions.contains(reg) {
                                                direct.insert(reg.clone());
                                            }
                                        }
                                    }
                                }
                                ScanEffectKind::Compact => {
                                    if let Some(lscopes) = lambda_compacts {
                                        for lscope in lscopes.iter().rev() {
                                            if let Some(regs) = lscope.get(fname) {
                                                direct.extend(regs.iter().cloned());
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Expr::GenericInst { name: sym, .. } => {
                        let fname = self.module.arena.text.resolve(*sym);
                        if let Some(sig) = self
                            .functions
                            .get(fname)
                            .or_else(|| self.pipelines.get(fname))
                        {
                            let mut remap = BTreeMap::new();
                            for (i, &arg) in args.iter().enumerate() {
                                if let Some((_, Ty::Region(preg), _)) = sig.params.get(i) {
                                    if let Some(areg) = self.resolve_expr_region(arg, var_regions) {
                                        if preg != &areg {
                                            remap.insert(preg.clone(), areg);
                                        }
                                    }
                                }
                            }
                            edges.push((DestroyFnKey::Free(fname.to_string()), remap));
                        }
                    }
                    _ => self.scan_expr_effects(
                        kind,
                        callee_expr,
                        var_regions,
                        lambda_compacts,
                        direct,
                        edges,
                    ),
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::Grouped(base)
            | Expr::Ref(base)
            | Expr::Move(base)
            | Expr::Unary { rhs: base, .. }
            | Expr::Try(base)
            | Expr::OkVal(Some(base))
            | Expr::ErrVal(base)
            | Expr::IsPattern {
                scrutinee: base, ..
            }
            | Expr::NumericConversion { receiver: base, .. } => {
                self.scan_expr_effects(kind, *base, var_regions, lambda_compacts, direct, edges);
            }
            Expr::Binary { lhs, rhs, .. }
            | Expr::BitIndex {
                base: lhs,
                bit: rhs,
            } => {
                self.scan_expr_effects(kind, *lhs, var_regions, lambda_compacts, direct, edges);
                self.scan_expr_effects(kind, *rhs, var_regions, lambda_compacts, direct, edges);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.scan_expr_effects(kind, *base, var_regions, lambda_compacts, direct, edges);
                self.scan_expr_effects(kind, *hi, var_regions, lambda_compacts, direct, edges);
                self.scan_expr_effects(kind, *lo, var_regions, lambda_compacts, direct, edges);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, v) in fields {
                    self.scan_expr_effects(kind, v, var_regions, lambda_compacts, direct, edges);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.scan_expr_effects(
                    kind,
                    *scrutinee,
                    var_regions,
                    lambda_compacts,
                    direct,
                    edges,
                );
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = &arm.pattern {
                        self.scan_expr_effects(
                            kind,
                            *pe,
                            var_regions,
                            lambda_compacts,
                            direct,
                            edges,
                        );
                    }
                    self.scan_expr_effects(
                        kind,
                        arm.value,
                        var_regions,
                        lambda_compacts,
                        direct,
                        edges,
                    );
                }
            }
            Expr::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        self.scan_expr_effects(
                            kind,
                            *e,
                            var_regions,
                            lambda_compacts,
                            direct,
                            edges,
                        );
                    }
                }
            }
            Expr::Query { source, stages } => {
                self.scan_expr_effects(kind, *source, var_regions, lambda_compacts, direct, edges);
                for s in stages {
                    if let Some(rhs) = s.rhs_region {
                        self.scan_expr_effects(
                            kind,
                            rhs,
                            var_regions,
                            lambda_compacts,
                            direct,
                            edges,
                        );
                    }
                    self.scan_expr_effects(
                        kind,
                        s.lambda_body,
                        var_regions,
                        lambda_compacts,
                        direct,
                        edges,
                    );
                }
            }
            Expr::Lambda { params, body } => {
                var_regions.push(BTreeMap::new());
                for lp in params {
                    if let Some(tr) = &lp.ty {
                        if let Some(r) = self.resolve_region_name_from_type_ref(tr) {
                            let pname = self.module.arena.text.resolve(lp.name).to_string();
                            var_regions.last_mut().unwrap().insert(pname, r);
                        }
                    }
                }
                match body {
                    LambdaBody::Expr(e) => {
                        self.scan_expr_effects(
                            kind,
                            *e,
                            var_regions,
                            lambda_compacts,
                            direct,
                            edges,
                        );
                    }
                    LambdaBody::Block(stmts) => {
                        self.scan_stmts_effects(
                            kind,
                            stmts,
                            var_regions,
                            lambda_compacts,
                            direct,
                            edges,
                        );
                    }
                }
                var_regions.pop();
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

    fn var_regions_from_ctx(ctx: &FnCtx<'_>) -> Vec<BTreeMap<String, String>> {
        ctx.scopes
            .iter()
            .map(|scope| {
                let mut m = BTreeMap::new();
                for (name, local) in scope {
                    if let Ty::Region(reg) = &local.ty {
                        m.insert(name.clone(), reg.clone());
                    } else {
                        m.insert(name.clone(), String::new());
                    }
                }
                m
            })
            .collect()
    }

    fn expand_effect_edges(
        &self,
        kind: ScanEffectKind,
        mut direct: BTreeSet<String>,
        edges: &[DestroyEdge],
    ) -> BTreeSet<String> {
        for (callee, remap) in edges {
            let set_opt = match (kind, callee) {
                (ScanEffectKind::Destroy, DestroyFnKey::Free(name)) => self.fn_destroys.get(name),
                (ScanEffectKind::Destroy, DestroyFnKey::Impl(target, method)) => {
                    self.impl_destroys.get(&(target.clone(), method.clone()))
                }
                (ScanEffectKind::Flip, DestroyFnKey::Free(name)) => self.fn_flips.get(name),
                (ScanEffectKind::Flip, DestroyFnKey::Impl(target, method)) => {
                    self.impl_flips.get(&(target.clone(), method.clone()))
                }
                (ScanEffectKind::Compact, DestroyFnKey::Free(name)) => self.fn_compacts.get(name),
                (ScanEffectKind::Compact, DestroyFnKey::Impl(target, method)) => {
                    self.impl_compacts.get(&(target.clone(), method.clone()))
                }
            };
            if let Some(set) = set_opt {
                for reg in set {
                    let mapped = remap.get(reg).cloned().unwrap_or_else(|| reg.clone());
                    direct.insert(mapped);
                }
            }
        }
        direct
    }

    fn stmts_destroyed_regions(&self, ctx: &FnCtx<'_>, stmts: &[StmtId]) -> BTreeSet<String> {
        let mut var_regions = Self::var_regions_from_ctx(ctx);
        let mut direct = BTreeSet::new();
        let mut edges = Vec::new();
        self.scan_stmts_effects(
            ScanEffectKind::Destroy,
            stmts,
            &mut var_regions,
            None,
            &mut direct,
            &mut edges,
        );
        self.expand_effect_edges(ScanEffectKind::Destroy, direct, &edges)
    }

    fn expr_destroyed_regions(&self, ctx: &FnCtx<'_>, expr: ExprId) -> BTreeSet<String> {
        let mut var_regions = Self::var_regions_from_ctx(ctx);
        let mut direct = BTreeSet::new();
        let mut edges = Vec::new();
        self.scan_expr_effects(
            ScanEffectKind::Destroy,
            expr,
            &mut var_regions,
            None,
            &mut direct,
            &mut edges,
        );
        self.expand_effect_edges(ScanEffectKind::Destroy, direct, &edges)
    }

    fn stmt_destroyed_regions(&self, ctx: &FnCtx<'_>, stmt: StmtId) -> BTreeSet<String> {
        let mut var_regions = Self::var_regions_from_ctx(ctx);
        let mut direct = BTreeSet::new();
        let mut edges = Vec::new();
        self.scan_stmt_effects(
            ScanEffectKind::Destroy,
            stmt,
            &mut var_regions,
            None,
            &mut direct,
            &mut edges,
        );
        self.expand_effect_edges(ScanEffectKind::Destroy, direct, &edges)
    }

    fn stmts_flipped_regions(&self, ctx: &FnCtx<'_>, stmts: &[StmtId]) -> BTreeSet<String> {
        let mut var_regions = Self::var_regions_from_ctx(ctx);
        let mut direct = BTreeSet::new();
        let mut edges = Vec::new();
        self.scan_stmts_effects(
            ScanEffectKind::Flip,
            stmts,
            &mut var_regions,
            None,
            &mut direct,
            &mut edges,
        );
        self.expand_effect_edges(ScanEffectKind::Flip, direct, &edges)
    }

    fn expr_flipped_regions(&self, ctx: &FnCtx<'_>, expr: ExprId) -> BTreeSet<String> {
        let mut var_regions = Self::var_regions_from_ctx(ctx);
        let mut direct = BTreeSet::new();
        let mut edges = Vec::new();
        self.scan_expr_effects(
            ScanEffectKind::Flip,
            expr,
            &mut var_regions,
            None,
            &mut direct,
            &mut edges,
        );
        self.expand_effect_edges(ScanEffectKind::Flip, direct, &edges)
    }

    fn stmt_flipped_regions(&self, ctx: &FnCtx<'_>, stmt: StmtId) -> BTreeSet<String> {
        let mut var_regions = Self::var_regions_from_ctx(ctx);
        let mut direct = BTreeSet::new();
        let mut edges = Vec::new();
        self.scan_stmt_effects(
            ScanEffectKind::Flip,
            stmt,
            &mut var_regions,
            None,
            &mut direct,
            &mut edges,
        );
        self.expand_effect_edges(ScanEffectKind::Flip, direct, &edges)
    }

    fn stmts_compacted_regions(&self, ctx: &FnCtx<'_>, stmts: &[StmtId]) -> BTreeSet<String> {
        let mut var_regions = Self::var_regions_from_ctx(ctx);
        let mut direct = BTreeSet::new();
        let mut edges = Vec::new();
        self.scan_stmts_effects(
            ScanEffectKind::Compact,
            stmts,
            &mut var_regions,
            Some(&ctx.var_lambda_compacts),
            &mut direct,
            &mut edges,
        );
        self.expand_effect_edges(ScanEffectKind::Compact, direct, &edges)
    }

    fn expr_compacted_regions(&self, ctx: &FnCtx<'_>, expr: ExprId) -> BTreeSet<String> {
        let mut var_regions = Self::var_regions_from_ctx(ctx);
        let mut direct = BTreeSet::new();
        let mut edges = Vec::new();
        self.scan_expr_effects(
            ScanEffectKind::Compact,
            expr,
            &mut var_regions,
            Some(&ctx.var_lambda_compacts),
            &mut direct,
            &mut edges,
        );
        self.expand_effect_edges(ScanEffectKind::Compact, direct, &edges)
    }

    fn stmt_compacted_regions(&self, ctx: &FnCtx<'_>, stmt: StmtId) -> BTreeSet<String> {
        let mut var_regions = Self::var_regions_from_ctx(ctx);
        let mut direct = BTreeSet::new();
        let mut edges = Vec::new();
        self.scan_stmt_effects(
            ScanEffectKind::Compact,
            stmt,
            &mut var_regions,
            Some(&ctx.var_lambda_compacts),
            &mut direct,
            &mut edges,
        );
        self.expand_effect_edges(ScanEffectKind::Compact, direct, &edges)
    }

    fn region_has_direct_fk_to(&self, dep_region: &str, target_region: &str) -> bool {
        self.regions.get(dep_region).is_some_and(|info| {
            info.column_type_refs.iter().any(|(_, col_ty)| {
                crate::fk_target_region_of_type(col_ty, &self.module.type_aliases).as_deref()
                    == Some(target_region)
            })
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_region_member(
        &mut self,
        member: &dekker_front::ast::RegionMember,
        columns: &mut BTreeMap<String, Ty>,
        column_type_refs: &mut Vec<(String, TypeRef)>,
        physical_columns: &mut Vec<(String, Ty)>,
        derived_columns: &mut BTreeSet<String>,
        ghost_columns: &mut BTreeSet<String>,
        span: Span,
    ) {
        match member {
            dekker_front::ast::RegionMember::Include { schema, span } => {
                if let Some(schema_decl) = self
                    .module
                    .columns
                    .iter()
                    .find(|s| s.name == *schema)
                    .cloned()
                {
                    let schema_cols = self.schemas.get(schema).cloned().unwrap_or_default();
                    for c in &schema_decl.columns {
                        let cty = schema_cols
                            .get(&c.name)
                            .cloned()
                            .unwrap_or_else(|| self.resolve_type(&c.ty));
                        let is_new = !columns.contains_key(&c.name);
                        columns.insert(c.name.clone(), cty.clone());
                        if c.is_ghost {
                            ghost_columns.insert(c.name.clone());
                        } else if c.derived_expr.is_some() {
                            column_type_refs.push((c.name.clone(), c.ty.clone()));
                            derived_columns.insert(c.name.clone());
                        } else {
                            column_type_refs.push((c.name.clone(), c.ty.clone()));
                            if is_new {
                                physical_columns.push((c.name.clone(), cty));
                            }
                        }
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
                let cty = self.resolve_type(&col.ty);
                let is_new = !columns.contains_key(&col.name);
                columns.insert(col.name.clone(), cty.clone());
                if col.is_ghost {
                    ghost_columns.insert(col.name.clone());
                } else if col.derived_expr.is_some() {
                    column_type_refs.push((col.name.clone(), col.ty.clone()));
                    derived_columns.insert(col.name.clone());
                } else {
                    column_type_refs.push((col.name.clone(), col.ty.clone()));
                    if is_new {
                        physical_columns.push((col.name.clone(), cty));
                    }
                }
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
            is_ghost: func.is_ghost,
            has_caps: !crate::extract_capabilities(&func.attrs).is_empty(),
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
            && matches!(
                name,
                "void"
                    | "bool"
                    | "u8"
                    | "byte"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "str"
                    | "Text"
                    | "Arena"
                    | "TextId"
            )
        {
            self.err(
                "DK-E312",
                format!(
                    "physical units are only supported on `f32` and `f64`, not `{}`",
                    ty.format_dekker()
                ),
                ty.span,
            );
        }
        match name {
            "void" => Ty::Void,
            "bool" => Ty::Bool,
            "u8" | "byte" => Ty::Int {
                signed: false,
                bits: 8,
            },
            "u16" => Ty::Int {
                signed: false,
                bits: 16,
            },
            "u32" => Ty::Int {
                signed: false,
                bits: 32,
            },
            "u64" => Ty::Int {
                signed: false,
                bits: 64,
            },
            "i8" => Ty::Int {
                signed: true,
                bits: 8,
            },
            "i16" => Ty::Int {
                signed: true,
                bits: 16,
            },
            "i32" => Ty::Int {
                signed: true,
                bits: 32,
            },
            "i64" => Ty::Int {
                signed: true,
                bits: 64,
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
            "Id" => {
                let raw_r = ty.unit.as_deref().unwrap_or("").trim();
                if raw_r.contains(',') {
                    self.err(
                        "DK-E317",
                        format!(
                            "protocol typestate requires `OwnedId<Region, Proto.State>`, not `{}`",
                            ty.format_dekker()
                        ),
                        ty.span,
                    );
                    return Ty::Unknown;
                }
                let resolved_r = self
                    .type_aliases
                    .get(raw_r)
                    .map_or_else(|| raw_r.to_string(), |a| a.base_ty.name.clone());
                Ty::Id { region: resolved_r }
            }
            "ProvenId" => {
                let raw_r = ty.unit.as_deref().unwrap_or("").trim();
                if raw_r.contains(',') {
                    self.err(
                        "DK-E317",
                        format!(
                            "protocol typestate requires `OwnedId<Region, Proto.State>`, not `{}`",
                            ty.format_dekker()
                        ),
                        ty.span,
                    );
                    return Ty::Unknown;
                }
                let resolved_r = self
                    .type_aliases
                    .get(raw_r)
                    .map_or_else(|| raw_r.to_string(), |a| a.base_ty.name.clone());
                Ty::ProvenId { region: resolved_r }
            }
            "OwnedId" => {
                if let Some((raw_r, proto, state)) = ty.split_owned_protocol() {
                    let resolved_r = self
                        .type_aliases
                        .get(raw_r)
                        .map_or_else(|| raw_r.to_string(), |a| a.base_ty.name.clone());
                    Ty::OwnedProto {
                        region: resolved_r,
                        proto: proto.to_string(),
                        state: state.to_string(),
                    }
                } else {
                    let raw_r = ty.unit.as_deref().unwrap_or("").trim();
                    if has_top_level_comma(raw_r) {
                        self.err(
                            "DK-E317",
                            format!(
                                "malformed protocol handle type `{}`; expected `OwnedId<Region, Proto.State>`",
                                ty.format_dekker()
                            ),
                            ty.span,
                        );
                        return Ty::Unknown;
                    }
                    let resolved_r = self
                        .type_aliases
                        .get(raw_r)
                        .map_or_else(|| raw_r.to_string(), |a| a.base_ty.name.clone());
                    Ty::OwnedId { region: resolved_r }
                }
            }
            "Span" | "ReadOnlySpan" => {
                let readonly = name == "ReadOnlySpan";
                if let Some((_, elem_raw)) = ty.split_span_elem() {
                    let elem_tr = parse_fn_type_piece(elem_raw, ty.span);
                    let elem = self.resolve_type(&elem_tr);
                    Ty::Span {
                        elem: Box::new(elem),
                        readonly,
                    }
                } else {
                    self.err(
                        "DK-E303",
                        format!(
                            "`{name}` requires a single element type argument (`{name}<T>`), found `{}`",
                            ty.format_dekker()
                        ),
                        ty.span,
                    );
                    Ty::Unknown
                }
            }
            "SliceRange" => {
                let raw_r = ty.unit.as_deref().unwrap_or("").trim();
                let resolved_r = self
                    .type_aliases
                    .get(raw_r)
                    .map_or_else(|| raw_r.to_string(), |a| a.base_ty.name.clone());
                Ty::SliceRange { region: resolved_r }
            }
            "Channel" => crate::par_reduce_chan::resolve_channel_type(self, ty),
            "ChunkPool" | "ChunkRange" | "SliceBuilder" => {
                if let Some((kind, raw_r)) = ty.split_chunk_or_slice_region() {
                    let resolved_r = self
                        .type_aliases
                        .get(raw_r)
                        .map_or_else(|| raw_r.to_string(), |a| a.base_ty.name.clone());
                    match kind {
                        "ChunkPool" => Ty::ChunkPool(resolved_r),
                        "ChunkRange" => Ty::ChunkRange(resolved_r),
                        _ => Ty::SliceBuilder(resolved_r),
                    }
                } else {
                    self.err(
                        "DK-E303",
                        format!(
                            "`{name}` requires a single region type argument (`{name}<R>`), found `{}`",
                            ty.format_dekker()
                        ),
                        ty.span,
                    );
                    Ty::Unknown
                }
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

    pub(crate) fn check_unknown_type(&mut self, ty: &TypeRef, type_params: &BTreeSet<String>) {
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
            || name == "Channel"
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
        if name == "Channel" {
            crate::par_reduce_chan::check_channel_type_ref(self, ty, type_params);
        }
        if matches!(name, "Span" | "ReadOnlySpan") {
            if let Some((_, elem_raw)) = ty.split_span_elem() {
                let elem_tr = parse_fn_type_piece(elem_raw, ty.span);
                self.check_unknown_type(&elem_tr, type_params);
            }
        }
        if matches!(name, "ChunkPool" | "ChunkRange" | "SliceBuilder") {
            if let Some((_, raw_r)) = ty.split_chunk_or_slice_region() {
                let resolved = self
                    .type_aliases
                    .get(raw_r)
                    .map_or(raw_r, |a| a.base_ty.name.as_str());
                if !self.regions.contains_key(resolved) && !type_params.contains(resolved) {
                    self.err_fix(
                        "DK-E301",
                        format!("unknown region `{raw_r}` in `{name}<{raw_r}>`"),
                        ty.span,
                        "declare the region, or pass a schema parameter that `has` the columns",
                        format!("region {raw_r}[1] {{ }}"),
                    );
                }
            } else {
                self.err(
                    "DK-E303",
                    format!(
                        "`{name}` requires a single region type argument (`{name}<R>`), found `{}`",
                        ty.format_dekker()
                    ),
                    ty.span,
                );
            }
        }
        if matches!(name, "Id" | "ProvenId" | "OwnedId" | "SliceRange") {
            if name == "OwnedId" {
                if let Some((raw_r, _proto, _state)) = ty.split_owned_protocol() {
                    let resolved = self
                        .type_aliases
                        .get(raw_r)
                        .map_or(raw_r, |a| a.base_ty.name.as_str());
                    if !self.regions.contains_key(resolved) && !type_params.contains(resolved) {
                        self.err_fix(
                            "DK-E301",
                            format!("unknown region `{raw_r}` in `{}`", ty.format_dekker()),
                            ty.span,
                            "declare the region, or pass a schema parameter that `has` the columns",
                            format!("region {raw_r}[1] {{ }}"),
                        );
                    }
                } else if let Some(region) = &ty.unit {
                    if has_top_level_comma(region) {
                        self.err(
                            "DK-E317",
                            format!(
                                "malformed protocol handle type `{}`; expected `OwnedId<Region, Proto.State>`",
                                ty.format_dekker()
                            ),
                            ty.span,
                        );
                    } else {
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
            } else if let Some(region) = &ty.unit {
                if matches!(name, "Id" | "ProvenId") && region.contains(',') {
                    self.err(
                        "DK-E317",
                        format!(
                            "protocol typestate requires `OwnedId<Region, Proto.State>`, not `{}`",
                            ty.format_dekker()
                        ),
                        ty.span,
                    );
                } else {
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
        }
        if let Some(err) = &ty.error_ty {
            self.check_unknown_type(err, type_params);
        }
    }

    fn check_interfaces(&mut self) {
        let interfaces = self.module.interfaces.clone();
        for iface in &interfaces {
            for m in &iface.methods {
                if m.contracts.is_empty() {
                    continue;
                }
                let ret_ty = self.resolve_type(&m.ret_ty);
                let mut ctx = FnCtx::new(ret_ty, false, BTreeMap::new());
                ctx.enclosing_caps = crate::extract_capabilities(&m.attrs);
                ctx.scopes[0].insert(
                    "self".into(),
                    Local {
                        ty: Ty::Unknown,
                        mode: ParamMode::Default,
                        mutable_region: true,
                        is_constant: false,
                        const_value: None,
                        is_ghost: false,
                    },
                );
                for p in &m.params {
                    self.bind_param(&mut ctx, p, false);
                }
                let subject = format!("{}.{}", iface.name, m.name);
                self.check_contract_clauses(&mut ctx, &m.contracts, &subject, false);
            }
        }
    }

    fn check_contract_clauses(
        &mut self,
        ctx: &mut FnCtx<'_>,
        clauses: &[ContractClause],
        subject: &str,
        is_loop: bool,
    ) {
        let saved_flow = FlowSnapshot::capture(ctx);
        for clause in clauses {
            self.check_contract_clause(ctx, clause, subject, is_loop);
        }
        saved_flow.restore(ctx);
    }

    fn check_contract_clause(
        &mut self,
        ctx: &mut FnCtx<'_>,
        clause: &ContractClause,
        subject: &str,
        is_loop: bool,
    ) {
        if is_loop && matches!(clause.kind, ContractKind::Requires | ContractKind::Ensures) {
            self.err(
                "DK-E326",
                format!(
                    "`{}` contract is not allowed on a loop ({subject}); use `invariant(...)` or `decreases(...)`",
                    clause.kind.as_str()
                ),
                clause.span,
            );
            return;
        }
        if !is_loop && clause.kind == ContractKind::Invariant {
            self.err(
                "DK-E326",
                format!(
                    "`invariant` contract is only allowed on loops, not on `{subject}`; use `requires(...)` or `ensures(...)`"
                ),
                clause.span,
            );
            return;
        }
        let Some(expr_id) = clause.expr else {
            return;
        };
        let prev_mode = ctx.contract_mode;
        let prev_old = ctx.in_old;
        ctx.in_old = false;
        ctx.contract_mode = match clause.kind {
            ContractKind::Requires => ContractMode::Requires,
            ContractKind::Ensures => ContractMode::Ensures,
            ContractKind::Invariant => ContractMode::Invariant,
            ContractKind::Decreases => ContractMode::Decreases,
        };
        match clause.kind {
            ContractKind::Requires | ContractKind::Ensures | ContractKind::Invariant => {
                let ty = self.check_expr_expected(ctx, expr_id, Some(&Ty::Bool));
                if !matches!(ty, Ty::Bool | Ty::Unknown) {
                    self.err(
                        "DK-E326",
                        format!(
                            "`{}` contract on `{subject}` must have type `bool`, found `{}`",
                            clause.kind.as_str(),
                            ty.display()
                        ),
                        self.module.arena.expr_span(expr_id),
                    );
                }
            }
            ContractKind::Decreases => {
                for &eid in std::iter::once(&expr_id).chain(clause.extra_exprs.iter()) {
                    let ty = self.check_expr(ctx, eid);
                    if !matches!(ty, Ty::Int { .. } | Ty::IntLit | Ty::Unknown) {
                        self.err(
                            "DK-E326",
                            format!(
                                "`decreases` measure on `{subject}` must have an integer type, found `{}`",
                                ty.display()
                            ),
                            self.module.arena.expr_span(eid),
                        );
                    }
                }
            }
        }
        ctx.contract_mode = prev_mode;
        ctx.in_old = prev_old;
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
        let lats = self.module.lattices.clone();
        for lat in &lats {
            for p in &lat.params {
                let mut params = BTreeSet::new();
                for tp in &lat.type_params {
                    params.insert(tp.clone());
                }
                self.check_unknown_type(&p.ty, &params);
            }
            let mut params = BTreeSet::new();
            for tp in &lat.type_params {
                params.insert(tp.clone());
            }
            self.check_unknown_type(&lat.ret_ty, &params);
            self.check_fn(lat, None);
        }
    }

    fn check_pipelines(&mut self) {
        let pipes = self.module.pipelines.clone();
        for pipe in &pipes {
            let mut ctx = FnCtx::new(Ty::Void, false, BTreeMap::new());
            ctx.enclosing_caps = crate::extract_capabilities(&pipe.attrs);
            for p in &pipe.params {
                self.bind_param(&mut ctx, p, false);
            }
            self.check_stmts(&mut ctx, &pipe.steps);
        }
    }

    fn check_migrations(&mut self) {
        let migrations = self.module.migrations.clone();
        for mig in &migrations {
            let from_cols = self
                .regions
                .get(&mig.from_region)
                .map(|r| r.physical_columns.clone())
                .unwrap_or_default();
            let from_all_cols = self
                .regions
                .get(&mig.from_region)
                .map(|r| r.columns.clone())
                .unwrap_or_default();
            let to_cols = self
                .regions
                .get(&mig.to_region)
                .map(|r| r.columns.clone())
                .unwrap_or_default();
            for clause in &mig.clauses {
                match clause {
                    dekker_front::ast::MigrateClause::Add { col, expr, span } => {
                        let mut ctx = FnCtx::new(Ty::Void, false, BTreeMap::new());
                        for (cname, cty) in &from_cols {
                            ctx.scopes[0].insert(
                                cname.clone(),
                                Local {
                                    ty: cty.clone(),
                                    mode: ParamMode::In,
                                    mutable_region: false,
                                    is_constant: true,
                                    const_value: None,
                                    is_ghost: false,
                                },
                            );
                        }
                        let expected = to_cols.get(col);
                        let found = self.check_expr_expected(&mut ctx, *expr, expected);
                        if let Some(exp) = expected {
                            if !self.compatible_expr_in_ctx(&ctx, exp, &found, *expr) {
                                self.err_fix(
                                    "DK-E323",
                                    format!(
                                        "`add {col}` expression in `migrate region {} -> {}` has type `{}`, expected `{}`",
                                        mig.from_region,
                                        mig.to_region,
                                        found.display(),
                                        exp.display()
                                    ),
                                    *span,
                                    format!(
                                        "make the `add {col}` expression produce `{}`",
                                        exp.display()
                                    ),
                                    format!("add {col} = {};", default_literal(exp)),
                                );
                            }
                        }
                    }
                    dekker_front::ast::MigrateClause::Transform {
                        from,
                        to,
                        expr,
                        span,
                    } => {
                        let mut ctx = FnCtx::new(Ty::Void, false, BTreeMap::new());
                        for (cname, cty) in &from_cols {
                            ctx.scopes[0].insert(
                                cname.clone(),
                                Local {
                                    ty: cty.clone(),
                                    mode: ParamMode::In,
                                    mutable_region: false,
                                    is_constant: true,
                                    const_value: None,
                                    is_ghost: false,
                                },
                            );
                        }
                        let expected = to_cols.get(to);
                        let found = self.check_expr_expected(&mut ctx, *expr, expected);
                        if let Some(exp) = expected {
                            if !self.compatible_expr_in_ctx(&ctx, exp, &found, *expr) {
                                self.err_fix(
                                    "DK-E323",
                                    format!(
                                        "`transform {from} -> {to}` expression in `migrate region {} -> {}` has type `{}`, expected `{}`",
                                        mig.from_region,
                                        mig.to_region,
                                        found.display(),
                                        exp.display()
                                    ),
                                    *span,
                                    format!(
                                        "make the `transform {from} -> {to}` expression produce `{}`",
                                        exp.display()
                                    ),
                                    format!(
                                        "transform {from} -> {to} = {};",
                                        default_literal(exp)
                                    ),
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }
            if !mig.contracts.is_empty() {
                let subject = format!("migrate {} -> {}", mig.from_region, mig.to_region);
                let from_ty = if self.regions.contains_key(&mig.from_region) {
                    Ty::Region(mig.from_region.clone())
                } else {
                    Ty::Unknown
                };
                let to_ty = if self.regions.contains_key(&mig.to_region) {
                    Ty::Region(mig.to_region.clone())
                } else {
                    Ty::Unknown
                };
                for contract in &mig.contracts {
                    let mut ctx = FnCtx::new(Ty::Void, false, BTreeMap::new());
                    match contract.kind {
                        ContractKind::Requires => {
                            for (cname, cty) in &from_all_cols {
                                ctx.scopes[0].insert(
                                    cname.clone(),
                                    Local {
                                        ty: cty.clone(),
                                        mode: ParamMode::In,
                                        mutable_region: false,
                                        is_constant: true,
                                        const_value: None,
                                        is_ghost: false,
                                    },
                                );
                            }
                        }
                        ContractKind::Ensures => {
                            for (alias, rty) in [
                                ("Old".to_string(), from_ty.clone()),
                                (mig.from_region.clone(), from_ty.clone()),
                                ("New".to_string(), to_ty.clone()),
                                (mig.to_region.clone(), to_ty.clone()),
                            ] {
                                ctx.scopes[0].insert(
                                    alias,
                                    Local {
                                        ty: rty,
                                        mode: ParamMode::In,
                                        mutable_region: false,
                                        is_constant: true,
                                        const_value: None,
                                        is_ghost: false,
                                    },
                                );
                            }
                        }
                        ContractKind::Invariant | ContractKind::Decreases => {
                            for (cname, cty) in &from_all_cols {
                                ctx.scopes[0].insert(
                                    cname.clone(),
                                    Local {
                                        ty: cty.clone(),
                                        mode: ParamMode::In,
                                        mutable_region: false,
                                        is_constant: true,
                                        const_value: None,
                                        is_ghost: false,
                                    },
                                );
                            }
                        }
                    }
                    self.check_contract_clause(&mut ctx, contract, &subject, false);
                }
            }
        }
    }

    fn check_fn(&mut self, func: &FnDecl, implement_self: Option<String>) {
        if func.is_ghost {
            if !crate::extract_capabilities(&func.attrs).is_empty() {
                self.err(
                    "DK-E326",
                    format!(
                        "`ghost` function `{}` cannot declare `[Capability(...)]`",
                        func.name
                    ),
                    func.span,
                );
            }
            for attr in &func.attrs {
                if matches!(attr.name.as_str(), "Transition" | "Diff") {
                    self.err(
                        "DK-E326",
                        format!(
                            "`ghost` function `{}` cannot carry `[{}]`",
                            func.name, attr.name
                        ),
                        attr.span,
                    );
                }
            }
        }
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
        let mut ctx = FnCtx::new(
            ret_ty,
            func.attrs.iter().any(|a| a.name == "Transition"),
            func.where_preds
                .iter()
                .filter(|p| p.is_has)
                .map(|p| (p.param.clone(), p.target.clone()))
                .collect(),
        );
        ctx.enclosing_caps = crate::extract_capabilities(&func.attrs);
        ctx.in_ghost = func.is_ghost;
        ctx.in_ghost_fn = func.is_ghost;
        if let Some(target) = implement_self {
            let self_ty = if self.structs.contains_key(&target) {
                Ty::Struct(target)
            } else if self.enums.contains(&target) {
                Ty::Enum(target)
            } else {
                Ty::Region(target)
            };
            let self_frame_regs = self.frame_handle_regions_of_ty(&self_ty);
            if !self_frame_regs.is_empty() {
                ctx.frame_handles[0].insert("self".into(), self_frame_regs);
            }
            let self_compact_regs = self.compact_handle_regions_of_ty(&self_ty);
            if !self_compact_regs.is_empty() {
                ctx.compact_handles[0].insert("self".into(), self_compact_regs);
            }
            if let Ty::Region(ref rname) = self_ty {
                if self.regions.get(rname).is_some_and(|info| info.is_phased) {
                    ctx.phase_states[0].insert("self".into(), PhaseState::Active);
                }
            }
            ctx.scopes[0].insert(
                "self".into(),
                Local {
                    ty: self_ty,
                    mode: ParamMode::Default,
                    mutable_region: true,
                    is_constant: false,
                    const_value: None,
                    is_ghost: false,
                },
            );
        }
        for p in &func.params {
            self.bind_param(&mut ctx, p, func.is_ghost);
        }
        if !func.contracts.is_empty() {
            self.check_contract_clauses(&mut ctx, &func.contracts, &func.name, false);
        }
        if let FnBody::Block(stmts) = &func.body {
            self.check_stmts(&mut ctx, stmts);
            let returns_all = block_returns(stmts, self.module, &self.comptime_branches);
            if !returns_all {
                self.check_out_ref_params_on_exit(&ctx, func.span);
            }
            if !matches!(ctx.ret, Ty::Void) && !returns_all {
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

    fn bind_param(
        &mut self,
        ctx: &mut FnCtx<'_>,
        p: &dekker_front::ast::ParamDecl,
        in_ghost_fn: bool,
    ) {
        let ty = self.resolve_type(&p.ty);
        let mutable_region = !matches!(p.mode, ParamMode::In);
        let is_ghost = in_ghost_fn && !matches!(ty, Ty::Region(_));
        if let Some(region) = proven_id_region_of_ty(&ty).or_else(|| owned_id_region_of_ty(&ty)) {
            ctx.proven_handles[0].insert(p.name.clone(), region.to_string());
        }
        if matches!(p.mode, ParamMode::Out | ParamMode::Ref) {
            ctx.out_ref_params.push(p.name.clone());
        }
        if !matches!(p.mode, ParamMode::Out) {
            let fregs = self.frame_handle_regions_of_ty(&ty);
            if !fregs.is_empty() {
                ctx.frame_handles[0].insert(p.name.clone(), fregs);
            }
            let cregs = self.compact_handle_regions_of_ty(&ty);
            if !cregs.is_empty() {
                ctx.compact_handles[0].insert(p.name.clone(), cregs);
            }
        }
        if let Ty::Region(ref rname) = ty {
            if self.regions.get(rname).is_some_and(|info| info.is_phased) {
                ctx.phase_states[0].insert(p.name.clone(), PhaseState::Active);
            }
        }
        ctx.scopes[0].insert(
            p.name.clone(),
            Local {
                ty,
                mode: p.mode,
                mutable_region,
                is_constant: false,
                const_value: None,
                is_ghost,
            },
        );
    }

    fn check_stmts(&mut self, ctx: &mut FnCtx<'_>, stmts: &[StmtId]) {
        ctx.push_scope();
        for &sid in stmts {
            self.check_stmt(ctx, sid);
        }
        ctx.pop_scope();
    }

    fn check_stmt(&mut self, ctx: &mut FnCtx<'_>, sid: StmtId) {
        let is_ghost_stmt = self.module.arena.ghost_stmts.contains(&sid);
        let prev_ghost = ctx.in_ghost;
        if is_ghost_stmt {
            ctx.in_ghost = true;
        }
        self.check_stmt_inner(ctx, sid);
        ctx.in_ghost = prev_ghost;
    }

    fn check_stmt_inner(&mut self, ctx: &mut FnCtx<'_>, sid: StmtId) {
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
                    if !self.compatible_expr_in_ctx(ctx, decl, &init_ty, init) {
                        let code = self.mismatch_code_expr(ctx, decl, &init_ty, init);
                        let repair = if code == "DK-E318" {
                            type_repair("DK-E318", "")
                        } else {
                            format!("{} {vname} = {};", decl.display(), default_literal(decl))
                        };
                        self.err_fix(
                            code,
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
                            repair,
                        );
                    }
                }
                let init_was_unknown = matches!(init_ty, Ty::Unknown);
                let init_was_stale = self.expr_uses_stale_frame_handle(ctx, init);
                let init_was_compact_stale = self.expr_uses_stale_compact_handle(ctx, init);
                let init_any_stale = init_was_stale || init_was_compact_stale;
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
                if let Ty::Region(ref rname) = bind_ty {
                    if self.is_frame_region(rname) && is_region_init_expr(self.module, init) {
                        if let Some(top_locals) = ctx.local_frame_regions.last_mut() {
                            top_locals.insert(rname.clone());
                        }
                    }
                }
                let frame_handle_regs = self.expr_carried_frame_regions(ctx, init, &bind_ty);
                let compact_handle_regs = self.expr_carried_compact_regions(ctx, init, &bind_ty);
                let mut unwrapped_init_for_lambda = init;
                while let Expr::Grouped(inner) = self.module.arena.expr(unwrapped_init_for_lambda) {
                    unwrapped_init_for_lambda = *inner;
                }
                let init_lambda_compacts = ctx
                    .expr_lambda_compacts
                    .get(&unwrapped_init_for_lambda)
                    .cloned()
                    .or_else(|| {
                        if let Expr::Ident(isym) = self.module.arena.expr(unwrapped_init_for_lambda)
                        {
                            let iname = self.module.arena.text.resolve(*isym);
                            let regs = ctx.lambda_compacts_of(iname);
                            (!regs.is_empty()).then_some(regs)
                        } else {
                            None
                        }
                    });
                let proven_region = match &bind_ty {
                    Ty::ProvenId { region } if !region.is_empty() => {
                        if !init_any_stale
                            && (self.expr_is_proven_for_region(ctx, init, region)
                                || init_was_unknown)
                        {
                            Some(region.clone())
                        } else {
                            None
                        }
                    }
                    Ty::Id { region } | Ty::OwnedId { region } | Ty::OwnedProto { region, .. }
                        if !region.is_empty() =>
                    {
                        if !init_any_stale && self.expr_is_proven_for_region(ctx, init, region) {
                            Some(region.clone())
                        } else {
                            None
                        }
                    }
                    Ty::Optional(inner) => match inner.as_ref() {
                        Ty::ProvenId { region } if !region.is_empty() => {
                            if !init_any_stale
                                && (self.expr_opt_payload_is_proven_for_region(ctx, init, region)
                                    || init_was_unknown)
                            {
                                Some(region.clone())
                            } else {
                                None
                            }
                        }
                        Ty::Id { region }
                        | Ty::OwnedId { region }
                        | Ty::OwnedProto { region, .. }
                            if !region.is_empty() =>
                        {
                            if !init_any_stale
                                && self.expr_opt_payload_is_proven_for_region(ctx, init, region)
                            {
                                Some(region.clone())
                            } else {
                                None
                            }
                        }
                        _ => None,
                    },
                    _ => None,
                };
                let bind_region_name = match &bind_ty {
                    Ty::Region(rname) => Some(rname.clone()),
                    _ => None,
                };
                let spawn_source_var = extract_region_method_receiver_var(self.module, init);
                ctx.scopes.last_mut().unwrap().insert(
                    vname.clone(),
                    Local {
                        ty: bind_ty,
                        mode: ParamMode::Default,
                        mutable_region: true,
                        is_constant: false,
                        const_value: None,
                        is_ghost: ctx.in_ghost,
                    },
                );
                ctx.reset_current_scope_handle_state(&vname);
                if let Some(rname) = bind_region_name {
                    if self.regions.get(&rname).is_some_and(|info| info.is_phased) {
                        let inherited_phase = extract_ident_var_name(self.module, init)
                            .and_then(|src_var| ctx.phase_state_of(&src_var))
                            .unwrap_or(PhaseState::Active);
                        ctx.set_phase_state_in_current_scope(vname.clone(), inherited_phase);
                    }
                }
                if let Some(src_var) = spawn_source_var {
                    ctx.set_cursor_source_var(vname.clone(), src_var);
                }
                if let Some(reg) = proven_region {
                    ctx.mark_proven_in_current_scope(vname.clone(), reg);
                }
                if !frame_handle_regs.is_empty() {
                    if init_was_stale {
                        ctx.mark_frame_handles_stale_in_current_scope(
                            vname.clone(),
                            frame_handle_regs,
                        );
                    } else {
                        ctx.mark_frame_handles_in_current_scope(vname.clone(), frame_handle_regs);
                    }
                }
                if !compact_handle_regs.is_empty() {
                    if init_was_compact_stale {
                        ctx.mark_compact_handles_stale_in_current_scope(
                            vname.clone(),
                            compact_handle_regs,
                        );
                    } else {
                        ctx.mark_compact_handles_in_current_scope(
                            vname.clone(),
                            compact_handle_regs,
                        );
                    }
                }
                if let Some(lcompacts) = init_lambda_compacts {
                    if let Some(top) = ctx.var_lambda_compacts.last_mut() {
                        top.insert(vname, lcompacts);
                    }
                }
            }
            Stmt::Assign { target, op, value } => {
                let lvalue_index = extract_region_index_in_lvalue(self.module, target);
                let plain_ident_target = if matches!(op, AssignOp::Assign) {
                    let mut unwrapped_target = target;
                    while let Expr::Grouped(inner) = self.module.arena.expr(unwrapped_target) {
                        unwrapped_target = *inner;
                    }
                    if let Expr::Ident(sym) = self.module.arena.expr(unwrapped_target) {
                        Some((
                            unwrapped_target,
                            self.module.arena.text.resolve(*sym).to_string(),
                        ))
                    } else {
                        None
                    }
                } else {
                    None
                };
                let prev_suppress = ctx.suppress_stale_ident;
                if let Some((ident_eid, _)) = &plain_ident_target {
                    ctx.suppress_stale_ident = Some(*ident_eid);
                }
                let lty = self.check_expr(ctx, target);
                ctx.suppress_stale_ident = prev_suppress;
                let lvalue_region_proven = lvalue_index.and_then(|(base, bit, idx_span)| {
                    let var_regions = Self::var_regions_from_ctx(ctx);
                    let region = self.resolve_expr_region(base, &var_regions)?;
                    let proven_before = self.expr_is_proven_for_region(ctx, bit, &region);
                    Some((base, bit, idx_span, region, proven_before))
                });
                let rty = if matches!(op, AssignOp::Assign) {
                    self.check_expr_expected(ctx, value, Some(&lty))
                } else {
                    self.check_expr(ctx, value)
                };
                if let Some((base, bit, idx_span, region, true)) = lvalue_region_proven {
                    let value_flips = self.expr_flipped_regions(ctx, value);
                    let value_compacts = self.expr_compacted_regions(ctx, value);
                    let value_destroys = self.expr_destroyed_regions(ctx, value);
                    let region_monotonic = self
                        .regions
                        .get(&region)
                        .is_some_and(|info| info.is_monotonic);
                    if self.is_frame_region(&region)
                        && (value_flips.contains(&region)
                            || self.expr_uses_stale_frame_handle(ctx, bit))
                    {
                        let hlabel = expr_label(self.module, bit);
                        let rlabel = expr_label(self.module, base);
                        self.err_fix(
                            "DK-E319",
                            format!(
                                "assignment value flips `[Frame]` region `{region}` and invalidates handle `{hlabel}` before write to `{rlabel}[{hlabel}]`"
                            ),
                            idx_span,
                            format!(
                                "finish writing to `{rlabel}[{hlabel}]` before calling `FlipFrame()` on `{region}`"
                            ),
                            format!(
                                "evaluate the value before flipping `{region}`, or spawn a fresh handle after `FlipFrame()`"
                            ),
                        );
                    } else if self.is_compactable_region(&region)
                        && (value_compacts.contains(&region)
                            || self.expr_uses_stale_compact_handle(ctx, bit))
                    {
                        let hlabel = expr_label(self.module, bit);
                        let rlabel = expr_label(self.module, base);
                        self.err_fix(
                            "DK-E503",
                            format!(
                                "assignment value compacts region `{region}` and invalidates handle `{hlabel}` before write to `{rlabel}[{hlabel}]`"
                            ),
                            idx_span,
                            format!(
                                "finish writing to `{rlabel}[{hlabel}]` before calling `Compact()` on `{region}`"
                            ),
                            format!(
                                "evaluate the value before compacting `{region}`, or spawn a fresh handle after `Compact()`"
                            ),
                        );
                    } else if (!region_monotonic && value_destroys.contains(&region))
                        || !self.expr_is_proven_for_region(ctx, bit, &region)
                    {
                        let hlabel = expr_label(self.module, bit);
                        let rlabel = expr_label(self.module, base);
                        self.err_fix(
                            "DK-E318",
                            format!(
                                "assignment value invalidates handle `{hlabel}` before write to `{rlabel}[{hlabel}]` on region `{region}`"
                            ),
                            idx_span,
                            "validate with `TryGet(id, out var e)` or `with (var e = r.Get(id))` in an `S-`-free scope, or mark the region `[Monotonic]`",
                            format!(
                                "evaluate the value before indexing `{rlabel}[{hlabel}]`, then revalidate `{hlabel}`"
                            ),
                        );
                    }
                }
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
                if matches!(op, AssignOp::Assign)
                    && !self.compatible_expr_in_ctx(ctx, &lty, &rty, value)
                {
                    let code = self.mismatch_code_expr(ctx, &lty, &rty, value);
                    let repair = if code == "DK-E318" {
                        type_repair("DK-E318", "")
                    } else {
                        format!("{target_name} = {};", default_literal(&lty))
                    };
                    self.err_fix(
                        code,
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
                        repair,
                    );
                }
                if let Some((_, tname)) = plain_ident_target {
                    let value_stale = self.expr_uses_stale_frame_handle(ctx, value);
                    let value_compact_stale = self.expr_uses_stale_compact_handle(ctx, value);
                    let value_any_stale = value_stale || value_compact_stale;
                    let new_proven = match &lty {
                        Ty::Id { region }
                        | Ty::ProvenId { region }
                        | Ty::OwnedId { region }
                        | Ty::OwnedProto { region, .. }
                            if !region.is_empty()
                                && !value_any_stale
                                && self.expr_is_proven_for_region(ctx, value, region) =>
                        {
                            Some(region.clone())
                        }
                        Ty::Optional(inner) => match inner.as_ref() {
                            Ty::Id { region }
                            | Ty::ProvenId { region }
                            | Ty::OwnedId { region }
                            | Ty::OwnedProto { region, .. }
                                if !region.is_empty()
                                    && !value_any_stale
                                    && self.expr_opt_payload_is_proven_for_region(
                                        ctx, value, region,
                                    ) =>
                            {
                                Some(region.clone())
                            }
                            _ => None,
                        },
                        _ => None,
                    };
                    ctx.clear_proven_handle(&tname);
                    if let Some(reg) = new_proven {
                        ctx.mark_proven_at_decl_scope(&tname, reg);
                    }
                    let assigned_regs = self.expr_carried_frame_regions(ctx, value, &lty);
                    let assigned_compact_regs = self.expr_carried_compact_regions(ctx, value, &lty);
                    let target_is_out_ref = self
                        .lookup(ctx, &tname)
                        .is_some_and(|l| matches!(l.mode, ParamMode::Out | ParamMode::Ref));
                    if target_is_out_ref {
                        ctx.reported_out_ref_escape.remove(&tname);
                        if value_stale {
                            ctx.reported_out_ref_escape.insert(tname.clone());
                        } else {
                            for reg in &assigned_regs {
                                if ctx.is_local_frame_region(reg) {
                                    self.err_fix(
                                        "DK-E319",
                                        format!(
                                            "cannot assign `[Frame]` handle for local region `{reg}` to `out`/`ref` parameter `{tname}` (region is destroyed on function exit)"
                                        ),
                                        value_span,
                                        format!(
                                            "pass `{reg}` as a caller-owned parameter or write copied data to `{tname}` instead"
                                        ),
                                        "write copied data instead of a handle to a local `[Frame]` region",
                                    );
                                    ctx.reported_out_ref_escape.insert(tname.clone());
                                } else if ctx.has_deferred_flip(reg) {
                                    self.err_fix(
                                        "DK-E319",
                                        format!(
                                            "cannot assign `[Frame]` handle for `{reg}` to `out`/`ref` parameter `{tname}` while an active `defer` block calls `FlipFrame()` on `{reg}`"
                                        ),
                                        value_span,
                                        format!(
                                            "remove the deferred `FlipFrame()` on `{reg}` before escaping a handle via `{tname}`, or write copied data instead"
                                        ),
                                        "remove `defer { r.FlipFrame(); }` or write copied data instead of a `[Frame]` handle",
                                    );
                                    ctx.reported_out_ref_escape.insert(tname.clone());
                                }
                            }
                        }
                        ctx.reported_out_ref_compact_escape.remove(&tname);
                        if value_compact_stale {
                            ctx.reported_out_ref_compact_escape.insert(tname.clone());
                        } else {
                            for reg in &assigned_compact_regs {
                                if ctx.has_deferred_compact(reg) {
                                    self.err_fix(
                                        "DK-E503",
                                        format!(
                                            "cannot assign handle to `{reg}` to `out`/`ref` parameter `{tname}` while an active `defer` block calls `Compact()` on `{reg}`"
                                        ),
                                        value_span,
                                        format!(
                                            "remove the deferred `Compact()` on `{reg}` before escaping a handle via `{tname}`, or write copied data instead"
                                        ),
                                        "remove `defer { r.Compact(...); }` or write copied data instead of a handle",
                                    );
                                    ctx.reported_out_ref_compact_escape.insert(tname.clone());
                                }
                            }
                        }
                    }
                    if !self.frame_handle_regions_of_ty(&lty).is_empty()
                        || !assigned_regs.is_empty()
                    {
                        if value_stale {
                            let stale_regs = if assigned_regs.is_empty() {
                                self.frame_handle_regions_of_ty(&lty)
                            } else {
                                assigned_regs
                            };
                            ctx.mark_frame_handles_stale_at_decl_scope(&tname, stale_regs);
                        } else if assigned_regs.is_empty() {
                            ctx.clear_frame_handle_at_decl_scope(&tname);
                        } else {
                            ctx.mark_frame_handles_fresh_at_decl_scope(&tname, assigned_regs);
                        }
                    }
                    if !self.compact_handle_regions_of_ty(&lty).is_empty()
                        || !assigned_compact_regs.is_empty()
                    {
                        if value_compact_stale {
                            let stale_regs = if assigned_compact_regs.is_empty() {
                                self.compact_handle_regions_of_ty(&lty)
                            } else {
                                assigned_compact_regs
                            };
                            ctx.mark_compact_handles_stale_at_decl_scope(&tname, stale_regs);
                        } else if assigned_compact_regs.is_empty() {
                            ctx.clear_compact_handle_at_decl_scope(&tname);
                        } else {
                            ctx.mark_compact_handles_fresh_at_decl_scope(
                                &tname,
                                assigned_compact_regs,
                            );
                        }
                    }
                    let assigned_lambda_compacts = self.arg_lambda_compacts(ctx, value);
                    if !assigned_lambda_compacts.is_empty() {
                        ctx.set_lambda_compacts_at_decl_scope(&tname, assigned_lambda_compacts);
                    }
                    if let Ty::Region(ref rname) = lty {
                        if self.regions.get(rname).is_some_and(|info| info.is_phased) {
                            let inherited_phase = extract_ident_var_name(self.module, value)
                                .and_then(|src_var| ctx.phase_state_of(&src_var))
                                .unwrap_or(PhaseState::Active);
                            ctx.set_phase_state_at_decl_scope(&tname, inherited_phase);
                        }
                    }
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
                    } else if !self.compatible_operands_in_ctx(ctx, &lty, &rty, target, value) {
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
                    expr_contains_wire_try_decode(self.module, &self.wire_structs, cond)
                        || expr_contains_out_var_call(self.module, cond);
                let neg_wire_decode =
                    extract_negated_wire_try_decode(self.module, &self.wire_structs, cond);
                if let Some((wire_ty, out_var)) = neg_wire_decode {
                    ctx.push_scope();
                    let cty = self.check_expr(ctx, cond);
                    ctx.pop_scope();
                    if !matches!(cty, Ty::Bool | Ty::Unknown) {
                        self.err_fix(
                            "DK-E303",
                            format!("`if` condition must be `bool`, found `{}`", cty.display()),
                            self.module.arena.expr_span(cond),
                            "compare the value so the condition has type `bool`",
                            "if (value != 0) { ... }",
                        );
                    }
                    let before_if = FlowSnapshot::capture(ctx);
                    ctx.push_scope();
                    for &sid in &then_body {
                        self.check_stmt(ctx, sid);
                    }
                    ctx.pop_scope();
                    let after_then = FlowSnapshot::capture(ctx);
                    let then_exits =
                        block_returns(&then_body, self.module, &self.comptime_branches);
                    let wire_local = Local {
                        ty: Ty::Struct(wire_ty),
                        mode: ParamMode::Default,
                        mutable_region: true,
                        is_constant: false,
                        const_value: None,
                        is_ghost: ctx.in_ghost,
                    };
                    if then_exits {
                        ctx.scopes
                            .last_mut()
                            .unwrap()
                            .insert(out_var.clone(), wire_local.clone());
                    }
                    before_if.restore(ctx);
                    ctx.push_scope();
                    ctx.scopes.last_mut().unwrap().insert(out_var, wire_local);
                    for &sid in &else_body {
                        self.check_stmt(ctx, sid);
                    }
                    ctx.pop_scope();
                    let after_else = FlowSnapshot::capture(ctx);
                    let else_exits = !else_body.is_empty()
                        && block_returns(&else_body, self.module, &self.comptime_branches);
                    Self::join_if_states(
                        ctx,
                        &before_if,
                        &after_then,
                        &after_else,
                        then_exits,
                        else_exits,
                        &[],
                        &[],
                    );
                } else if has_wire_decode {
                    let try_get_then = extract_try_get_handles(self.module, cond, true);
                    let try_get_else = extract_try_get_handles(self.module, cond, false);
                    ctx.push_scope();
                    let cty = self.check_expr(ctx, cond);
                    let mut cond_destroys = self.expr_destroyed_regions(ctx, cond);
                    let cond_flips = self.expr_flipped_regions(ctx, cond);
                    let cond_compacts = self.expr_compacted_regions(ctx, cond);
                    cond_destroys.extend(cond_flips.iter().cloned());
                    cond_destroys.extend(cond_compacts.iter().cloned());
                    let cond_mutated = self.expr_reassigned_handles(ctx, cond);
                    let outer_len = ctx.proven_handles.len() - 1;
                    let before_if = FlowSnapshot::capture_prefix(ctx, outer_len);
                    if !matches!(cty, Ty::Bool | Ty::Unknown) {
                        self.err_fix(
                            "DK-E303",
                            format!("`if` condition must be `bool`, found `{}`", cty.display()),
                            self.module.arena.expr_span(cond),
                            "compare the value so the condition has type `bool`",
                            "if (value != 0) { ... }",
                        );
                    }
                    self.bind_try_get_cursors(ctx, cond, true, &cond_flips, &cond_compacts);
                    self.mark_try_get_proven_handles(
                        ctx,
                        &try_get_then,
                        &cond_destroys,
                        &cond_mutated,
                    );
                    for &sid in &then_body {
                        self.check_stmt(ctx, sid);
                    }
                    let mut survived_then = self.collect_survived_proven(ctx, &try_get_then);
                    let (then_defers, then_defer_flips, then_defer_compacts) = ctx.pop_scope();
                    survived_then.retain(|(_, reg)| {
                        !then_defers.contains(reg)
                            && !then_defer_flips.contains(reg)
                            && !then_defer_compacts.contains(reg)
                    });
                    let after_then = FlowSnapshot::capture(ctx);
                    let then_exits =
                        block_returns(&then_body, self.module, &self.comptime_branches);
                    before_if.restore(ctx);
                    ctx.push_scope();
                    self.bind_try_get_cursors(ctx, cond, false, &cond_flips, &cond_compacts);
                    self.mark_try_get_proven_handles(
                        ctx,
                        &try_get_else,
                        &cond_destroys,
                        &cond_mutated,
                    );
                    for &sid in &else_body {
                        self.check_stmt(ctx, sid);
                    }
                    let mut survived_else = self.collect_survived_proven(ctx, &try_get_else);
                    let (else_defers, else_defer_flips, else_defer_compacts) = ctx.pop_scope();
                    survived_else.retain(|(_, reg)| {
                        !else_defers.contains(reg)
                            && !else_defer_flips.contains(reg)
                            && !else_defer_compacts.contains(reg)
                    });
                    let after_else = FlowSnapshot::capture(ctx);
                    let else_exits = !else_body.is_empty()
                        && block_returns(&else_body, self.module, &self.comptime_branches);
                    Self::join_if_states(
                        ctx,
                        &before_if,
                        &after_then,
                        &after_else,
                        then_exits,
                        else_exits,
                        &survived_then,
                        &survived_else,
                    );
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
                    let mut cond_destroys = self.expr_destroyed_regions(ctx, cond);
                    let cond_flips = self.expr_flipped_regions(ctx, cond);
                    let cond_compacts = self.expr_compacted_regions(ctx, cond);
                    cond_destroys.extend(cond_flips.iter().cloned());
                    cond_destroys.extend(cond_compacts.iter().cloned());
                    let cond_mutated = self.expr_reassigned_handles(ctx, cond);
                    let before_if = FlowSnapshot::capture(ctx);
                    let try_get_then = extract_try_get_handles(self.module, cond, true);
                    let try_get_else = extract_try_get_handles(self.module, cond, false);

                    ctx.push_scope();
                    self.bind_try_get_cursors(ctx, cond, true, &cond_flips, &cond_compacts);
                    self.mark_try_get_proven_handles(
                        ctx,
                        &try_get_then,
                        &cond_destroys,
                        &cond_mutated,
                    );
                    for &sid in &then_body {
                        self.check_stmt(ctx, sid);
                    }
                    let mut survived_then = self.collect_survived_proven(ctx, &try_get_then);
                    let (then_defers, then_defer_flips, then_defer_compacts) = ctx.pop_scope();
                    survived_then.retain(|(_, reg)| {
                        !then_defers.contains(reg)
                            && !then_defer_flips.contains(reg)
                            && !then_defer_compacts.contains(reg)
                    });
                    let after_then = FlowSnapshot::capture(ctx);
                    let then_exits =
                        block_returns(&then_body, self.module, &self.comptime_branches);
                    let mut hoisted_try_get_cursor: Option<(String, String)> = None;
                    if let Some((region_var, out_var, true)) = extract_try_get(self.module, cond) {
                        if then_exits {
                            if let Some(local) = self.lookup(ctx, &region_var) {
                                if let Ty::Region(region) = local.ty {
                                    hoisted_try_get_cursor =
                                        Some((out_var.clone(), region.clone()));
                                    ctx.scopes.last_mut().unwrap().insert(
                                        out_var,
                                        Local {
                                            ty: Ty::Cursor { region },
                                            mode: ParamMode::Default,
                                            mutable_region: local.mutable_region,
                                            is_constant: false,
                                            const_value: None,
                                            is_ghost: ctx.in_ghost,
                                        },
                                    );
                                }
                            }
                        }
                    }

                    before_if.restore(ctx);
                    ctx.push_scope();
                    self.bind_try_get_cursors(ctx, cond, false, &cond_flips, &cond_compacts);
                    self.mark_try_get_proven_handles(
                        ctx,
                        &try_get_else,
                        &cond_destroys,
                        &cond_mutated,
                    );
                    for &sid in &else_body {
                        self.check_stmt(ctx, sid);
                    }
                    let mut survived_else = self.collect_survived_proven(ctx, &try_get_else);
                    let (else_defers, else_defer_flips, else_defer_compacts) = ctx.pop_scope();
                    survived_else.retain(|(_, reg)| {
                        !else_defers.contains(reg)
                            && !else_defer_flips.contains(reg)
                            && !else_defer_compacts.contains(reg)
                    });
                    let after_else = FlowSnapshot::capture(ctx);
                    let else_exits = !else_body.is_empty()
                        && block_returns(&else_body, self.module, &self.comptime_branches);
                    Self::join_if_states(
                        ctx,
                        &before_if,
                        &after_then,
                        &after_else,
                        then_exits,
                        else_exits,
                        &survived_then,
                        &survived_else,
                    );
                    if let Some((out_var, region)) = hoisted_try_get_cursor {
                        if let Some((region_var, _, _)) = extract_try_get(self.module, cond) {
                            ctx.set_cursor_source_var(out_var.clone(), region_var);
                        }
                        let regs = BTreeSet::from([region.clone()]);
                        if self.is_frame_region(&region) {
                            if cond_flips.contains(&region) {
                                ctx.mark_frame_handles_stale_in_current_scope(
                                    out_var.clone(),
                                    regs.clone(),
                                );
                            } else {
                                ctx.mark_frame_handles_in_current_scope(
                                    out_var.clone(),
                                    regs.clone(),
                                );
                            }
                        }
                        if self.is_compactable_region(&region) {
                            if cond_compacts.contains(&region) {
                                ctx.mark_compact_handles_stale_in_current_scope(out_var, regs);
                            } else {
                                ctx.mark_compact_handles_in_current_scope(out_var, regs);
                            }
                        }
                    }
                }
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                let init_ty = self.check_expr(ctx, init);
                let init_was_stale = self.expr_uses_stale_frame_handle(ctx, init);
                let init_was_compact_stale = self.expr_uses_stale_compact_handle(ctx, init);
                let init_any_stale = init_was_stale || init_was_compact_stale;
                let inner_ty = match init_ty {
                    Ty::Optional(inner) => *inner,
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "`with` initializer must be an optional type `T?`, found `{}`",
                                other.display()
                            ),
                            self.module.arena.expr_span(init),
                            "pass an optional expression such as `r.Get(id)` to `with`",
                            "with (var e = r.Get(id)) { ... }",
                        );
                        Ty::Unknown
                    }
                };
                let region_get = extract_region_get(self.module, init);
                let mutable_region = region_get
                    .as_ref()
                    .is_none_or(|(recv, _)| self.region_expr_mutable(ctx, *recv));
                let with_proven_handle = match (&inner_ty, &region_get) {
                    (Ty::Cursor { region }, Some((_, Some(h_name)))) if !region.is_empty() => {
                        let matches_region =
                            self.lookup(ctx, h_name)
                                .is_some_and(|h_local| match &h_local.ty {
                                    Ty::Id { region: hr }
                                    | Ty::ProvenId { region: hr }
                                    | Ty::OwnedId { region: hr }
                                    | Ty::OwnedProto { region: hr, .. } => {
                                        hr.is_empty() || hr == region
                                    }
                                    _ => false,
                                });
                        matches_region.then(|| (h_name.clone(), region.clone()))
                    }
                    _ => None,
                };
                let vname = self.module.arena.text.resolve(var).to_string();
                let before_with = FlowSnapshot::capture(ctx);

                let with_var_proven_region = match &inner_ty {
                    Ty::Id { region }
                    | Ty::ProvenId { region }
                    | Ty::OwnedId { region }
                    | Ty::OwnedProto { region, .. }
                        if !region.is_empty()
                            && !init_any_stale
                            && self.expr_opt_payload_is_proven_for_region(ctx, init, region) =>
                    {
                        Some(region.clone())
                    }
                    _ => None,
                };

                ctx.push_scope();
                if let Some(region) = with_var_proven_region {
                    ctx.mark_proven_in_current_scope(vname.clone(), region);
                }
                if let Some((h_name, region)) = &with_proven_handle {
                    if ctx.stale_frame_region_of(h_name).is_none()
                        && ctx.stale_compact_region_of(h_name).is_none()
                    {
                        ctx.mark_proven_in_current_scope(h_name.clone(), region.clone());
                    }
                }
                let with_frame_regs = self.frame_handle_regions_of_ty(&inner_ty);
                let with_compact_regs = self.compact_handle_regions_of_ty(&inner_ty);
                ctx.scopes.last_mut().unwrap().insert(
                    vname.clone(),
                    Local {
                        ty: inner_ty,
                        mode: ParamMode::Default,
                        mutable_region,
                        is_constant: false,
                        const_value: None,
                        is_ghost: ctx.in_ghost,
                    },
                );
                if let Some((recv_expr, _)) = &region_get {
                    if let Some(rvar) = extract_ident_var_name(self.module, *recv_expr) {
                        ctx.set_cursor_source_var(vname.clone(), rvar);
                    }
                }
                if !with_frame_regs.is_empty() {
                    let arg_stale = with_proven_handle
                        .as_ref()
                        .is_some_and(|(h, _)| ctx.stale_frame_region_of(h).is_some());
                    if init_was_stale || arg_stale {
                        ctx.mark_frame_handles_stale_in_current_scope(
                            vname.clone(),
                            with_frame_regs,
                        );
                    } else {
                        ctx.mark_frame_handles_in_current_scope(vname.clone(), with_frame_regs);
                    }
                }
                if !with_compact_regs.is_empty() {
                    let arg_compact_stale = with_proven_handle
                        .as_ref()
                        .is_some_and(|(h, _)| ctx.stale_compact_region_of(h).is_some());
                    if init_was_compact_stale || arg_compact_stale {
                        ctx.mark_compact_handles_stale_in_current_scope(vname, with_compact_regs);
                    } else {
                        ctx.mark_compact_handles_in_current_scope(vname, with_compact_regs);
                    }
                }
                for &s in &body {
                    self.check_stmt(ctx, s);
                }
                let mut survived_body = match &with_proven_handle {
                    Some((h_name, region)) if ctx.is_proven_handle(h_name, region) => {
                        vec![(h_name.clone(), region.clone())]
                    }
                    _ => Vec::new(),
                };
                let (body_defers, body_defer_flips, body_defer_compacts) = ctx.pop_scope();
                survived_body.retain(|(_, reg)| {
                    !body_defers.contains(reg)
                        && !body_defer_flips.contains(reg)
                        && !body_defer_compacts.contains(reg)
                });
                let after_body = FlowSnapshot::capture(ctx);
                let body_exits = block_returns(&body, self.module, &self.comptime_branches);

                before_with.restore(ctx);
                ctx.push_scope();
                for &s in &else_body {
                    self.check_stmt(ctx, s);
                }
                ctx.pop_scope();
                let after_else = FlowSnapshot::capture(ctx);
                let else_exits = !else_body.is_empty()
                    && block_returns(&else_body, self.module, &self.comptime_branches);
                Self::join_if_states(
                    ctx,
                    &before_with,
                    &after_body,
                    &after_else,
                    body_exits,
                    else_exits,
                    &survived_body,
                    &[],
                );
            }
            Stmt::Switch { scrutinee, arms } => {
                let sty = self.check_expr(ctx, scrutinee);
                let scrutinee_stale = self.expr_uses_stale_frame_handle(ctx, scrutinee);
                let scrutinee_compact_stale = self.expr_uses_stale_compact_handle(ctx, scrutinee);
                let scrutinee_opt_proven_region = self.scrutinee_opt_proven_region(
                    ctx,
                    scrutinee,
                    &sty,
                    scrutinee_stale || scrutinee_compact_stale,
                );
                let patterns: Vec<&SwitchPattern> = arms.iter().map(|a| &a.pattern).collect();
                self.check_switch_exhaustiveness_typed(&sty, &patterns, false, span);
                let guaranteed_exhaustive = self.switch_is_guaranteed_exhaustive(&sty, &patterns);
                let before_switch = FlowSnapshot::capture(ctx);
                let mut branch_states: Vec<Vec<BTreeMap<String, String>>> = Vec::new();
                let mut branch_frames: Vec<Vec<FrameScopeMap>> = Vec::new();
                let mut branch_stales: Vec<Vec<FrameScopeMap>> = Vec::new();
                let mut branch_compacts: Vec<Vec<FrameScopeMap>> = Vec::new();
                let mut branch_compact_stales: Vec<Vec<FrameScopeMap>> = Vec::new();
                let mut branch_phases: Vec<Vec<BTreeMap<String, PhaseState>>> = Vec::new();
                for arm in arms {
                    before_switch.restore(ctx);
                    ctx.push_scope();
                    self.check_switch_pattern(
                        ctx,
                        &sty,
                        &arm.pattern,
                        arm.span,
                        scrutinee_stale,
                        scrutinee_compact_stale,
                        scrutinee_opt_proven_region.as_deref(),
                    );
                    for &s in &arm.body {
                        self.check_stmt(ctx, s);
                    }
                    ctx.pop_scope();
                    if !block_returns(&arm.body, self.module, &self.comptime_branches) {
                        branch_states.push(ctx.proven_handles.clone());
                        branch_frames.push(ctx.frame_handles.clone());
                        branch_stales.push(ctx.stale_frame_handles.clone());
                        branch_compacts.push(ctx.compact_handles.clone());
                        branch_compact_stales.push(ctx.stale_compact_handles.clone());
                        branch_phases.push(ctx.phase_states.clone());
                    }
                }
                if !guaranteed_exhaustive {
                    branch_states.push(before_switch.proven.clone());
                    branch_frames.push(before_switch.frame.clone());
                    branch_stales.push(before_switch.stale.clone());
                    branch_compacts.push(before_switch.compact.clone());
                    branch_compact_stales.push(before_switch.compact_stale.clone());
                    branch_phases.push(before_switch.phase.clone());
                }
                if let Some(joined) = intersect_proven_many(&branch_states) {
                    ctx.proven_handles = joined;
                } else {
                    ctx.proven_handles = before_switch.proven;
                }
                if let Some(joined_frame) = union_frame_many(&branch_frames) {
                    ctx.frame_handles = joined_frame;
                } else {
                    ctx.frame_handles = before_switch.frame;
                }
                if let Some(joined_stale) = union_frame_many(&branch_stales) {
                    ctx.stale_frame_handles = joined_stale;
                } else {
                    ctx.stale_frame_handles = before_switch.stale;
                }
                if let Some(joined_compact) = union_frame_many(&branch_compacts) {
                    ctx.compact_handles = joined_compact;
                } else {
                    ctx.compact_handles = before_switch.compact;
                }
                if let Some(joined_compact_stale) = union_frame_many(&branch_compact_stales) {
                    ctx.stale_compact_handles = joined_compact_stale;
                } else {
                    ctx.stale_compact_handles = before_switch.compact_stale;
                }
                if let Some(joined_phase) = join_phase_many(&branch_phases) {
                    ctx.phase_states = joined_phase;
                } else {
                    ctx.phase_states = before_switch.phase;
                }
            }
            Stmt::While { cond, body } => {
                let mut before_loop = FlowSnapshot::capture(ctx);
                self.apply_cond_exit_effects(ctx, cond, &mut before_loop);
                ctx.loop_exits.push(LoopExitState {
                    scope_depth: ctx.scopes.len(),
                    break_proven: None,
                    break_stale: None,
                    break_compact_stale: None,
                    break_phase: None,
                    continue_proven: None,
                    continue_frame: None,
                    continue_stale: None,
                    continue_compact: None,
                    continue_compact_stale: None,
                    continue_phase: None,
                });
                self.pre_invalidate_loop(ctx, Some(cond), None, &body);
                ctx.push_scope();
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
                if let Some(contracts) = self.module.arena.loop_contracts.get(&sid).cloned() {
                    self.check_contract_clauses(ctx, &contracts, "while loop", true);
                }
                ctx.loop_depth += 1;
                self.check_stmts(ctx, &body);
                ctx.loop_depth -= 1;
                ctx.pop_scope();
                let loop_exit = ctx.loop_exits.pop();
                let mut after_body = FlowSnapshot::capture(ctx);
                if let Some(ref le) = loop_exit {
                    if let Some(ref cp) = le.continue_proven {
                        after_body.proven = intersect_proven_scopes(&after_body.proven, cp);
                    }
                    if let Some(ref cf) = le.continue_frame {
                        after_body.frame = union_frame_scopes(&after_body.frame, cf);
                    }
                    if let Some(ref cs) = le.continue_stale {
                        after_body.stale = union_frame_scopes(&after_body.stale, cs);
                    }
                    if let Some(ref cc) = le.continue_compact {
                        after_body.compact = union_frame_scopes(&after_body.compact, cc);
                    }
                    if let Some(ref ccs) = le.continue_compact_stale {
                        after_body.compact_stale =
                            union_frame_scopes(&after_body.compact_stale, ccs);
                    }
                    if let Some(ref cp) = le.continue_phase {
                        after_body.phase = join_phase_scopes(&after_body.phase, cp);
                    }
                }
                self.apply_cond_exit_effects(ctx, cond, &mut after_body);
                ctx.proven_handles =
                    intersect_proven_scopes(&before_loop.proven, &after_body.proven);
                ctx.frame_handles = union_frame_scopes(&before_loop.frame, &after_body.frame);
                ctx.stale_frame_handles = union_frame_scopes(&before_loop.stale, &after_body.stale);
                ctx.compact_handles = union_frame_scopes(&before_loop.compact, &after_body.compact);
                ctx.stale_compact_handles =
                    union_frame_scopes(&before_loop.compact_stale, &after_body.compact_stale);
                ctx.phase_states = join_phase_scopes(&before_loop.phase, &after_body.phase);
                if let Some(le) = loop_exit {
                    if let Some(bp) = le.break_proven {
                        ctx.proven_handles = intersect_proven_scopes(&ctx.proven_handles, &bp);
                    }
                    if let Some(bst) = le.break_stale {
                        ctx.stale_frame_handles =
                            union_frame_scopes(&ctx.stale_frame_handles, &bst);
                    }
                    if let Some(bcst) = le.break_compact_stale {
                        ctx.stale_compact_handles =
                            union_frame_scopes(&ctx.stale_compact_handles, &bcst);
                    }
                    if let Some(bph) = le.break_phase {
                        ctx.phase_states = join_phase_scopes(&ctx.phase_states, &bph);
                    }
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                ctx.loop_depth += 1;
                ctx.push_scope();
                if let Some(i) = init {
                    self.check_stmt(ctx, i);
                }
                let mut before_loop = FlowSnapshot::capture(ctx);
                if let Some(c) = cond {
                    self.apply_cond_exit_effects(ctx, c, &mut before_loop);
                }
                ctx.loop_exits.push(LoopExitState {
                    scope_depth: ctx.scopes.len(),
                    break_proven: None,
                    break_stale: None,
                    break_compact_stale: None,
                    break_phase: None,
                    continue_proven: None,
                    continue_frame: None,
                    continue_stale: None,
                    continue_compact: None,
                    continue_compact_stale: None,
                    continue_phase: None,
                });
                self.pre_invalidate_loop(ctx, cond, step, &body);
                if let Some(c) = cond {
                    self.check_expr(ctx, c);
                }
                if let Some(contracts) = self.module.arena.loop_contracts.get(&sid).cloned() {
                    self.check_contract_clauses(ctx, &contracts, "for loop", true);
                }
                self.check_stmts(ctx, &body);
                if let Some(le) = ctx.loop_exits.last() {
                    if let Some(ref cp) = le.continue_proven {
                        ctx.proven_handles = intersect_proven_scopes(&ctx.proven_handles, cp);
                    }
                    if let Some(ref cf) = le.continue_frame {
                        ctx.frame_handles = union_frame_scopes(&ctx.frame_handles, cf);
                    }
                    if let Some(ref cs) = le.continue_stale {
                        ctx.stale_frame_handles = union_frame_scopes(&ctx.stale_frame_handles, cs);
                    }
                    if let Some(ref cc) = le.continue_compact {
                        ctx.compact_handles = union_frame_scopes(&ctx.compact_handles, cc);
                    }
                    if let Some(ref ccs) = le.continue_compact_stale {
                        ctx.stale_compact_handles =
                            union_frame_scopes(&ctx.stale_compact_handles, ccs);
                    }
                    if let Some(ref cph) = le.continue_phase {
                        ctx.phase_states = join_phase_scopes(&ctx.phase_states, cph);
                    }
                }
                if let Some(s) = step {
                    self.check_stmt(ctx, s);
                }
                let mut after_body = FlowSnapshot::capture(ctx);
                if let Some(c) = cond {
                    self.apply_cond_exit_effects(ctx, c, &mut after_body);
                }
                let loop_exit = ctx.loop_exits.pop();
                ctx.proven_handles =
                    intersect_proven_scopes(&before_loop.proven, &after_body.proven);
                ctx.frame_handles = union_frame_scopes(&before_loop.frame, &after_body.frame);
                ctx.stale_frame_handles = union_frame_scopes(&before_loop.stale, &after_body.stale);
                ctx.compact_handles = union_frame_scopes(&before_loop.compact, &after_body.compact);
                ctx.stale_compact_handles =
                    union_frame_scopes(&before_loop.compact_stale, &after_body.compact_stale);
                ctx.phase_states = join_phase_scopes(&before_loop.phase, &after_body.phase);
                if let Some(le) = loop_exit {
                    if let Some(bp) = le.break_proven {
                        ctx.proven_handles = intersect_proven_scopes(&ctx.proven_handles, &bp);
                    }
                    if let Some(bst) = le.break_stale {
                        ctx.stale_frame_handles =
                            union_frame_scopes(&ctx.stale_frame_handles, &bst);
                    }
                    if let Some(bcst) = le.break_compact_stale {
                        ctx.stale_compact_handles =
                            union_frame_scopes(&ctx.stale_compact_handles, &bcst);
                    }
                    if let Some(bph) = le.break_phase {
                        ctx.phase_states = join_phase_scopes(&ctx.phase_states, &bph);
                    }
                }
                ctx.pop_scope();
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
                let before_loop = FlowSnapshot::capture(ctx);
                ctx.loop_exits.push(LoopExitState {
                    scope_depth: ctx.scopes.len(),
                    break_proven: None,
                    break_stale: None,
                    break_compact_stale: None,
                    break_phase: None,
                    continue_proven: None,
                    continue_frame: None,
                    continue_stale: None,
                    continue_compact: None,
                    continue_compact_stale: None,
                    continue_phase: None,
                });
                self.pre_invalidate_loop(ctx, None, None, &body);
                ctx.loop_depth += 1;
                ctx.push_scope();
                let vname = self.module.arena.text.resolve(var).to_string();
                ctx.scopes.last_mut().unwrap().insert(
                    vname,
                    Local {
                        ty: elem_ty,
                        mode: ParamMode::Default,
                        mutable_region: false,
                        is_constant: false,
                        const_value: None,
                        is_ghost: ctx.in_ghost,
                    },
                );
                if let Some(contracts) = self.module.arena.loop_contracts.get(&sid).cloned() {
                    self.check_contract_clauses(ctx, &contracts, "for-in loop", true);
                }
                self.check_stmts(ctx, &body);
                ctx.pop_scope();
                ctx.loop_depth -= 1;
                let loop_exit = ctx.loop_exits.pop();
                ctx.proven_handles =
                    intersect_proven_scopes(&before_loop.proven, &ctx.proven_handles);
                ctx.frame_handles = union_frame_scopes(&before_loop.frame, &ctx.frame_handles);
                ctx.stale_frame_handles =
                    union_frame_scopes(&before_loop.stale, &ctx.stale_frame_handles);
                ctx.compact_handles =
                    union_frame_scopes(&before_loop.compact, &ctx.compact_handles);
                ctx.stale_compact_handles =
                    union_frame_scopes(&before_loop.compact_stale, &ctx.stale_compact_handles);
                ctx.phase_states = join_phase_scopes(&before_loop.phase, &ctx.phase_states);
                if let Some(le) = loop_exit {
                    if let Some(cp) = le.continue_proven {
                        ctx.proven_handles = intersect_proven_scopes(&ctx.proven_handles, &cp);
                    }
                    if let Some(cf) = le.continue_frame {
                        ctx.frame_handles = union_frame_scopes(&ctx.frame_handles, &cf);
                    }
                    if let Some(cs) = le.continue_stale {
                        ctx.stale_frame_handles = union_frame_scopes(&ctx.stale_frame_handles, &cs);
                    }
                    if let Some(cc) = le.continue_compact {
                        ctx.compact_handles = union_frame_scopes(&ctx.compact_handles, &cc);
                    }
                    if let Some(ccs) = le.continue_compact_stale {
                        ctx.stale_compact_handles =
                            union_frame_scopes(&ctx.stale_compact_handles, &ccs);
                    }
                    if let Some(cph) = le.continue_phase {
                        ctx.phase_states = join_phase_scopes(&ctx.phase_states, &cph);
                    }
                    if let Some(bp) = le.break_proven {
                        ctx.proven_handles = intersect_proven_scopes(&ctx.proven_handles, &bp);
                    }
                    if let Some(bst) = le.break_stale {
                        ctx.stale_frame_handles =
                            union_frame_scopes(&ctx.stale_frame_handles, &bst);
                    }
                    if let Some(bcst) = le.break_compact_stale {
                        ctx.stale_compact_handles =
                            union_frame_scopes(&ctx.stale_compact_handles, &bcst);
                    }
                    if let Some(bph) = le.break_phase {
                        ctx.phase_states = join_phase_scopes(&ctx.phase_states, &bph);
                    }
                }
            }
            Stmt::Defer { body } => {
                if ctx.in_ghost {
                    self.err(
                        "DK-E326",
                        "`defer` is forbidden inside `ghost` code".into(),
                        span,
                    );
                }
                let defer_destroys = self.stmts_destroyed_regions(ctx, &body);
                let defer_flips = self.stmts_flipped_regions(ctx, &body);
                let defer_compacts = self.stmts_compacted_regions(ctx, &body);
                let mut defer_used_compact = BTreeSet::new();
                let mut defer_stale_compact = BTreeSet::new();
                self.collect_stmts_captured_compact_regions(
                    ctx,
                    &body,
                    &BTreeSet::new(),
                    &mut defer_used_compact,
                    &mut defer_stale_compact,
                );
                let saved = FlowSnapshot::capture(ctx);
                let prev_defer = ctx.defer_base_loop_depth;
                ctx.defer_base_loop_depth = Some(ctx.loop_depth);
                ctx.push_scope();
                self.check_stmts(ctx, &body);
                ctx.pop_scope();
                ctx.defer_base_loop_depth = prev_defer;
                saved.restore(ctx);
                if let Some(top_defers) = ctx.deferred_destroys.last_mut() {
                    top_defers.extend(defer_destroys);
                }
                if let Some(top_flips) = ctx.deferred_flips.last_mut() {
                    top_flips.extend(defer_flips);
                }
                if let Some(top_compacts) = ctx.deferred_compacts.last_mut() {
                    top_compacts.extend(defer_compacts);
                }
                if let Some(top_uses) = ctx.deferred_compact_uses.last_mut() {
                    for reg in defer_used_compact {
                        if !defer_stale_compact.contains(&reg) {
                            top_uses.entry(reg).or_default().push(span);
                        }
                    }
                }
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
                } else if ctx.in_ghost
                    && !ctx.in_ghost_fn
                    && ctx
                        .ghost_base_loop_depth
                        .is_some_and(|base| ctx.loop_depth <= base)
                {
                    self.err(
                        "DK-E326",
                        "`break`/`continue` cannot escape a `ghost` block into non-ghost control flow".into(),
                        span,
                    );
                } else if let Some(loop_state) = ctx.loop_exits.last_mut() {
                    let is_break = matches!(self.module.arena.stmt(sid), Stmt::Break);
                    let depth = loop_state.scope_depth;
                    let mut jump_proven = ctx.proven_handles.clone();
                    let mut jump_frame = ctx.frame_handles.clone();
                    let mut jump_stale = ctx.stale_frame_handles.clone();
                    let mut jump_compact = ctx.compact_handles.clone();
                    let mut jump_compact_stale = ctx.stale_compact_handles.clone();
                    let mut jump_phase = ctx.phase_states.clone();
                    for idx in depth..ctx.scopes.len() {
                        for reg in &ctx.deferred_destroys[idx] {
                            for scope in &mut jump_proven {
                                scope.retain(|_, r| r != reg);
                            }
                        }
                        let mut flips = ctx.deferred_flips[idx].clone();
                        flips.extend(ctx.local_frame_regions[idx].iter().cloned());
                        for reg in &flips {
                            for scope in &mut jump_proven {
                                scope.retain(|_, r| r != reg);
                            }
                            for (active, stale) in
                                ctx.frame_handles.iter().zip(jump_stale.iter_mut())
                            {
                                for (handle, hregs) in active {
                                    if hregs.contains(reg) {
                                        stale
                                            .entry(handle.clone())
                                            .or_default()
                                            .insert(reg.clone());
                                    }
                                }
                            }
                        }
                        for reg in &ctx.deferred_compacts[idx] {
                            for scope in &mut jump_proven {
                                scope.retain(|_, r| r != reg);
                            }
                            for (active, stale) in ctx
                                .compact_handles
                                .iter()
                                .zip(jump_compact_stale.iter_mut())
                            {
                                for (handle, hregs) in active {
                                    if hregs.contains(reg) {
                                        stale
                                            .entry(handle.clone())
                                            .or_default()
                                            .insert(reg.clone());
                                    }
                                }
                            }
                        }
                    }
                    jump_proven.truncate(depth);
                    jump_frame.truncate(depth);
                    jump_stale.truncate(depth);
                    jump_compact.truncate(depth);
                    jump_compact_stale.truncate(depth);
                    jump_phase.truncate(depth);
                    if is_break {
                        loop_state.break_proven = Some(match loop_state.break_proven.take() {
                            Some(prev) => intersect_proven_scopes(&prev, &jump_proven),
                            None => jump_proven,
                        });
                        loop_state.break_stale = Some(match loop_state.break_stale.take() {
                            Some(prev) => union_frame_scopes(&prev, &jump_stale),
                            None => jump_stale,
                        });
                        loop_state.break_compact_stale =
                            Some(match loop_state.break_compact_stale.take() {
                                Some(prev) => union_frame_scopes(&prev, &jump_compact_stale),
                                None => jump_compact_stale,
                            });
                        loop_state.break_phase = Some(match loop_state.break_phase.take() {
                            Some(prev) => join_phase_scopes(&prev, &jump_phase),
                            None => jump_phase,
                        });
                    } else {
                        loop_state.continue_proven =
                            Some(match loop_state.continue_proven.take() {
                                Some(prev) => intersect_proven_scopes(&prev, &jump_proven),
                                None => jump_proven,
                            });
                        loop_state.continue_frame = Some(match loop_state.continue_frame.take() {
                            Some(prev) => union_frame_scopes(&prev, &jump_frame),
                            None => jump_frame,
                        });
                        loop_state.continue_stale = Some(match loop_state.continue_stale.take() {
                            Some(prev) => union_frame_scopes(&prev, &jump_stale),
                            None => jump_stale,
                        });
                        loop_state.continue_compact =
                            Some(match loop_state.continue_compact.take() {
                                Some(prev) => union_frame_scopes(&prev, &jump_compact),
                                None => jump_compact,
                            });
                        loop_state.continue_compact_stale =
                            Some(match loop_state.continue_compact_stale.take() {
                                Some(prev) => union_frame_scopes(&prev, &jump_compact_stale),
                                None => jump_compact_stale,
                            });
                        loop_state.continue_phase = Some(match loop_state.continue_phase.take() {
                            Some(prev) => join_phase_scopes(&prev, &jump_phase),
                            None => jump_phase,
                        });
                    }
                }
            }
            Stmt::Parallel(body) => {
                if ctx.in_ghost {
                    self.err(
                        "DK-E326",
                        "`parallel` is forbidden inside `ghost` code".into(),
                        span,
                    );
                }
                let prev_par = ctx.in_parallel;
                ctx.in_parallel = true;
                self.check_stmts(ctx, &body);
                ctx.in_parallel = prev_par;
            }
            Stmt::Foreach {
                parallel,
                var,
                region_expr,
                reductions,
                body,
            } => {
                let rty = self.check_expr(ctx, region_expr);
                let (region, is_id_iter) = match rty {
                    Ty::Region(n) => (n, false),
                    Ty::SliceBuilder(n) | Ty::ChunkIter(n) => (n, true),
                    _ => {
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "`foreach` requires a region, `SliceBuilder<R>`, or `pool.Iter(range)`, found `{}`",
                                rty.display()
                            ),
                            self.module.arena.expr_span(region_expr),
                            "iterate a `region`, `SliceBuilder<R>`, or `pool.Iter(range)`",
                            "foreach (var item in region) { ... }",
                        );
                        (String::new(), false)
                    }
                };
                let body_flips = self.stmts_flipped_regions(ctx, &body);
                let body_compacts = self.stmts_compacted_regions(ctx, &body);
                let before_loop = FlowSnapshot::capture(ctx);
                ctx.loop_exits.push(LoopExitState {
                    scope_depth: ctx.scopes.len(),
                    break_proven: None,
                    break_stale: None,
                    break_compact_stale: None,
                    break_phase: None,
                    continue_proven: None,
                    continue_frame: None,
                    continue_stale: None,
                    continue_compact: None,
                    continue_compact_stale: None,
                    continue_phase: None,
                });
                self.pre_invalidate_loop(ctx, None, None, &body);
                ctx.loop_depth += 1;
                if !is_id_iter && !region.is_empty() {
                    ctx.active_foreach_regions.push(region.clone());
                }
                ctx.push_scope();
                let vname = self.module.arena.text.resolve(var).to_string();
                let mutable_region = !is_id_iter && self.region_expr_mutable(ctx, region_expr);
                let elem_ty = if is_id_iter {
                    Ty::Id {
                        region: region.clone(),
                    }
                } else {
                    Ty::Cursor {
                        region: region.clone(),
                    }
                };
                ctx.scopes.last_mut().unwrap().insert(
                    vname.clone(),
                    Local {
                        ty: elem_ty,
                        mode: ParamMode::Default,
                        mutable_region,
                        is_constant: false,
                        const_value: None,
                        is_ghost: ctx.in_ghost,
                    },
                );
                if !is_id_iter {
                    if let Some(rvar) = extract_ident_var_name(self.module, region_expr) {
                        ctx.set_cursor_source_var(vname.clone(), rvar);
                    }
                }
                if self.is_frame_region(&region) {
                    let regs = BTreeSet::from([region.clone()]);
                    if body_flips.contains(&region) {
                        ctx.mark_frame_handles_stale_in_current_scope(vname.clone(), regs);
                    } else {
                        ctx.mark_frame_handles_in_current_scope(vname.clone(), regs);
                    }
                }
                if self.is_compactable_region(&region) {
                    let regs = BTreeSet::from([region.clone()]);
                    if body_compacts.contains(&region) {
                        ctx.mark_compact_handles_stale_in_current_scope(vname, regs);
                    } else {
                        ctx.mark_compact_handles_in_current_scope(vname, regs);
                    }
                }
                if let Some(contracts) = self.module.arena.loop_contracts.get(&sid).cloned() {
                    self.check_contract_clauses(ctx, &contracts, "foreach loop", true);
                }
                self.check_stmts(ctx, &body);
                crate::par_reduce_chan::check_foreach_reductions(
                    self,
                    ctx,
                    sid,
                    parallel,
                    var,
                    region_expr,
                    &reductions,
                    &body,
                    span,
                );
                ctx.pop_scope();
                if !is_id_iter && !region.is_empty() {
                    ctx.active_foreach_regions.pop();
                }
                ctx.loop_depth -= 1;
                let loop_exit = ctx.loop_exits.pop();
                ctx.proven_handles =
                    intersect_proven_scopes(&before_loop.proven, &ctx.proven_handles);
                ctx.frame_handles = union_frame_scopes(&before_loop.frame, &ctx.frame_handles);
                ctx.stale_frame_handles =
                    union_frame_scopes(&before_loop.stale, &ctx.stale_frame_handles);
                ctx.compact_handles =
                    union_frame_scopes(&before_loop.compact, &ctx.compact_handles);
                ctx.stale_compact_handles =
                    union_frame_scopes(&before_loop.compact_stale, &ctx.stale_compact_handles);
                ctx.phase_states = join_phase_scopes(&before_loop.phase, &ctx.phase_states);
                if let Some(le) = loop_exit {
                    if let Some(cp) = le.continue_proven {
                        ctx.proven_handles = intersect_proven_scopes(&ctx.proven_handles, &cp);
                    }
                    if let Some(cf) = le.continue_frame {
                        ctx.frame_handles = union_frame_scopes(&ctx.frame_handles, &cf);
                    }
                    if let Some(cs) = le.continue_stale {
                        ctx.stale_frame_handles = union_frame_scopes(&ctx.stale_frame_handles, &cs);
                    }
                    if let Some(cc) = le.continue_compact {
                        ctx.compact_handles = union_frame_scopes(&ctx.compact_handles, &cc);
                    }
                    if let Some(ccs) = le.continue_compact_stale {
                        ctx.stale_compact_handles =
                            union_frame_scopes(&ctx.stale_compact_handles, &ccs);
                    }
                    if let Some(cph) = le.continue_phase {
                        ctx.phase_states = join_phase_scopes(&ctx.phase_states, &cph);
                    }
                    if let Some(bp) = le.break_proven {
                        ctx.proven_handles = intersect_proven_scopes(&ctx.proven_handles, &bp);
                    }
                    if let Some(bst) = le.break_stale {
                        ctx.stale_frame_handles =
                            union_frame_scopes(&ctx.stale_frame_handles, &bst);
                    }
                    if let Some(bcst) = le.break_compact_stale {
                        ctx.stale_compact_handles =
                            union_frame_scopes(&ctx.stale_compact_handles, &bcst);
                    }
                    if let Some(bph) = le.break_phase {
                        ctx.phase_states = join_phase_scopes(&ctx.phase_states, &bph);
                    }
                }
            }
            Stmt::Snapshot { region_expr, body } => {
                if ctx.in_ghost {
                    self.err(
                        "DK-E326",
                        "`snapshot` is forbidden inside `ghost` code".into(),
                        span,
                    );
                }
                if ctx.in_parallel {
                    self.err(
                        "DK-E501",
                        "`snapshot` cannot be used inside a `parallel` block".into(),
                        span,
                    );
                }
                let reg_span = self.module.arena.expr_span(region_expr);
                let rty = self.check_expr(ctx, region_expr);
                let mut reg_u = region_expr;
                while let Expr::Grouped(inner) = self.module.arena.expr(reg_u) {
                    reg_u = *inner;
                }
                let var_name = match self.module.arena.expr(reg_u) {
                    Expr::Ident(sym) => Some(self.module.arena.text.resolve(*sym).to_string()),
                    _ => None,
                };
                let mut pushed_snapshot = false;
                match rty {
                    Ty::Region(rname) => {
                        self.require_mutable_region(ctx, region_expr, reg_span);
                        if !self
                            .regions
                            .get(&rname)
                            .is_some_and(|info| info.is_snapshot)
                        {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "`snapshot` requires a region declared with `[Snapshot]`, found `{rname}`"
                                ),
                                reg_span,
                                format!("annotate `region {rname}` with `[Snapshot]` to enable rollback snapshots"),
                                format!("add `[Snapshot]` above `region {rname}`"),
                            );
                        }
                        if let Some(vname) = var_name {
                            if ctx.active_snapshots.iter().any(|(v, _)| v == &vname) {
                                self.err(
                                    "DK-E303",
                                    format!(
                                        "nested `snapshot ({vname})` on the same region variable is forbidden"
                                    ),
                                    span,
                                );
                            } else {
                                ctx.active_snapshots.push((vname, rname));
                                pushed_snapshot = true;
                            }
                        } else {
                            self.err(
                                "DK-E303",
                                "`snapshot` target must be a mutable `[Snapshot]` region variable"
                                    .into(),
                                reg_span,
                            );
                        }
                    }
                    Ty::Unknown => {}
                    other => {
                        self.err(
                            "DK-E303",
                            format!(
                                "`snapshot` requires a mutable `[Snapshot]` region, found `{}`",
                                other.display()
                            ),
                            reg_span,
                        );
                    }
                }
                self.check_stmts(ctx, &body);
                if pushed_snapshot {
                    ctx.active_snapshots.pop();
                }
            }
            Stmt::GhostBlock(body) => {
                let saved_flow = FlowSnapshot::capture(ctx);
                let prev_ghost = ctx.in_ghost;
                let prev_ghost_depth = ctx.ghost_base_loop_depth;
                ctx.in_ghost = true;
                if prev_ghost_depth.is_none() {
                    ctx.ghost_base_loop_depth = Some(ctx.loop_depth);
                }
                self.check_stmts(ctx, &body);
                ctx.in_ghost = prev_ghost;
                ctx.ghost_base_loop_depth = prev_ghost_depth;
                saved_flow.restore(ctx);
            }
            Stmt::Return(None) => {
                if ctx.in_ghost && !ctx.in_ghost_fn {
                    self.err(
                        "DK-E326",
                        "`return` is forbidden inside a `ghost` block of a non-ghost function"
                            .into(),
                        span,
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
                self.check_out_ref_params_on_exit(ctx, span);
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
                if ctx.in_ghost && !ctx.in_ghost_fn {
                    self.err(
                        "DK-E326",
                        "`return` is forbidden inside a `ghost` block of a non-ghost function"
                            .into(),
                        span,
                    );
                    return;
                }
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
                self.check_out_ref_params_on_exit(ctx, span);
                let mut unwrapped_ret_e = e;
                while let Expr::Grouped(inner) | Expr::Move(inner) =
                    self.module.arena.expr(unwrapped_ret_e)
                {
                    unwrapped_ret_e = *inner;
                }
                if !matches!(
                    self.module.arena.expr(unwrapped_ret_e),
                    Expr::NoneLit | Expr::ErrVal(_)
                ) {
                    let mut ret_proven_regions = BTreeSet::new();
                    collect_proven_id_regions(&ctx.ret, &mut ret_proven_regions);
                    for reg in ret_proven_regions {
                        if ctx.has_deferred_destroy(&reg)
                            && !ctx.has_deferred_flip(&reg)
                            && !ctx.has_deferred_compact(&reg)
                        {
                            self.err_fix(
                                "DK-E318",
                                format!(
                                    "cannot return `ProvenId<{reg}>` while an active `defer` block destroys `{reg}` on function exit"
                                ),
                                self.module.arena.expr_span(e),
                                format!(
                                    "remove the deferred `Destroy` on `{reg}` before returning `ProvenId<{reg}>`, or return `Id<{reg}>` instead"
                                ),
                                format!(
                                    "change the return type to `Id<{reg}>` or remove the deferred destroy"
                                ),
                            );
                        }
                    }
                }
                let mut ret_frame_regions = BTreeSet::new();
                match self.module.arena.expr(unwrapped_ret_e) {
                    Expr::NoneLit | Expr::OkVal(None) => {}
                    Expr::ErrVal(_) => {
                        if let Ty::Result { err, .. } = &ety {
                            collect_frame_handle_regions(
                                err,
                                &self.frame_regions,
                                &mut ret_frame_regions,
                            );
                        }
                        if let Ty::Result { err, .. } = &ctx.ret {
                            collect_frame_handle_regions(
                                err,
                                &self.frame_regions,
                                &mut ret_frame_regions,
                            );
                        }
                    }
                    Expr::OkVal(Some(_)) => {
                        if let Ty::Result { ok, .. } = &ety {
                            collect_frame_handle_regions(
                                ok,
                                &self.frame_regions,
                                &mut ret_frame_regions,
                            );
                        }
                        if let Ty::Result { ok, .. } = &ctx.ret {
                            collect_frame_handle_regions(
                                ok,
                                &self.frame_regions,
                                &mut ret_frame_regions,
                            );
                        }
                    }
                    _ => {
                        collect_frame_handle_regions(
                            &ety,
                            &self.frame_regions,
                            &mut ret_frame_regions,
                        );
                        collect_frame_handle_regions(
                            &ctx.ret,
                            &self.frame_regions,
                            &mut ret_frame_regions,
                        );
                    }
                }
                for reg in ret_frame_regions {
                    if ctx.is_local_frame_region(&reg) {
                        self.err_fix(
                            "DK-E319",
                            format!(
                                "cannot return `[Frame]` handle for local region `{reg}` (region is destroyed on function exit)"
                            ),
                            self.module.arena.expr_span(e),
                            format!(
                                "pass `{reg}` as a caller-owned parameter or return copied value data instead"
                            ),
                            "return copied data instead of a handle to a local `[Frame]` region",
                        );
                    } else if ctx.has_deferred_flip(&reg) {
                        self.err_fix(
                            "DK-E319",
                            format!(
                                "cannot return `[Frame]` handle for `{reg}` while an active `defer` block calls `FlipFrame()` on `{reg}`"
                            ),
                            self.module.arena.expr_span(e),
                            format!(
                                "remove the deferred `FlipFrame()` on `{reg}` before returning a handle to `{reg}`, or return copied data instead"
                            ),
                            "remove `defer { r.FlipFrame(); }` or return copied data instead of a `[Frame]` handle",
                        );
                    }
                }
                let mut ret_compact_regions = BTreeSet::new();
                match self.module.arena.expr(unwrapped_ret_e) {
                    Expr::NoneLit | Expr::OkVal(None) => {}
                    Expr::ErrVal(_) => {
                        if let Ty::Result { err, .. } = &ety {
                            ret_compact_regions.extend(self.compact_handle_regions_of_ty(err));
                        }
                        if let Ty::Result { err, .. } = &ctx.ret {
                            ret_compact_regions.extend(self.compact_handle_regions_of_ty(err));
                        }
                    }
                    Expr::OkVal(Some(_)) => {
                        if let Ty::Result { ok, .. } = &ety {
                            ret_compact_regions.extend(self.compact_handle_regions_of_ty(ok));
                        }
                        if let Ty::Result { ok, .. } = &ctx.ret {
                            ret_compact_regions.extend(self.compact_handle_regions_of_ty(ok));
                        }
                    }
                    _ => {
                        ret_compact_regions.extend(self.compact_handle_regions_of_ty(&ety));
                        ret_compact_regions.extend(self.compact_handle_regions_of_ty(&ctx.ret));
                    }
                }
                for reg in ret_compact_regions {
                    if ctx.has_deferred_compact(&reg) {
                        self.err_fix(
                            "DK-E503",
                            format!(
                                "cannot return handle to `{reg}` while an active `defer` block calls `Compact()` on `{reg}`"
                            ),
                            self.module.arena.expr_span(e),
                            format!(
                                "remove the deferred `Compact()` on `{reg}` before returning a handle to `{reg}`, or return copied data instead"
                            ),
                            "remove `defer { r.Compact(...); }` or return copied data instead of a handle",
                        );
                    }
                }
                if !self.compatible_expr_in_ctx(ctx, &ctx.ret, &ety, e)
                    && !self.return_ok_err_ok(ctx, e, &ety)
                    && !(ctx.in_transition && is_same_proto_region(&ctx.ret, &ety))
                {
                    let code = self.mismatch_code_expr(ctx, &ctx.ret, &ety, e);
                    let repair = if code == "DK-E318" {
                        type_repair("DK-E318", "")
                    } else {
                        format!("return {};", default_literal(&ctx.ret))
                    };
                    self.err_fix(
                        code,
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
                        repair,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn join_if_states(
        ctx: &mut FnCtx<'_>,
        before_if: &FlowSnapshot,
        after_then: &FlowSnapshot,
        after_else: &FlowSnapshot,
        then_exits: bool,
        else_exits: bool,
        survived_then: &[(String, String)],
        survived_else: &[(String, String)],
    ) {
        if then_exits && !else_exits {
            after_else.restore(ctx);
            for (hvar, region) in survived_else {
                ctx.mark_proven_in_current_scope(hvar.clone(), region.clone());
            }
        } else if !then_exits && else_exits {
            after_then.restore(ctx);
            for (hvar, region) in survived_then {
                ctx.mark_proven_in_current_scope(hvar.clone(), region.clone());
            }
        } else if then_exits && else_exits {
            before_if.restore(ctx);
        } else {
            ctx.proven_handles = intersect_proven_scopes(&after_then.proven, &after_else.proven);
            ctx.frame_handles = union_frame_scopes(&after_then.frame, &after_else.frame);
            ctx.stale_frame_handles = union_frame_scopes(&after_then.stale, &after_else.stale);
            ctx.compact_handles = union_frame_scopes(&after_then.compact, &after_else.compact);
            ctx.stale_compact_handles =
                union_frame_scopes(&after_then.compact_stale, &after_else.compact_stale);
            ctx.phase_states = join_phase_scopes(&after_then.phase, &after_else.phase);
        }
    }

    fn switch_is_guaranteed_exhaustive(&self, sty: &Ty, patterns: &[&SwitchPattern]) -> bool {
        if patterns.iter().any(|p| matches!(p, SwitchPattern::Default)) {
            return true;
        }
        match sty {
            Ty::Optional(_) => {
                patterns.iter().any(|p| matches!(p, SwitchPattern::Some(_)))
                    && patterns.iter().any(|p| matches!(p, SwitchPattern::None))
            }
            Ty::Result { .. } => {
                patterns.iter().any(|p| matches!(p, SwitchPattern::Ok(_)))
                    && patterns.iter().any(|p| matches!(p, SwitchPattern::Err(_)))
            }
            Ty::Bool => {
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
                has_true && has_false
            }
            _ => false,
        }
    }

    fn apply_cond_exit_effects(&self, ctx: &FnCtx<'_>, cond: ExprId, snap: &mut FlowSnapshot) {
        let cond_destroys = self.expr_destroyed_regions(ctx, cond);
        for reg in &cond_destroys {
            for scope in snap.proven.iter_mut() {
                scope.retain(|_, r| r != reg);
            }
        }
        let cond_flips = self.expr_flipped_regions(ctx, cond);
        for reg in &cond_flips {
            for scope in snap.proven.iter_mut() {
                scope.retain(|_, r| r != reg);
            }
            for (active, st) in snap.frame.iter().zip(snap.stale.iter_mut()) {
                for (handle, hregs) in active {
                    if hregs.contains(reg) {
                        st.entry(handle.clone()).or_default().insert(reg.clone());
                    }
                }
            }
        }
        let cond_compacts = self.expr_compacted_regions(ctx, cond);
        for reg in &cond_compacts {
            for scope in snap.proven.iter_mut() {
                scope.retain(|_, r| r != reg);
            }
            for (active, st) in snap.compact.iter().zip(snap.compact_stale.iter_mut()) {
                for (handle, hregs) in active {
                    if hregs.contains(reg) {
                        st.entry(handle.clone()).or_default().insert(reg.clone());
                    }
                }
            }
        }
        let cond_reassigned = self.expr_reassigned_handles(ctx, cond);
        for handle in &cond_reassigned {
            let decl_idx = ctx
                .scopes
                .iter()
                .enumerate()
                .rev()
                .find_map(|(idx, scope)| scope.contains_key(handle).then_some(idx))
                .unwrap_or(0);
            for scope in snap.proven.iter_mut().skip(decl_idx) {
                scope.remove(handle);
            }
        }
    }

    fn pre_invalidate_loop(
        &self,
        ctx: &mut FnCtx<'_>,
        cond: Option<ExprId>,
        step: Option<StmtId>,
        body: &[StmtId],
    ) {
        let mut destroyed = self.stmts_destroyed_regions(ctx, body);
        if let Some(c) = cond {
            destroyed.extend(self.expr_destroyed_regions(ctx, c));
        }
        if let Some(s) = step {
            destroyed.extend(self.stmt_destroyed_regions(ctx, s));
        }
        for reg in destroyed {
            ctx.invalidate_region(&reg);
        }
        let mut flipped = self.stmts_flipped_regions(ctx, body);
        if let Some(c) = cond {
            flipped.extend(self.expr_flipped_regions(ctx, c));
        }
        if let Some(s) = step {
            flipped.extend(self.stmt_flipped_regions(ctx, s));
        }
        for reg in &flipped {
            ctx.flip_frame_region(reg);
        }
        let mut compacted = self.stmts_compacted_regions(ctx, body);
        if let Some(c) = cond {
            compacted.extend(self.expr_compacted_regions(ctx, c));
        }
        if let Some(s) = step {
            compacted.extend(self.stmt_compacted_regions(ctx, s));
        }
        for reg in &compacted {
            ctx.compact_region(reg);
        }
        let mut var_regions = Self::var_regions_from_ctx(ctx);
        let mut reassigned = BTreeSet::new();
        let mut all_written = BTreeSet::new();
        let mut shadowed = BTreeSet::new();
        if let Some(c) = cond {
            self.collect_expr_reassigned_handles(
                c,
                &mut var_regions,
                &shadowed,
                &mut reassigned,
                &mut all_written,
            );
        }
        if let Some(s) = step {
            self.collect_stmt_reassigned_handles(
                s,
                &mut var_regions,
                &mut shadowed,
                &mut reassigned,
                &mut all_written,
            );
        }
        self.collect_stmts_reassigned_handles(
            body,
            &mut var_regions,
            &mut shadowed,
            &mut reassigned,
            &mut all_written,
        );
        for handle in reassigned {
            ctx.clear_proven_handle(&handle);
        }
        if !flipped.is_empty() {
            for (scope_idx, scope) in ctx.scopes.iter().enumerate() {
                for (vname, local) in scope {
                    if all_written.contains(vname) {
                        for freg in self.frame_handle_regions_of_ty(&local.ty) {
                            if flipped.contains(&freg) {
                                ctx.frame_handles[scope_idx]
                                    .entry(vname.clone())
                                    .or_default()
                                    .insert(freg.clone());
                                ctx.stale_frame_handles[scope_idx]
                                    .entry(vname.clone())
                                    .or_default()
                                    .insert(freg);
                            }
                        }
                    }
                }
            }
        }
        if !compacted.is_empty() {
            for (scope_idx, scope) in ctx.scopes.iter().enumerate() {
                for (vname, local) in scope {
                    if all_written.contains(vname) {
                        for creg in self.compact_handle_regions_of_ty(&local.ty) {
                            if compacted.contains(&creg) {
                                ctx.compact_handles[scope_idx]
                                    .entry(vname.clone())
                                    .or_default()
                                    .insert(creg.clone());
                                ctx.stale_compact_handles[scope_idx]
                                    .entry(vname.clone())
                                    .or_default()
                                    .insert(creg);
                            }
                        }
                    }
                }
            }
        }
        // Pre-apply M6 phase transitions from loop back-edges before checking the loop body.
        let mut loop_phase_trs: BTreeMap<String, PhaseTransition> = BTreeMap::new();
        let mut loop_shadowed = BTreeSet::new();
        if let Some(c) = cond {
            self.collect_expr_phase_transitions(ctx, c, &loop_shadowed, &mut loop_phase_trs);
        }
        if let Some(s) = step {
            self.collect_stmts_phase_transitions(
                ctx,
                &[s],
                &mut loop_shadowed,
                &mut loop_phase_trs,
            );
        }
        self.collect_stmts_phase_transitions(ctx, body, &mut loop_shadowed, &mut loop_phase_trs);
        for (vname, tr) in loop_phase_trs {
            if let Some(cur) = ctx.phase_state_of(&vname) {
                let next = loop_backedge_phase_state(cur, tr);
                ctx.set_phase_state_at_decl_scope(&vname, next);
                if next == PhaseState::Reclaimed {
                    if let Some(local) = self.lookup(ctx, &vname) {
                        if let Ty::Region(rname) = local.ty {
                            ctx.invalidate_region(&rname);
                        }
                    }
                }
            }
        }
    }

    fn collect_stmts_phase_transitions(
        &self,
        ctx: &FnCtx<'_>,
        stmts: &[StmtId],
        shadowed: &mut BTreeSet<String>,
        out: &mut BTreeMap<String, PhaseTransition>,
    ) {
        let mut inner = shadowed.clone();
        for &sid in stmts {
            if self.module.arena.ghost_stmts.contains(&sid) {
                continue;
            }
            match self.module.arena.stmt(sid) {
                Stmt::VarDecl { name, init, .. } => {
                    self.collect_expr_phase_transitions(ctx, *init, &inner, out);
                    inner.insert(self.module.arena.text.resolve(*name).to_string());
                }
                Stmt::Assign { target, value, .. } => {
                    self.collect_expr_phase_transitions(ctx, *target, &inner, out);
                    self.collect_expr_phase_transitions(ctx, *value, &inner, out);
                }
                Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                    self.collect_expr_phase_transitions(ctx, *e, &inner, out);
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    self.collect_expr_phase_transitions(ctx, *cond, &inner, out);
                    let mut st = inner.clone();
                    self.collect_stmts_phase_transitions(ctx, then_body, &mut st, out);
                    let mut se = inner.clone();
                    self.collect_stmts_phase_transitions(ctx, else_body, &mut se, out);
                }
                Stmt::With {
                    var,
                    init,
                    body,
                    else_body,
                } => {
                    self.collect_expr_phase_transitions(ctx, *init, &inner, out);
                    let mut sb = inner.clone();
                    sb.insert(self.module.arena.text.resolve(*var).to_string());
                    self.collect_stmts_phase_transitions(ctx, body, &mut sb, out);
                    let mut se = inner.clone();
                    self.collect_stmts_phase_transitions(ctx, else_body, &mut se, out);
                }
                Stmt::Switch { scrutinee, arms } => {
                    self.collect_expr_phase_transitions(ctx, *scrutinee, &inner, out);
                    for arm in arms {
                        if let SwitchPattern::Expr(pe) = arm.pattern {
                            self.collect_expr_phase_transitions(ctx, pe, &inner, out);
                        }
                        let mut sa = inner.clone();
                        if let Some(sym) = arm.pattern.binding() {
                            sa.insert(self.module.arena.text.resolve(sym).to_string());
                        }
                        self.collect_stmts_phase_transitions(ctx, &arm.body, &mut sa, out);
                    }
                }
                Stmt::While { cond, body } => {
                    self.collect_expr_phase_transitions(ctx, *cond, &inner, out);
                    let mut sb = inner.clone();
                    self.collect_stmts_phase_transitions(ctx, body, &mut sb, out);
                }
                Stmt::For {
                    init,
                    cond,
                    step,
                    body,
                } => {
                    let mut sl = inner.clone();
                    if let Some(i) = init {
                        self.collect_stmts_phase_transitions(ctx, &[*i], &mut sl, out);
                    }
                    if let Some(c) = cond {
                        self.collect_expr_phase_transitions(ctx, *c, &sl, out);
                    }
                    if let Some(s) = step {
                        self.collect_stmts_phase_transitions(ctx, &[*s], &mut sl, out);
                    }
                    self.collect_stmts_phase_transitions(ctx, body, &mut sl, out);
                }
                Stmt::ForRange {
                    var,
                    start,
                    end,
                    body,
                } => {
                    self.collect_expr_phase_transitions(ctx, *start, &inner, out);
                    self.collect_expr_phase_transitions(ctx, *end, &inner, out);
                    let mut sl = inner.clone();
                    sl.insert(self.module.arena.text.resolve(*var).to_string());
                    self.collect_stmts_phase_transitions(ctx, body, &mut sl, out);
                }
                Stmt::Foreach {
                    var,
                    region_expr,
                    body,
                    ..
                } => {
                    self.collect_expr_phase_transitions(ctx, *region_expr, &inner, out);
                    let mut sl = inner.clone();
                    sl.insert(self.module.arena.text.resolve(*var).to_string());
                    self.collect_stmts_phase_transitions(ctx, body, &mut sl, out);
                }
                Stmt::Defer { body } | Stmt::Parallel(body) => {
                    let mut sb = inner.clone();
                    self.collect_stmts_phase_transitions(ctx, body, &mut sb, out);
                }
                Stmt::Snapshot { region_expr, body } => {
                    self.collect_expr_phase_transitions(ctx, *region_expr, &inner, out);
                    let mut sb = inner.clone();
                    self.collect_stmts_phase_transitions(ctx, body, &mut sb, out);
                }
                Stmt::GhostBlock(_) | Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
            }
        }
    }

    fn collect_expr_phase_transitions(
        &self,
        ctx: &FnCtx<'_>,
        eid: ExprId,
        shadowed: &BTreeSet<String>,
        out: &mut BTreeMap<String, PhaseTransition>,
    ) {
        let record =
            |out: &mut BTreeMap<String, PhaseTransition>, vname: String, tr: PhaseTransition| {
                out.entry(vname)
                    .and_modify(|prev| *prev = seq_phase_transition(*prev, tr))
                    .or_insert(tr);
            };
        match self.module.arena.expr(eid) {
            Expr::Call { callee, args } => {
                let mut cu = *callee;
                while let Expr::Grouped(inner) = self.module.arena.expr(cu) {
                    cu = *inner;
                }
                match self.module.arena.expr(cu) {
                    Expr::Field { base, field } => {
                        let method = self.module.arena.text.resolve(*field);
                        if matches!(method, "Freeze" | "AdvancePhase" | "Reclaim") {
                            if let Some(vname) = extract_ident_var_name(self.module, *base) {
                                if !shadowed.contains(&vname) {
                                    let tr = match method {
                                        "Freeze" => PhaseTransition::Freeze,
                                        "AdvancePhase" => PhaseTransition::Advance,
                                        _ => PhaseTransition::Reclaim,
                                    };
                                    record(out, vname, tr);
                                }
                            }
                        } else if let Some(vname) = extract_ident_var_name(self.module, *base) {
                            if !shadowed.contains(&vname) {
                                if let Some(local) = self.lookup(ctx, &vname) {
                                    if let Ty::Region(rname) = local.ty {
                                        if let Some(impl_eff) = self
                                            .impl_phase_effects
                                            .get(&(rname, method.to_string()))
                                        {
                                            if let Some(tr) = impl_eff.self_tr {
                                                record(out, vname, tr);
                                            }
                                            for (&pidx, &tr) in &impl_eff.params {
                                                if let Some(&arg) = args.get(pidx) {
                                                    if let Some(aname) =
                                                        extract_ident_var_name(self.module, arg)
                                                    {
                                                        if !shadowed.contains(&aname) {
                                                            record(out, aname, tr);
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Expr::Ident(sym) => {
                        let fname = self.module.arena.text.resolve(*sym);
                        if let Some(param_trs) = self.fn_phase_effects.get(fname) {
                            for (&pidx, &tr) in param_trs {
                                if let Some(&arg) = args.get(pidx) {
                                    if let Some(aname) = extract_ident_var_name(self.module, arg) {
                                        if !shadowed.contains(&aname) {
                                            record(out, aname, tr);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
                self.collect_expr_phase_transitions(ctx, *callee, shadowed, out);
                for &a in args {
                    self.collect_expr_phase_transitions(ctx, a, shadowed, out);
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::Grouped(base)
            | Expr::Ref(base)
            | Expr::Move(base)
            | Expr::Unary { rhs: base, .. }
            | Expr::Try(base)
            | Expr::OkVal(Some(base))
            | Expr::ErrVal(base)
            | Expr::IsPattern {
                scrutinee: base, ..
            }
            | Expr::NumericConversion { receiver: base, .. } => {
                self.collect_expr_phase_transitions(ctx, *base, shadowed, out);
            }
            Expr::Binary { lhs, rhs, .. }
            | Expr::BitIndex {
                base: lhs,
                bit: rhs,
            } => {
                self.collect_expr_phase_transitions(ctx, *lhs, shadowed, out);
                self.collect_expr_phase_transitions(ctx, *rhs, shadowed, out);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.collect_expr_phase_transitions(ctx, *base, shadowed, out);
                self.collect_expr_phase_transitions(ctx, *hi, shadowed, out);
                self.collect_expr_phase_transitions(ctx, *lo, shadowed, out);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, v) in fields {
                    self.collect_expr_phase_transitions(ctx, v, shadowed, out);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.collect_expr_phase_transitions(ctx, *scrutinee, shadowed, out);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        self.collect_expr_phase_transitions(ctx, pe, shadowed, out);
                    }
                    let mut sa = shadowed.clone();
                    if let Some(sym) = arm.pattern.binding() {
                        sa.insert(self.module.arena.text.resolve(sym).to_string());
                    }
                    self.collect_expr_phase_transitions(ctx, arm.value, &sa, out);
                }
            }
            Expr::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        self.collect_expr_phase_transitions(ctx, *e, shadowed, out);
                    }
                }
            }
            Expr::Query { source, stages } => {
                self.collect_expr_phase_transitions(ctx, *source, shadowed, out);
                for st in stages {
                    if let Some(rhs) = st.rhs_region {
                        self.collect_expr_phase_transitions(ctx, rhs, shadowed, out);
                    }
                    let mut ss = shadowed.clone();
                    ss.insert(self.module.arena.text.resolve(st.lambda_param).to_string());
                    if let Some(sp) = st.second_param {
                        ss.insert(self.module.arena.text.resolve(sp).to_string());
                    }
                    self.collect_expr_phase_transitions(ctx, st.lambda_body, &ss, out);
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
            | Expr::GenericInst { .. }
            | Expr::OutVar(_)
            | Expr::OkVal(None) => {}
        }
    }

    fn expr_reassigned_handles(&self, ctx: &FnCtx<'_>, expr: ExprId) -> BTreeSet<String> {
        let mut var_regions = Self::var_regions_from_ctx(ctx);
        let shadowed = BTreeSet::new();
        let mut out = BTreeSet::new();
        let mut all_written = BTreeSet::new();
        self.collect_expr_reassigned_handles(
            expr,
            &mut var_regions,
            &shadowed,
            &mut out,
            &mut all_written,
        );
        out
    }

    fn collect_stmts_reassigned_handles(
        &self,
        stmts: &[StmtId],
        var_regions: &mut Vec<BTreeMap<String, String>>,
        shadowed: &mut BTreeSet<String>,
        out: &mut BTreeSet<String>,
        all_written: &mut BTreeSet<String>,
    ) {
        var_regions.push(BTreeMap::new());
        let mut inner_shadowed = shadowed.clone();
        for &sid in stmts {
            self.collect_stmt_reassigned_handles(
                sid,
                var_regions,
                &mut inner_shadowed,
                out,
                all_written,
            );
        }
        var_regions.pop();
    }

    fn collect_stmt_reassigned_handles(
        &self,
        sid: StmtId,
        var_regions: &mut Vec<BTreeMap<String, String>>,
        shadowed: &mut BTreeSet<String>,
        out: &mut BTreeSet<String>,
        all_written: &mut BTreeSet<String>,
    ) {
        if self.module.arena.ghost_stmts.contains(&sid) {
            return;
        }
        match self.module.arena.stmt(sid) {
            Stmt::VarDecl { ty, name, init, .. } => {
                self.collect_expr_reassigned_handles(
                    *init,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                let vname = self.module.arena.text.resolve(*name).to_string();
                let reg = ty
                    .as_ref()
                    .and_then(|tr| self.resolve_region_name_from_type_ref(tr))
                    .or_else(|| self.resolve_expr_region(*init, var_regions));
                if let Some(top) = var_regions.last_mut() {
                    top.insert(vname.clone(), reg.unwrap_or_default());
                }
                shadowed.insert(vname);
            }
            Stmt::Assign { target, op, value } => {
                self.collect_expr_reassigned_handles(
                    *target,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                self.collect_expr_reassigned_handles(
                    *value,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                if matches!(op, AssignOp::Assign) {
                    let mut t = *target;
                    while let Expr::Grouped(inner) = self.module.arena.expr(t) {
                        t = *inner;
                    }
                    if let Expr::Ident(sym) = self.module.arena.expr(t) {
                        let name = self.module.arena.text.resolve(*sym).to_string();
                        if !shadowed.contains(&name) {
                            all_written.insert(name.clone());
                            if self
                                .region_spawn_call_in_scopes(*value, var_regions)
                                .is_none()
                            {
                                out.insert(name);
                            }
                        }
                    }
                }
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                self.collect_expr_reassigned_handles(*e, var_regions, shadowed, out, all_written);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                self.collect_expr_reassigned_handles(
                    *cond,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                self.collect_stmts_reassigned_handles(
                    then_body,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                self.collect_stmts_reassigned_handles(
                    else_body,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                self.collect_expr_reassigned_handles(
                    *init,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                let mut body_shadowed = shadowed.clone();
                body_shadowed.insert(self.module.arena.text.resolve(*var).to_string());
                self.collect_stmts_reassigned_handles(
                    body,
                    var_regions,
                    &mut body_shadowed,
                    out,
                    all_written,
                );
                self.collect_stmts_reassigned_handles(
                    else_body,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
            }
            Stmt::Switch { scrutinee, arms } => {
                self.collect_expr_reassigned_handles(
                    *scrutinee,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = &arm.pattern {
                        self.collect_expr_reassigned_handles(
                            *pe,
                            var_regions,
                            shadowed,
                            out,
                            all_written,
                        );
                    }
                    let mut arm_shadowed = shadowed.clone();
                    if let Some(sym) = arm.pattern.binding() {
                        arm_shadowed.insert(self.module.arena.text.resolve(sym).to_string());
                    }
                    self.collect_stmts_reassigned_handles(
                        &arm.body,
                        var_regions,
                        &mut arm_shadowed,
                        out,
                        all_written,
                    );
                }
            }
            Stmt::While { cond, body } => {
                self.collect_expr_reassigned_handles(
                    *cond,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                self.collect_stmts_reassigned_handles(
                    body,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                var_regions.push(BTreeMap::new());
                let mut loop_shadowed = shadowed.clone();
                if let Some(i) = init {
                    self.collect_stmt_reassigned_handles(
                        *i,
                        var_regions,
                        &mut loop_shadowed,
                        out,
                        all_written,
                    );
                }
                if let Some(c) = cond {
                    self.collect_expr_reassigned_handles(
                        *c,
                        var_regions,
                        &loop_shadowed,
                        out,
                        all_written,
                    );
                }
                if let Some(s) = step {
                    self.collect_stmt_reassigned_handles(
                        *s,
                        var_regions,
                        &mut loop_shadowed,
                        out,
                        all_written,
                    );
                }
                self.collect_stmts_reassigned_handles(
                    body,
                    var_regions,
                    &mut loop_shadowed,
                    out,
                    all_written,
                );
                var_regions.pop();
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                self.collect_expr_reassigned_handles(
                    *start,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                self.collect_expr_reassigned_handles(*end, var_regions, shadowed, out, all_written);
                let mut loop_shadowed = shadowed.clone();
                loop_shadowed.insert(self.module.arena.text.resolve(*var).to_string());
                self.collect_stmts_reassigned_handles(
                    body,
                    var_regions,
                    &mut loop_shadowed,
                    out,
                    all_written,
                );
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                self.collect_expr_reassigned_handles(
                    *region_expr,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                let mut loop_shadowed = shadowed.clone();
                loop_shadowed.insert(self.module.arena.text.resolve(*var).to_string());
                self.collect_stmts_reassigned_handles(
                    body,
                    var_regions,
                    &mut loop_shadowed,
                    out,
                    all_written,
                );
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                self.collect_stmts_reassigned_handles(
                    body,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
            }
            Stmt::Snapshot { region_expr, body } => {
                self.collect_expr_reassigned_handles(
                    *region_expr,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                self.collect_stmts_reassigned_handles(
                    body,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
            }
            Stmt::GhostBlock(_) | Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
        }
    }

    fn collect_expr_reassigned_handles(
        &self,
        eid: ExprId,
        var_regions: &mut Vec<BTreeMap<String, String>>,
        shadowed: &BTreeSet<String>,
        out: &mut BTreeSet<String>,
        all_written: &mut BTreeSet<String>,
    ) {
        match self.module.arena.expr(eid) {
            Expr::Call { callee, args } => {
                for &a in args {
                    self.collect_expr_reassigned_handles(
                        a,
                        var_regions,
                        shadowed,
                        out,
                        all_written,
                    );
                }
                match self.module.arena.expr(*callee) {
                    Expr::Ident(sym) | Expr::GenericInst { name: sym, .. } => {
                        let fname = self.module.arena.text.resolve(*sym);
                        if let Some(sig) = self
                            .functions
                            .get(fname)
                            .or_else(|| self.pipelines.get(fname))
                        {
                            for (i, &arg) in args.iter().enumerate() {
                                if sig.params.get(i).is_some_and(|(_, _, mode)| {
                                    matches!(mode, ParamMode::Ref | ParamMode::Out)
                                }) {
                                    let mut a = arg;
                                    while let Expr::Grouped(inner) | Expr::Ref(inner) =
                                        self.module.arena.expr(a)
                                    {
                                        a = *inner;
                                    }
                                    if let Expr::Ident(asym) = self.module.arena.expr(a) {
                                        let aname = self.module.arena.text.resolve(*asym);
                                        if !shadowed.contains(aname) {
                                            all_written.insert(aname.to_string());
                                            out.insert(aname.to_string());
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Expr::Field { base, field } => {
                        self.collect_expr_reassigned_handles(
                            *base,
                            var_regions,
                            shadowed,
                            out,
                            all_written,
                        );
                        let method = self.module.arena.text.resolve(*field);
                        if let Some(target_ty) = self.resolve_expr_region(*base, var_regions) {
                            if let Some(m) = self
                                .module
                                .implements
                                .iter()
                                .filter(|imp| imp.target_ty == target_ty)
                                .find_map(|imp| imp.methods.iter().find(|m| m.name == method))
                            {
                                for (i, &arg) in args.iter().enumerate() {
                                    if m.params.get(i).is_some_and(|p| {
                                        matches!(p.mode, ParamMode::Ref | ParamMode::Out)
                                    }) {
                                        let mut a = arg;
                                        while let Expr::Grouped(inner) | Expr::Ref(inner) =
                                            self.module.arena.expr(a)
                                        {
                                            a = *inner;
                                        }
                                        if let Expr::Ident(asym) = self.module.arena.expr(a) {
                                            let aname = self.module.arena.text.resolve(*asym);
                                            if !shadowed.contains(aname) {
                                                all_written.insert(aname.to_string());
                                                out.insert(aname.to_string());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => self.collect_expr_reassigned_handles(
                        *callee,
                        var_regions,
                        shadowed,
                        out,
                        all_written,
                    ),
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::Grouped(base)
            | Expr::Ref(base)
            | Expr::Move(base)
            | Expr::Unary { rhs: base, .. }
            | Expr::Try(base)
            | Expr::OkVal(Some(base))
            | Expr::ErrVal(base)
            | Expr::IsPattern {
                scrutinee: base, ..
            }
            | Expr::NumericConversion { receiver: base, .. } => {
                self.collect_expr_reassigned_handles(
                    *base,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
            }
            Expr::Binary { lhs, rhs, .. }
            | Expr::BitIndex {
                base: lhs,
                bit: rhs,
            } => {
                self.collect_expr_reassigned_handles(*lhs, var_regions, shadowed, out, all_written);
                self.collect_expr_reassigned_handles(*rhs, var_regions, shadowed, out, all_written);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.collect_expr_reassigned_handles(
                    *base,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                self.collect_expr_reassigned_handles(*hi, var_regions, shadowed, out, all_written);
                self.collect_expr_reassigned_handles(*lo, var_regions, shadowed, out, all_written);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, v) in fields {
                    self.collect_expr_reassigned_handles(
                        v,
                        var_regions,
                        shadowed,
                        out,
                        all_written,
                    );
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.collect_expr_reassigned_handles(
                    *scrutinee,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = &arm.pattern {
                        self.collect_expr_reassigned_handles(
                            *pe,
                            var_regions,
                            shadowed,
                            out,
                            all_written,
                        );
                    }
                    let mut arm_shadowed = shadowed.clone();
                    if let Some(sym) = arm.pattern.binding() {
                        arm_shadowed.insert(self.module.arena.text.resolve(sym).to_string());
                    }
                    self.collect_expr_reassigned_handles(
                        arm.value,
                        var_regions,
                        &arm_shadowed,
                        out,
                        all_written,
                    );
                }
            }
            Expr::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        self.collect_expr_reassigned_handles(
                            *e,
                            var_regions,
                            shadowed,
                            out,
                            all_written,
                        );
                    }
                }
            }
            Expr::Query { source, stages } => {
                self.collect_expr_reassigned_handles(
                    *source,
                    var_regions,
                    shadowed,
                    out,
                    all_written,
                );
                for s in stages {
                    if let Some(rhs) = s.rhs_region {
                        self.collect_expr_reassigned_handles(
                            rhs,
                            var_regions,
                            shadowed,
                            out,
                            all_written,
                        );
                    }
                    let mut stage_shadowed = shadowed.clone();
                    stage_shadowed
                        .insert(self.module.arena.text.resolve(s.lambda_param).to_string());
                    if let Some(sp) = s.second_param {
                        stage_shadowed.insert(self.module.arena.text.resolve(sp).to_string());
                    }
                    self.collect_expr_reassigned_handles(
                        s.lambda_body,
                        var_regions,
                        &stage_shadowed,
                        out,
                        all_written,
                    );
                }
            }
            Expr::Lambda { params, body } => {
                var_regions.push(BTreeMap::new());
                let mut lambda_shadowed = shadowed.clone();
                for lp in params {
                    let pname = self.module.arena.text.resolve(lp.name).to_string();
                    if let Some(tr) = &lp.ty {
                        if let Some(r) = self.resolve_region_name_from_type_ref(tr) {
                            var_regions.last_mut().unwrap().insert(pname.clone(), r);
                        }
                    }
                    lambda_shadowed.insert(pname);
                }
                match body {
                    LambdaBody::Expr(e) => {
                        self.collect_expr_reassigned_handles(
                            *e,
                            var_regions,
                            &lambda_shadowed,
                            out,
                            all_written,
                        );
                    }
                    LambdaBody::Block(stmts) => {
                        self.collect_stmts_reassigned_handles(
                            stmts,
                            var_regions,
                            &mut lambda_shadowed,
                            out,
                            all_written,
                        );
                    }
                }
                var_regions.pop();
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

    fn mark_try_get_proven_handles(
        &self,
        ctx: &mut FnCtx<'_>,
        pairs: &[(String, String)],
        cond_destroys: &BTreeSet<String>,
        cond_mutated: &BTreeSet<String>,
    ) {
        for (region_var, handle_var) in pairs {
            if cond_mutated.contains(handle_var)
                || ctx.stale_frame_region_of(handle_var).is_some()
                || ctx.stale_compact_region_of(handle_var).is_some()
            {
                continue;
            }
            let Some(reg_local) = self.lookup(ctx, region_var) else {
                continue;
            };
            let Ty::Region(region) = reg_local.ty else {
                continue;
            };
            if cond_destroys.contains(&region) {
                continue;
            }
            if let Some(h_local) = self.lookup(ctx, handle_var) {
                let matches_region = match &h_local.ty {
                    Ty::Id { region: hr }
                    | Ty::ProvenId { region: hr }
                    | Ty::OwnedId { region: hr }
                    | Ty::OwnedProto { region: hr, .. } => hr.is_empty() || hr == &region,
                    _ => false,
                };
                if matches_region {
                    ctx.mark_proven_in_current_scope(handle_var.clone(), region);
                }
            }
        }
    }

    fn collect_survived_proven(
        &self,
        ctx: &FnCtx<'_>,
        pairs: &[(String, String)],
    ) -> Vec<(String, String)> {
        pairs
            .iter()
            .filter_map(|(rvar, hvar)| {
                let local = self.lookup(ctx, rvar)?;
                if let Ty::Region(region) = local.ty {
                    if ctx.is_proven_handle(hvar, &region) {
                        return Some((hvar.clone(), region));
                    }
                }
                None
            })
            .collect()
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
        if contains_proven_id_ty(&declared) {
            self.err(
                "DK-E318",
                format!(
                    "`ProvenId<R>` is a lexical proof token and cannot be stored in structs, columns, or constants (`{name}`); store `Id<R>` instead"
                ),
                self.module.arena.stmt_span(sid),
            );
        }
        self.check_no_stored_frame_handle(
            &declared,
            &format!("local constant `{name}`"),
            self.module.arena.stmt_span(sid),
        );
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
                is_ghost: ctx.in_ghost,
            },
        );
    }

    fn return_ok_err_ok(&self, ctx: &FnCtx<'_>, expr: ExprId, ety: &Ty) -> bool {
        match (&ctx.ret, self.module.arena.expr(expr), ety) {
            (Ty::Result { ok, .. }, Expr::OkVal(None), _) => matches!(ok.as_ref(), Ty::Void),
            (Ty::Result { ok, .. }, Expr::OkVal(Some(inner)), Ty::Result { ok: got, .. }) => {
                self.compatible_expr_in_ctx(ctx, ok, got, *inner)
            }
            (Ty::Result { err, .. }, Expr::ErrVal(inner), Ty::Result { err: got, .. }) => {
                self.compatible_expr_in_ctx(ctx, err, got, *inner)
            }
            (Ty::Result { ok, err }, _, Ty::Result { ok: gok, err: gerr }) => {
                self.compatible_expr_in_ctx(ctx, ok, gok, expr) && self.compatible(err, gerr)
            }
            _ => false,
        }
    }

    fn bind_try_get_cursors(
        &mut self,
        ctx: &mut FnCtx<'_>,
        cond: ExprId,
        in_then: bool,
        cond_flips: &BTreeSet<String>,
        cond_compacts: &BTreeSet<String>,
    ) {
        if let Some((region_var, out_var, negated)) = extract_try_get(self.module, cond) {
            let bind = if in_then { !negated } else { negated };
            if bind {
                if let Some(local) = self.lookup(ctx, &region_var) {
                    if let Ty::Region(region) = local.ty {
                        let is_frame = self.is_frame_region(&region);
                        let is_compactable = self.is_compactable_region(&region);
                        ctx.scopes.last_mut().unwrap().insert(
                            out_var.clone(),
                            Local {
                                ty: Ty::Cursor {
                                    region: region.clone(),
                                },
                                mode: ParamMode::Default,
                                mutable_region: local.mutable_region,
                                is_constant: false,
                                const_value: None,
                                is_ghost: ctx.in_ghost,
                            },
                        );
                        ctx.set_cursor_source_var(out_var.clone(), region_var.clone());
                        if is_frame {
                            let regs = BTreeSet::from([region.clone()]);
                            if cond_flips.contains(&region) {
                                ctx.mark_frame_handles_stale_in_current_scope(
                                    out_var.clone(),
                                    regs,
                                );
                            } else {
                                ctx.mark_frame_handles_in_current_scope(out_var.clone(), regs);
                            }
                        }
                        if is_compactable {
                            let regs = BTreeSet::from([region.clone()]);
                            if cond_compacts.contains(&region) {
                                ctx.mark_compact_handles_stale_in_current_scope(out_var, regs);
                            } else {
                                ctx.mark_compact_handles_in_current_scope(out_var, regs);
                            }
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn check_expr(&mut self, ctx: &mut FnCtx<'_>, eid: ExprId) -> Ty {
        self.check_expr_expected(ctx, eid, None)
    }

    pub(crate) fn record_expr_type(&mut self, eid: ExprId, ty: &Ty) {
        if let Some(tr) = type_ref_from_concrete_ty(ty, eid, self.module) {
            self.expr_types.insert(eid, tr);
        }
    }

    pub(crate) fn check_expr_expected(
        &mut self,
        ctx: &mut FnCtx<'_>,
        eid: ExprId,
        expected: Option<&Ty>,
    ) -> Ty {
        let ty = self.check_expr_expected_inner(ctx, eid, expected);
        self.record_expr_type(eid, &ty);
        ty
    }

    fn check_expr_expected_inner(
        &mut self,
        ctx: &mut FnCtx<'_>,
        eid: ExprId,
        expected: Option<&Ty>,
    ) -> Ty {
        let span = self.module.arena.expr_span(eid);
        match self.module.arena.expr(eid).clone() {
            Expr::IntLit(_) => Ty::IntLit,
            Expr::FloatLit(raw) => {
                let (numeric, unit_raw) = split_float_lit_unit(&raw);
                let unit = match unit_raw {
                    Some(u) => self.resolve_unit_expr(u, span),
                    None => UnitDim::dimensionless(),
                };
                if matches!(numeric.chars().last(), Some('f' | 'F')) {
                    Ty::Float { bits: 32, unit }
                } else {
                    Ty::FloatLit { unit }
                }
            }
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
            Expr::CharLit(_, _) => Ty::Int {
                signed: false,
                bits: 8,
            },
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
                if name == "result" && ctx.contract_mode != ContractMode::None {
                    if ctx.contract_mode == ContractMode::Ensures {
                        let result_ty = match &ctx.ret {
                            Ty::Void => {
                                self.err(
                                    "DK-E326",
                                    "`result` cannot be used in `ensures(...)` of a `void` function"
                                        .into(),
                                    span,
                                );
                                return Ty::Unknown;
                            }
                            Ty::Result { ok, .. } => {
                                if matches!(ok.as_ref(), Ty::Void) {
                                    self.err(
                                        "DK-E326",
                                        "`result` cannot be used in `ensures(...)` of a `void ! E` function"
                                            .into(),
                                        span,
                                    );
                                    return Ty::Unknown;
                                }
                                ok.as_ref().clone()
                            }
                            other => other.clone(),
                        };
                        if ctx.in_old {
                            self.err(
                                "DK-E326",
                                "`result` cannot be used inside `old(...)`".into(),
                                span,
                            );
                        }
                        return result_ty;
                    }
                    if self.lookup(ctx, "result").is_none() {
                        self.err(
                            "DK-E326",
                            "`result` is only allowed inside `ensures(...)` postconditions".into(),
                            span,
                        );
                        return Ty::Unknown;
                    }
                }
                if let Some(local) = self.lookup(ctx, &name) {
                    if local.is_ghost && !ctx.in_ghost && ctx.contract_mode == ContractMode::None {
                        self.err(
                            "DK-E326",
                            format!("non-ghost code cannot access `ghost` variable `{name}`"),
                            span,
                        );
                    }
                    if ctx.suppress_stale_ident != Some(eid) {
                        if let Some(reg) = ctx.stale_frame_region_of(&name) {
                            let reg = reg.to_string();
                            self.err_fix(
                                "DK-E319",
                                format!(
                                    "cannot use `[Frame]` handle `{name}` after `{reg}.FlipFrame()`"
                                ),
                                span,
                                format!(
                                    "`{name}` belongs to a previous frame of `[Frame]` region `{reg}` and was invalidated by `FlipFrame()`"
                                ),
                                format!(
                                    "spawn a fresh handle after `FlipFrame()` or finish using `{name}` before calling `FlipFrame()`"
                                ),
                            );
                        } else if let Some(reg) = ctx.stale_compact_region_of(&name) {
                            let reg = reg.to_string();
                            self.err_fix(
                                "DK-E503",
                                format!(
                                    "cannot use handle `{name}` to region `{reg}` after `{reg}.Compact()`"
                                ),
                                span,
                                format!(
                                    "`{name}` holds a handle or cursor to `{reg}` that was invalidated by quiescent compaction (`Compact()`)"
                                ),
                                format!(
                                    "finish using `{name}` before calling `{reg}.Compact(...)`, or spawn/assign a fresh handle after compaction"
                                ),
                            );
                        } else if ctx.phase_state_of(&name) == Some(PhaseState::Reclaimed) {
                            self.err_fix(
                                "DK-E321",
                                format!("cannot access region `{name}` after `Reclaim()`"),
                                span,
                                format!("region `{name}` has been reclaimed and its backing memory is no longer accessible"),
                                format!("complete all reads and writes on `{name}` before calling `{name}.Reclaim()`"),
                            );
                        } else if let Some(src_var) =
                            ctx.cursor_source_var_of(&name).map(str::to_string)
                        {
                            if ctx.phase_state_of(&src_var) == Some(PhaseState::Reclaimed) {
                                self.err_fix(
                                    "DK-E321",
                                    format!(
                                        "cannot use handle or cursor `{name}` after its region `{src_var}` was reclaimed"
                                    ),
                                    span,
                                    format!(
                                        "`{name}` references region `{src_var}`, which was reclaimed by `Reclaim()`"
                                    ),
                                    format!("finish using `{name}` before calling `{src_var}.Reclaim()`"),
                                );
                            }
                        }
                    }
                    return local.ty;
                }
                if let Some(ty) = self.const_types.get(&name) {
                    return ty.clone();
                }
                if ctx.in_derived_expr {
                    if matches!(
                        name.as_str(),
                        "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64"
                    ) {
                        return Ty::Unknown;
                    }
                    self.err(
                        "DK-E303",
                        format!(
                            "unknown or non-column identifier `{name}` in `derived` column expression"
                        ),
                        span,
                    );
                    return Ty::Unknown;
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
                        return Ty::Int {
                            signed: false,
                            bits: 32,
                        };
                    }
                }
                let bty = self.check_expr(ctx, base);
                match &bty {
                    Ty::Cursor { region } => {
                        if fname == "Tag" {
                            return Ty::Enum(format!("{region}Tag"));
                        }
                        if fname == "Slot" {
                            return Ty::Int {
                                signed: false,
                                bits: 32,
                            };
                        }
                        if let Some(col) = self.column_ty(ctx, region, &fname) {
                            if self.is_ghost_column_on(ctx, region, &fname)
                                && !ctx.in_ghost
                                && ctx.contract_mode == ContractMode::None
                            {
                                self.err(
                                    "DK-E326",
                                    format!(
                                        "non-ghost code cannot access `ghost` column `{region}.{fname}`"
                                    ),
                                    span,
                                );
                            }
                            return col;
                        }
                        if let Some(grad_ty) = crate::autodiff_tensor::try_check_cursor_grad_field(
                            self, region, &fname, span,
                        ) {
                            return grad_ty;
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
                    Ty::Region(_)
                        if matches!(fname.as_str(), "LiveCount" | "Capacity" | "RetiredCount") =>
                    {
                        Ty::Int {
                            signed: false,
                            bits: 32,
                        }
                    }
                    Ty::Region(rname) if fname == "DeltaCount" => {
                        if !self
                            .regions
                            .get(rname)
                            .is_some_and(|info| info.is_append_delta)
                        {
                            self.err(
                                "DK-E308",
                                format!(
                                    "region `{rname}` has no property `DeltaCount` (requires `[AppendDelta]`)"
                                ),
                                span,
                            );
                        }
                        Ty::Int {
                            signed: false,
                            bits: 32,
                        }
                    }
                    Ty::ChunkRange(_) if fname == "Len" => Ty::Int {
                        signed: false,
                        bits: 32,
                    },
                    Ty::SliceBuilder(_) if matches!(fname.as_str(), "Len" | "Capacity") => {
                        Ty::Int {
                            signed: false,
                            bits: 32,
                        }
                    }
                    Ty::Channel { region, cap_raw } => {
                        crate::par_reduce_chan::check_channel_field_access(
                            self, region, cap_raw, &fname, span,
                        )
                    }
                    Ty::Text if fname == "Count" => Ty::Int {
                        signed: false,
                        bits: 32,
                    },
                    Ty::Arena if fname == "UsedBytes" || fname == "CapacityBytes" => Ty::Int {
                        signed: false,
                        bits: 32,
                    },
                    Ty::Span { .. } if fname == "Len" => Ty::Int {
                        signed: false,
                        bits: 32,
                    },
                    Ty::Id { .. }
                    | Ty::ProvenId { .. }
                    | Ty::OwnedId { .. }
                    | Ty::OwnedProto { .. }
                    | Ty::Int { .. }
                    | Ty::IntLit
                        if fname == "Slot" =>
                    {
                        Ty::Int {
                            signed: false,
                            bits: 32,
                        }
                    }
                    Ty::IntLit if fname == "KB" || fname == "MB" => Ty::Int {
                        signed: false,
                        bits: 32,
                    },
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        // Allow method names to be typed later at the call site.
                        let _ = other;
                        Ty::Unknown
                    }
                }
            }
            Expr::OptionalField { base, field } => {
                let fname = self.module.arena.text.resolve(field).to_string();
                let bty = self.check_expr(ctx, base);
                match bty {
                    Ty::Optional(inner) => match inner.as_ref() {
                        Ty::Cursor { region } => {
                            let field_ty = if fname == "Tag" {
                                Ty::Enum(format!("{region}Tag"))
                            } else if fname == "Slot" {
                                Ty::Int {
                                    signed: false,
                                    bits: 32,
                                }
                            } else if let Some(col) = self.column_ty(ctx, region, &fname) {
                                if self.is_ghost_column_on(ctx, region, &fname)
                                    && !ctx.in_ghost
                                    && ctx.contract_mode == ContractMode::None
                                {
                                    self.err(
                                        "DK-E326",
                                        format!(
                                            "non-ghost code cannot access `ghost` column `{region}.{fname}`"
                                        ),
                                        span,
                                    );
                                }
                                col
                            } else if let Some(grad_ty) =
                                crate::autodiff_tensor::try_check_cursor_grad_field(
                                    self, region, &fname, span,
                                )
                            {
                                grad_ty
                            } else {
                                self.err_fix(
                                    "DK-E308",
                                    format!("region `{region}` has no column `{fname}`"),
                                    span,
                                    format!("use a column declared on `{region}`"),
                                    format!(
                                        "replace `{fname}` with a column that exists on `{region}`"
                                    ),
                                );
                                return Ty::Optional(Box::new(Ty::Unknown));
                            };
                            if matches!(field_ty, Ty::Optional(_)) {
                                field_ty
                            } else {
                                Ty::Optional(Box::new(field_ty))
                            }
                        }
                        Ty::Struct(sname) => {
                            let Some(field_ty) = self
                                .structs
                                .get(sname)
                                .and_then(|fields| fields.get(&fname))
                                .cloned()
                            else {
                                self.err(
                                    "DK-E308",
                                    format!("struct `{sname}` has no field `{fname}`"),
                                    span,
                                );
                                return Ty::Optional(Box::new(Ty::Unknown));
                            };
                            if matches!(field_ty, Ty::Optional(_)) {
                                field_ty
                            } else {
                                Ty::Optional(Box::new(field_ty))
                            }
                        }
                        Ty::Unknown => Ty::Optional(Box::new(Ty::Unknown)),
                        other => {
                            self.err(
                                "DK-E303",
                                format!(
                                    "optional field access `?.{fname}` requires an optional cursor or struct, found `{}?`",
                                    other.display()
                                ),
                                span,
                            );
                            Ty::Unknown
                        }
                    },
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.err(
                            "DK-E303",
                            format!(
                                "optional field access `?.{fname}` requires an optional receiver, found `{}`",
                                other.display()
                            ),
                            span,
                        );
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
                let bty = self.check_expr(ctx, base);
                let idx_ty = self.check_expr(ctx, bit);
                if let Ty::Region(region) = bty {
                    let handle_region = match &idx_ty {
                        Ty::Id { region: hr }
                        | Ty::ProvenId { region: hr }
                        | Ty::OwnedId { region: hr }
                        | Ty::OwnedProto { region: hr, .. } => Some(hr.as_str()),
                        Ty::Unknown => None,
                        _ => {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "region index on `{region}` requires `Id<{region}>` or `ProvenId<{region}>`, found `{}`",
                                    idx_ty.display()
                                ),
                                self.module.arena.expr_span(bit),
                                format!("index `{region}` with a proven handle for `{region}`"),
                                format!("use a `ProvenId<{region}>` or validated `Id<{region}>`"),
                            );
                            return Ty::Cursor { region };
                        }
                    };
                    if let Some(hr) = handle_region {
                        let base_phase = extract_ident_var_name(self.module, base)
                            .and_then(|v| ctx.phase_state_of(&v));
                        let base_is_frozen = base_phase == Some(PhaseState::Frozen);
                        let base_is_reclaimed = base_phase == Some(PhaseState::Reclaimed);
                        if !hr.is_empty() && hr != region {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "cannot index region `{region}` with handle of type `{}`",
                                    idx_ty.display()
                                ),
                                self.module.arena.expr_span(bit),
                                format!("use a handle belonging to region `{region}`"),
                                format!("pass a `ProvenId<{region}>` or `Id<{region}>`"),
                            );
                        } else if !base_is_frozen
                            && !base_is_reclaimed
                            && ctx.contract_mode == ContractMode::None
                            && !ctx.in_ghost
                            && !self.expr_is_proven_for_region(ctx, bit, &region)
                            && !self.expr_uses_stale_frame_handle(ctx, bit)
                            && !self.expr_uses_stale_compact_handle(ctx, bit)
                        {
                            let hlabel = expr_label(self.module, bit);
                            let rlabel = expr_label(self.module, base);
                            self.err_fix(
                                "DK-E318",
                                format!(
                                    "handle `{hlabel}` is not proven live for direct index `{rlabel}[{hlabel}]` on region `{region}`"
                                ),
                                span,
                                "validate with `TryGet(id, out var e)` or `with (var e = r.Get(id))` in an `S-`-free scope, or mark the region `[Monotonic]`",
                                format!("with (var e = {rlabel}.Get({hlabel})) {{ ... }}"),
                            );
                        }
                    }
                    Ty::Cursor { region }
                } else if let Ty::Span { elem, .. } = bty {
                    let u32_ty = Ty::Int {
                        signed: false,
                        bits: 32,
                    };
                    if !self.compatible_expr(&u32_ty, &idx_ty, bit) {
                        self.err_fix(
                            "DK-E303",
                            format!("span index must be `u32`, found `{}`", idx_ty.display()),
                            self.module.arena.expr_span(bit),
                            "index `Span<T>` / `ReadOnlySpan<T>` with a `u32` index",
                            "convert the index with `.ProvenTo<u32>()` or `.ClampTo<u32>()`",
                        );
                    }
                    *elem
                } else {
                    Ty::Bool
                }
            }
            Expr::BitSlice { base, hi, lo } => {
                self.check_expr(ctx, base);
                self.check_expr(ctx, hi);
                self.check_expr(ctx, lo);
                Ty::Int {
                    signed: false,
                    bits: 32,
                }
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
                        } else if matches!(rt, Ty::Optional(_)) {
                            let opt_expected = Ty::Optional(inner.clone());
                            if !self.compatible_expr_in_ctx(ctx, &opt_expected, &rt, rhs) {
                                self.err(
                                    self.mismatch_code_expr(ctx, &opt_expected, &rt, rhs),
                                    format!(
                                        "`??` fallback type `{}` does not match `{}`",
                                        rt.display(),
                                        opt_expected.display()
                                    ),
                                    span,
                                );
                            }
                            opt_expected
                        } else {
                            if !self.compatible_expr_in_ctx(ctx, &inner, &rt, rhs) {
                                self.err(
                                    self.mismatch_code_expr(ctx, &inner, &rt, rhs),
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
                        if !self.compatible_operands_in_ctx(ctx, &lt, &rt, lhs, rhs) {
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
                    BinaryOp::Implies => {
                        if ctx.contract_mode == ContractMode::None {
                            self.err(
                                "DK-E326",
                                "`=>` implication operator is only allowed inside specification contracts (`requires`/`ensures`/`invariant`)"
                                    .into(),
                                span,
                            );
                        }
                        if !matches!(lt, Ty::Bool | Ty::Unknown)
                            || !matches!(rt, Ty::Bool | Ty::Unknown)
                        {
                            self.err(
                                "DK-E326",
                                format!(
                                    "`=>` implication requires `bool` operands, found `{}` and `{}`",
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
                        } else if !self.compatible_operands_in_ctx(ctx, &lt, &rt, lhs, rhs) {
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
            Expr::Call { callee, args } => self.check_call(ctx, eid, callee, &args, expected, span),
            Expr::StructLit {
                ty_name, fields, ..
            } => self.check_struct_lit(ctx, eid, ty_name, &fields, expected, span),
            Expr::Switch { scrutinee, arms } => {
                self.check_switch_expr(ctx, eid, scrutinee, &arms, expected, span)
            }
            Expr::Try(inner) => {
                if ctx.contract_mode != ContractMode::None {
                    self.err(
                        "DK-E326",
                        "`?` error propagation is forbidden inside specification contracts".into(),
                        span,
                    );
                    let _ = self.check_expr(ctx, inner);
                    return Ty::Unknown;
                }
                if ctx.in_ghost && !ctx.in_ghost_fn {
                    self.err(
                        "DK-E326",
                        "`?` error propagation cannot escape a `ghost` block into non-ghost control flow"
                            .into(),
                        span,
                    );
                    let _ = self.check_expr(ctx, inner);
                    return Ty::Unknown;
                }
                if ctx.in_derived_expr {
                    self.err(
                        "DK-E303",
                        "`?` error propagation is forbidden inside pure `derived` column expressions"
                            .into(),
                        span,
                    );
                    return Ty::Unknown;
                }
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
                if ctx.contract_mode != ContractMode::None {
                    self.err(
                        "DK-E326",
                        "`out var` is forbidden inside specification contracts".into(),
                        span,
                    );
                    return Ty::Unknown;
                }
                if ctx.in_derived_expr {
                    self.err(
                        "DK-E303",
                        "`out var` is forbidden inside pure `derived` column expressions".into(),
                        span,
                    );
                    return Ty::Unknown;
                }
                let name = self.module.arena.text.resolve(sym).to_string();
                // Bound by the enclosing TryGet if/pattern; type is filled when the
                // cursor is used. Accept as unknown here.
                let _ = name;
                Ty::Unknown
            }
            Expr::Ref(inner) => {
                let inner_ty = self.check_expr_expected(ctx, inner, expected);
                if ctx.contract_mode != ContractMode::None {
                    self.err(
                        "DK-E326",
                        "`ref` mutation is forbidden inside specification contracts".into(),
                        span,
                    );
                    return inner_ty;
                }
                self.err_fix(
                    "DK-E303",
                    "`ref` modifier is only allowed for `ref` parameters, `Compact(ref ...)`, or `PageFlipSwap(ref ...)` arguments"
                        .into(),
                    span,
                    "remove `ref` unless the callee parameter is declared `ref` or you are calling `Compact(ref ...)` / `PageFlipSwap(ref ...)`",
                    format!("pass `{}` without `ref`", expr_label(self.module, inner)),
                );
                inner_ty
            }
            Expr::Move(inner) => {
                if ctx.contract_mode != ContractMode::None {
                    self.err(
                        "DK-E326",
                        "`move` ownership transfer is forbidden inside specification contracts"
                            .into(),
                        span,
                    );
                    return self.check_expr_expected(ctx, inner, expected);
                }
                if ctx.in_derived_expr {
                    self.err(
                        "DK-E303",
                        "`move` is forbidden inside pure `derived` column expressions".into(),
                        span,
                    );
                    return Ty::Unknown;
                }
                let inner_ty = self.check_expr_expected(ctx, inner, expected);
                let mut inner_u = inner;
                while let Expr::Grouped(g) = self.module.arena.expr(inner_u) {
                    inner_u = *g;
                }
                let inner_ident = match self.module.arena.expr(inner_u) {
                    Expr::Ident(sym) => Some(*sym),
                    _ => None,
                };
                if let Some(sym) = inner_ident {
                    let name = self.module.arena.text.resolve(sym).to_string();
                    if let Some(local) = self.lookup(ctx, &name) {
                        if ctx.in_ghost && !local.is_ghost {
                            self.err(
                                "DK-E326",
                                format!("`ghost` code cannot `move` non-ghost variable `{name}`"),
                                span,
                            );
                        } else if local.is_constant {
                            self.err_fix(
                                "DK-E306",
                                format!("cannot `move` immutable constant `{name}`"),
                                span,
                                "constants cannot be moved out of",
                                format!("copy `{name}` without `move`"),
                            );
                        } else if matches!(local.mode, ParamMode::In) {
                            self.err_fix(
                                "DK-E306",
                                format!("cannot `move` read-only `in` parameter `{name}`"),
                                span,
                                format!(
                                    "`{name}` is borrowed `in`; ownership transfer requires a mutable or `move` parameter"
                                ),
                                format!("change `in` on `{name}` to `move`"),
                            );
                        }
                    } else if self.const_types.contains_key(&name) {
                        self.err_fix(
                            "DK-E306",
                            format!("cannot `move` module constant `{name}`"),
                            span,
                            "module constants cannot be moved",
                            format!("use `{name}` without `move`"),
                        );
                    }
                } else if !is_lvalue_expr(self.module, inner_u) && !self.is_affine_ty(&inner_ty) {
                    self.err_fix(
                        "DK-E303",
                        "`move` requires an assignable local variable or affine value".into(),
                        span,
                        "bind the value to a mutable local variable before moving it",
                        format!("var tmp = {}; move tmp", expr_label(self.module, inner_u)),
                    );
                }
                inner_ty
            }
            Expr::IsPattern {
                scrutinee,
                kind,
                binding,
            } => {
                let sty = self.check_expr(ctx, scrutinee);
                let scrutinee_stale = self.expr_uses_stale_frame_handle(ctx, scrutinee);
                let scrutinee_compact_stale = self.expr_uses_stale_compact_handle(ctx, scrutinee);
                let scrutinee_any_stale = scrutinee_stale || scrutinee_compact_stale;
                let opt_proven_region = if matches!(kind, PatternKind::Some) {
                    self.scrutinee_opt_proven_region(ctx, scrutinee, &sty, scrutinee_any_stale)
                } else {
                    None
                };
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
                    let proven_region = if matches!(kind, PatternKind::Some) {
                        opt_proven_region
                    } else if let Ty::ProvenId { region } = &bty {
                        (!region.is_empty() && !scrutinee_any_stale).then(|| region.clone())
                    } else {
                        None
                    };
                    let b_frame_regs = self.frame_handle_regions_of_ty(&bty);
                    let b_compact_regs = self.compact_handle_regions_of_ty(&bty);
                    ctx.scopes.last_mut().unwrap().insert(
                        bname.clone(),
                        Local {
                            ty: bty,
                            mode: ParamMode::Default,
                            mutable_region: true,
                            is_constant: false,
                            const_value: None,
                            is_ghost: ctx.in_ghost,
                        },
                    );
                    ctx.reset_current_scope_handle_state(&bname);
                    if let Some(region) = proven_region {
                        ctx.mark_proven_in_current_scope(bname.clone(), region);
                    }
                    if !b_frame_regs.is_empty() {
                        if scrutinee_stale {
                            ctx.mark_frame_handles_stale_in_current_scope(
                                bname.clone(),
                                b_frame_regs,
                            );
                        } else {
                            ctx.mark_frame_handles_in_current_scope(bname.clone(), b_frame_regs);
                        }
                    }
                    if !b_compact_regs.is_empty() {
                        if scrutinee_compact_stale {
                            ctx.mark_compact_handles_stale_in_current_scope(bname, b_compact_regs);
                        } else {
                            ctx.mark_compact_handles_in_current_scope(bname, b_compact_regs);
                        }
                    }
                }
                Ty::Bool
            }
            Expr::Query { source, stages } => {
                crate::fusion_query::check_query_expr(self, ctx, eid, source, &stages, span)
            }
            Expr::Lambda { params, body } => {
                if ctx.contract_mode != ContractMode::None {
                    self.err(
                        "DK-E326",
                        "closures are forbidden inside specification contracts".into(),
                        span,
                    );
                    return Ty::Unknown;
                }
                if ctx.in_derived_expr {
                    self.err(
                        "DK-E303",
                        "closures are forbidden inside pure `derived` column expressions".into(),
                        span,
                    );
                    return Ty::Unknown;
                }
                self.check_lambda_expr(ctx, eid, &params, &body, expected, span)
            }
            Expr::OkVal(inner) => {
                if inner.is_none() && ctx.contract_mode == ContractMode::Ensures {
                    if ctx.in_old {
                        self.err(
                            "DK-E326",
                            "`ok` postcondition predicate cannot be used inside `old(...)`".into(),
                            span,
                        );
                        return Ty::Bool;
                    }
                    if matches!(ctx.ret, Ty::Result { .. }) {
                        return Ty::Bool;
                    }
                    self.err(
                        "DK-E326",
                        "bare `ok` in `ensures(...)` requires a `T ! E` Result return type".into(),
                        span,
                    );
                    return Ty::Unknown;
                }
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
        eid: ExprId,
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
        let (captured_active, captured_stale) =
            self.collect_lambda_captured_frame_regions(ctx, params, body);
        if !captured_active.is_empty() {
            ctx.expr_frame_regions.insert(eid, captured_active);
        }
        if !captured_stale.is_empty() {
            ctx.expr_stale_frame_regions.insert(eid, captured_stale);
        }
        let (captured_compact_active, captured_compact_stale) =
            self.collect_lambda_captured_compact_regions(ctx, params, body);
        if !captured_compact_active.is_empty() {
            ctx.expr_compact_regions
                .insert(eid, captured_compact_active);
        }
        if !captured_compact_stale.is_empty() {
            ctx.expr_stale_compact_regions
                .insert(eid, captured_compact_stale);
        }
        let mut resolved_params = Vec::with_capacity(params.len());
        let mut seen_params = BTreeSet::new();
        let saved_outer_frame = ctx.frame_handles.clone();
        let saved_outer_stale = ctx.stale_frame_handles.clone();
        let saved_outer_compact = ctx.compact_handles.clone();
        let saved_outer_compact_stale = ctx.stale_compact_handles.clone();
        let saved_deferred_compact_uses = std::mem::take(&mut ctx.deferred_compact_uses);
        ctx.deferred_compact_uses.push(BTreeMap::new());
        let saved_loop_exits = std::mem::take(&mut ctx.loop_exits);
        let saved_out_ref_params = std::mem::take(&mut ctx.out_ref_params);
        let saved_active_snapshots = std::mem::take(&mut ctx.active_snapshots);
        ctx.push_scope();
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
                if let Some(region) =
                    proven_id_region_of_ty(&pty).or_else(|| owned_id_region_of_ty(&pty))
                {
                    ctx.mark_proven_in_current_scope(pname.clone(), region.to_string());
                }
                let p_frame_regs = self.frame_handle_regions_of_ty(&pty);
                let p_compact_regs = self.compact_handle_regions_of_ty(&pty);
                ctx.scopes.last_mut().unwrap().insert(
                    pname.clone(),
                    Local {
                        ty: pty.clone(),
                        mode: ParamMode::Default,
                        mutable_region: true,
                        is_constant: false,
                        const_value: None,
                        is_ghost: ctx.in_ghost,
                    },
                );
                if !p_frame_regs.is_empty() {
                    ctx.mark_frame_handles_in_current_scope(pname.clone(), p_frame_regs);
                }
                if !p_compact_regs.is_empty() {
                    ctx.mark_compact_handles_in_current_scope(pname, p_compact_regs);
                }
            }
            resolved_params.push(pty);
        }

        let lambda_destroys = match body {
            LambdaBody::Expr(expr_id) => self.expr_destroyed_regions(ctx, *expr_id),
            LambdaBody::Block(stmts) => self.stmts_destroyed_regions(ctx, stmts),
        };
        for reg in lambda_destroys {
            ctx.invalidate_region(&reg);
        }
        let lambda_flips = match body {
            LambdaBody::Expr(expr_id) => self.expr_flipped_regions(ctx, *expr_id),
            LambdaBody::Block(stmts) => self.stmts_flipped_regions(ctx, stmts),
        };
        for reg in lambda_flips {
            ctx.flip_frame_region(&reg);
        }
        let lambda_compacts = match body {
            LambdaBody::Expr(expr_id) => self.expr_compacted_regions(ctx, *expr_id),
            LambdaBody::Block(stmts) => self.stmts_compacted_regions(ctx, stmts),
        };
        if !lambda_compacts.is_empty() {
            ctx.expr_lambda_compacts
                .insert(eid, lambda_compacts.clone());
        }
        for reg in lambda_compacts {
            ctx.compact_region(&reg);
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
                    if !self.compatible_expr_in_ctx(ctx, er, &bty, *expr_id) {
                        self.err(
                            self.mismatch_code_expr(ctx, er, &bty, *expr_id),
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
                    Ty::Int {
                        signed: is_neg,
                        bits: 64,
                    }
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
        ctx.pop_scope();
        ctx.frame_handles = saved_outer_frame;
        ctx.stale_frame_handles = saved_outer_stale;
        ctx.compact_handles = saved_outer_compact;
        ctx.stale_compact_handles = saved_outer_compact_stale;
        ctx.deferred_compact_uses = saved_deferred_compact_uses;
        ctx.loop_exits = saved_loop_exits;
        ctx.out_ref_params = saved_out_ref_params;
        ctx.active_snapshots = saved_active_snapshots;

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
                    if !self.compatible_expr_in_ctx(ctx, fty, &vty, val) {
                        let code = self.mismatch_code_expr(ctx, fty, &vty, val);
                        let repair = if code == "DK-E318" {
                            type_repair("DK-E318", "")
                        } else {
                            format!("{fname} = {}", default_literal(fty))
                        };
                        self.err_fix(
                            code,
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
                            repair,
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

    fn scrutinee_opt_proven_region(
        &self,
        ctx: &FnCtx<'_>,
        scrutinee: ExprId,
        sty: &Ty,
        scrutinee_stale: bool,
    ) -> Option<String> {
        if scrutinee_stale {
            return None;
        }
        let Ty::Optional(inner) = sty else {
            return None;
        };
        match inner.as_ref() {
            Ty::Id { region }
            | Ty::ProvenId { region }
            | Ty::OwnedId { region }
            | Ty::OwnedProto { region, .. }
                if !region.is_empty()
                    && self.expr_opt_payload_is_proven_for_region(ctx, scrutinee, region) =>
            {
                Some(region.clone())
            }
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_switch_pattern(
        &mut self,
        ctx: &mut FnCtx<'_>,
        sty: &Ty,
        pattern: &SwitchPattern,
        span: Span,
        scrutinee_stale: bool,
        scrutinee_compact_stale: bool,
        scrutinee_opt_proven_region: Option<&str>,
    ) {
        let scrutinee_any_stale = scrutinee_stale || scrutinee_compact_stale;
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
                    if let Some(region) = scrutinee_opt_proven_region {
                        ctx.mark_proven_in_current_scope(bname.clone(), region.to_string());
                    }
                    let b_frame_regs = self.frame_handle_regions_of_ty(&inner_ty);
                    let b_compact_regs = self.compact_handle_regions_of_ty(&inner_ty);
                    ctx.scopes.last_mut().unwrap().insert(
                        bname.clone(),
                        Local {
                            ty: inner_ty,
                            mode: ParamMode::Default,
                            mutable_region: true,
                            is_constant: false,
                            const_value: None,
                            is_ghost: ctx.in_ghost,
                        },
                    );
                    if !b_frame_regs.is_empty() {
                        if scrutinee_stale {
                            ctx.mark_frame_handles_stale_in_current_scope(
                                bname.clone(),
                                b_frame_regs,
                            );
                        } else {
                            ctx.mark_frame_handles_in_current_scope(bname.clone(), b_frame_regs);
                        }
                    }
                    if !b_compact_regs.is_empty() {
                        if scrutinee_compact_stale {
                            ctx.mark_compact_handles_stale_in_current_scope(bname, b_compact_regs);
                        } else {
                            ctx.mark_compact_handles_in_current_scope(bname, b_compact_regs);
                        }
                    }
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
                    if let Ty::ProvenId { region } = &ok_ty {
                        if !region.is_empty() && !scrutinee_any_stale {
                            ctx.mark_proven_in_current_scope(bname.clone(), region.clone());
                        }
                    }
                    let b_frame_regs = self.frame_handle_regions_of_ty(&ok_ty);
                    let b_compact_regs = self.compact_handle_regions_of_ty(&ok_ty);
                    ctx.scopes.last_mut().unwrap().insert(
                        bname.clone(),
                        Local {
                            ty: ok_ty,
                            mode: ParamMode::Default,
                            mutable_region: true,
                            is_constant: false,
                            const_value: None,
                            is_ghost: ctx.in_ghost,
                        },
                    );
                    if !b_frame_regs.is_empty() {
                        if scrutinee_stale {
                            ctx.mark_frame_handles_stale_in_current_scope(
                                bname.clone(),
                                b_frame_regs,
                            );
                        } else {
                            ctx.mark_frame_handles_in_current_scope(bname.clone(), b_frame_regs);
                        }
                    }
                    if !b_compact_regs.is_empty() {
                        if scrutinee_compact_stale {
                            ctx.mark_compact_handles_stale_in_current_scope(bname, b_compact_regs);
                        } else {
                            ctx.mark_compact_handles_in_current_scope(bname, b_compact_regs);
                        }
                    }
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
                    if let Ty::ProvenId { region } = &err_ty {
                        if !region.is_empty() && !scrutinee_any_stale {
                            ctx.mark_proven_in_current_scope(bname.clone(), region.clone());
                        }
                    }
                    let b_frame_regs = self.frame_handle_regions_of_ty(&err_ty);
                    let b_compact_regs = self.compact_handle_regions_of_ty(&err_ty);
                    ctx.scopes.last_mut().unwrap().insert(
                        bname.clone(),
                        Local {
                            ty: err_ty,
                            mode: ParamMode::Default,
                            mutable_region: true,
                            is_constant: false,
                            const_value: None,
                            is_ghost: ctx.in_ghost,
                        },
                    );
                    if !b_frame_regs.is_empty() {
                        if scrutinee_stale {
                            ctx.mark_frame_handles_stale_in_current_scope(
                                bname.clone(),
                                b_frame_regs,
                            );
                        } else {
                            ctx.mark_frame_handles_in_current_scope(bname.clone(), b_frame_regs);
                        }
                    }
                    if !b_compact_regs.is_empty() {
                        if scrutinee_compact_stale {
                            ctx.mark_compact_handles_stale_in_current_scope(bname, b_compact_regs);
                        } else {
                            ctx.mark_compact_handles_in_current_scope(bname, b_compact_regs);
                        }
                    }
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
                    if !self.compatible_expr_in_ctx(ctx, sty, &pty, *pat) {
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

    fn unify_arm_types(
        &self,
        ctx: &FnCtx<'_>,
        acc: &Ty,
        arm_ty: &Ty,
        arm_expr: ExprId,
        has_expected: bool,
    ) -> Option<Ty> {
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
            (Ty::ProvenId { region: a }, Ty::Id { region: b }) if a == b => {
                if self.expr_is_proven_for_region(ctx, arm_expr, a) {
                    Some(acc.clone())
                } else if !has_expected {
                    Some(Ty::Id { region: a.clone() })
                } else {
                    None
                }
            }
            (Ty::Id { region: a }, Ty::ProvenId { region: b }) if a == b => {
                Some(Ty::Id { region: a.clone() })
            }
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
                if let (Ty::ProvenId { region: ra }, Ty::Id { region: rb }) =
                    (a.as_ref(), b.as_ref())
                {
                    if ra == rb {
                        return if self.expr_opt_payload_is_proven_for_region(ctx, arm_expr, ra) {
                            Some(acc.clone())
                        } else if !has_expected {
                            Some(Ty::Optional(Box::new(Ty::Id { region: ra.clone() })))
                        } else {
                            None
                        };
                    }
                }
                let inner = self.unify_arm_types(ctx, a, b, arm_expr, has_expected)?;
                Some(Ty::Optional(Box::new(inner)))
            }
            (Ty::Optional(a), b) => {
                let inner = self.unify_arm_types(ctx, a, b, arm_expr, has_expected)?;
                Some(Ty::Optional(Box::new(inner)))
            }
            (a, Ty::Optional(b)) => {
                let inner = self.unify_arm_types(ctx, a, b, arm_expr, has_expected)?;
                Some(Ty::Optional(Box::new(inner)))
            }
            (
                Ty::Span {
                    elem: ea,
                    readonly: ra,
                },
                Ty::Span {
                    elem: eb,
                    readonly: rb,
                },
            ) if ea == eb => {
                if *ra || !*rb {
                    Some(acc.clone())
                } else if !has_expected {
                    Some(Ty::Span {
                        elem: ea.clone(),
                        readonly: true,
                    })
                } else {
                    None
                }
            }
            (Ty::Result { ok: aok, err: aerr }, Ty::Result { ok: bok, err: berr }) => {
                let ok = self.unify_arm_types(ctx, aok, bok, arm_expr, has_expected)?;
                let err = self.unify_arm_types(ctx, aerr, berr, arm_expr, has_expected)?;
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
        eid: ExprId,
        scrutinee: ExprId,
        arms: &[dekker_front::ast::SwitchExprArm],
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        enum SwitchArmProven {
            Unset,
            AnyNone,
            Region(String),
            NotProven,
        }

        let sty = self.check_expr(ctx, scrutinee);
        let scrutinee_stale = self.expr_uses_stale_frame_handle(ctx, scrutinee);
        let scrutinee_compact_stale = self.expr_uses_stale_compact_handle(ctx, scrutinee);
        let scrutinee_opt_proven_region = self.scrutinee_opt_proven_region(
            ctx,
            scrutinee,
            &sty,
            scrutinee_stale || scrutinee_compact_stale,
        );
        let patterns: Vec<&SwitchPattern> = arms.iter().map(|a| &a.pattern).collect();
        self.check_switch_exhaustiveness_typed(&sty, &patterns, true, span);

        let before_switch = FlowSnapshot::capture(ctx);
        let mut arm_states: Vec<Vec<BTreeMap<String, String>>> = Vec::with_capacity(arms.len());
        let mut arm_frames: Vec<Vec<FrameScopeMap>> = Vec::with_capacity(arms.len());
        let mut arm_stales: Vec<Vec<FrameScopeMap>> = Vec::with_capacity(arms.len());
        let mut arm_compacts: Vec<Vec<FrameScopeMap>> = Vec::with_capacity(arms.len());
        let mut arm_compact_stales: Vec<Vec<FrameScopeMap>> = Vec::with_capacity(arms.len());
        let mut unified = expected.cloned().unwrap_or(Ty::Unknown);
        let mut arm_results: Vec<(ExprId, Ty)> = Vec::with_capacity(arms.len());
        let mut all_arms_proven = SwitchArmProven::Unset;
        let mut all_arms_opt_proven = SwitchArmProven::Unset;
        for arm in arms {
            before_switch.restore(ctx);
            ctx.push_scope();
            self.check_switch_pattern(
                ctx,
                &sty,
                &arm.pattern,
                arm.span,
                scrutinee_stale,
                scrutinee_compact_stale,
                scrutinee_opt_proven_region.as_deref(),
            );
            let hint = if matches!(unified, Ty::Unknown | Ty::IntLit | Ty::FloatLit { .. }) {
                expected
            } else {
                Some(&unified)
            };
            let vty = self.check_expr_expected(ctx, arm.value, hint);
            let invalidated = self.is_invalidated_proven_id(ctx, &unified, &vty, arm.value);
            let unified_next = if invalidated {
                None
            } else {
                self.unify_arm_types(ctx, &unified, &vty, arm.value, expected.is_some())
            };
            if let Some(next) = unified_next {
                unified = next;
            } else {
                self.err(
                    self.mismatch_code_expr(ctx, &unified, &vty, arm.value),
                    format!(
                        "`switch` arm type `{}` does not match expected type `{}`",
                        vty.display(),
                        unified.display()
                    ),
                    self.module.arena.expr_span(arm.value),
                );
            }
            let arm_stale = self.expr_uses_stale_frame_handle(ctx, arm.value)
                || self.expr_uses_stale_compact_handle(ctx, arm.value);
            let arm_non_opt = if arm_stale {
                None
            } else {
                match &vty {
                    Ty::Id { region }
                    | Ty::ProvenId { region }
                    | Ty::OwnedId { region }
                    | Ty::OwnedProto { region, .. }
                        if !region.is_empty()
                            && self.expr_is_proven_for_region(ctx, arm.value, region) =>
                    {
                        Some(region.clone())
                    }
                    _ => None,
                }
            };
            all_arms_proven = match (all_arms_proven, arm_non_opt.clone()) {
                (SwitchArmProven::Unset, Some(r)) => SwitchArmProven::Region(r),
                (SwitchArmProven::Region(prev), Some(r)) if prev == r => {
                    SwitchArmProven::Region(prev)
                }
                _ => SwitchArmProven::NotProven,
            };
            let arm_opt = if arm_stale {
                SwitchArmProven::NotProven
            } else if let Some(r) = arm_non_opt {
                SwitchArmProven::Region(r)
            } else {
                match &vty {
                    Ty::Optional(inner) => match inner.as_ref() {
                        Ty::Unknown => {
                            let mut unwrapped = arm.value;
                            while let Expr::Grouped(g) = self.module.arena.expr(unwrapped) {
                                unwrapped = *g;
                            }
                            if matches!(self.module.arena.expr(unwrapped), Expr::NoneLit) {
                                SwitchArmProven::AnyNone
                            } else {
                                SwitchArmProven::NotProven
                            }
                        }
                        Ty::Id { region }
                        | Ty::ProvenId { region }
                        | Ty::OwnedId { region }
                        | Ty::OwnedProto { region, .. }
                            if !region.is_empty()
                                && self.expr_opt_payload_is_proven_for_region(
                                    ctx, arm.value, region,
                                ) =>
                        {
                            SwitchArmProven::Region(region.clone())
                        }
                        _ => SwitchArmProven::NotProven,
                    },
                    _ => SwitchArmProven::NotProven,
                }
            };
            all_arms_opt_proven = match (all_arms_opt_proven, arm_opt) {
                (SwitchArmProven::Unset, next) => next,
                (SwitchArmProven::AnyNone, SwitchArmProven::AnyNone) => SwitchArmProven::AnyNone,
                (SwitchArmProven::AnyNone, SwitchArmProven::Region(r))
                | (SwitchArmProven::Region(r), SwitchArmProven::AnyNone) => {
                    SwitchArmProven::Region(r)
                }
                (SwitchArmProven::Region(a), SwitchArmProven::Region(b)) if a == b => {
                    SwitchArmProven::Region(a)
                }
                _ => SwitchArmProven::NotProven,
            };
            ctx.pop_scope();
            arm_states.push(ctx.proven_handles.clone());
            arm_frames.push(ctx.frame_handles.clone());
            arm_stales.push(ctx.stale_frame_handles.clone());
            arm_compacts.push(ctx.compact_handles.clone());
            arm_compact_stales.push(ctx.stale_compact_handles.clone());
            arm_results.push((arm.value, vty));
        }
        if let Some(joined) = intersect_proven_many(&arm_states) {
            ctx.proven_handles = joined;
        }
        if let Some(joined_frame) = union_frame_many(&arm_frames) {
            ctx.frame_handles = joined_frame;
        }
        if let Some(joined_stale) = union_frame_many(&arm_stales) {
            ctx.stale_frame_handles = joined_stale;
        }
        if let Some(joined_compact) = union_frame_many(&arm_compacts) {
            ctx.compact_handles = joined_compact;
        }
        if let Some(joined_compact_stale) = union_frame_many(&arm_compact_stales) {
            ctx.stale_compact_handles = joined_compact_stale;
        }
        if let SwitchArmProven::Region(reg) = all_arms_proven {
            ctx.proven_exprs.insert(eid, reg);
        }
        match all_arms_opt_proven {
            SwitchArmProven::Region(reg) => {
                ctx.proven_opt_exprs.insert(eid, reg);
            }
            SwitchArmProven::AnyNone => {
                if let Ty::Optional(inner) = &unified {
                    if let Ty::Id { region }
                    | Ty::ProvenId { region }
                    | Ty::OwnedId { region }
                    | Ty::OwnedProto { region, .. } = inner.as_ref()
                    {
                        if !region.is_empty() {
                            ctx.proven_opt_exprs.insert(eid, region.clone());
                        }
                    }
                }
            }
            SwitchArmProven::Unset | SwitchArmProven::NotProven => {}
        }

        if expected.is_none()
            && matches!(unified, Ty::IntLit)
            && arms
                .iter()
                .any(|a| integer_literal_value(self.module, a.value).is_some_and(|v| v < 0))
        {
            unified = Ty::Int {
                signed: true,
                bits: 64,
            };
        }

        // Re-check earlier literal arms against final concrete unified type (e.g. `case true: 300; case false: u8_val;`).
        if !matches!(unified, Ty::Unknown | Ty::IntLit | Ty::FloatLit { .. }) {
            for (expr, ty) in &arm_results {
                if matches!(ty, Ty::IntLit | Ty::FloatLit { .. })
                    && !self.compatible_expr(&unified, ty, *expr)
                {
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
        call_expr_id: ExprId,
        callee: ExprId,
        args: &[ExprId],
        expected: Option<&Ty>,
        span: Span,
    ) -> Ty {
        if ctx.in_derived_expr {
            return self.check_derived_call(ctx, callee, args, span);
        }
        // Region / Text / Arena / SliceRange / ChunkPool / ChunkRange / SliceBuilder / Channel / type methods
        if let Expr::Field { base, field } = self.module.arena.expr(callee).clone() {
            let method = self.module.arena.text.resolve(field).to_string();
            if let Expr::GenericInst { name, type_args } = self.module.arena.expr(base).clone() {
                let gname = self.module.arena.text.resolve(name).to_string();
                if gname == "Channel" {
                    return crate::par_reduce_chan::check_channel_static_call(
                        self, ctx, &type_args, &method, args, span,
                    );
                }
                if matches!(gname.as_str(), "ChunkPool" | "ChunkRange" | "SliceBuilder") {
                    if type_args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{gname}` expects 1 region type argument, found {}",
                                type_args.len()
                            ),
                            self.module.arena.expr_span(base),
                        );
                        for &a in args {
                            self.check_expr(ctx, a);
                        }
                        return Ty::Unknown;
                    }
                    return self.check_chunk_or_slice_static_call(
                        ctx,
                        &gname,
                        &type_args[0],
                        &method,
                        args,
                        span,
                    );
                }
            }
            if let Expr::Ident(sym) = self.module.arena.expr(base) {
                let bname = self.module.arena.text.resolve(*sym).to_string();
                if let Some(alias) = self.type_aliases.get(&bname).cloned() {
                    if let Some((raw_r, raw_cap)) = alias.base_ty.split_channel() {
                        let type_args = vec![format!("OwnedId<{raw_r}>"), raw_cap.to_string()];
                        return crate::par_reduce_chan::check_channel_static_call(
                            self, ctx, &type_args, &method, args, span,
                        );
                    }
                    if let Some((kind, raw_r)) = alias.base_ty.split_chunk_or_slice_region() {
                        return self.check_chunk_or_slice_static_call(
                            ctx, kind, raw_r, &method, args, span,
                        );
                    }
                }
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
                if self.regions.contains_key(&bname) && method == "OpenPersistent" {
                    if ctx.contract_mode != ContractMode::None || ctx.in_ghost {
                        self.err(
                            "DK-E326",
                            format!(
                                "`{bname}.OpenPersistent` is forbidden inside specification contracts and `ghost` code"
                            ),
                            span,
                        );
                    }
                    if !self
                        .regions
                        .get(&bname)
                        .is_some_and(|info| info.is_persistent)
                    {
                        self.err_fix(
                            "DK-E324",
                            format!(
                                "`{bname}.OpenPersistent` requires `[Persistent]` on region `{bname}`"
                            ),
                            span,
                            format!("annotate `region {bname}` with `[Persistent]`"),
                            format!("[Persistent]\nregion {bname}[...] {{ ... }}"),
                        );
                    }
                    if !ctx.enclosing_caps.contains("Fs") {
                        self.err_fix(
                            "DK-E706",
                            format!(
                                "ambient authority violation: `{bname}.OpenPersistent` requires `[Capability(Fs)]`"
                            ),
                            span,
                            "add `[Capability(Fs)]` to the enclosing function or pipeline",
                            "[Capability(Fs)]",
                        );
                    }
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{bname}.OpenPersistent` expects 1 argument (`str` path), found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let pty = self.check_expr_expected(ctx, args[0], Some(&Ty::Str));
                        if !self.compatible_expr(&Ty::Str, &pty, args[0]) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 1 of `{bname}.OpenPersistent` expects `str`, found `{}`",
                                    pty.display()
                                ),
                                self.module.arena.expr_span(args[0]),
                            );
                        }
                    }
                    return Ty::Region(bname);
                }
                if self.regions.contains_key(&bname) && method == "OpenShared" {
                    if ctx.contract_mode != ContractMode::None || ctx.in_ghost {
                        self.err(
                            "DK-E326",
                            format!(
                                "`{bname}.OpenShared` is forbidden inside specification contracts and `ghost` code"
                            ),
                            span,
                        );
                    }
                    if !self
                        .regions
                        .get(&bname)
                        .is_some_and(|info| info.is_shared_mem)
                    {
                        self.err_fix(
                            "DK-E324",
                            format!(
                                "`{bname}.OpenShared` requires `[SharedMem]` or `[SharedCap]` on region `{bname}`"
                            ),
                            span,
                            format!("annotate `region {bname}` with `[SharedMem]` or `[SharedCap]`"),
                            format!("[SharedMem]\nregion {bname}[...] {{ ... }}"),
                        );
                    }
                    if !ctx.enclosing_caps.contains("Fs") {
                        self.err_fix(
                            "DK-E706",
                            format!(
                                "ambient authority violation: `{bname}.OpenShared` requires `[Capability(Fs)]`"
                            ),
                            span,
                            "add `[Capability(Fs)]` to the enclosing function or pipeline",
                            "[Capability(Fs)]",
                        );
                    }
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{bname}.OpenShared` expects 1 argument (`str` name), found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let nty = self.check_expr_expected(ctx, args[0], Some(&Ty::Str));
                        if !self.compatible_expr(&Ty::Str, &nty, args[0]) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 1 of `{bname}.OpenShared` expects `str`, found `{}`",
                                    nty.display()
                                ),
                                self.module.arena.expr_span(args[0]),
                            );
                        }
                    }
                    return Ty::Region(bname);
                }
                if self.structs.contains_key(&bname)
                    && matches!(method.as_str(), "TryDecode" | "Encode")
                {
                    if ctx.contract_mode != ContractMode::None
                        || (ctx.in_ghost && method == "Encode")
                    {
                        self.err(
                            "DK-E326",
                            format!(
                                "`{bname}.{method}` is forbidden inside specification contracts / `ghost` code"
                            ),
                            span,
                        );
                    }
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
                        let is_u8_span = matches!(
                            &buf_ty,
                            Ty::Span { elem, .. }
                                if matches!(elem.as_ref(), Ty::Int { signed: false, bits: 8 } | Ty::Unknown)
                        );
                        if !matches!(buf_ty, Ty::Arena | Ty::Unknown) && !is_u8_span {
                            self.err(
                                "DK-E303",
                                format!(
                                    "`{bname}.TryDecode` first argument must be `Arena`, `ReadOnlySpan<u8>`, or `Span<u8>`, found `{}`",
                                    buf_ty.display()
                                ),
                                self.module.arena.expr_span(args[0]),
                            );
                        }
                        if args.len() == 3 {
                            let u32_ty = Ty::Int {
                                signed: false,
                                bits: 32,
                            };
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
                                    is_ghost: ctx.in_ghost,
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
                    let is_mut_u8_span = matches!(
                        &buf_ty,
                        Ty::Span { elem, readonly: false }
                            if matches!(elem.as_ref(), Ty::Int { signed: false, bits: 8 } | Ty::Unknown)
                    );
                    let is_ro_u8_span = matches!(
                        &buf_ty,
                        Ty::Span { elem, readonly: true }
                            if matches!(elem.as_ref(), Ty::Int { signed: false, bits: 8 } | Ty::Unknown)
                    );
                    if is_ro_u8_span {
                        self.err(
                            "DK-E306",
                            format!("cannot call `{bname}.Encode` on read-only `ReadOnlySpan<u8>`"),
                            self.module.arena.expr_span(args[0]),
                        );
                    } else if !matches!(buf_ty, Ty::Arena | Ty::Unknown) && !is_mut_u8_span {
                        self.err(
                            "DK-E303",
                            format!(
                                "`{bname}.Encode` first argument must be `Arena` or `Span<u8>`, found `{}`",
                                buf_ty.display()
                            ),
                            self.module.arena.expr_span(args[0]),
                        );
                    } else if matches!(buf_ty, Ty::Arena) {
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
            let is_region_compact = matches!(bty, Ty::Region(_)) && method == "Compact";
            let is_region_page_flip_swap = matches!(bty, Ty::Region(_)) && method == "PageFlipSwap";
            let is_region_migrate_to = matches!(bty, Ty::Region(_)) && method == "MigrateTo";
            let is_region_column_span = matches!(bty, Ty::Region(_)) && method == "ColumnSpan";
            let is_region_sum = matches!(bty, Ty::Region(_)) && method == "Sum";
            let is_region_advise_cold = matches!(bty, Ty::Region(_)) && method == "AdviseCold";
            let is_region_delegate_cap = matches!(bty, Ty::Region(_)) && method == "DelegateCap";
            let is_chunk_pool_ref_arg0 =
                matches!(bty, Ty::ChunkPool(_)) && matches!(method.as_str(), "Push" | "Clear");
            let interned_expected_cols: Option<Vec<Ty>> = match &bty {
                Ty::Region(r) if matches!(method.as_str(), "Intern" | "TryIntern" | "Find") => {
                    self.regions.get(r).map(|info| {
                        info.physical_columns
                            .iter()
                            .map(|(_, ty)| ty.clone())
                            .collect()
                    })
                }
                _ => None,
            };
            let impl_sig = match &bty {
                Ty::Region(target)
                    if !matches!(
                        method.as_str(),
                        "Init"
                            | "Spawn"
                            | "TrySpawn"
                            | "SpawnDefault"
                            | "TrySpawnDefault"
                            | "AcquireOwned"
                            | "TryAcquireOwned"
                            | "Release"
                            | "Destroy"
                            | "FlipFrame"
                            | "Compact"
                            | "ColumnSpan"
                            | "Drop"
                            | "PageFlip"
                            | "PageFlipSwap"
                            | "Get"
                            | "TryGet"
                            | "TryGetAt"
                            | "IsAlive"
                            | "SweepOrphans"
                            | "Rollback"
                            | "Intern"
                            | "TryIntern"
                            | "Find"
                            | "Sum"
                            | "FreezeBase"
                            | "FlushDeltas"
                            | "DiscardDeltas"
                            | "Freeze"
                            | "AdvancePhase"
                            | "Reclaim"
                            | "Sync"
                            | "Commit"
                            | "AdviseCold"
                            | "DelegateCap"
                            | "MigrateTo"
                    ) =>
                {
                    self.implement_method_sig(target, &method)
                }
                Ty::Struct(target) => self.implement_method_sig(target, &method),
                _ => None,
            };
            if let Some(ref isig) = impl_sig {
                if isig.is_ghost && !ctx.in_ghost && ctx.contract_mode == ContractMode::None {
                    self.err(
                        "DK-E326",
                        format!("non-ghost code cannot call `ghost` method `{method}`"),
                        span,
                    );
                }
            }
            if ctx.contract_mode != ContractMode::None || ctx.in_ghost {
                let mutating_call = is_mutating_region_method(&method)
                    || method == "ColumnSpan"
                    || (ctx.contract_mode != ContractMode::None
                        && matches!(method.as_str(), "TryGet" | "TryGetAt"))
                    || (matches!(bty, Ty::Arena | Ty::Text)
                        && matches!(
                            method.as_str(),
                            "Append" | "AppendStr" | "Format" | "Reset" | "Restore" | "Intern"
                        ));
                if mutating_call {
                    let context = if ctx.contract_mode != ContractMode::None {
                        "specification contracts"
                    } else {
                        "`ghost` code"
                    };
                    self.err(
                        "DK-E326",
                        format!("mutating method `{method}` is forbidden inside {context}"),
                        span,
                    );
                } else if let Some(ref isig) = impl_sig {
                    let target_name = match &bty {
                        Ty::Region(t) | Ty::Struct(t) => Some(t.clone()),
                        _ => None,
                    };
                    let impl_impure = target_name.as_ref().is_some_and(|t| {
                        self.impl_is_impure.contains(&(t.clone(), method.clone()))
                    });
                    let has_mut_param = isig.params.iter().any(|(_, _, m)| {
                        matches!(m, ParamMode::Ref | ParamMode::Out | ParamMode::Move)
                    });
                    if !isig.is_ghost
                        && (isig.has_caps
                            || impl_impure
                            || (ctx.contract_mode != ContractMode::None && has_mut_param))
                    {
                        let context = if ctx.contract_mode != ContractMode::None {
                            "specification contracts"
                        } else {
                            "`ghost` code"
                        };
                        self.err(
                            "DK-E326",
                            format!("impure method `{method}` cannot be called inside {context}"),
                            span,
                        );
                    }
                }
            }
            let checked_args: Vec<(ExprId, Ty)> = args
                .iter()
                .enumerate()
                .map(|(idx, &a)| {
                    // out var and `r.ColumnSpan(ColName)` / `r.Sum(ColName)` / `r.AdviseCold(ColName)` column identifier are not value expressions
                    let is_delegate_mode_ident = is_region_delegate_cap
                        && idx == 0
                        && matches!(
                            self.module.arena.expr(a),
                            Expr::Ident(sym)
                                if matches!(self.module.arena.text.resolve(*sym), "Read" | "Write")
                                    && self.lookup(ctx, self.module.arena.text.resolve(*sym)).is_none()
                        );
                    let ty = if ((is_region_column_span || is_region_sum || is_region_advise_cold)
                        && idx == 0
                        && matches!(self.module.arena.expr(a), Expr::Ident(_)))
                        || is_delegate_mode_ident
                    {
                        Ty::Unknown
                    } else if !matches!(self.module.arena.expr(a), Expr::OutVar(_)) {
                        let param_mode = impl_sig
                            .as_ref()
                            .and_then(|s| s.params.get(idx))
                            .map(|(_, _, m)| *m);
                        if is_region_compact || is_region_page_flip_swap || is_region_migrate_to {
                            let ref_inner = match self.module.arena.expr(a) {
                                Expr::Ref(inner) => Some(*inner),
                                _ => None,
                            };
                            if let Some(inner) = ref_inner {
                                if ctx.contract_mode != ContractMode::None {
                                    self.err(
                                        "DK-E326",
                                        "`ref` mutation is forbidden inside specification contracts"
                                            .into(),
                                        self.module.arena.expr_span(a),
                                    );
                                }
                                let t = self.check_expr(ctx, inner);
                                self.record_expr_type(a, &t);
                                t
                            } else {
                                self.check_expr(ctx, a)
                            }
                        } else if (is_chunk_pool_ref_arg0 && idx == 0)
                            || matches!(param_mode, Some(ParamMode::Ref))
                        {
                            let ref_inner = match self.module.arena.expr(a) {
                                Expr::Ref(inner) => Some(*inner),
                                _ => None,
                            };
                            if let Some(inner) = ref_inner {
                                if ctx.contract_mode != ContractMode::None {
                                    self.err(
                                        "DK-E326",
                                        "`ref` mutation is forbidden inside specification contracts"
                                            .into(),
                                        self.module.arena.expr_span(a),
                                    );
                                }
                                if !is_lvalue_expr(self.module, inner) {
                                    self.err_fix(
                                        "DK-E303",
                                        "`ref` argument must be a mutable variable or place".into(),
                                        self.module.arena.expr_span(inner),
                                        "pass a mutable variable, field, or indexed column by `ref`",
                                        "bind the value to a local variable first",
                                    );
                                }
                                let t = self.check_expr(ctx, inner);
                                self.record_expr_type(a, &t);
                                t
                            } else {
                                self.check_expr(ctx, a)
                            }
                        } else if let Some(expected_col) =
                            interned_expected_cols.as_ref().and_then(|v| v.get(idx))
                        {
                            self.check_expr_expected(ctx, a, Some(expected_col))
                        } else {
                            let prev = ctx.allow_interp_expr;
                            let prev_suppress = ctx.suppress_stale_ident;
                            if allow_interp_arg0 && idx == 0 {
                                ctx.allow_interp_expr = Some(a);
                            }
                            if matches!(param_mode, Some(ParamMode::Out)) {
                                let mut u = a;
                                while let Expr::Grouped(inner) = self.module.arena.expr(u) {
                                    u = *inner;
                                }
                                if matches!(self.module.arena.expr(u), Expr::Ident(_)) {
                                    ctx.suppress_stale_ident = Some(u);
                                }
                            }
                            let t = self.check_expr(ctx, a);
                            ctx.allow_interp_expr = prev;
                            ctx.suppress_stale_ident = prev_suppress;
                            t
                        }
                    } else {
                        if ctx.contract_mode != ContractMode::None {
                            self.err(
                                "DK-E326",
                                "`out var` is forbidden inside specification contracts".into(),
                                self.module.arena.expr_span(a),
                            );
                        }
                        Ty::Unknown
                    };
                    (a, ty)
                })
                .collect();
            return self.method_return(ctx, &bty, &method, &checked_args, span, base);
        }

        if let Expr::Ident(sym) = self.module.arena.expr(callee) {
            let name = self.module.arena.text.resolve(*sym).to_string();
            if name == "old"
                && self.lookup(ctx, "old").is_none()
                && !self.functions.contains_key("old")
                && !self.pipelines.contains_key("old")
            {
                if ctx.contract_mode != ContractMode::Ensures {
                    self.err(
                        "DK-E326",
                        "`old(...)` is only allowed inside `ensures(...)` postconditions".into(),
                        span,
                    );
                    for &a in args {
                        self.check_expr(ctx, a);
                    }
                    return Ty::Unknown;
                }
                if ctx.in_old {
                    self.err(
                        "DK-E326",
                        "nested `old(old(...))` is forbidden in `ensures(...)` postconditions"
                            .into(),
                        span,
                    );
                    for &a in args {
                        self.check_expr(ctx, a);
                    }
                    return Ty::Unknown;
                }
                if args.len() != 1 {
                    self.err(
                        "DK-E326",
                        format!(
                            "`old(...)` expects exactly 1 argument, found {}",
                            args.len()
                        ),
                        span,
                    );
                    for &a in args {
                        self.check_expr(ctx, a);
                    }
                    return Ty::Unknown;
                }
                let prev_old = ctx.in_old;
                ctx.in_old = true;
                let inner_ty = self.check_expr_expected(ctx, args[0], expected);
                ctx.in_old = prev_old;
                return inner_ty;
            }
            if let Some(local) = self.lookup(ctx, &name) {
                if let Ty::Fn { params, ret } = local.ty {
                    if ctx.contract_mode != ContractMode::None {
                        self.err(
                            "DK-E326",
                            format!(
                                "closure `{name}` cannot be invoked inside specification contracts"
                            ),
                            span,
                        );
                    } else if ctx.in_ghost && !local.is_ghost {
                        self.err(
                            "DK-E326",
                            format!("`ghost` code cannot invoke non-ghost closure `{name}`"),
                            span,
                        );
                    } else if local.is_ghost && !ctx.in_ghost {
                        self.err(
                            "DK-E326",
                            format!("non-ghost code cannot invoke `ghost` closure `{name}`"),
                            span,
                        );
                    }
                    if let Some(reg) = ctx.stale_frame_region_of(&name) {
                        let reg = reg.to_string();
                        self.err_fix(
                            "DK-E319",
                            format!(
                                "cannot invoke closure `{name}` capturing `[Frame]` handle after `{reg}.FlipFrame()`"
                            ),
                            self.module.arena.expr_span(callee),
                            format!(
                                "`{name}` captured a handle or cursor from `[Frame]` region `{reg}` that was invalidated by `FlipFrame()`"
                            ),
                            format!(
                                "invoke `{name}` before calling `{reg}.FlipFrame()`, or create a fresh closure after `FlipFrame()`"
                            ),
                        );
                    } else if let Some(reg) = ctx.stale_compact_region_of(&name) {
                        let reg = reg.to_string();
                        self.err_fix(
                            "DK-E503",
                            format!(
                                "cannot invoke closure `{name}` capturing handle to `{reg}` after `{reg}.Compact()`"
                            ),
                            self.module.arena.expr_span(callee),
                            format!(
                                "`{name}` captured a handle, cursor, or struct containing a handle to `{reg}` that was invalidated by `Compact()`"
                            ),
                            format!(
                                "invoke `{name}` before calling `{reg}.Compact(...)`, or create a fresh closure after `Compact()`"
                            ),
                        );
                    }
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
                    let mut closure_arg_pairs: Vec<(ExprId, Ty)> = Vec::with_capacity(args.len());
                    for (i, &a) in args.iter().enumerate() {
                        let expected_arg = params.get(i);
                        let at = self.check_expr_expected(ctx, a, expected_arg);
                        self.check_no_compacting_closure_arg(ctx, a, &name);
                        if let Some(exp) = expected_arg {
                            if matches!(exp, Ty::Region(_)) {
                                self.require_mutable_region(ctx, a, self.module.arena.expr_span(a));
                            }
                            if !self.compatible_expr_in_ctx(ctx, exp, &at, a) {
                                self.err(
                                    self.mismatch_code_expr(ctx, exp, &at, a),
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
                        closure_arg_pairs.push((a, at));
                    }
                    self.check_mutable_region_aliasing(ctx, &name, None, &closure_arg_pairs, &[]);
                    let regions_to_invalidate: BTreeSet<String> = ctx
                        .proven_handles
                        .iter()
                        .flat_map(|scope| scope.values().cloned())
                        .filter(|reg| !self.regions.get(reg).is_some_and(|r| r.is_monotonic))
                        .collect();
                    for reg in regions_to_invalidate {
                        ctx.invalidate_region(&reg);
                    }
                    let frame_regions_to_flip: BTreeSet<String> = ctx
                        .frame_handles
                        .iter()
                        .flat_map(|scope| scope.values().flat_map(|regs| regs.iter().cloned()))
                        .chain(
                            ctx.proven_handles
                                .iter()
                                .flat_map(|scope| scope.values().cloned())
                                .filter(|reg| self.is_frame_region(reg)),
                        )
                        .collect();
                    for reg in frame_regions_to_flip {
                        ctx.flip_frame_region(&reg);
                    }
                    for creg in ctx.lambda_compacts_of(&name) {
                        self.apply_compacted_region(ctx, &creg, &name, span);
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
                let is_pipeline = self.pipelines.contains_key(&name);
                if sig.is_ghost && !ctx.in_ghost && ctx.contract_mode == ContractMode::None {
                    self.err(
                        "DK-E326",
                        format!("non-ghost code cannot call `ghost` function `{name}`"),
                        span,
                    );
                }
                if ctx.contract_mode != ContractMode::None || ctx.in_ghost {
                    let context = if ctx.contract_mode != ContractMode::None {
                        "specification contracts"
                    } else {
                        "`ghost` code"
                    };
                    if is_pipeline {
                        self.err(
                            "DK-E326",
                            format!("pipeline `{name}` cannot be called inside {context}"),
                            span,
                        );
                    } else if !sig.is_ghost {
                        if sig.has_caps {
                            self.err(
                                "DK-E326",
                                format!(
                                    "function `{name}` with `[Capability(...)]` cannot be called inside {context}"
                                ),
                                span,
                            );
                        } else if self.fn_is_impure.contains(&name) {
                            self.err(
                                "DK-E326",
                                format!(
                                    "impure function `{name}` cannot be called inside {context}"
                                ),
                                span,
                            );
                        } else if ctx.contract_mode != ContractMode::None
                            && sig.params.iter().any(|(_, _, m)| {
                                matches!(m, ParamMode::Ref | ParamMode::Out | ParamMode::Move)
                            })
                        {
                            self.err(
                                "DK-E326",
                                format!(
                                    "function `{name}` taking `ref`/`out`/`move` parameters cannot be called inside specification contracts"
                                ),
                                span,
                            );
                        }
                    }
                }
                let arg_tys: Vec<Ty> = args
                    .iter()
                    .enumerate()
                    .map(|(i, &a)| {
                        let expected_arg = if sig.type_params.is_empty() {
                            sig.params.get(i).map(|(_, pty, _)| pty)
                        } else {
                            None
                        };
                        let param_mode = sig.params.get(i).map(|(_, _, mode)| *mode);
                        if matches!(param_mode, Some(ParamMode::Ref)) {
                            let ref_inner = match self.module.arena.expr(a) {
                                Expr::Ref(inner) => Some(*inner),
                                _ => None,
                            };
                            if let Some(inner) = ref_inner {
                                if ctx.contract_mode != ContractMode::None {
                                    self.err(
                                        "DK-E326",
                                        "`ref` mutation is forbidden inside specification contracts"
                                            .into(),
                                        self.module.arena.expr_span(a),
                                    );
                                }
                                if !is_lvalue_expr(self.module, inner) {
                                    self.err_fix(
                                        "DK-E303",
                                        "`ref` argument must be a mutable variable or place".into(),
                                        self.module.arena.expr_span(inner),
                                        "pass a mutable variable, field, or indexed column by `ref`",
                                        "bind the value to a local variable first",
                                    );
                                }
                                let t = self.check_expr_expected(ctx, inner, expected_arg);
                                let a_span = self.module.arena.expr_span(a);
                                self.check_ref_column_addressable(ctx, inner, a_span);
                                self.record_expr_type(a, &t);
                                return t;
                            }
                        }
                        let is_out_param = sig.type_params.is_empty()
                            && matches!(param_mode, Some(ParamMode::Out));
                        let prev_suppress = ctx.suppress_stale_ident;
                        if is_out_param {
                            let mut u = a;
                            while let Expr::Grouped(inner) = self.module.arena.expr(u) {
                                u = *inner;
                            }
                            if matches!(self.module.arena.expr(u), Expr::Ident(_)) {
                                ctx.suppress_stale_ident = Some(u);
                            }
                        }
                        let t = self.check_expr_expected(ctx, a, expected_arg);
                        ctx.suppress_stale_ident = prev_suppress;
                        t
                    })
                    .collect();
                let mut out_frame_refreshes: Vec<(String, BTreeSet<String>)> = Vec::new();
                let mut out_compact_refreshes: Vec<(String, BTreeSet<String>)> = Vec::new();
                for &a in args {
                    self.check_no_compacting_closure_arg(ctx, a, &name);
                }
                let fn_arg_pairs: Vec<(ExprId, Ty)> =
                    args.iter().copied().zip(arg_tys.iter().cloned()).collect();
                let fn_param_modes: Vec<ParamMode> =
                    sig.params.iter().map(|(_, _, m)| *m).collect();
                self.check_mutable_region_aliasing(
                    ctx,
                    &name,
                    None,
                    &fn_arg_pairs,
                    &fn_param_modes,
                );
                for (i, (&a, at)) in args.iter().zip(arg_tys.iter()).enumerate() {
                    if matches!(at, Ty::Region(_))
                        && !matches!(sig.params.get(i).map(|(_, _, m)| *m), Some(ParamMode::In))
                    {
                        self.require_active_phased_region(ctx, a, self.module.arena.expr_span(a));
                    }
                }
                for (i, &a) in args.iter().enumerate() {
                    if let Some((_, _, mode)) = sig.params.get(i) {
                        if matches!(mode, ParamMode::Ref | ParamMode::Out) {
                            let a_span = self.module.arena.expr_span(a);
                            self.check_writable(ctx, a, a_span);
                            if !matches!(self.module.arena.expr(a), Expr::Ref(_)) {
                                self.check_ref_column_addressable(ctx, a, a_span);
                            }
                        }
                        if ctx.in_ghost
                            && matches!(mode, ParamMode::Move)
                            && !matches!(self.module.arena.expr(a), Expr::Move(_))
                        {
                            if let Some(aname) = extract_ident_var_name(self.module, a) {
                                if self.lookup(ctx, &aname).is_some_and(|l| !l.is_ghost) {
                                    self.err(
                                        "DK-E326",
                                        format!(
                                            "`ghost` code cannot pass non-ghost variable `{aname}` via `move`"
                                        ),
                                        self.module.arena.expr_span(a),
                                    );
                                }
                            }
                        }
                    }
                }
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
                        if !self.compatible_expr_in_ctx(ctx, &sig.params[i].1, at, a) {
                            let code = self.mismatch_code_expr(ctx, &sig.params[i].1, at, a);
                            let repair = if code == "DK-E318" {
                                type_repair("DK-E318", "")
                            } else {
                                default_literal(&sig.params[i].1)
                            };
                            self.err_fix(
                                code,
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
                                repair,
                            );
                        }
                        if matches!(sig.params[i].2, ParamMode::Ref | ParamMode::Out) {
                            let mut unwrapped_arg = a;
                            while let Expr::Grouped(inner) | Expr::Ref(inner) =
                                self.module.arena.expr(unwrapped_arg)
                            {
                                unwrapped_arg = *inner;
                            }
                            if let Expr::Ident(asym) = self.module.arena.expr(unwrapped_arg) {
                                let aname = self.module.arena.text.resolve(*asym).to_string();
                                ctx.clear_proven_handle(&aname);
                                if let Some(region) = proven_id_region_of_ty(&sig.params[i].1) {
                                    ctx.mark_proven_at_decl_scope(&aname, region.to_string());
                                }
                                if matches!(sig.params[i].2, ParamMode::Out) {
                                    let fregs = self.frame_handle_regions_of_ty(&sig.params[i].1);
                                    if !fregs.is_empty() {
                                        out_frame_refreshes.push((aname.clone(), fregs));
                                    }
                                    let cregs = self.compact_handle_regions_of_ty(&sig.params[i].1);
                                    if !cregs.is_empty() {
                                        out_compact_refreshes.push((aname, cregs));
                                    }
                                }
                            }
                        }
                    }
                }
                let mut remap = BTreeMap::new();
                for (i, at) in arg_tys.iter().enumerate() {
                    if let (Some((_, Ty::Region(preg), _)), Ty::Region(areg)) =
                        (sig.params.get(i), at)
                    {
                        if preg != areg {
                            remap.insert(preg.clone(), areg.clone());
                        }
                    }
                }
                if let Some(destroyed) = self.fn_destroys.get(&name).cloned() {
                    for dreg in destroyed {
                        let mapped = remap.get(&dreg).unwrap_or(&dreg);
                        ctx.invalidate_region(mapped);
                    }
                }
                if let Some(flipped) = self.fn_flips.get(&name).cloned() {
                    for freg in flipped {
                        let mapped = remap.get(&freg).unwrap_or(&freg);
                        ctx.flip_frame_region(mapped);
                    }
                }
                if let Some(compacted) = self.fn_compacts.get(&name).cloned() {
                    for creg in compacted {
                        let mapped = remap.get(&creg).unwrap_or(&creg);
                        self.apply_compacted_region(ctx, mapped, &name, span);
                    }
                }
                if let Some(phase_trs) = self.fn_phase_effects.get(&name).cloned() {
                    for (pidx, tr) in phase_trs {
                        if let Some(&arg) = args.get(pidx) {
                            self.apply_var_phase_transition(ctx, arg, tr);
                        }
                    }
                }
                for (aname, fregs) in out_frame_refreshes {
                    ctx.reported_out_ref_escape.remove(&aname);
                    ctx.mark_frame_handles_fresh_at_decl_scope(&aname, fregs);
                }
                for (aname, cregs) in out_compact_refreshes {
                    ctx.reported_out_ref_compact_escape.remove(&aname);
                    ctx.mark_compact_handles_fresh_at_decl_scope(&aname, cregs);
                }
                crate::poly_effects::check_polymorphic_call_effects(
                    self,
                    ctx,
                    &name,
                    &fn_arg_pairs,
                    span,
                );
                return sig.ret;
            }
            if (ctx.contract_mode != ContractMode::None || ctx.in_ghost) && is_impure_builtin(&name)
            {
                let context = if ctx.contract_mode != ContractMode::None {
                    "specification contracts"
                } else {
                    "`ghost` code"
                };
                self.err(
                    "DK-E326",
                    format!("impure builtin `{name}` cannot be called inside {context}"),
                    span,
                );
            }
            if let Some(p29_ty) = crate::autodiff_tensor::try_check_builtin_call(
                self,
                ctx,
                call_expr_id,
                &name,
                args,
                expected,
                span,
            ) {
                return p29_ty;
            }
            if let Some(crdt_ty) = crate::crdt_perf::try_check_builtin_call(
                self,
                ctx,
                call_expr_id,
                &name,
                args,
                expected,
                span,
            ) {
                return crdt_ty;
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
            self.check_no_compacting_closure_arg(ctx, a, "callee");
        }
        Ty::Unknown
    }

    fn check_derived_call(
        &mut self,
        ctx: &mut FnCtx<'_>,
        callee: ExprId,
        args: &[ExprId],
        span: Span,
    ) -> Ty {
        let math_name = match self.module.arena.expr(callee) {
            Expr::Ident(sym) => Some(self.module.arena.text.resolve(*sym).to_string()),
            Expr::Field { base, field } => {
                if let Expr::Ident(bsym) = self.module.arena.expr(*base) {
                    if self.module.arena.text.resolve(*bsym) == "Math" {
                        Some(self.module.arena.text.resolve(*field).to_string())
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            _ => None,
        };
        let Some(mname) = math_name.filter(|n| {
            matches!(
                n.as_str(),
                "Sqrt"
                    | "Abs"
                    | "Min"
                    | "Max"
                    | "Clamp"
                    | "Floor"
                    | "Ceil"
                    | "Round"
                    | "Sin"
                    | "Cos"
                    | "Tan"
                    | "Exp"
                    | "Log"
                    | "Log2"
                    | "Pow"
                    | "Fma"
            )
        }) else {
            self.err(
                "DK-E303",
                format!(
                    "impure or unsupported call `{}` is forbidden inside `derived` column expression",
                    expr_label(self.module, callee)
                ),
                span,
            );
            return Ty::Unknown;
        };
        let arg_tys: Vec<Ty> = args.iter().map(|&a| self.check_expr(ctx, a)).collect();
        match mname.as_str() {
            "Sqrt" => {
                if args.len() != 1 {
                    self.err(
                        "DK-E304",
                        format!("`Sqrt` expects 1 argument, found {}", args.len()),
                        span,
                    );
                    return Ty::Unknown;
                }
                match &arg_tys[0] {
                    Ty::Float { bits, unit } => match unit.sqrt() {
                        Some(u) => Ty::Float {
                            bits: *bits,
                            unit: u,
                        },
                        None => {
                            self.err(
                                "DK-E312",
                                format!(
                                    "`Sqrt` requires even physical unit exponents, found `{}`",
                                    arg_tys[0].display()
                                ),
                                span,
                            );
                            Ty::Float {
                                bits: *bits,
                                unit: UnitDim::dimensionless(),
                            }
                        }
                    },
                    Ty::FloatLit { unit } => match unit.sqrt() {
                        Some(u) => Ty::FloatLit { unit: u },
                        None => {
                            self.err(
                                "DK-E312",
                                format!(
                                    "`Sqrt` requires even physical unit exponents, found `{}`",
                                    arg_tys[0].display()
                                ),
                                span,
                            );
                            Ty::FloatLit {
                                unit: UnitDim::dimensionless(),
                            }
                        }
                    },
                    Ty::IntLit => Ty::FloatLit {
                        unit: UnitDim::dimensionless(),
                    },
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.err(
                            "DK-E303",
                            format!(
                                "`Sqrt` requires a floating-point argument, found `{}`",
                                other.display()
                            ),
                            self.module.arena.expr_span(args[0]),
                        );
                        Ty::Unknown
                    }
                }
            }
            "Floor" | "Ceil" | "Round" | "Sin" | "Cos" | "Tan" | "Exp" | "Log" | "Log2" => {
                if args.len() != 1 {
                    self.err(
                        "DK-E304",
                        format!("`{mname}` expects 1 argument, found {}", args.len()),
                        span,
                    );
                    return Ty::Unknown;
                }
                match &arg_tys[0] {
                    Ty::Float { .. } | Ty::FloatLit { .. } | Ty::Unknown => arg_tys[0].clone(),
                    Ty::IntLit => Ty::FloatLit {
                        unit: UnitDim::dimensionless(),
                    },
                    other => {
                        self.err(
                            "DK-E303",
                            format!(
                                "`{mname}` requires a floating-point argument, found `{}`",
                                other.display()
                            ),
                            self.module.arena.expr_span(args[0]),
                        );
                        Ty::Unknown
                    }
                }
            }
            "Abs" => {
                if args.len() != 1 {
                    self.err(
                        "DK-E304",
                        format!("`Abs` expects 1 argument, found {}", args.len()),
                        span,
                    );
                    return Ty::Unknown;
                }
                if !is_arithmetic_numeric(&arg_tys[0]) {
                    self.err(
                        "DK-E303",
                        format!(
                            "`Abs` requires a numeric argument, found `{}`",
                            arg_tys[0].display()
                        ),
                        self.module.arena.expr_span(args[0]),
                    );
                    return Ty::Unknown;
                }
                arg_tys[0].clone()
            }
            "Min" | "Max" | "Pow" => {
                if args.len() != 2 {
                    self.err(
                        "DK-E304",
                        format!("`{mname}` expects 2 arguments, found {}", args.len()),
                        span,
                    );
                    return Ty::Unknown;
                }
                let is_pow = mname == "Pow";
                let ok_kind = if is_pow {
                    matches!(
                        arg_tys[0],
                        Ty::Float { .. } | Ty::FloatLit { .. } | Ty::IntLit | Ty::Unknown
                    ) && matches!(
                        arg_tys[1],
                        Ty::Float { .. } | Ty::FloatLit { .. } | Ty::IntLit | Ty::Unknown
                    )
                } else {
                    is_arithmetic_numeric(&arg_tys[0]) && is_arithmetic_numeric(&arg_tys[1])
                };
                if !ok_kind {
                    self.err(
                        "DK-E303",
                        format!(
                            "`{mname}` requires compatible {} arguments, found `{}` and `{}`",
                            if is_pow { "floating-point" } else { "numeric" },
                            arg_tys[0].display(),
                            arg_tys[1].display()
                        ),
                        span,
                    );
                    return Ty::Unknown;
                }
                if !self.compatible_operands_in_ctx(ctx, &arg_tys[0], &arg_tys[1], args[0], args[1])
                {
                    self.err(
                        mismatch_code(&arg_tys[0], &arg_tys[1]),
                        format!(
                            "`{mname}` arguments have incompatible types `{}` and `{}`",
                            arg_tys[0].display(),
                            arg_tys[1].display()
                        ),
                        span,
                    );
                    return Ty::Unknown;
                }
                if matches!(arg_tys[0], Ty::Float { .. } | Ty::Int { .. }) {
                    arg_tys[0].clone()
                } else if matches!(arg_tys[1], Ty::Float { .. } | Ty::Int { .. }) {
                    arg_tys[1].clone()
                } else if is_pow {
                    Ty::FloatLit {
                        unit: UnitDim::dimensionless(),
                    }
                } else {
                    arg_tys[0].clone()
                }
            }
            "Clamp" | "Fma" => {
                if args.len() != 3 {
                    self.err(
                        "DK-E304",
                        format!("`{mname}` expects 3 arguments, found {}", args.len()),
                        span,
                    );
                    return Ty::Unknown;
                }
                let is_fma = mname == "Fma";
                let mut concrete: Option<Ty> = None;
                for (i, ty) in arg_tys.iter().enumerate() {
                    let valid = if is_fma {
                        matches!(
                            ty,
                            Ty::Float { .. } | Ty::FloatLit { .. } | Ty::IntLit | Ty::Unknown
                        )
                    } else {
                        is_arithmetic_numeric(ty)
                    };
                    if !valid {
                        self.err(
                            "DK-E303",
                            format!(
                                "argument {} of `{mname}` requires a {} value, found `{}`",
                                i + 1,
                                if is_fma { "floating-point" } else { "numeric" },
                                ty.display()
                            ),
                            self.module.arena.expr_span(args[i]),
                        );
                        return Ty::Unknown;
                    }
                    if concrete.is_none() && matches!(ty, Ty::Float { .. } | Ty::Int { .. }) {
                        concrete = Some(ty.clone());
                    }
                }
                let unified = concrete.unwrap_or_else(|| arg_tys[0].clone());
                for (i, ty) in arg_tys.iter().enumerate() {
                    if !self.compatible_expr_in_ctx(ctx, &unified, ty, args[i]) {
                        self.err(
                            mismatch_code(&unified, ty),
                            format!(
                                "argument {} of `{mname}` has incompatible type `{}` (expected `{}`)",
                                i + 1,
                                ty.display(),
                                unified.display()
                            ),
                            self.module.arena.expr_span(args[i]),
                        );
                    }
                }
                unified
            }
            _ => Ty::Unknown,
        }
    }

    fn check_chunk_or_slice_static_call(
        &mut self,
        ctx: &mut FnCtx<'_>,
        kind: &str,
        raw_r: &str,
        method: &str,
        args: &[ExprId],
        span: Span,
    ) -> Ty {
        let trimmed_r = raw_r.trim();
        let resolved_r = self
            .type_aliases
            .get(trimmed_r)
            .map_or_else(|| trimmed_r.to_string(), |a| a.base_ty.name.clone());
        if !self.regions.contains_key(&resolved_r) && !ctx.schema_bounds.contains_key(&resolved_r) {
            self.err_fix(
                "DK-E301",
                format!("unknown region `{trimmed_r}` in `{kind}<{trimmed_r}>.{method}`"),
                span,
                "declare the region before constructing a chunk pool, chunk range, or slice builder for it",
                format!("region {trimmed_r}[1] {{ }}"),
            );
        }
        let u32_ty = Ty::Int {
            signed: false,
            bits: 32,
        };
        match (kind, method) {
            ("ChunkPool", "Init") => {
                if args.len() != 1 {
                    self.err(
                        "DK-E304",
                        format!(
                            "`ChunkPool<{resolved_r}>.Init` expects 1 argument (`maxChunks: u32`), found {}",
                            args.len()
                        ),
                        span,
                    );
                } else {
                    let at = self.check_expr_expected(ctx, args[0], Some(&u32_ty));
                    if !self.compatible_expr(&u32_ty, &at, args[0]) {
                        self.err(
                            "DK-E303",
                            format!(
                                "argument 1 of `ChunkPool<{resolved_r}>.Init` expects `u32`, found `{}`",
                                at.display()
                            ),
                            self.module.arena.expr_span(args[0]),
                        );
                    }
                }
                Ty::ChunkPool(resolved_r)
            }
            ("ChunkRange", "Empty") => {
                if !args.is_empty() {
                    self.err(
                        "DK-E304",
                        format!(
                            "`ChunkRange<{resolved_r}>.Empty` expects 0 arguments, found {}",
                            args.len()
                        ),
                        span,
                    );
                    for &a in args {
                        self.check_expr(ctx, a);
                    }
                }
                Ty::ChunkRange(resolved_r)
            }
            ("SliceBuilder", "Init") => {
                if args.len() != 1 {
                    self.err(
                        "DK-E304",
                        format!(
                            "`SliceBuilder<{resolved_r}>.Init` expects 1 argument (`cap: u32`), found {}",
                            args.len()
                        ),
                        span,
                    );
                } else {
                    let at = self.check_expr_expected(ctx, args[0], Some(&u32_ty));
                    if !self.compatible_expr(&u32_ty, &at, args[0]) {
                        self.err(
                            "DK-E303",
                            format!(
                                "argument 1 of `SliceBuilder<{resolved_r}>.Init` expects `u32`, found `{}`",
                                at.display()
                            ),
                            self.module.arena.expr_span(args[0]),
                        );
                    }
                }
                Ty::SliceBuilder(resolved_r)
            }
            _ => {
                for &a in args {
                    self.check_expr(ctx, a);
                }
                self.err(
                    "DK-E308",
                    format!("type `{kind}<{resolved_r}>` has no static method `{method}`"),
                    span,
                );
                Ty::Unknown
            }
        }
    }

    fn is_region_like_ty(&self, ctx: &FnCtx<'_>, ty: &Ty) -> bool {
        matches!(
            ty,
            Ty::Region(r)
                if self.regions.contains_key(r)
                    || ctx.schema_bounds.contains_key(r)
                    || self.schemas.contains_key(r)
        ) || matches!(
            ty,
            Ty::ChunkPool(_) | Ty::SliceBuilder(_) | Ty::Channel { .. } | Ty::Text | Ty::Arena
        )
    }

    fn extract_region_var_arg(
        &self,
        ctx: &FnCtx<'_>,
        mut expr: ExprId,
        arg_ty: &Ty,
    ) -> Option<String> {
        while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) =
            self.module.arena.expr(expr)
        {
            expr = *inner;
        }
        if let Expr::Ident(sym) = self.module.arena.expr(expr) {
            let name = self.module.arena.text.resolve(*sym);
            let ty_is_region = self.is_region_like_ty(ctx, arg_ty)
                || self
                    .lookup(ctx, name)
                    .is_some_and(|l| self.is_region_like_ty(ctx, &l.ty));
            if ty_is_region {
                return Some(name.to_string());
            }
        }
        None
    }

    fn check_mutable_region_aliasing(
        &mut self,
        ctx: &FnCtx<'_>,
        callee_label: &str,
        receiver: Option<(ExprId, &Ty, bool)>,
        args: &[(ExprId, Ty)],
        param_modes: &[ParamMode],
    ) {
        let mut seen: BTreeMap<String, (String, bool)> = BTreeMap::new();
        if let Some((recv_expr, recv_ty, recv_mut)) = receiver {
            if let Some(vname) = self.extract_region_var_arg(ctx, recv_expr, recv_ty) {
                seen.insert(vname, ("`self`".to_string(), recv_mut));
            }
        }
        for (i, (arg_expr, arg_ty)) in args.iter().enumerate() {
            let Some(vname) = self.extract_region_var_arg(ctx, *arg_expr, arg_ty) else {
                continue;
            };
            let arg_mut = param_modes
                .get(i)
                .is_none_or(|m| !matches!(m, ParamMode::In));
            let pos_desc = format!("argument {}", i + 1);
            if let Some((prev_pos, prev_mut)) = seen.get_mut(&vname) {
                if *prev_mut || arg_mut {
                    let prev_pos_str = prev_pos.clone();
                    *prev_mut = true;
                    self.err_fix(
                        "DK-E502",
                        format!(
                            "mutable region aliasing in call to `{callee_label}`: region `{vname}` is passed to both {prev_pos_str} and {pos_desc} with mutable access"
                        ),
                        self.module.arena.expr_span(*arg_expr),
                        format!(
                            "passing the same region `{vname}` to multiple parameters when at least one is mutable violates aliasing safety"
                        ),
                        format!(
                            "pass distinct region variables to `{callee_label}`, or mark all aliased parameters `in`"
                        ),
                    );
                }
            } else {
                seen.insert(vname, (pos_desc, arg_mut));
            }
        }
    }

    fn check_interned_args(
        &mut self,
        ctx: &FnCtx<'_>,
        region: &str,
        method: &str,
        args: &[(ExprId, Ty)],
        span: Span,
    ) {
        let Some(phys_cols) = self
            .regions
            .get(region)
            .map(|info| info.physical_columns.clone())
        else {
            return;
        };
        if args.len() != phys_cols.len() {
            self.err(
                "DK-E304",
                format!(
                    "`{region}.{method}` expects {} argument(s) matching physical columns, found {}",
                    phys_cols.len(),
                    args.len()
                ),
                span,
            );
            return;
        }
        for (idx, ((col_name, col_ty), (arg_expr, arg_ty))) in
            phys_cols.iter().zip(args.iter()).enumerate()
        {
            if !self.compatible_expr_in_ctx(ctx, col_ty, arg_ty, *arg_expr) {
                let code = self.mismatch_code_expr(ctx, col_ty, arg_ty, *arg_expr);
                self.err(
                    code,
                    format!(
                        "argument {} (`{col_name}`) of `{region}.{method}` expects `{}`, found `{}`",
                        idx + 1,
                        col_ty.display(),
                        arg_ty.display()
                    ),
                    self.module.arena.expr_span(*arg_expr),
                );
            }
        }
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
                    Ty::Int {
                        signed: true,
                        bits: 64,
                    }
                } else {
                    Ty::Int {
                        signed: false,
                        bits: 64,
                    }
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
                "Spawn" | "TrySpawn" => {
                    self.require_mutable_region(ctx, base, span);
                    if self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_interned)
                    {
                        self.err_fix(
                            "DK-E306",
                            format!("cannot call `{method}` on `[Interned]` region `{region}`"),
                            span,
                            format!(
                                "`{region}` is marked `[Interned]`; rows must be inserted via `Intern(...)` or `TryIntern(...)`"
                            ),
                            format!("use `{region}.Intern(...)` or `{region}.TryIntern(...)`"),
                        );
                    }
                    let is_variant = self.regions.get(region).is_some_and(|info| info.is_variant);
                    if is_variant {
                        let tag_name = format!("{region}Tag");
                        if args.len() != 1 {
                            self.err(
                                "DK-E304",
                                format!(
                                    "variant region `{region}.{method}` expects 1 argument (`{tag_name}`), found {}",
                                    args.len()
                                ),
                                span,
                            );
                        } else {
                            let (arg_expr, arg_ty) = &args[0];
                            let valid_tag = matches!(arg_ty, Ty::Enum(e) if e == &tag_name)
                                || matches!(arg_ty, Ty::Unknown);
                            if !valid_tag {
                                self.err_fix(
                                    "DK-E303",
                                    format!(
                                        "argument 1 of `{region}.{method}` expects `{tag_name}`, found `{}`",
                                        arg_ty.display()
                                    ),
                                    self.module.arena.expr_span(*arg_expr),
                                    format!(
                                        "pass a `{tag_name}` variant tag to `{region}.{method}(...)`"
                                    ),
                                    format!("{region}.{method}({tag_name}.Case)"),
                                );
                            }
                        }
                    } else if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.{method}` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    let id_ty = Ty::Id {
                        region: region.clone(),
                    };
                    if method == "TrySpawn" {
                        Ty::Optional(Box::new(id_ty))
                    } else {
                        id_ty
                    }
                }
                "SpawnDefault" | "TrySpawnDefault" => {
                    self.require_mutable_region(ctx, base, span);
                    if self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_interned)
                    {
                        self.err_fix(
                            "DK-E306",
                            format!("cannot call `{method}` on `[Interned]` region `{region}`"),
                            span,
                            format!(
                                "`{region}` is marked `[Interned]`; rows must be inserted via `Intern(...)` or `TryIntern(...)`"
                            ),
                            format!("use `{region}.Intern(...)` or `{region}.TryIntern(...)`"),
                        );
                    }
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.{method}` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if self.regions.get(region).is_some_and(|info| info.is_variant) {
                        let alt = if method == "TrySpawnDefault" {
                            "TrySpawn"
                        } else {
                            "Spawn"
                        };
                        self.err(
                            "DK-E308",
                            format!(
                                "variant region `{region}` does not support `{method}()`; use `{alt}(Case)`"
                            ),
                            span,
                        );
                    }
                    let id_ty = Ty::Id {
                        region: region.clone(),
                    };
                    if method == "TrySpawnDefault" {
                        Ty::Optional(Box::new(id_ty))
                    } else {
                        id_ty
                    }
                }
                "AcquireOwned" | "TryAcquireOwned" => {
                    self.require_mutable_region(ctx, base, span);
                    if self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_interned)
                    {
                        self.err_fix(
                            "DK-E306",
                            format!("cannot call `{method}` on `[Interned]` region `{region}`"),
                            span,
                            format!(
                                "`{region}` is marked `[Interned]`; rows must be inserted via `Intern(...)` or `TryIntern(...)`"
                            ),
                            format!("use `{region}.Intern(...)` or `{region}.TryIntern(...)`"),
                        );
                    }
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.{method}` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_monotonic)
                    {
                        self.err_fix(
                            "DK-E306",
                            format!("cannot call `{method}` on `[Monotonic]` region `{region}`"),
                            span,
                            format!(
                                "`{region}` is marked `[Monotonic]` (append-only); affine `OwnedId` acquire/release is forbidden"
                            ),
                            format!(
                                "use `Spawn()` on `[Monotonic]` region `{region}`, or remove `[Monotonic]`"
                            ),
                        );
                    }
                    if self.regions.get(region).is_some_and(|info| info.is_frame) {
                        self.err_fix(
                            "DK-E319",
                            format!("cannot call `{method}` on `[Frame]` region `{region}`"),
                            span,
                            format!(
                                "`{region}` is a `[Frame]` region; affine `OwnedId` acquire/release is forbidden because all slots reset on `FlipFrame()`"
                            ),
                            "use `Spawn()` with `FlipFrame()` on `[Frame]` regions",
                        );
                    }
                    let id_ty = Ty::OwnedId {
                        region: region.clone(),
                    };
                    if method == "TryAcquireOwned" {
                        Ty::Optional(Box::new(id_ty))
                    } else {
                        id_ty
                    }
                }
                "Release" => {
                    self.require_mutable_region(ctx, base, span);
                    if self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_interned)
                    {
                        self.err_fix(
                            "DK-E306",
                            format!("cannot call `Release` on `[Interned]` region `{region}`"),
                            span,
                            format!(
                                "`{region}` is marked `[Interned]` (append-only deduplicated storage); `Release` is forbidden"
                            ),
                            format!("use `Intern(...)` / `TryIntern(...)` / `Find(...)` on `{region}`"),
                        );
                    }
                    if self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_monotonic)
                    {
                        self.err_fix(
                            "DK-E306",
                            format!("cannot call `Release` on `[Monotonic]` region `{region}`"),
                            span,
                            format!(
                                "`{region}` is marked `[Monotonic]` (append-only); `Release` is forbidden"
                            ),
                            format!(
                                "remove `Release(...)` or remove `[Monotonic]` from `region {region}`"
                            ),
                        );
                    }
                    if self.regions.get(region).is_some_and(|info| info.is_frame) {
                        self.err_fix(
                            "DK-E319",
                            format!("cannot call `Release` on `[Frame]` region `{region}`"),
                            span,
                            format!(
                                "`{region}` is a `[Frame]` region; reset all slots together with `FlipFrame()` instead of per-slot `Release`"
                            ),
                            "replace `Release(...)` with `FlipFrame()` at the frame boundary",
                        );
                    }
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.Release` expects 1 argument (`move id`), found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let (arg_expr, arg_ty) = &args[0];
                        let rlabel = expr_label(self.module, base);
                        if !matches!(self.module.arena.expr(*arg_expr), Expr::Move(_)) {
                            let alabel = expr_label(self.module, *arg_expr);
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "`{region}.Release` requires explicit `move` on the handle argument"
                                ),
                                self.module.arena.expr_span(*arg_expr),
                                format!(
                                    "pass the `OwnedId<{region}>` with `move` to transfer and release ownership"
                                ),
                                format!("{rlabel}.Release(move {alabel})"),
                            );
                        }
                        let valid = match arg_ty {
                            Ty::OwnedId { region: hr } => hr == region,
                            Ty::Unknown => true,
                            _ => false,
                        };
                        if !valid {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "argument 1 of `{region}.Release` expects `OwnedId<{region}>`, found `{}`",
                                    arg_ty.display()
                                ),
                                self.module.arena.expr_span(*arg_expr),
                                format!(
                                    "pass an `OwnedId<{region}>` acquired from `{region}.AcquireOwned()`"
                                ),
                                format!("{rlabel}.Release(move id)"),
                            );
                        }
                    }
                    ctx.invalidate_region(region);
                    Ty::Void
                }
                "ColumnSpan" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.ColumnSpan` expects 1 argument (column name), found {}",
                                args.len()
                            ),
                            span,
                        );
                        return Ty::Unknown;
                    }
                    let mut col_expr = args[0].0;
                    while let Expr::Grouped(inner) = self.module.arena.expr(col_expr) {
                        col_expr = *inner;
                    }
                    let col_sym = match self.module.arena.expr(col_expr) {
                        Expr::Ident(sym) => Some(*sym),
                        _ => None,
                    };
                    let Some(col_sym) = col_sym else {
                        self.err(
                            "DK-E303",
                            format!("`{region}.ColumnSpan` expects a column name identifier"),
                            self.module.arena.expr_span(args[0].0),
                        );
                        return Ty::Unknown;
                    };
                    let col_name = self.module.arena.text.resolve(col_sym).to_string();
                    let Some(col_ty) = self.column_ty(ctx, region, &col_name).or_else(|| {
                        crate::autodiff_tensor::try_check_cursor_grad_field(
                            self,
                            region,
                            &col_name,
                            self.module.arena.expr_span(args[0].0),
                        )
                    }) else {
                        self.err_fix(
                            "DK-E308",
                            format!("region `{region}` has no column `{col_name}`"),
                            self.module.arena.expr_span(args[0].0),
                            format!("use a column declared on `{region}`"),
                            format!("replace `{col_name}` with a column declared on `{region}`"),
                        );
                        return Ty::Unknown;
                    };
                    if self.is_ghost_column_on(ctx, region, &col_name) {
                        self.err(
                            "DK-E326",
                            format!(
                                "cannot create `ColumnSpan` for `ghost` column `{region}.{col_name}` (ghost columns have no physical backing buffer)"
                            ),
                            span,
                        );
                        return Ty::Unknown;
                    }
                    if self.is_derived_column_on(ctx, region, &col_name) {
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "cannot create `ColumnSpan` for `derived` column `{region}.{col_name}` (derived column has no physical backing storage)"
                            ),
                            span,
                            "`derived` columns are computed on the fly and have no physical column buffer",
                            format!("access `{col_name}` through a cursor or create a `ColumnSpan` on a physical column"),
                        );
                        return Ty::Unknown;
                    }
                    if self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_append_delta)
                    {
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "cannot create `ColumnSpan` for `[AppendDelta]` region `{region}` (base slab may be read-only and shadowed by delta overlay)"
                            ),
                            span,
                            "`[AppendDelta]` regions overlay deltas onto a frozen base slab and cannot be exposed as a flat contiguous span",
                            "iterate elements with `foreach` or access slots via `Get`/`TryGet`",
                        );
                        return Ty::Unknown;
                    }
                    let is_interned = self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_interned);
                    let is_dense = self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_monotonic || info.is_frame || info.is_interned);
                    if !is_dense {
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "`{region}.ColumnSpan` requires a dense `[Monotonic]` or `[Frame]` region"
                            ),
                            span,
                            "`ColumnSpan` exposes contiguous slots `0..LiveCount`, which is only valid on dense `[Monotonic]` or `[Frame]` regions (not sparse regions that allow `Destroy`)".to_string(),
                            format!("add `[Monotonic]` or `[Frame]` above `region {region}`"),
                        );
                        return Ty::Unknown;
                    }
                    if self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.tmr_columns.contains(&col_name))
                    {
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "cannot create `ColumnSpan` for `[Tmr]` column `{region}.{col_name}` (triplicated across 3 banks)"
                            ),
                            span,
                            "`[Tmr]` columns are stored across three redundant banks and cannot be exposed as a single contiguous span",
                            format!("remove `[Tmr]` from `{col_name}` or access elements via `foreach`/`TryGet`"),
                        );
                        return Ty::Unknown;
                    }
                    if self.regions.get(region).is_some_and(|info| {
                        info.is_aosoa || info.non_span_columns.contains(&col_name)
                    }) {
                        self.err_fix(
                            "DK-E322",
                            format!(
                                "cannot create `ColumnSpan` for non-linear column `{region}.{col_name}` (`[BitPacked]`/`[PackedBits]`/`[Compressed]`/`[FuseBits]`/`[AoSoA]`)"
                            ),
                            span,
                            "bit-packed, compressed, fused-bitfield, and AoSoA-tiled columns do not have flat contiguous element storage",
                            format!("access `{col_name}` via `foreach`, `r[id].{col_name}`, or `TryGet` instead"),
                        );
                        return Ty::Unknown;
                    }
                    let readonly = !self.region_expr_mutable(ctx, base)
                        || is_interned
                        || self.region_expr_frozen(ctx, base);
                    Ty::Span {
                        elem: Box::new(col_ty),
                        readonly,
                    }
                }
                "Drop" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!("`{region}.Drop` expects 0 arguments, found {}", args.len()),
                            span,
                        );
                    }
                    if !self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_owned_island)
                    {
                        self.err_fix(
                            "DK-E308",
                            format!(
                                "`Drop()` is only available on `OwnedRegion` (`[OwnedIsland]`) regions, not `{region}`"
                            ),
                            span,
                            "use `using var` scope cleanup for normal regions, or `OwnedRegion<Schema, Cap>` for move-only islands",
                            "remove `.Drop()` or declare the region as `OwnedRegion<Schema, Cap>`",
                        );
                    }
                    self.require_mutable_region(ctx, base, span);
                    ctx.invalidate_region(region);
                    Ty::Void
                }
                "PageFlip" => {
                    let supports_page_flip = self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_page_flip || info.is_owned_island);
                    if !supports_page_flip {
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "`PageFlip` requires a `[PageFlip]` or `OwnedRegion` (`[OwnedIsland]`) region, not `{region}`"
                            ),
                            span,
                            format!(
                                "annotate `region {region}` with `[PageFlip]` to enable zero-copy slab ownership transfer"
                            ),
                            format!("add `[PageFlip]` above `region {region}`"),
                        );
                    }
                    self.require_mutable_region(ctx, base, span);
                    let mut base_u = base;
                    while let Expr::Grouped(inner) = self.module.arena.expr(base_u) {
                        base_u = *inner;
                    }
                    let dst_var_name = match self.module.arena.expr(base_u) {
                        Expr::Ident(sym) => Some(self.module.arena.text.resolve(*sym).to_string()),
                        _ => None,
                    };
                    let rlabel = expr_label(self.module, base_u);
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.PageFlip` expects 1 argument (`move src`), found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let (arg_expr, arg_ty) = &args[0];
                        let arg_span = self.module.arena.expr_span(*arg_expr);
                        let (had_move, move_inner) = match self.module.arena.expr(*arg_expr) {
                            Expr::Move(inner) => (true, *inner),
                            _ => {
                                let alabel = expr_label(self.module, *arg_expr);
                                self.err_fix(
                                    "DK-E303",
                                    format!(
                                        "`{region}.PageFlip` requires explicit `move` on the source region"
                                    ),
                                    arg_span,
                                    "pass the source region with `move` to transfer slab ownership",
                                    format!("{rlabel}.PageFlip(move {alabel})"),
                                );
                                (false, *arg_expr)
                            }
                        };
                        let mut src_u = move_inner;
                        while let Expr::Grouped(inner) = self.module.arena.expr(src_u) {
                            src_u = *inner;
                        }
                        let type_ok = match arg_ty {
                            Ty::Region(sr) => sr == region,
                            Ty::Unknown => true,
                            _ => false,
                        };
                        if !type_ok {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "argument 1 of `{region}.PageFlip` expects `{region}`, found `{}`",
                                    arg_ty.display()
                                ),
                                arg_span,
                                format!(
                                    "`PageFlip` requires both source and destination to have the exact same region type `{region}`"
                                ),
                                format!("{rlabel}.PageFlip(move src)"),
                            );
                        }
                        let src_sym = match self.module.arena.expr(src_u) {
                            Expr::Ident(sym) => Some(*sym),
                            _ => None,
                        };
                        if let Some(sym) = src_sym {
                            let src_name = self.module.arena.text.resolve(sym).to_string();
                            if !had_move {
                                self.require_mutable_region(ctx, src_u, arg_span);
                            }
                            if dst_var_name.as_deref() == Some(src_name.as_str()) {
                                self.err_fix(
                                    "DK-E303",
                                    format!("cannot `PageFlip` region `{src_name}` into itself"),
                                    arg_span,
                                    "pass a distinct source region variable of the same type",
                                    format!("{rlabel}.PageFlip(move other)"),
                                );
                            }
                        } else {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "argument of `{region}.PageFlip` must be a mutable `{region}` variable"
                                ),
                                arg_span,
                                "bind the source region to a mutable local variable before moving it",
                                format!("{rlabel}.PageFlip(move src)"),
                            );
                        }
                    }
                    ctx.invalidate_region(region);
                    Ty::Void
                }
                "PageFlipSwap" => {
                    let supports_page_flip = self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_page_flip || info.is_owned_island);
                    if !supports_page_flip {
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "`PageFlipSwap` requires a `[PageFlip]` or `OwnedRegion` (`[OwnedIsland]`) region, not `{region}`"
                            ),
                            span,
                            format!(
                                "annotate `region {region}` with `[PageFlip]` to enable zero-copy slab swap"
                            ),
                            format!("add `[PageFlip]` above `region {region}`"),
                        );
                    }
                    self.require_mutable_region(ctx, base, span);
                    let mut base_u = base;
                    while let Expr::Grouped(inner) = self.module.arena.expr(base_u) {
                        base_u = *inner;
                    }
                    let dst_var_name = match self.module.arena.expr(base_u) {
                        Expr::Ident(sym) => Some(self.module.arena.text.resolve(*sym).to_string()),
                        _ => None,
                    };
                    let rlabel = expr_label(self.module, base_u);
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.PageFlipSwap` expects 1 argument (`ref other`), found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let (arg_expr, arg_ty) = &args[0];
                        let arg_span = self.module.arena.expr_span(*arg_expr);
                        let ref_inner = match self.module.arena.expr(*arg_expr) {
                            Expr::Ref(inner) => *inner,
                            _ => {
                                let alabel = expr_label(self.module, *arg_expr);
                                self.err_fix(
                                    "DK-E303",
                                    format!(
                                        "`{region}.PageFlipSwap` requires explicit `ref` on the other region"
                                    ),
                                    arg_span,
                                    "pass the peer region with `ref` to swap slabs in place",
                                    format!("{rlabel}.PageFlipSwap(ref {alabel})"),
                                );
                                *arg_expr
                            }
                        };
                        let mut other_u = ref_inner;
                        while let Expr::Grouped(inner) = self.module.arena.expr(other_u) {
                            other_u = *inner;
                        }
                        let type_ok = match arg_ty {
                            Ty::Region(sr) => sr == region,
                            Ty::Unknown => true,
                            _ => false,
                        };
                        if !type_ok {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "argument 1 of `{region}.PageFlipSwap` expects `{region}`, found `{}`",
                                    arg_ty.display()
                                ),
                                arg_span,
                                format!(
                                    "`PageFlipSwap` requires both regions to have the exact same region type `{region}`"
                                ),
                                format!("{rlabel}.PageFlipSwap(ref other)"),
                            );
                        }
                        let other_sym = match self.module.arena.expr(other_u) {
                            Expr::Ident(sym) => Some(*sym),
                            _ => None,
                        };
                        if let Some(sym) = other_sym {
                            let other_name = self.module.arena.text.resolve(sym).to_string();
                            self.require_mutable_region(ctx, other_u, arg_span);
                            if dst_var_name.as_deref() == Some(other_name.as_str()) {
                                self.err_fix(
                                    "DK-E303",
                                    format!(
                                        "cannot `PageFlipSwap` region `{other_name}` with itself"
                                    ),
                                    arg_span,
                                    "pass a distinct mutable region variable of the same type",
                                    format!("{rlabel}.PageFlipSwap(ref other)"),
                                );
                            }
                        } else {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "argument of `{region}.PageFlipSwap` must be a mutable `{region}` variable"
                                ),
                                arg_span,
                                "pass a mutable local or parameter region variable by `ref`",
                                format!("{rlabel}.PageFlipSwap(ref other)"),
                            );
                        }
                    }
                    ctx.invalidate_region(region);
                    Ty::Void
                }
                "Destroy" => {
                    self.require_mutable_region(ctx, base, span);
                    if self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_interned)
                    {
                        self.err_fix(
                            "DK-E306",
                            format!("cannot call `Destroy` on `[Interned]` region `{region}`"),
                            span,
                            format!(
                                "`{region}` is marked `[Interned]` (append-only deduplicated storage); `Destroy` is forbidden"
                            ),
                            format!("use `Intern(...)` / `TryIntern(...)` / `Find(...)` on `{region}`"),
                        );
                    }
                    if let Some((arg_expr, Ty::OwnedId { .. })) = args.first() {
                        let rlabel = expr_label(self.module, base);
                        let inner_expr = match self.module.arena.expr(*arg_expr) {
                            Expr::Move(inner) => *inner,
                            _ => *arg_expr,
                        };
                        let alabel = expr_label(self.module, inner_expr);
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "cannot pass affine `OwnedId<{region}>` to `{region}.Destroy`; use `{region}.Release(move {alabel})` instead"
                            ),
                            self.module.arena.expr_span(*arg_expr),
                            format!(
                                "affine `OwnedId<{region}>` handles must be consumed with `{region}.Release(move ...)` rather than `Destroy(...)`"
                            ),
                            format!("{rlabel}.Release(move {alabel})"),
                        );
                    }
                    if self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_monotonic)
                    {
                        self.err_fix(
                            "DK-E306",
                            format!("cannot call `Destroy` on `[Monotonic]` region `{region}`"),
                            span,
                            format!(
                                "`{region}` is marked `[Monotonic]` (append-only); `Destroy` is forbidden"
                            ),
                            format!(
                                "remove `Destroy(...)` or remove `[Monotonic]` from `region {region}`"
                            ),
                        );
                    }
                    if self.regions.get(region).is_some_and(|info| info.is_frame) {
                        self.err_fix(
                            "DK-E319",
                            format!("cannot call `Destroy` on `[Frame]` region `{region}`"),
                            span,
                            format!(
                                "`{region}` is a `[Frame]` region; reset all slots together with `FlipFrame()` instead of per-slot `Destroy`"
                            ),
                            "replace `Destroy(...)` with `FlipFrame()` at the frame boundary",
                        );
                    }
                    ctx.invalidate_region(region);
                    Ty::Void
                }
                "FlipFrame" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.FlipFrame` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_interned)
                    {
                        self.err_fix(
                            "DK-E306",
                            format!("cannot call `FlipFrame` on `[Interned]` region `{region}`"),
                            span,
                            format!("`{region}` is marked `[Interned]`; `FlipFrame` is forbidden"),
                            format!(
                                "use `Intern(...)` / `TryIntern(...)` / `Find(...)` on `{region}`"
                            ),
                        );
                    } else if !self.regions.get(region).is_some_and(|info| info.is_frame) {
                        self.err_fix(
                            "DK-E308",
                            format!(
                                "`FlipFrame()` is only available on `[Frame]` regions, not `{region}`"
                            ),
                            span,
                            format!("mark `region {region}` with `[Frame]` to use `FlipFrame()`"),
                            format!("add `[Frame]` above `region {region}`"),
                        );
                    }
                    self.require_mutable_region(ctx, base, span);
                    ctx.flip_frame_region(region);
                    Ty::Void
                }
                "SweepOrphans" => {
                    self.require_mutable_region(ctx, base, span);
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.SweepOrphans` expects 1 argument (parent region), found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let (arg_expr, arg_ty) = &args[0];
                        match arg_ty {
                            Ty::Region(parent_reg) => {
                                let valid_parent = self.regions.contains_key(parent_reg)
                                    && self.regions.get(region).is_some_and(|info| {
                                        info.cascade_parents.contains(parent_reg)
                                    });
                                if !valid_parent {
                                    self.err_fix(
                                        "DK-E303",
                                        format!(
                                            "region `{region}` has no `[CascadeFrom({parent_reg})]` column for `SweepOrphans`"
                                        ),
                                        self.module.arena.expr_span(*arg_expr),
                                        format!(
                                            "annotate an `Id<{parent_reg}>` column on `{region}` with `[CascadeFrom({parent_reg})]`"
                                        ),
                                        format!("[CascadeFrom({parent_reg})] Id<{parent_reg}> Parent;"),
                                    );
                                }
                            }
                            Ty::Unknown => {}
                            other => {
                                self.err(
                                    "DK-E303",
                                    format!(
                                        "argument 1 of `{region}.SweepOrphans` expects a parent `region`, found `{}`",
                                        other.display()
                                    ),
                                    self.module.arena.expr_span(*arg_expr),
                                );
                            }
                        }
                    }
                    ctx.invalidate_region(region);
                    Ty::Int {
                        signed: false,
                        bits: 32,
                    }
                }
                "Rollback" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.Rollback` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if !self.region_expr_mutable(ctx, base) {
                        self.require_mutable_region(ctx, base, span);
                        return Ty::Void;
                    }
                    let mut base_u = base;
                    while let Expr::Grouped(inner) = self.module.arena.expr(base_u) {
                        base_u = *inner;
                    }
                    let var_name = match self.module.arena.expr(base_u) {
                        Expr::Ident(sym) => Some(self.module.arena.text.resolve(*sym).to_string()),
                        _ => None,
                    };
                    let in_active_snapshot = var_name
                        .as_deref()
                        .is_some_and(|v| ctx.active_snapshots.iter().any(|(sv, _)| sv == v));
                    if !in_active_snapshot {
                        let rlabel = expr_label(self.module, base_u);
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "`{rlabel}.Rollback()` is only allowed inside an active `snapshot ({rlabel}) {{ ... }}` block"
                            ),
                            span,
                            format!("wrap `{rlabel}.Rollback()` inside `snapshot ({rlabel}) {{ ... }}`"),
                            format!("snapshot ({rlabel}) {{ ... {rlabel}.Rollback(); }}"),
                        );
                    }
                    ctx.invalidate_region(region);
                    Ty::Void
                }
                "Intern" | "TryIntern" => {
                    if !self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_interned)
                    {
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "`{method}` is only available on `[Interned]` regions, not `{region}`"
                            ),
                            span,
                            format!("annotate `region {region}` with `[Interned]` to use `{method}(...)`"),
                            format!("add `[Interned]` above `region {region}`"),
                        );
                    } else {
                        self.require_mutable_region(ctx, base, span);
                        self.check_interned_args(ctx, region, method, args, span);
                    }
                    let id_ty = Ty::Id {
                        region: region.clone(),
                    };
                    if method == "TryIntern" {
                        Ty::Optional(Box::new(id_ty))
                    } else {
                        id_ty
                    }
                }
                "Find" => {
                    if !self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_interned)
                    {
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "`Find` is only available on `[Interned]` regions, not `{region}`"
                            ),
                            span,
                            format!(
                                "annotate `region {region}` with `[Interned]` to use `Find(...)`"
                            ),
                            format!("add `[Interned]` above `region {region}`"),
                        );
                    } else {
                        self.check_interned_args(ctx, region, "Find", args, span);
                    }
                    Ty::Optional(Box::new(Ty::Id {
                        region: region.clone(),
                    }))
                }
                "Sum" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.Sum` expects 1 argument (column name), found {}",
                                args.len()
                            ),
                            span,
                        );
                        return Ty::Unknown;
                    }
                    let mut col_expr = args[0].0;
                    while let Expr::Grouped(inner) = self.module.arena.expr(col_expr) {
                        col_expr = *inner;
                    }
                    let col_sym = match self.module.arena.expr(col_expr) {
                        Expr::Ident(sym) => Some(*sym),
                        _ => None,
                    };
                    let Some(col_sym) = col_sym else {
                        self.err(
                            "DK-E303",
                            format!("`{region}.Sum` expects a column name identifier"),
                            self.module.arena.expr_span(args[0].0),
                        );
                        return Ty::Unknown;
                    };
                    let col_name = self.module.arena.text.resolve(col_sym).to_string();
                    let Some(col_ty) = self.column_ty(ctx, region, &col_name).or_else(|| {
                        crate::autodiff_tensor::try_check_cursor_grad_field(
                            self,
                            region,
                            &col_name,
                            self.module.arena.expr_span(args[0].0),
                        )
                    }) else {
                        self.err_fix(
                            "DK-E308",
                            format!("region `{region}` has no column `{col_name}`"),
                            self.module.arena.expr_span(args[0].0),
                            format!("use a numeric column declared on `{region}`"),
                            format!("replace `{col_name}` with a column declared on `{region}`"),
                        );
                        return Ty::Unknown;
                    };
                    if self.is_ghost_column_on(ctx, region, &col_name)
                        && !ctx.in_ghost
                        && ctx.contract_mode == ContractMode::None
                    {
                        self.err(
                            "DK-E326",
                            format!(
                                "non-ghost code cannot call `{region}.Sum({col_name})` on `ghost` column"
                            ),
                            span,
                        );
                    }
                    let sum_ok = is_arithmetic_numeric(&col_ty)
                        || (ctx.contract_mode != ContractMode::None && col_ty.is_numeric());
                    if !sum_ok {
                        self.err(
                            "DK-E303",
                            format!(
                                "`{region}.Sum({col_name})` requires a numeric column, found `{}`",
                                col_ty.display()
                            ),
                            self.module.arena.expr_span(args[0].0),
                        );
                        return Ty::Unknown;
                    }
                    if ctx.contract_mode != ContractMode::None {
                        match col_ty {
                            Ty::Int { signed, .. } => Ty::Int { signed, bits: 64 },
                            other => other,
                        }
                    } else {
                        col_ty
                    }
                }
                "FreezeBase" | "FlushDeltas" | "DiscardDeltas" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.{method}` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if !self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_append_delta)
                    {
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "`{method}()` is only available on `[AppendDelta]` regions, not `{region}`"
                            ),
                            span,
                            format!("annotate `region {region}` with `[AppendDelta]` to use `{method}()`"),
                            format!("add `[AppendDelta]` above `region {region}`"),
                        );
                    }
                    self.require_mutable_region(ctx, base, span);
                    if method == "FlushDeltas" {
                        Ty::Int {
                            signed: false,
                            bits: 32,
                        }
                    } else {
                        Ty::Void
                    }
                }
                "Freeze" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.Freeze` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if !self.regions.get(region).is_some_and(|info| info.is_phased) {
                        self.err_fix(
                            "DK-E321",
                            format!(
                                "`Freeze()` is only available on phased regions (`in Phase.Stage`), not `{region}`"
                            ),
                            span,
                            format!("bind `region {region}` to a declared `phase` stage"),
                            format!("region {region}[...] in Phase.Stage {{ ... }}"),
                        );
                    } else {
                        self.require_non_in_region(ctx, base, span);
                        if let Some(var_name) = extract_ident_var_name(self.module, base) {
                            match ctx.phase_state_of(&var_name) {
                                Some(PhaseState::Frozen) => {
                                    self.err_fix(
                                        "DK-E321",
                                        format!("region `{var_name}` is already frozen"),
                                        span,
                                        "a phased region can only be frozen once",
                                        format!("remove the duplicate `{var_name}.Freeze()` call"),
                                    );
                                }
                                Some(PhaseState::Reclaimed) => {}
                                _ => {
                                    ctx.set_phase_state_at_decl_scope(
                                        &var_name,
                                        PhaseState::Frozen,
                                    );
                                }
                            }
                        }
                    }
                    Ty::Void
                }
                "AdvancePhase" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.AdvancePhase` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if !self.regions.get(region).is_some_and(|info| info.is_phased) {
                        self.err_fix(
                            "DK-E321",
                            format!(
                                "`AdvancePhase()` is only available on phased regions (`in Phase.Stage`), not `{region}`"
                            ),
                            span,
                            format!("bind `region {region}` to a declared `phase` stage"),
                            format!("region {region}[...] in Phase.Stage {{ ... }}"),
                        );
                    } else {
                        self.require_non_in_region(ctx, base, span);
                        if let Some(var_name) = extract_ident_var_name(self.module, base) {
                            match ctx.phase_state_of(&var_name) {
                                Some(PhaseState::Active) | None => {
                                    ctx.set_phase_state_at_decl_scope(
                                        &var_name,
                                        PhaseState::Frozen,
                                    );
                                }
                                Some(PhaseState::Frozen | PhaseState::MaybeFrozen) => {
                                    ctx.set_phase_state_at_decl_scope(
                                        &var_name,
                                        PhaseState::Reclaimed,
                                    );
                                    ctx.invalidate_region(region);
                                }
                                Some(PhaseState::Reclaimed) => {}
                            }
                        }
                    }
                    Ty::Void
                }
                "Reclaim" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.Reclaim` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if !self.regions.get(region).is_some_and(|info| info.is_phased) {
                        self.err_fix(
                            "DK-E321",
                            format!(
                                "`Reclaim()` is only available on phased regions (`in Phase.Stage`), not `{region}`"
                            ),
                            span,
                            format!("bind `region {region}` to a declared `phase` stage"),
                            format!("region {region}[...] in Phase.Stage {{ ... }}"),
                        );
                    } else {
                        self.require_non_in_region(ctx, base, span);
                        if let Some(var_name) = extract_ident_var_name(self.module, base) {
                            ctx.set_phase_state_at_decl_scope(&var_name, PhaseState::Reclaimed);
                        }
                        ctx.invalidate_region(region);
                    }
                    Ty::Void
                }
                "Sync" | "Commit" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.{method}` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    if !self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_persistent || info.is_shared_mem)
                    {
                        self.err_fix(
                            "DK-E324",
                            format!(
                                "`{method}()` is only available on `[Persistent]` or `[SharedMem]`/`[SharedCap]` regions, not `{region}`"
                            ),
                            span,
                            format!(
                                "annotate `region {region}` with `[Persistent]` or `[SharedMem]`"
                            ),
                            format!("[Persistent]\nregion {region}[...] {{ ... }}"),
                        );
                    }
                    self.require_mutable_region(ctx, base, span);
                    Ty::Bool
                }
                "AdviseCold" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.AdviseCold` expects 1 argument (column name), found {}",
                                args.len()
                            ),
                            span,
                        );
                        return Ty::Void;
                    }
                    let mut col_expr = args[0].0;
                    while let Expr::Grouped(inner) = self.module.arena.expr(col_expr) {
                        col_expr = *inner;
                    }
                    let Expr::Ident(col_sym) = self.module.arena.expr(col_expr) else {
                        self.err(
                            "DK-E303",
                            format!("`{region}.AdviseCold` expects a column name identifier"),
                            self.module.arena.expr_span(args[0].0),
                        );
                        return Ty::Void;
                    };
                    let col_name = self.module.arena.text.resolve(*col_sym).to_string();
                    if self.column_ty(ctx, region, &col_name).is_none() {
                        self.err_fix(
                            "DK-E308",
                            format!("region `{region}` has no column `{col_name}`"),
                            self.module.arena.expr_span(args[0].0),
                            format!("use a `[Cold]` column declared on `{region}`"),
                            format!("replace `{col_name}` with a `[Cold]` column on `{region}`"),
                        );
                    } else if !self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.cold_columns.contains(&col_name))
                    {
                        self.err_fix(
                            "DK-E322",
                            format!(
                                "`{region}.AdviseCold({col_name})` requires `[Cold]` on column `{region}.{col_name}`"
                            ),
                            span,
                            format!("annotate column `{col_name}` on `{region}` with `[Cold]`"),
                            format!("[Cold] ... {col_name};"),
                        );
                    }
                    Ty::Void
                }
                "DelegateCap" => {
                    if !self
                        .regions
                        .get(region)
                        .is_some_and(|info| info.is_shared_cap)
                    {
                        self.err_fix(
                            "DK-E324",
                            format!(
                                "`DelegateCap` is only available on `[SharedCap]` regions, not `{region}`"
                            ),
                            span,
                            format!("annotate `region {region}` with `[SharedCap]`"),
                            format!("[SharedCap]\nregion {region}[...] {{ ... }}"),
                        );
                    }
                    if args.len() > 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.DelegateCap` expects 0 or 1 argument (`bool` write_cap), found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else if let Some((arg_expr, arg_ty)) = args.first() {
                        let mut au = *arg_expr;
                        while let Expr::Grouped(inner) = self.module.arena.expr(au) {
                            au = *inner;
                        }
                        let wants_write = match self.module.arena.expr(au) {
                            Expr::BoolLit(b) => *b,
                            Expr::Ident(sym)
                                if self.module.arena.text.resolve(*sym) == "Read"
                                    && self.lookup(ctx, "Read").is_none() =>
                            {
                                false
                            }
                            Expr::Ident(sym)
                                if self.module.arena.text.resolve(*sym) == "Write"
                                    && self.lookup(ctx, "Write").is_none() =>
                            {
                                true
                            }
                            _ => {
                                if !matches!(arg_ty, Ty::Bool | Ty::Unknown) {
                                    self.err(
                                        "DK-E303",
                                        format!(
                                            "argument 1 of `{region}.DelegateCap` expects `bool`, found `{}`",
                                            arg_ty.display()
                                        ),
                                        self.module.arena.expr_span(*arg_expr),
                                    );
                                }
                                true
                            }
                        };
                        if wants_write && !self.region_expr_mutable(ctx, base) {
                            self.err_fix(
                                "DK-E324",
                                format!(
                                    "cannot grant write capability via `DelegateCap` from read-only `in` region `{}`",
                                    expr_label(self.module, base)
                                ),
                                span,
                                "a read-only `in` `[SharedCap]` borrow may only delegate read capability (`DelegateCap(false)`)",
                                "pass `false` to `DelegateCap(false)` or take the region without `in`",
                            );
                        }
                    }
                    Ty::Bool
                }
                "MigrateTo" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.MigrateTo` expects 1 argument (target `[Persistent]` region), found {}",
                                args.len()
                            ),
                            span,
                        );
                        return Ty::Bool;
                    }
                    let (arg_expr, arg_ty) = &args[0];
                    let arg_span = self.module.arena.expr_span(*arg_expr);
                    match arg_ty {
                        Ty::Region(to_reg) => {
                            self.require_mutable_region(ctx, *arg_expr, arg_span);
                            if let (Some(src_var), Some(dst_var)) = (
                                extract_ident_var_name(self.module, base),
                                extract_ident_var_name(self.module, *arg_expr),
                            ) {
                                if src_var == dst_var {
                                    self.err_fix(
                                        "DK-E502",
                                        format!(
                                            "mutable region aliasing violation: cannot call `{src_var}.MigrateTo({dst_var})` with the same region variable as both source and target"
                                        ),
                                        span,
                                        "pass a distinct target region variable to `MigrateTo`",
                                        format!("{src_var}.MigrateTo(other)"),
                                    );
                                }
                            }
                            let has_decl = self
                                .module
                                .migrations
                                .iter()
                                .any(|m| m.from_region == *region && m.to_region == *to_reg);
                            if !has_decl {
                                self.err_fix(
                                    "DK-E323",
                                    format!(
                                        "no `migrate region {region} -> {to_reg}` declaration found for `MigrateTo`"
                                    ),
                                    span,
                                    format!(
                                        "declare `migrate region {region} -> {to_reg} {{ ... }}` before calling `MigrateTo`"
                                    ),
                                    format!("migrate region {region} -> {to_reg} {{ ... }}"),
                                );
                            }
                        }
                        Ty::Unknown => {}
                        other => {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 1 of `{region}.MigrateTo` expects a target `region`, found `{}`",
                                    other.display()
                                ),
                                arg_span,
                            );
                        }
                    }
                    Ty::Bool
                }
                "Compact" => {
                    self.check_region_compact(ctx, region, args, span, base);
                    Ty::Void
                }
                "Get" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!("`{region}.Get` expects 1 argument, found {}", args.len()),
                            span,
                        );
                    } else {
                        let (arg_expr, arg_ty) = &args[0];
                        let valid = match arg_ty {
                            Ty::Id { region: hr }
                            | Ty::ProvenId { region: hr }
                            | Ty::OwnedId { region: hr }
                            | Ty::OwnedProto { region: hr, .. } => hr.is_empty() || hr == region,
                            Ty::Unknown => true,
                            _ => false,
                        };
                        if !valid {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "argument 1 of `{region}.Get` expects `Id<{region}>`, found `{}`",
                                    arg_ty.display()
                                ),
                                self.module.arena.expr_span(*arg_expr),
                                format!(
                                    "pass an `Id<{region}>` or `ProvenId<{region}>` to `{region}.Get(...)`"
                                ),
                                format!("{region}.Get(id)"),
                            );
                        }
                    }
                    Ty::Optional(Box::new(Ty::Cursor {
                        region: region.clone(),
                    }))
                }
                "TryGet" | "TryGetAt" => Ty::Bool,
                "IsAlive" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`{region}.IsAlive` expects 1 argument, found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let (arg_expr, arg_ty) = &args[0];
                        let valid = match arg_ty {
                            Ty::Id { region: hr }
                            | Ty::ProvenId { region: hr }
                            | Ty::OwnedId { region: hr }
                            | Ty::OwnedProto { region: hr, .. } => hr.is_empty() || hr == region,
                            Ty::Unknown => true,
                            _ => false,
                        };
                        if !valid {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "argument 1 of `{region}.IsAlive` expects `Id<{region}>`, found `{}`",
                                    arg_ty.display()
                                ),
                                self.module.arena.expr_span(*arg_expr),
                                format!(
                                    "pass an `Id<{region}>` or `ProvenId<{region}>` to `{region}.IsAlive(...)`"
                                ),
                                format!("{region}.IsAlive(id)"),
                            );
                        }
                    }
                    Ty::Bool
                }
                other => {
                    if let Some(crdt_ty) = crate::crdt_perf::try_check_region_method(
                        self, ctx, base, recv, region, other, args, span,
                    ) {
                        return crdt_ty;
                    }
                    if let Some(ad_ty) = crate::autodiff_tensor::try_check_region_method(
                        self, ctx, base, recv, region, other, args, span,
                    ) {
                        return ad_ty;
                    }
                    if let Some(sig) = self.implement_method_sig(region, other) {
                        let impl_modes: Vec<ParamMode> =
                            sig.params.iter().map(|(_, _, m)| *m).collect();
                        let recv_mut = self.region_expr_mutable(ctx, base);
                        self.check_mutable_region_aliasing(
                            ctx,
                            &format!("{region}.{other}"),
                            Some((base, recv, recv_mut)),
                            args,
                            &impl_modes,
                        );
                        self.require_active_phased_region(ctx, base, span);
                        let (out_frame_refreshes, out_compact_refreshes) =
                            self.check_implement_method_args(ctx, region, other, &sig, args, span);
                        if let Some(destroyed) = self
                            .impl_destroys
                            .get(&(region.clone(), other.to_string()))
                            .cloned()
                        {
                            for dreg in destroyed {
                                ctx.invalidate_region(&dreg);
                            }
                        }
                        if let Some(flipped) = self
                            .impl_flips
                            .get(&(region.clone(), other.to_string()))
                            .cloned()
                        {
                            for freg in flipped {
                                ctx.flip_frame_region(&freg);
                            }
                        }
                        if let Some(compacted) = self
                            .impl_compacts
                            .get(&(region.clone(), other.to_string()))
                            .cloned()
                        {
                            let callee_label = format!("{region}.{other}");
                            for creg in compacted {
                                self.apply_compacted_region(ctx, &creg, &callee_label, span);
                            }
                        }
                        if let Some(impl_eff) = self
                            .impl_phase_effects
                            .get(&(region.clone(), other.to_string()))
                            .cloned()
                        {
                            if let Some(tr) = impl_eff.self_tr {
                                self.apply_var_phase_transition(ctx, base, tr);
                            }
                            for (pidx, tr) in impl_eff.params {
                                if let Some(&(arg_id, _)) = args.get(pidx) {
                                    self.apply_var_phase_transition(ctx, arg_id, tr);
                                }
                            }
                        }
                        for (aname, fregs) in out_frame_refreshes {
                            ctx.reported_out_ref_escape.remove(&aname);
                            ctx.mark_frame_handles_fresh_at_decl_scope(&aname, fregs);
                        }
                        for (aname, cregs) in out_compact_refreshes {
                            ctx.reported_out_ref_compact_escape.remove(&aname);
                            ctx.mark_compact_handles_fresh_at_decl_scope(&aname, cregs);
                        }
                        sig.ret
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
                "Len" => Ty::Int {
                    signed: false,
                    bits: 32,
                },
                other => {
                    self.err("DK-E308", format!("Text has no method `{other}`"), span);
                    Ty::Unknown
                }
            },
            Ty::Arena => match method {
                "PushU64" | "AllocBytes" => Ty::Int {
                    signed: false,
                    bits: 32,
                },
                "Mark" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!("`Arena.Mark` expects 0 arguments, found {}", args.len()),
                            span,
                        );
                    }
                    Ty::Int {
                        signed: false,
                        bits: 32,
                    }
                }
                "Restore" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!("`Arena.Restore` expects 1 argument, found {}", args.len()),
                            span,
                        );
                    } else {
                        let expected = Ty::Int {
                            signed: false,
                            bits: 32,
                        };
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
                "GetU64" => Ty::Int {
                    signed: false,
                    bits: 64,
                },
                "ByteAt" => Ty::Int {
                    signed: false,
                    bits: 8,
                },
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
                "AsBytes" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!("`Arena.AsBytes` expects 0 arguments, found {}", args.len()),
                            span,
                        );
                    }
                    Ty::Span {
                        elem: Box::new(Ty::Int {
                            signed: false,
                            bits: 8,
                        }),
                        readonly: !self.region_expr_mutable(ctx, base),
                    }
                }
                "AsReadOnlyBytes" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`Arena.AsReadOnlyBytes` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    Ty::Span {
                        elem: Box::new(Ty::Int {
                            signed: false,
                            bits: 8,
                        }),
                        readonly: true,
                    }
                }
                "SliceBytes" => {
                    if args.len() != 2 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`Arena.SliceBytes` expects 2 arguments `(offset, len)`, found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let u32_ty = Ty::Int {
                            signed: false,
                            bits: 32,
                        };
                        for (idx, (arg_expr, arg_ty)) in args.iter().enumerate() {
                            if !self.compatible_expr(&u32_ty, arg_ty, *arg_expr) {
                                self.err(
                                    "DK-E303",
                                    format!(
                                        "argument {} of `Arena.SliceBytes` expects `u32`, found `{}`",
                                        idx + 1,
                                        arg_ty.display()
                                    ),
                                    self.module.arena.expr_span(*arg_expr),
                                );
                            }
                        }
                    }
                    Ty::Span {
                        elem: Box::new(Ty::Int {
                            signed: false,
                            bits: 8,
                        }),
                        readonly: !self.region_expr_mutable(ctx, base),
                    }
                }
                "AppendByte" | "SetByte" | "AppendStr" | "AppendU64" | "Reset" => Ty::Void,
                other => {
                    self.err("DK-E308", format!("Arena has no method `{other}`"), span);
                    Ty::Unknown
                }
            },
            Ty::Str => match method {
                "AsBytes" | "AsSpan" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!("`str.{method}` expects 0 arguments, found {}", args.len()),
                            span,
                        );
                    }
                    Ty::Span {
                        elem: Box::new(Ty::Int {
                            signed: false,
                            bits: 8,
                        }),
                        readonly: true,
                    }
                }
                other => {
                    self.err(
                        "DK-E308",
                        format!("type `str` has no method `{other}`"),
                        span,
                    );
                    Ty::Unknown
                }
            },
            Ty::Span { elem, readonly } => match method {
                "Slice" => {
                    if args.len() != 2 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`Span.Slice` expects 2 arguments `(start, len)`, found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let u32_ty = Ty::Int {
                            signed: false,
                            bits: 32,
                        };
                        for (idx, (arg_expr, arg_ty)) in args.iter().enumerate() {
                            if !self.compatible_expr(&u32_ty, arg_ty, *arg_expr) {
                                self.err(
                                    "DK-E303",
                                    format!(
                                        "argument {} of `Span.Slice` expects `u32`, found `{}`",
                                        idx + 1,
                                        arg_ty.display()
                                    ),
                                    self.module.arena.expr_span(*arg_expr),
                                );
                            }
                        }
                    }
                    Ty::Span {
                        elem: elem.clone(),
                        readonly: *readonly,
                    }
                }
                "AsReadOnly" => {
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`Span.AsReadOnly` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    Ty::Span {
                        elem: elem.clone(),
                        readonly: true,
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
            Ty::ChunkPool(region) => match method {
                "Push" => {
                    self.require_mutable_region(ctx, base, span);
                    if args.len() != 2 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`ChunkPool<{region}>.Push` expects 2 arguments `(ref range, id)`, found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let (r_expr, r_ty) = &args[0];
                        let r_span = self.module.arena.expr_span(*r_expr);
                        if let Expr::Ref(inner) = self.module.arena.expr(*r_expr) {
                            let inner = *inner;
                            self.check_writable(ctx, inner, r_span);
                            self.check_ref_column_addressable(ctx, inner, r_span);
                        } else {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "`ChunkPool<{region}>.Push` requires explicit `ref` on the `ChunkRange<{region}>` argument"
                                ),
                                r_span,
                                "pass the `ChunkRange` by `ref` so its head chunk and length can be updated",
                                format!("pool.Push(ref {}, id)", expr_label(self.module, *r_expr)),
                            );
                        }
                        let expected_range = Ty::ChunkRange(region.clone());
                        if !self.compatible_expr_in_ctx(ctx, &expected_range, r_ty, *r_expr) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 1 of `ChunkPool<{region}>.Push` expects `ChunkRange<{region}>`, found `{}`",
                                    r_ty.display()
                                ),
                                r_span,
                            );
                        }
                        let (id_expr, id_ty) = &args[1];
                        let id_ok = match id_ty {
                            Ty::Id { region: hr } | Ty::ProvenId { region: hr } => {
                                hr.is_empty() || hr == region
                            }
                            Ty::Unknown => true,
                            _ => false,
                        };
                        if !id_ok {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 2 of `ChunkPool<{region}>.Push` expects `Id<{region}>` or `ProvenId<{region}>`, found `{}`",
                                    id_ty.display()
                                ),
                                self.module.arena.expr_span(*id_expr),
                            );
                        }
                    }
                    Ty::Bool
                }
                "Get" => {
                    if args.len() != 2 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`ChunkPool<{region}>.Get` expects 2 arguments `(range, idx)`, found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let expected_range = Ty::ChunkRange(region.clone());
                        if !self.compatible_expr_in_ctx(ctx, &expected_range, &args[0].1, args[0].0)
                        {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 1 of `ChunkPool<{region}>.Get` expects `ChunkRange<{region}>`, found `{}`",
                                    args[0].1.display()
                                ),
                                self.module.arena.expr_span(args[0].0),
                            );
                        }
                        let u32_ty = Ty::Int {
                            signed: false,
                            bits: 32,
                        };
                        if !self.compatible_expr(&u32_ty, &args[1].1, args[1].0) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 2 of `ChunkPool<{region}>.Get` expects `u32`, found `{}`",
                                    args[1].1.display()
                                ),
                                self.module.arena.expr_span(args[1].0),
                            );
                        }
                    }
                    Ty::Optional(Box::new(Ty::Id {
                        region: region.clone(),
                    }))
                }
                "Clear" => {
                    self.require_mutable_region(ctx, base, span);
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`ChunkPool<{region}>.Clear` expects 1 argument `(ref range)`, found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let (r_expr, r_ty) = &args[0];
                        let r_span = self.module.arena.expr_span(*r_expr);
                        if let Expr::Ref(inner) = self.module.arena.expr(*r_expr) {
                            let inner = *inner;
                            self.check_writable(ctx, inner, r_span);
                            self.check_ref_column_addressable(ctx, inner, r_span);
                        } else {
                            self.err_fix(
                                "DK-E303",
                                format!(
                                    "`ChunkPool<{region}>.Clear` requires explicit `ref` on the `ChunkRange<{region}>` argument"
                                ),
                                r_span,
                                "pass the `ChunkRange` by `ref` to clear it",
                                format!("pool.Clear(ref {})", expr_label(self.module, *r_expr)),
                            );
                        }
                        let expected_range = Ty::ChunkRange(region.clone());
                        if !self.compatible_expr_in_ctx(ctx, &expected_range, r_ty, *r_expr) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 1 of `ChunkPool<{region}>.Clear` expects `ChunkRange<{region}>`, found `{}`",
                                    r_ty.display()
                                ),
                                r_span,
                            );
                        }
                    }
                    Ty::Void
                }
                "Iter" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`ChunkPool<{region}>.Iter` expects 1 argument `(range)`, found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let expected_range = Ty::ChunkRange(region.clone());
                        if !self.compatible_expr_in_ctx(ctx, &expected_range, &args[0].1, args[0].0)
                        {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 1 of `ChunkPool<{region}>.Iter` expects `ChunkRange<{region}>`, found `{}`",
                                    args[0].1.display()
                                ),
                                self.module.arena.expr_span(args[0].0),
                            );
                        }
                    }
                    Ty::ChunkIter(region.clone())
                }
                other => {
                    self.err(
                        "DK-E308",
                        format!("type `ChunkPool<{region}>` has no method `{other}`"),
                        span,
                    );
                    Ty::Unknown
                }
            },
            Ty::SliceBuilder(region) => match method {
                "Push" => {
                    self.require_mutable_region(ctx, base, span);
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`SliceBuilder<{region}>.Push` expects 1 argument `(id)`, found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let (id_expr, id_ty) = &args[0];
                        let id_ok = match id_ty {
                            Ty::Id { region: hr } | Ty::ProvenId { region: hr } => {
                                hr.is_empty() || hr == region
                            }
                            Ty::Unknown => true,
                            _ => false,
                        };
                        if !id_ok {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 1 of `SliceBuilder<{region}>.Push` expects `Id<{region}>` or `ProvenId<{region}>`, found `{}`",
                                    id_ty.display()
                                ),
                                self.module.arena.expr_span(*id_expr),
                            );
                        }
                    }
                    Ty::Bool
                }
                "Get" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`SliceBuilder<{region}>.Get` expects 1 argument `(idx)`, found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let u32_ty = Ty::Int {
                            signed: false,
                            bits: 32,
                        };
                        if !self.compatible_expr(&u32_ty, &args[0].1, args[0].0) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 1 of `SliceBuilder<{region}>.Get` expects `u32`, found `{}`",
                                    args[0].1.display()
                                ),
                                self.module.arena.expr_span(args[0].0),
                            );
                        }
                    }
                    Ty::Optional(Box::new(Ty::Id {
                        region: region.clone(),
                    }))
                }
                "Reset" => {
                    self.require_mutable_region(ctx, base, span);
                    if !args.is_empty() {
                        self.err(
                            "DK-E304",
                            format!(
                                "`SliceBuilder<{region}>.Reset` expects 0 arguments, found {}",
                                args.len()
                            ),
                            span,
                        );
                    }
                    Ty::Void
                }
                "AsSliceRange" => {
                    if args.len() != 1 {
                        self.err(
                            "DK-E304",
                            format!(
                                "`SliceBuilder<{region}>.AsSliceRange` expects 1 argument `(offset)`, found {}",
                                args.len()
                            ),
                            span,
                        );
                    } else {
                        let u32_ty = Ty::Int {
                            signed: false,
                            bits: 32,
                        };
                        if !self.compatible_expr(&u32_ty, &args[0].1, args[0].0) {
                            self.err(
                                "DK-E303",
                                format!(
                                    "argument 1 of `SliceBuilder<{region}>.AsSliceRange` expects `u32`, found `{}`",
                                    args[0].1.display()
                                ),
                                self.module.arena.expr_span(args[0].0),
                            );
                        }
                    }
                    Ty::SliceRange {
                        region: region.clone(),
                    }
                }
                other => {
                    self.err(
                        "DK-E308",
                        format!("type `SliceBuilder<{region}>` has no method `{other}`"),
                        span,
                    );
                    Ty::Unknown
                }
            },
            Ty::Channel { region, cap_raw } => crate::par_reduce_chan::check_channel_method_call(
                self, ctx, base, region, cap_raw, method, args, span,
            ),
            Ty::Struct(target) => {
                if let Some(sig) = self.implement_method_sig(target, method) {
                    let impl_modes: Vec<ParamMode> =
                        sig.params.iter().map(|(_, _, m)| *m).collect();
                    self.check_mutable_region_aliasing(
                        ctx,
                        &format!("{target}.{method}"),
                        None,
                        args,
                        &impl_modes,
                    );
                    let (out_frame_refreshes, out_compact_refreshes) =
                        self.check_implement_method_args(ctx, target, method, &sig, args, span);
                    if let Some(destroyed) = self
                        .impl_destroys
                        .get(&(target.clone(), method.to_string()))
                        .cloned()
                    {
                        for dreg in destroyed {
                            ctx.invalidate_region(&dreg);
                        }
                    }
                    if let Some(flipped) = self
                        .impl_flips
                        .get(&(target.clone(), method.to_string()))
                        .cloned()
                    {
                        for freg in flipped {
                            ctx.flip_frame_region(&freg);
                        }
                    }
                    if let Some(compacted) = self
                        .impl_compacts
                        .get(&(target.clone(), method.to_string()))
                        .cloned()
                    {
                        let callee_label = format!("{target}.{method}");
                        for creg in compacted {
                            self.apply_compacted_region(ctx, &creg, &callee_label, span);
                        }
                    }
                    for (aname, fregs) in out_frame_refreshes {
                        ctx.reported_out_ref_escape.remove(&aname);
                        ctx.mark_frame_handles_fresh_at_decl_scope(&aname, fregs);
                    }
                    for (aname, cregs) in out_compact_refreshes {
                        ctx.reported_out_ref_compact_escape.remove(&aname);
                        ctx.mark_compact_handles_fresh_at_decl_scope(&aname, cregs);
                    }
                    sig.ret
                } else {
                    self.err(
                        "DK-E308",
                        format!("type `{target}` has no method `{method}`"),
                        span,
                    );
                    Ty::Unknown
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

    fn implement_method_sig(&mut self, target: &str, method: &str) -> Option<FnSig> {
        let m = self
            .module
            .implements
            .iter()
            .filter(|imp| imp.target_ty == target)
            .find_map(|imp| imp.methods.iter().find(|m| m.name == method))
            .cloned()?;
        Some(self.sig_of(&m))
    }

    fn arg_lambda_compacts(&self, ctx: &FnCtx<'_>, mut arg: ExprId) -> BTreeSet<String> {
        while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) =
            self.module.arena.expr(arg)
        {
            arg = *inner;
        }
        if let Some(regs) = ctx.expr_lambda_compacts.get(&arg) {
            return regs.clone();
        }
        if let Expr::Ident(sym) = self.module.arena.expr(arg) {
            let name = self.module.arena.text.resolve(*sym);
            return ctx.lambda_compacts_of(name);
        }
        BTreeSet::new()
    }

    fn check_no_compacting_closure_arg(&mut self, ctx: &FnCtx<'_>, arg: ExprId, callee_desc: &str) {
        let compacted = self.arg_lambda_compacts(ctx, arg);
        if !compacted.is_empty() {
            let regions_list = compacted.into_iter().collect::<Vec<_>>().join(", ");
            self.err_fix(
                "DK-E503",
                format!(
                    "closures that invoke `Compact()` (on `{regions_list}`) cannot be passed as opaque `fn(...)` callbacks to `{callee_desc}`"
                ),
                self.module.arena.expr_span(arg),
                "`Compact()` requires static quiescence and cannot be hidden behind an opaque `fn(...)` parameter",
                "call `Compact()` directly in a concrete function instead of passing a compacting closure as a callback",
            );
        }
    }

    fn check_deferred_compact_uses(&mut self, ctx: &FnCtx<'_>, region: &str, compact_span: Span) {
        let spans: Vec<Span> = ctx
            .deferred_compact_uses
            .iter()
            .filter_map(|scope| scope.get(region))
            .flatten()
            .copied()
            .collect();
        for defer_span in spans {
            self.err_fix(
                "DK-E503",
                format!(
                    "cannot compact region `{region}` while an active `defer` block captures a handle to `{region}` (the `defer` will run after compaction)"
                ),
                compact_span,
                format!(
                    "a `defer` block registered at line {} uses a handle or cursor to `{region}` and will execute after `Compact()`",
                    defer_span.line.max(1)
                ),
                format!(
                    "finish or remove the `defer` using `{region}` handles before calling `Compact()`, or move `Compact()` into a `defer` registered earlier"
                ),
            );
        }
    }

    fn apply_compacted_region(
        &mut self,
        ctx: &mut FnCtx<'_>,
        region: &str,
        callee_label: &str,
        span: Span,
    ) {
        if ctx.in_parallel {
            self.err_fix(
                "DK-E503",
                format!(
                    "cannot call `{callee_label}` which compacts region `{region}` inside a `parallel` block"
                ),
                span,
                "`Compact()` requires exclusive quiescent access and cannot run inside `parallel`",
                format!("move `{callee_label}` outside the `parallel` block"),
            );
        }
        if ctx
            .active_foreach_regions
            .iter()
            .any(|r| r.as_str() == region)
        {
            self.err_fix(
                "DK-E503",
                format!(
                    "cannot call `{callee_label}` which compacts region `{region}` while iterating `{region}` in an enclosing `foreach`"
                ),
                span,
                format!("finish iterating `{region}` before calling `{callee_label}`"),
                format!("move `{callee_label}` after the `foreach` loop over `{region}`"),
            );
        }
        if ctx
            .active_snapshots
            .iter()
            .any(|(_, r)| r.as_str() == region)
        {
            self.err_fix(
                "DK-E503",
                format!(
                    "cannot call `{callee_label}` which compacts region `{region}` inside an active `snapshot` block"
                ),
                span,
                "`Compact()` cannot execute inside a `snapshot` scope",
                format!("move `{callee_label}` outside the `snapshot` block"),
            );
        }
        self.check_deferred_compact_uses(ctx, region, span);
        ctx.compact_region(region);
    }

    fn check_region_compact(
        &mut self,
        ctx: &mut FnCtx<'_>,
        region: &str,
        args: &[(ExprId, Ty)],
        span: Span,
        base: ExprId,
    ) {
        if ctx.schema_bounds.contains_key(region) || !self.regions.contains_key(region) {
            self.err_fix(
                "DK-E503",
                format!(
                    "`Compact()` requires a concrete `region` type, not schema-bounded generic `{region}`"
                ),
                span,
                "`Compact()` must statically verify region attributes (`[Monotonic]`/`[Frame]`) and module-wide foreign-key completeness across all concrete dependent regions",
                format!("call `Compact(...)` on a concrete `region` instead of generic `{region}`"),
            );
            return;
        }
        if self
            .regions
            .get(region)
            .is_some_and(|info| info.is_interned)
        {
            self.err_fix(
                "DK-E306",
                format!("cannot call `Compact` on `[Interned]` region `{region}`"),
                span,
                format!(
                    "`{region}` is marked `[Interned]` (append-only deduplicated storage) and cannot be compacted"
                ),
                format!("use `Intern(...)` / `TryIntern(...)` / `Find(...)` on `{region}`"),
            );
            return;
        }
        if self
            .regions
            .get(region)
            .is_some_and(|info| info.has_compressed_columns)
        {
            self.err_fix(
                "DK-E322",
                format!(
                    "cannot call `Compact` on region `{region}` containing `[Compressed]` column(s)"
                ),
                span,
                "`Compact()` performs raw slot-element moves that are incompatible with block-compressed `[Compressed]` columns",
                "remove `Compact(...)` or remove `[Compressed]` from this region's columns",
            );
            return;
        }
        if self
            .regions
            .get(region)
            .is_some_and(|info| info.is_append_delta)
        {
            self.err_fix(
                "DK-E306",
                format!("cannot call `Compact` on `[AppendDelta]` region `{region}`"),
                span,
                format!(
                    "`{region}` is marked `[AppendDelta]` (immutable base slab + delta overlay) and does not support `Compact()`"
                ),
                format!(
                    "use `FlushDeltas()` / `DiscardDeltas()` on `{region}`, or remove `[AppendDelta]`"
                ),
            );
            return;
        }
        if self
            .regions
            .get(region)
            .is_some_and(|info| info.is_monotonic)
        {
            self.err_fix(
                "DK-E306",
                format!("cannot call `Compact` on `[Monotonic]` region `{region}`"),
                span,
                format!(
                    "`{region}` is marked `[Monotonic]` (append-only) and has no holes or epochs to compact"
                ),
                format!(
                    "remove `Compact(...)` or remove `[Monotonic]` from `region {region}`"
                ),
            );
            return;
        }
        if self.regions.get(region).is_some_and(|info| info.is_frame) {
            self.err_fix(
                "DK-E319",
                format!("cannot call `Compact` on `[Frame]` region `{region}`"),
                span,
                format!(
                    "`{region}` is a `[Frame]` region; reset all slots together with `FlipFrame()` instead of `Compact()`"
                ),
                "replace `Compact(...)` with `FlipFrame()` at the frame boundary",
            );
            return;
        }
        self.require_mutable_region(ctx, base, span);

        let mut base_unwrapped = base;
        while let Expr::Grouped(inner) = self.module.arena.expr(base_unwrapped) {
            base_unwrapped = *inner;
        }
        let recv_var_name = match self.module.arena.expr(base_unwrapped) {
            Expr::Ident(sym) => Some(self.module.arena.text.resolve(*sym).to_string()),
            _ => None,
        };
        let recv_label = expr_label(self.module, base_unwrapped);

        if ctx.in_parallel {
            self.err_fix(
                "DK-E503",
                format!("cannot call `Compact` on region `{region}` inside a `parallel` block"),
                span,
                "`Compact()` requires exclusive quiescent access to the region and all dependent regions",
                format!("move `{recv_label}.Compact(...)` outside the `parallel` block"),
            );
        }
        if ctx
            .active_foreach_regions
            .iter()
            .any(|r| r.as_str() == region)
        {
            self.err_fix(
                "DK-E503",
                format!(
                    "cannot call `Compact` on region `{region}` while iterating `{region}` in an enclosing `foreach`"
                ),
                span,
                format!("finish iterating `{region}` before calling `{recv_label}.Compact(...)`"),
                format!("move `{recv_label}.Compact(...)` after the `foreach` loop"),
            );
        }
        if recv_var_name
            .as_deref()
            .is_some_and(|v| ctx.active_snapshots.iter().any(|(sv, _)| sv == v))
            || ctx
                .active_snapshots
                .iter()
                .any(|(_, r)| r.as_str() == region)
        {
            self.err_fix(
                "DK-E503",
                format!(
                    "cannot call `Compact` on region `{region}` inside an active `snapshot` block"
                ),
                span,
                "`Compact()` cannot execute inside a `snapshot` scope",
                format!("move `{recv_label}.Compact(...)` outside the `snapshot` block"),
            );
        }

        let mut passed_dep_regions: BTreeSet<String> = BTreeSet::new();
        let mut passed_dep_vars: BTreeSet<String> = BTreeSet::new();

        for &(arg_id, ref arg_ty) in args {
            let arg_span = self.module.arena.expr_span(arg_id);
            let ref_inner = match self.module.arena.expr(arg_id) {
                Expr::Ref(inner) => Some(*inner),
                _ => None,
            };
            let inner_id = if let Some(inner) = ref_inner {
                inner
            } else {
                let arg_label = expr_label(self.module, arg_id);
                self.err_fix(
                    "DK-E503",
                    format!(
                        "dependent region argument `{arg_label}` in `{recv_label}.Compact(...)` must be passed with `ref`"
                    ),
                    arg_span,
                    "`Compact()` mutates foreign-key columns in place and requires explicit `ref` on every dependent region argument",
                    format!("{recv_label}.Compact(ref {arg_label})"),
                );
                arg_id
            };
            let mut inner_unwrapped = inner_id;
            while let Expr::Grouped(inner) = self.module.arena.expr(inner_unwrapped) {
                inner_unwrapped = *inner;
            }
            match arg_ty {
                Ty::Region(dep_region) => {
                    let dep_sym = match self.module.arena.expr(inner_unwrapped) {
                        Expr::Ident(sym) => Some(*sym),
                        _ => None,
                    };
                    let Some(dep_sym) = dep_sym else {
                        self.err_fix(
                            "DK-E303",
                            format!(
                                "argument of `{region}.Compact(...)` must be a mutable region variable passed by `ref`"
                            ),
                            arg_span,
                            "pass a local or parameter region variable by `ref`",
                            format!("{recv_label}.Compact(ref dep)"),
                        );
                        continue;
                    };
                    let dep_var = self.module.arena.text.resolve(dep_sym).to_string();
                    self.require_mutable_region(ctx, inner_unwrapped, arg_span);
                    if recv_var_name.as_deref() == Some(dep_var.as_str()) {
                        self.err_fix(
                            "DK-E503",
                            format!(
                                "cannot pass receiver `{dep_var}` to `{recv_label}.Compact(...)`; self-referential `Id<{region}>` columns on `{region}` are remapped automatically"
                            ),
                            arg_span,
                            format!(
                                "remove `ref {dep_var}` from `{recv_label}.Compact(...)` — self-FK columns are remapped without passing `{dep_var}`"
                            ),
                            format!("{recv_label}.Compact()"),
                        );
                        continue;
                    }
                    if !passed_dep_vars.insert(dep_var.clone()) {
                        self.err_fix(
                            "DK-E503",
                            format!(
                                "duplicate dependent region argument `ref {dep_var}` in `{recv_label}.Compact(...)`"
                            ),
                            arg_span,
                            "each dependent region variable must be passed at most once",
                            format!("remove the duplicate `ref {dep_var}` argument"),
                        );
                        continue;
                    }
                    passed_dep_regions.insert(dep_region.clone());
                    if self
                        .regions
                        .get(dep_region)
                        .is_some_and(|info| info.is_append_delta)
                    {
                        self.err_fix(
                            "DK-E306",
                            format!(
                                "cannot pass `[AppendDelta]` region `{dep_region}` (`{dep_var}`) as `ref` dependent to `{recv_label}.Compact(...)`"
                            ),
                            arg_span,
                            format!(
                                "`{dep_region}` is marked `[AppendDelta]` (immutable base slab + delta overlay) and cannot be rewritten in place by `Compact()`"
                            ),
                            format!(
                                "remove `[AppendDelta]` from `region {dep_region}` or avoid compacting `{region}`"
                            ),
                        );
                        continue;
                    }
                    if !self.region_has_direct_fk_to(dep_region, region) {
                        self.err_fix(
                            "DK-E503",
                            format!(
                                "region `{dep_region}` has no `Id<{region}>` foreign-key columns targeting `{region}` and cannot be passed to `{recv_label}.Compact(...)`"
                            ),
                            arg_span,
                            format!(
                                "only pass dependent regions that declare at least one `Id<{region}>` or `Id<{region}>?` column"
                            ),
                            format!("remove `ref {dep_var}` from `{recv_label}.Compact(...)`"),
                        );
                    }
                    if ctx
                        .active_foreach_regions
                        .iter()
                        .any(|r| r.as_str() == dep_region.as_str())
                    {
                        self.err_fix(
                            "DK-E503",
                            format!(
                                "cannot pass dependent region `{dep_region}` (`{dep_var}`) to `{recv_label}.Compact(...)` while iterating `{dep_region}` in an enclosing `foreach`"
                            ),
                            arg_span,
                            format!(
                                "finish iterating `{dep_region}` before compacting `{region}`"
                            ),
                            format!("move `{recv_label}.Compact(...)` after the `foreach` loop"),
                        );
                    }
                }
                Ty::Unknown => {}
                other => {
                    self.err_fix(
                        "DK-E303",
                        format!(
                            "argument of `{region}.Compact(...)` must be a dependent region passed by `ref`, found `{}`",
                            other.display()
                        ),
                        arg_span,
                        format!(
                            "pass only mutable dependent regions with `Id<{region}>` columns to `{recv_label}.Compact(ref ...)`"
                        ),
                        format!("{recv_label}.Compact()"),
                    );
                }
            }
        }

        // Module-wide nested FK check (including `R` itself, included schemas, and variant cases).
        let nested_fk_hits: Vec<(String, String, String)> = self
            .regions
            .iter()
            .flat_map(|(rname, rinfo)| {
                rinfo
                    .column_type_refs
                    .iter()
                    .filter(|(_, cty)| {
                        crate::type_contains_nested_fk(
                            cty,
                            region,
                            &self.module.structs,
                            &self.module.type_aliases,
                        )
                    })
                    .map(|(cname, cty)| (rname.clone(), cname.clone(), cty.format_dekker()))
            })
            .collect();
        for (rname, cname, ty_str) in nested_fk_hits {
            self.err_fix(
                "DK-E503",
                format!(
                    "cannot compact region `{region}` because column `{rname}.{cname}` embeds a handle to `{region}` inside `{ty_str}`"
                ),
                span,
                format!(
                    "handles to `{region}` must be top-level `Id<{region}>` or `Id<{region}>?` columns so `Compact()` can remap them"
                ),
                format!(
                    "flatten `{rname}.{cname}` into a top-level `Id<{region}>` or `Id<{region}>?` column"
                ),
            );
        }

        // Module-wide and in-scope FK completeness check for every other region schema `Dep != R`.
        let dep_schemas_with_fk: Vec<String> = self
            .regions
            .keys()
            .filter(|dep_name| {
                dep_name.as_str() != region && self.region_has_direct_fk_to(dep_name, region)
            })
            .cloned()
            .collect();

        let dep_schema_set: BTreeSet<&str> =
            dep_schemas_with_fk.iter().map(String::as_str).collect();
        let mut in_scope_dep_vars: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for scope in &ctx.scopes {
            for (vname, local) in scope {
                if let Ty::Region(dep_name) = &local.ty {
                    if dep_schema_set.contains(dep_name.as_str()) {
                        in_scope_dep_vars
                            .entry(dep_name.clone())
                            .or_default()
                            .insert(vname.clone());
                    }
                }
            }
        }

        for dep_schema in &dep_schemas_with_fk {
            if let Some(vars) = in_scope_dep_vars.get(dep_schema) {
                for vname in vars {
                    if !passed_dep_vars.contains(vname) {
                        self.err_fix(
                            "DK-E503",
                            format!(
                                "in-scope dependent region `{vname}` of type `{dep_schema}` holds `Id<{region}>` foreign-key columns and must be passed to `{recv_label}.Compact(...)`"
                            ),
                            span,
                            format!(
                                "pass every live `{dep_schema}` instance by `ref` so its `Id<{region}>` columns are remapped atomically"
                            ),
                            format!("pass `ref {vname}` to `{recv_label}.Compact(...)`"),
                        );
                    }
                }
            } else if !passed_dep_regions.contains(dep_schema) {
                self.err_fix(
                    "DK-E503",
                    format!(
                        "dependent region schema `{dep_schema}` declares `Id<{region}>` foreign-key columns and must be passed by `ref` to `{recv_label}.Compact(...)`"
                    ),
                    span,
                    format!(
                        "`{dep_schema}` holds foreign keys into `{region}`; pass a mutable `{dep_schema}` by `ref` to `{recv_label}.Compact(...)`"
                    ),
                    format!("pass a mutable `{dep_schema}` via `{recv_label}.Compact(ref ...)`"),
                );
            }
        }

        self.check_deferred_compact_uses(ctx, region, span);
        ctx.compact_region(region);
    }

    #[allow(clippy::type_complexity)]
    fn check_implement_method_args(
        &mut self,
        ctx: &mut FnCtx<'_>,
        target: &str,
        method: &str,
        sig: &FnSig,
        args: &[(ExprId, Ty)],
        span: Span,
    ) -> (
        Vec<(String, BTreeSet<String>)>,
        Vec<(String, BTreeSet<String>)>,
    ) {
        let mut out_frame_refreshes = Vec::new();
        let mut out_compact_refreshes = Vec::new();
        let method_desc = format!("{target}.{method}");
        for &(arg_id, _) in args {
            self.check_no_compacting_closure_arg(ctx, arg_id, &method_desc);
        }
        if args.len() != sig.params.len() {
            self.err(
                "DK-E304",
                format!(
                    "method `{target}.{method}` expects {} argument(s), found {}",
                    sig.params.len(),
                    args.len()
                ),
                span,
            );
            return (out_frame_refreshes, out_compact_refreshes);
        }
        for (i, &(arg_id, ref arg_ty)) in args.iter().enumerate() {
            if matches!(arg_ty, Ty::Region(_)) && !matches!(sig.params[i].2, ParamMode::In) {
                self.require_active_phased_region(ctx, arg_id, self.module.arena.expr_span(arg_id));
            }
            if matches!(sig.params[i].2, ParamMode::Ref | ParamMode::Out) {
                let arg_span = self.module.arena.expr_span(arg_id);
                self.check_writable(ctx, arg_id, arg_span);
                self.check_ref_column_addressable(ctx, arg_id, arg_span);
            }
            if ctx.in_ghost
                && matches!(sig.params[i].2, ParamMode::Move)
                && !matches!(self.module.arena.expr(arg_id), Expr::Move(_))
            {
                if let Some(aname) = extract_ident_var_name(self.module, arg_id) {
                    if self.lookup(ctx, &aname).is_some_and(|l| !l.is_ghost) {
                        self.err(
                            "DK-E326",
                            format!(
                                "`ghost` code cannot pass non-ghost variable `{aname}` via `move`"
                            ),
                            self.module.arena.expr_span(arg_id),
                        );
                    }
                }
            }
            if !self.compatible_expr_in_ctx(ctx, &sig.params[i].1, arg_ty, arg_id) {
                let code = self.mismatch_code_expr(ctx, &sig.params[i].1, arg_ty, arg_id);
                let repair = if code == "DK-E318" {
                    type_repair("DK-E318", "")
                } else {
                    default_literal(&sig.params[i].1)
                };
                self.err_fix(
                    code,
                    format!(
                        "argument {} (`{}`) of `{target}.{method}` expects `{}`, found `{}`",
                        i + 1,
                        sig.params[i].0,
                        sig.params[i].1.display(),
                        arg_ty.display()
                    ),
                    self.module.arena.expr_span(arg_id),
                    format!(
                        "pass a `{}` for parameter `{}`; {}",
                        sig.params[i].1.display(),
                        sig.params[i].0,
                        conversion_guidance(&sig.params[i].1)
                    ),
                    repair,
                );
            }
            if matches!(sig.params[i].2, ParamMode::Ref | ParamMode::Out) {
                let mut unwrapped_arg = arg_id;
                while let Expr::Grouped(inner) | Expr::Ref(inner) =
                    self.module.arena.expr(unwrapped_arg)
                {
                    unwrapped_arg = *inner;
                }
                if let Expr::Ident(asym) = self.module.arena.expr(unwrapped_arg) {
                    let aname = self.module.arena.text.resolve(*asym).to_string();
                    ctx.clear_proven_handle(&aname);
                    if let Some(region) = proven_id_region_of_ty(&sig.params[i].1) {
                        ctx.mark_proven_at_decl_scope(&aname, region.to_string());
                    }
                    if matches!(sig.params[i].2, ParamMode::Out) {
                        let fregs = self.frame_handle_regions_of_ty(&sig.params[i].1);
                        if !fregs.is_empty() {
                            out_frame_refreshes.push((aname.clone(), fregs));
                        }
                        let cregs = self.compact_handle_regions_of_ty(&sig.params[i].1);
                        if !cregs.is_empty() {
                            out_compact_refreshes.push((aname, cregs));
                        }
                    }
                }
            }
        }
        (out_frame_refreshes, out_compact_refreshes)
    }

    fn is_spawn_to_proto(&self, ctx: &FnCtx<'_>, expected: &Ty, found: &Ty, expr: ExprId) -> bool {
        match (expected, found) {
            (Ty::OwnedProto { region: er, .. }, Ty::Id { region: fr }) => {
                er == fr
                    && matches!(
                        self.region_spawn_call(ctx, expr),
                        Some((false, ref r)) if r == er
                    )
            }
            (Ty::Optional(inner), Ty::Id { region: fr }) => match inner.as_ref() {
                Ty::OwnedProto { region: er, .. } => {
                    er == fr
                        && matches!(
                            self.region_spawn_call(ctx, expr),
                            Some((false, ref r)) if r == er
                        )
                }
                _ => false,
            },
            (Ty::Optional(e_inner), Ty::Optional(f_inner)) => {
                match (e_inner.as_ref(), f_inner.as_ref()) {
                    (Ty::OwnedProto { region: er, .. }, Ty::Id { region: fr }) => {
                        er == fr
                            && matches!(
                                self.region_spawn_call(ctx, expr),
                                Some((true, ref r)) if r == er
                            )
                    }
                    _ => false,
                }
            }
            (Ty::Result { ok: eok, err: eerr }, Ty::Result { ok: fok, err: ferr }) => {
                self.compatible(eerr, ferr) && self.is_spawn_to_proto(ctx, eok, fok, expr)
            }
            _ => false,
        }
    }

    fn compatible(&self, expected: &Ty, found: &Ty) -> bool {
        if matches!(expected, Ty::Unknown) || matches!(found, Ty::Unknown) {
            return true;
        }
        if expected == found {
            return true;
        }
        match (expected, found) {
            (Ty::Int { .. }, Ty::IntLit)
            | (Ty::Enum(_), Ty::IntLit)
            | (Ty::TextId, Ty::IntLit)
            | (Ty::Id { .. }, Ty::IntLit) => true,
            (Ty::Float { unit: eu, .. }, Ty::FloatLit { unit: fu }) => eu == fu,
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
            (Ty::Id { region: a }, Ty::Id { region: b })
            | (Ty::Id { region: a }, Ty::ProvenId { region: b })
            | (Ty::ProvenId { region: a }, Ty::ProvenId { region: b }) => {
                a.is_empty() || b.is_empty() || a == b
            }
            (Ty::OwnedId { region: a }, Ty::OwnedId { region: b }) => a == b,
            (
                Ty::OwnedProto {
                    region: ra,
                    proto: pa,
                    state: sa,
                },
                Ty::OwnedProto {
                    region: rb,
                    proto: pb,
                    state: sb,
                },
            ) => ra == rb && pa == pb && sa == sb,
            (
                Ty::Span {
                    elem: ea,
                    readonly: ra,
                },
                Ty::Span {
                    elem: eb,
                    readonly: rb,
                },
            ) => {
                (*ra || !*rb)
                    && (ea == eb
                        || matches!(ea.as_ref(), Ty::Unknown)
                        || matches!(eb.as_ref(), Ty::Unknown))
            }
            (Ty::SliceRange { region: a }, Ty::SliceRange { region: b }) => {
                a.is_empty() || b.is_empty() || a == b
            }
            (Ty::ChunkPool(a), Ty::ChunkPool(b))
            | (Ty::ChunkRange(a), Ty::ChunkRange(b))
            | (Ty::SliceBuilder(a), Ty::SliceBuilder(b)) => a.is_empty() || b.is_empty() || a == b,
            (
                Ty::Channel {
                    region: ra,
                    cap_raw: ca,
                },
                Ty::Channel {
                    region: rb,
                    cap_raw: cb,
                },
            ) => {
                let norm_cap = |raw: &str| -> String {
                    let clean = raw.trim().replace('_', "");
                    if let Ok(v) = clean.parse::<u64>() {
                        return v.to_string();
                    }
                    if let Some(ConstValue::Int(v)) = self.const_values.get(raw.trim()) {
                        return v.to_string();
                    }
                    clean
                };
                (ra.is_empty() || rb.is_empty() || ra == rb) && norm_cap(ca) == norm_cap(cb)
            }
            (Ty::Region(a), Ty::Region(b)) => a == b || self.schemas.contains_key(a),
            (Ty::Cursor { region: a }, Ty::Cursor { region: b }) => a == b,
            _ => false,
        }
    }

    fn resolve_region_receiver_in_ctx(&self, ctx: &FnCtx<'_>, mut expr: ExprId) -> Option<String> {
        while let Expr::Grouped(inner) = self.module.arena.expr(expr) {
            expr = *inner;
        }
        match self.module.arena.expr(expr) {
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(*sym);
                let local = self.lookup(ctx, name)?;
                if let Ty::Region(reg) = local.ty {
                    if self.regions.contains_key(&reg) || ctx.schema_bounds.contains_key(&reg) {
                        return Some(reg);
                    }
                }
                None
            }
            Expr::Call { callee, .. } => {
                if let Expr::Field { base, field } = self.module.arena.expr(*callee) {
                    if self.module.arena.text.resolve(*field) == "Init" {
                        if let Expr::Ident(sym) = self.module.arena.expr(*base) {
                            let name = self.module.arena.text.resolve(*sym);
                            if self.regions.contains_key(name) {
                                return Some(name.to_string());
                            }
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn region_spawn_call(&self, ctx: &FnCtx<'_>, mut expr: ExprId) -> Option<(bool, String)> {
        loop {
            match self.module.arena.expr(expr) {
                Expr::Grouped(inner) | Expr::Move(inner) | Expr::OkVal(Some(inner)) => {
                    expr = *inner
                }
                Expr::Call { callee, .. } => {
                    if let Expr::Field { base, field } = self.module.arena.expr(*callee) {
                        let method = self.module.arena.text.resolve(*field);
                        let is_try = match method {
                            "Spawn" | "SpawnDefault" | "AcquireOwned" | "Intern" => false,
                            "TrySpawn" | "TrySpawnDefault" | "TryAcquireOwned" | "TryIntern" => {
                                true
                            }
                            _ => return None,
                        };
                        let region = self.resolve_region_receiver_in_ctx(ctx, *base)?;
                        return Some((is_try, region));
                    }
                    return None;
                }
                _ => return None,
            }
        }
    }

    fn region_spawn_call_in_scopes(
        &self,
        mut expr: ExprId,
        var_regions: &[BTreeMap<String, String>],
    ) -> Option<String> {
        loop {
            match self.module.arena.expr(expr) {
                Expr::Grouped(inner) | Expr::Move(inner) | Expr::OkVal(Some(inner)) => {
                    expr = *inner
                }
                Expr::Call { callee, .. } => {
                    if let Expr::Field { base, field } = self.module.arena.expr(*callee) {
                        let method = self.module.arena.text.resolve(*field);
                        if matches!(
                            method,
                            "Spawn"
                                | "SpawnDefault"
                                | "TrySpawn"
                                | "TrySpawnDefault"
                                | "AcquireOwned"
                                | "TryAcquireOwned"
                                | "Intern"
                                | "TryIntern"
                        ) {
                            let mut b = *base;
                            while let Expr::Grouped(inner) = self.module.arena.expr(b) {
                                b = *inner;
                            }
                            return match self.module.arena.expr(b) {
                                Expr::Ident(sym) => {
                                    let bname = self.module.arena.text.resolve(*sym);
                                    Self::lookup_var_region(var_regions, bname)
                                }
                                Expr::Call { callee: c2, .. } => {
                                    if let Expr::Field {
                                        base: b2,
                                        field: f2,
                                    } = self.module.arena.expr(*c2)
                                    {
                                        if self.module.arena.text.resolve(*f2) == "Init" {
                                            if let Expr::Ident(sym) = self.module.arena.expr(*b2) {
                                                let rname = self.module.arena.text.resolve(*sym);
                                                if self.regions.contains_key(rname) {
                                                    return Some(rname.to_string());
                                                }
                                            }
                                        }
                                    }
                                    None
                                }
                                _ => None,
                            };
                        }
                    }
                    return None;
                }
                _ => return None,
            }
        }
    }

    fn expr_is_proven_for_region(&self, ctx: &FnCtx<'_>, mut expr: ExprId, region: &str) -> bool {
        while let Expr::Grouped(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::OkVal(Some(inner)) = self.module.arena.expr(expr)
        {
            expr = *inner;
        }
        if matches!(self.module.arena.expr(expr), Expr::NoneLit) {
            return false;
        }
        if let Expr::Ident(sym) = self.module.arena.expr(expr) {
            let name = self.module.arena.text.resolve(*sym);
            if self
                .lookup(ctx, name)
                .is_some_and(|l| matches!(l.ty, Ty::Optional(_)))
            {
                return false;
            }
        }
        if self
            .regions
            .get(region)
            .is_some_and(|r| r.is_monotonic || r.is_interned)
        {
            return true;
        }
        if ctx.region_is_uniquely_frozen(region) {
            return true;
        }
        if ctx.proven_exprs.get(&expr).map(String::as_str) == Some(region) {
            return true;
        }
        if matches!(
            self.region_spawn_call(ctx, expr),
            Some((false, ref r)) if r == region
        ) {
            return true;
        }
        match self.module.arena.expr(expr) {
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(*sym);
                ctx.is_proven_handle(name, region)
            }
            Expr::Call { .. } => {
                if let Some(tr) = self.expr_types.get(&expr) {
                    if (tr.name == "ProvenId"
                        || (tr.name == "OwnedId" && tr.split_owned_protocol().is_none()))
                        && !tr.optional
                        && tr.error_ty.is_none()
                    {
                        if let Some(unit) = &tr.unit {
                            let resolved = self
                                .type_aliases
                                .get(unit.trim())
                                .map_or(unit.trim(), |a| a.base_ty.name.as_str());
                            return resolved == region;
                        }
                    }
                }
                false
            }
            Expr::Binary {
                op: BinaryOp::Coalesce,
                lhs,
                rhs,
            } => {
                self.expr_opt_payload_is_proven_for_region(ctx, *lhs, region)
                    && self.expr_is_proven_for_region(ctx, *rhs, region)
            }
            _ => false,
        }
    }

    fn expr_opt_payload_is_proven_for_region(
        &self,
        ctx: &FnCtx<'_>,
        mut expr: ExprId,
        region: &str,
    ) -> bool {
        if self
            .regions
            .get(region)
            .is_some_and(|r| r.is_monotonic || r.is_interned)
        {
            return true;
        }
        if ctx.region_is_uniquely_frozen(region) {
            return true;
        }
        while let Expr::Grouped(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::OkVal(Some(inner)) = self.module.arena.expr(expr)
        {
            expr = *inner;
        }
        if ctx.proven_opt_exprs.get(&expr).map(String::as_str) == Some(region)
            || ctx.proven_exprs.get(&expr).map(String::as_str) == Some(region)
        {
            return true;
        }
        if matches!(
            self.region_spawn_call(ctx, expr),
            Some((_, ref r)) if r == region
        ) {
            return true;
        }
        match self.module.arena.expr(expr) {
            Expr::NoneLit => true,
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(*sym);
                ctx.is_proven_handle(name, region)
            }
            Expr::Call { .. } => {
                if let Some(tr) = self.expr_types.get(&expr) {
                    if (tr.name == "ProvenId"
                        || (tr.name == "OwnedId" && tr.split_owned_protocol().is_none()))
                        && tr.error_ty.is_none()
                    {
                        if let Some(unit) = &tr.unit {
                            let resolved = self
                                .type_aliases
                                .get(unit.trim())
                                .map_or(unit.trim(), |a| a.base_ty.name.as_str());
                            return resolved == region;
                        }
                    }
                }
                false
            }
            Expr::Binary {
                op: BinaryOp::Coalesce,
                lhs,
                rhs,
            } => {
                self.expr_opt_payload_is_proven_for_region(ctx, *lhs, region)
                    && self.expr_opt_payload_is_proven_for_region(ctx, *rhs, region)
            }
            _ => false,
        }
    }

    fn is_proven_coercion(&self, ctx: &FnCtx<'_>, expected: &Ty, found: &Ty, expr: ExprId) -> bool {
        match (expected, found) {
            (Ty::ProvenId { region: er }, Ty::Id { region: fr }) => {
                (er.is_empty() || fr.is_empty() || er == fr)
                    && (self.expr_is_proven_for_region(ctx, expr, er)
                        || self.expr_uses_stale_frame_handle(ctx, expr)
                        || self.expr_uses_stale_compact_handle(ctx, expr))
            }
            (Ty::Optional(e), Ty::Optional(f)) => match (e.as_ref(), f.as_ref()) {
                (Ty::ProvenId { region: er }, Ty::Id { region: fr }) => {
                    (er.is_empty() || fr.is_empty() || er == fr)
                        && (self.expr_opt_payload_is_proven_for_region(ctx, expr, er)
                            || self.expr_uses_stale_frame_handle(ctx, expr)
                            || self.expr_uses_stale_compact_handle(ctx, expr))
                }
                _ => false,
            },
            (Ty::Optional(e), f) if !matches!(f, Ty::Optional(_)) => {
                self.is_proven_coercion(ctx, e, f, expr)
            }
            (Ty::Result { ok: eok, err: eerr }, Ty::Result { ok: fok, err: ferr }) => {
                self.compatible(eerr, ferr) && self.is_proven_coercion(ctx, eok, fok, expr)
            }
            _ => false,
        }
    }

    fn is_invalidated_proven_id(
        &self,
        ctx: &FnCtx<'_>,
        expected: &Ty,
        found: &Ty,
        expr: ExprId,
    ) -> bool {
        if self.expr_uses_stale_frame_handle(ctx, expr)
            || self.expr_uses_stale_compact_handle(ctx, expr)
        {
            return false;
        }
        match (expected, found) {
            (Ty::ProvenId { region: er }, Ty::ProvenId { region: fr }) => {
                !er.is_empty() && er == fr && !self.expr_is_proven_for_region(ctx, expr, er)
            }
            (Ty::Optional(e), Ty::Optional(f)) => match (e.as_ref(), f.as_ref()) {
                (Ty::ProvenId { region: er }, Ty::ProvenId { region: fr }) => {
                    !er.is_empty()
                        && er == fr
                        && !self.expr_opt_payload_is_proven_for_region(ctx, expr, er)
                }
                _ => false,
            },
            (Ty::Optional(e), f) if !matches!(f, Ty::Optional(_)) => {
                self.is_invalidated_proven_id(ctx, e, f, expr)
            }
            (Ty::Result { ok: eok, err: eerr }, Ty::Result { ok: fok, err: ferr }) => {
                self.compatible(eerr, ferr) && self.is_invalidated_proven_id(ctx, eok, fok, expr)
            }
            _ => false,
        }
    }

    fn mismatch_code_expr(
        &self,
        ctx: &FnCtx<'_>,
        expected: &Ty,
        found: &Ty,
        expr: ExprId,
    ) -> &'static str {
        if is_proto_mismatch(expected, found) {
            "DK-E317"
        } else if is_proven_id_mismatch(expected, found)
            || self.is_invalidated_proven_id(ctx, expected, found, expr)
        {
            "DK-E318"
        } else if is_unit_mismatch(expected, found) {
            "DK-E312"
        } else {
            "DK-E303"
        }
    }

    fn compatible_expr_in_ctx(
        &self,
        ctx: &FnCtx<'_>,
        expected: &Ty,
        found: &Ty,
        expr: ExprId,
    ) -> bool {
        if self.is_invalidated_proven_id(ctx, expected, found, expr) {
            return false;
        }
        if self.is_proven_coercion(ctx, expected, found, expr) {
            return true;
        }
        if self.is_spawn_to_proto(ctx, expected, found, expr) {
            return true;
        }
        self.compatible_expr(expected, found, expr)
    }

    fn compatible_operands_in_ctx(
        &self,
        ctx: &FnCtx<'_>,
        left: &Ty,
        right: &Ty,
        left_expr: ExprId,
        right_expr: ExprId,
    ) -> bool {
        self.compatible_expr_in_ctx(ctx, left, right, right_expr)
            || self.compatible_expr_in_ctx(ctx, right, left, left_expr)
    }

    fn compatible_expr(&self, expected: &Ty, found: &Ty, expr: ExprId) -> bool {
        if !self.compatible(expected, found) {
            return false;
        }
        let Ty::Int { signed, bits } = expected else {
            return true;
        };
        if !matches!(found, Ty::IntLit) {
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

    fn column_ty(&self, ctx: &FnCtx<'_>, region: &str, col: &str) -> Option<Ty> {
        if let Some(info) = self.regions.get(region) {
            return info.columns.get(col).cloned();
        }
        if let Some(schema) = ctx.schema_bounds.get(region) {
            return self.schemas.get(schema).and_then(|c| c.get(col).cloned());
        }
        None
    }

    fn is_derived_column_on(&self, ctx: &FnCtx<'_>, region: &str, col: &str) -> bool {
        if let Some(info) = self.regions.get(region) {
            return info.derived_columns.contains(col);
        }
        if let Some(schema) = ctx.schema_bounds.get(region) {
            return self
                .schema_derived_columns
                .get(schema)
                .is_some_and(|cols| cols.contains(col));
        }
        false
    }

    fn is_ghost_column_on(&self, ctx: &FnCtx<'_>, region: &str, col: &str) -> bool {
        if let Some(info) = self.regions.get(region) {
            return info.ghost_columns.contains(col);
        }
        if let Some(schema) = ctx.schema_bounds.get(region) {
            return self
                .schema_ghost_columns
                .get(schema)
                .is_some_and(|cols| cols.contains(col));
        }
        false
    }

    fn cursor_region_of_expr(&self, ctx: &FnCtx<'_>, mut expr: ExprId) -> Option<String> {
        while let Expr::Grouped(inner) = self.module.arena.expr(expr) {
            expr = *inner;
        }
        match self.module.arena.expr(expr) {
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(*sym);
                if let Some(local) = self.lookup(ctx, name) {
                    if let Ty::Cursor { region } = local.ty {
                        return Some(region);
                    }
                }
                None
            }
            Expr::BitIndex { base, .. } => self.resolve_region_receiver_in_ctx(ctx, *base),
            _ => None,
        }
    }

    pub(crate) fn lookup(&self, ctx: &FnCtx<'_>, name: &str) -> Option<Local> {
        for scope in ctx.scopes.iter().rev() {
            if let Some(local) = scope.get(name) {
                return Some(local.clone());
            }
        }
        None
    }

    pub(crate) fn bind_out_var_in_ctx(&self, ctx: &mut FnCtx<'_>, name: String, ty: Ty) {
        if let Some(top) = ctx.scopes.last_mut() {
            top.insert(
                name,
                Local {
                    ty,
                    mode: ParamMode::Default,
                    mutable_region: true,
                    is_constant: false,
                    const_value: None,
                    is_ghost: ctx.in_ghost,
                },
            );
        }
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

    fn is_affine_ty(&self, ty: &Ty) -> bool {
        match ty {
            Ty::OwnedId { .. } | Ty::OwnedProto { .. } | Ty::Unknown => true,
            Ty::Region(r) => self
                .regions
                .get(r)
                .is_some_and(|info| info.is_owned_island || info.is_page_flip),
            Ty::Optional(inner) => self.is_affine_ty(inner),
            Ty::Result { ok, err } => self.is_affine_ty(ok) || self.is_affine_ty(err),
            _ => false,
        }
    }

    fn is_readonly_span_expr(&self, ctx: &FnCtx<'_>, mut expr: ExprId) -> bool {
        while let Expr::Grouped(inner) = self.module.arena.expr(expr) {
            expr = *inner;
        }
        if self
            .expr_types
            .get(&expr)
            .is_some_and(|tr| tr.name == "ReadOnlySpan")
        {
            return true;
        }
        if let Expr::Ident(sym) = self.module.arena.expr(expr) {
            let name = self.module.arena.text.resolve(*sym);
            if let Some(local) = self.lookup(ctx, name) {
                return matches!(local.ty, Ty::Span { readonly: true, .. });
            }
        }
        false
    }

    fn is_any_span_expr(&self, ctx: &FnCtx<'_>, mut expr: ExprId) -> bool {
        while let Expr::Grouped(inner) = self.module.arena.expr(expr) {
            expr = *inner;
        }
        if self
            .expr_types
            .get(&expr)
            .is_some_and(|tr| matches!(tr.name.as_str(), "Span" | "ReadOnlySpan"))
        {
            return true;
        }
        if let Expr::Ident(sym) = self.module.arena.expr(expr) {
            let name = self.module.arena.text.resolve(*sym);
            if let Some(local) = self.lookup(ctx, name) {
                return matches!(local.ty, Ty::Span { .. });
            }
        }
        false
    }

    fn check_writable(&mut self, ctx: &mut FnCtx<'_>, target: ExprId, span: Span) {
        match self.module.arena.expr(target) {
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(*sym);
                if let Some(local) = self.lookup(ctx, name) {
                    if ctx.in_ghost && !local.is_ghost {
                        self.err(
                            "DK-E326",
                            format!("`ghost` code cannot mutate non-ghost variable `{name}`"),
                            span,
                        );
                        return;
                    }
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
            Expr::BitIndex { base, .. } => {
                if ctx.in_ghost && self.is_any_span_expr(ctx, *base) {
                    self.err(
                        "DK-E326",
                        format!(
                            "`ghost` code cannot write through `Span` `{}`",
                            expr_label(self.module, *base)
                        ),
                        span,
                    );
                    return;
                }
                if self.is_readonly_span_expr(ctx, *base) {
                    self.err_fix(
                        "DK-E306",
                        format!(
                            "cannot write through `ReadOnlySpan` `{}`",
                            expr_label(self.module, *base)
                        ),
                        span,
                        "`ReadOnlySpan<T>` is read-only; mutating elements requires a mutable `Span<T>`",
                        "use `Span<T>` instead of `ReadOnlySpan<T>`, or remove the write",
                    );
                    return;
                }
                if let Some(rvar) = extract_ident_var_name(self.module, *base) {
                    if matches!(
                        ctx.phase_state_of(&rvar),
                        Some(PhaseState::Frozen | PhaseState::MaybeFrozen)
                    ) {
                        self.err_fix(
                            "DK-E321",
                            format!("cannot write to frozen phased region `{rvar}`"),
                            span,
                            format!(
                                "region `{rvar}` was frozen via `Freeze()`/`AdvancePhase()` and is hardware read-only"
                            ),
                            format!("complete all writes before calling `{rvar}.Freeze()`"),
                        );
                        return;
                    }
                }
                self.check_writable(ctx, *base, span);
            }
            Expr::Field { base, field } => {
                let base = *base;
                let col_name = self.module.arena.text.resolve(*field).to_string();
                if let Some(cvar) = extract_ident_var_name(self.module, base) {
                    if let Some(src_var) = ctx.cursor_source_var_of(&cvar).map(str::to_string) {
                        if matches!(
                            ctx.phase_state_of(&src_var),
                            Some(PhaseState::Frozen | PhaseState::MaybeFrozen)
                        ) {
                            self.err_fix(
                                "DK-E321",
                                format!(
                                    "cannot write column `{col_name}` through cursor `{cvar}` on frozen phased region `{src_var}`"
                                ),
                                span,
                                format!(
                                    "region `{src_var}` was frozen via `Freeze()`/`AdvancePhase()` and is hardware read-only"
                                ),
                                format!("complete all writes before calling `{src_var}.Freeze()`"),
                            );
                            return;
                        }
                    }
                }
                if let Some(region) = self.cursor_region_of_expr(ctx, base) {
                    if ctx.in_ghost {
                        if !self.is_ghost_column_on(ctx, &region, &col_name) {
                            self.err(
                                "DK-E326",
                                format!(
                                    "`ghost` code cannot mutate non-ghost column `{region}.{col_name}`"
                                ),
                                span,
                            );
                            return;
                        }
                        // Ghost column write: verify underlying region/cursor mutability without
                        // rejecting the non-ghost cursor/region binding itself.
                        let prev_ghost = ctx.in_ghost;
                        ctx.in_ghost = false;
                        self.check_writable(ctx, base, span);
                        ctx.in_ghost = prev_ghost;
                        return;
                    }
                    if self
                        .regions
                        .get(&region)
                        .is_some_and(|info| info.is_interned)
                    {
                        self.err_fix(
                            "DK-E306",
                            format!(
                                "cannot mutate column `{region}.{col_name}`: `[Interned]` rows are immutable after creation"
                            ),
                            span,
                            format!(
                                "`{region}` is marked `[Interned]`; insert a new row via `Intern(...)` instead of mutating existing rows"
                            ),
                            format!("use `{region}.Intern(...)` to create or deduplicate a row"),
                        );
                        return;
                    }
                    if self.is_derived_column_on(ctx, &region, &col_name) {
                        self.err_fix(
                            "DK-E306",
                            format!(
                                "cannot assign to `derived` column `{region}.{col_name}`: derived columns are read-only"
                            ),
                            span,
                            format!(
                                "`{col_name}` is a `derived` virtual column computed from physical columns"
                            ),
                            "mutate the underlying physical columns instead",
                        );
                        return;
                    }
                }
                self.check_writable(ctx, base, span);
            }
            Expr::Grouped(inner) | Expr::Ref(inner) => {
                self.check_writable(ctx, *inner, span);
            }
            _ => {}
        }
    }

    fn check_ref_column_addressable(&mut self, ctx: &FnCtx<'_>, mut target: ExprId, span: Span) {
        loop {
            match self.module.arena.expr(target) {
                Expr::Grouped(inner) | Expr::Ref(inner) => {
                    target = *inner;
                }
                Expr::BitIndex { base, .. } => {
                    target = *base;
                }
                Expr::Field { base, field } => {
                    let base = *base;
                    let col_name = self.module.arena.text.resolve(*field).to_string();
                    if let Some(region) = self.cursor_region_of_expr(ctx, base) {
                        let is_append_delta = self
                            .regions
                            .get(&region)
                            .is_some_and(|info| info.is_append_delta);
                        if is_append_delta {
                            self.err_fix(
                                "DK-E306",
                                format!(
                                    "cannot take `ref` to column `{region}.{col_name}` on `[AppendDelta]` region `{region}`"
                                ),
                                span,
                                format!(
                                    "`{region}` is marked `[AppendDelta]`; its base slab may be read-only and shadowed by a delta overlay, so columns cannot be addressed directly by `ref`"
                                ),
                                format!(
                                    "copy `{col_name}` into a local variable, modify it by `ref`, and assign it back to `{region}.{col_name}`"
                                ),
                            );
                            return;
                        }
                        let is_tmr = self
                            .regions
                            .get(&region)
                            .is_some_and(|info| info.tmr_columns.contains(&col_name));
                        if is_tmr {
                            self.err_fix(
                                "DK-E306",
                                format!(
                                    "cannot take `ref` to `[Tmr]` column `{region}.{col_name}`"
                                ),
                                span,
                                format!(
                                    "`{region}.{col_name}` uses triple-modular redundancy (`[Tmr]`); taking a raw `ref` pointer would bypass 3-bank voting and replication"
                                ),
                                format!(
                                    "copy `{col_name}` into a local variable, modify it by `ref`, and assign it back to `{region}.{col_name}`"
                                ),
                            );
                            return;
                        }
                        let is_non_addr = self
                            .regions
                            .get(&region)
                            .is_some_and(|info| info.non_span_columns.contains(&col_name));
                        if is_non_addr {
                            self.err_fix(
                                "DK-E322",
                                format!(
                                    "cannot take `ref` to packed/compressed/fused column `{region}.{col_name}`"
                                ),
                                span,
                                format!(
                                    "`{region}.{col_name}` is bit-packed, compressed, or fused into a sub-word slot and is not byte-addressable by `ref`"
                                ),
                                format!(
                                    "copy `{col_name}` into a local variable, modify it by `ref`, and assign it back to `{region}.{col_name}`"
                                ),
                            );
                            return;
                        }
                        return;
                    }
                    target = base;
                }
                _ => return,
            }
        }
    }

    fn require_non_in_region(&mut self, ctx: &FnCtx<'_>, base: ExprId, span: Span) {
        let mut cur = base;
        while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) =
            self.module.arena.expr(cur)
        {
            cur = *inner;
        }
        if let Expr::Ident(sym) = self.module.arena.expr(cur) {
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

    fn require_mutable_region(&mut self, ctx: &FnCtx<'_>, base: ExprId, span: Span) {
        self.require_non_in_region(ctx, base, span);
        if let Some(name) = extract_ident_var_name(self.module, base) {
            if matches!(
                ctx.phase_state_of(&name),
                Some(PhaseState::Frozen | PhaseState::MaybeFrozen)
            ) {
                self.err_fix(
                    "DK-E321",
                    format!("cannot mutate frozen phased region `{name}`"),
                    span,
                    format!(
                        "region `{name}` was frozen via `Freeze()`/`AdvancePhase()` and is hardware read-only"
                    ),
                    format!("complete all mutations before calling `{name}.Freeze()`"),
                );
            }
        }
    }

    fn require_active_phased_region(&mut self, ctx: &FnCtx<'_>, base: ExprId, span: Span) {
        if let Some(name) = extract_ident_var_name(self.module, base) {
            let is_phased_var = self.lookup(ctx, &name).is_some_and(|l| {
                matches!(&l.ty, Ty::Region(r) if self.regions.get(r).is_some_and(|i| i.is_phased))
            });
            if is_phased_var {
                self.require_mutable_region(ctx, base, span);
            }
        }
    }

    fn apply_var_phase_transition(&self, ctx: &mut FnCtx<'_>, expr: ExprId, tr: PhaseTransition) {
        if let Some(vname) = extract_ident_var_name(self.module, expr) {
            if let Some(cur) = ctx.phase_state_of(&vname) {
                let next = apply_phase_transition(cur, tr);
                ctx.set_phase_state_at_decl_scope(&vname, next);
                if next == PhaseState::Reclaimed {
                    if let Some(local) = self.lookup(ctx, &vname) {
                        if let Ty::Region(rname) = local.ty {
                            ctx.invalidate_region(&rname);
                        }
                    }
                }
            }
        }
    }

    fn region_expr_frozen(&self, ctx: &FnCtx<'_>, expr: ExprId) -> bool {
        extract_ident_var_name(self.module, expr).is_some_and(|name| {
            matches!(
                ctx.phase_state_of(&name),
                Some(PhaseState::Frozen | PhaseState::MaybeFrozen)
            )
        })
    }

    fn region_expr_mutable(&self, ctx: &FnCtx<'_>, mut expr: ExprId) -> bool {
        while let Expr::Grouped(inner) = self.module.arena.expr(expr) {
            expr = *inner;
        }
        if let Expr::Ident(sym) = self.module.arena.expr(expr) {
            let name = self.module.arena.text.resolve(*sym);
            if let Some(local) = self.lookup(ctx, name) {
                return local.mutable_region && !matches!(local.mode, ParamMode::In);
            }
        }
        true
    }

    pub(crate) fn err(&mut self, code: &str, message: String, span: Span) {
        let hint = type_help(code);
        let repair = type_repair(code, &message);
        self.diags
            .error_with_repair(code, "type", message, span, hint, repair);
    }

    pub(crate) fn err_fix(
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
        Ty::Int { signed, bits } => Some(simple(format!(
            "{}{}",
            if *signed { "i" } else { "u" },
            bits
        ))),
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
        Ty::ProvenId { region } => Some(TypeRef {
            name: "ProvenId".into(),
            unit: (!region.is_empty()).then(|| region.clone()),
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        }),
        Ty::OwnedId { region } => Some(TypeRef {
            name: "OwnedId".into(),
            unit: (!region.is_empty()).then(|| region.clone()),
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        }),
        Ty::OwnedProto {
            region,
            proto,
            state,
        } => Some(TypeRef {
            name: "OwnedId".into(),
            unit: Some(format!("{region}, {proto}.{state}")),
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        }),
        Ty::Span { elem, readonly } => {
            let elem_tr = type_ref_from_concrete_ty(elem, expr, module)?;
            Some(TypeRef {
                name: if *readonly { "ReadOnlySpan" } else { "Span" }.into(),
                unit: Some(elem_tr.format_dekker()),
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            })
        }
        Ty::SliceRange { .. } => Some(simple("SliceRange".into())),
        Ty::ChunkPool(region) => Some(TypeRef {
            name: "ChunkPool".into(),
            unit: (!region.is_empty()).then(|| region.clone()),
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        }),
        Ty::ChunkRange(region) => Some(TypeRef {
            name: "ChunkRange".into(),
            unit: (!region.is_empty()).then(|| region.clone()),
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        }),
        Ty::SliceBuilder(region) => Some(TypeRef {
            name: "SliceBuilder".into(),
            unit: (!region.is_empty()).then(|| region.clone()),
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        }),
        Ty::Channel { region, cap_raw } => Some(TypeRef {
            name: "Channel".into(),
            unit: Some(format!("OwnedId<{region}>, {cap_raw}")),
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        }),
        Ty::Enum(n) | Ty::Struct(n) => Some(simple(n.clone())),
        Ty::IntLit => {
            let is_neg = integer_literal_value(module, expr).is_some_and(|v| v < 0);
            Some(simple(if is_neg { "i64" } else { "u64" }.into()))
        }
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
        Ty::Int { signed, bits } => format!("{}{}", if *signed { "i" } else { "u" }, bits),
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
        "DK-E311" => "keep `Span<T>` / `ReadOnlySpan<T>` strictly within the lexical scope of its backing owner",
        "DK-E312" => "match physical unit dimensions or declare the unit",
        "DK-E315" => "do not use an affine `OwnedId<R>`, `OwnedRegion`, or `[PageFlip]` slab after it has been moved or released",
        "DK-E316" => "consume every affine `OwnedId<R>` via `Release(move id)` / `move` and every `OwnedRegion` via `Drop()` / `move` / `using var` before scope exit",
        "DK-E317" => "follow declared protocol transitions and consume affine handles exactly once",
        "DK-E318" => "validate with `TryGet(id, out var e)` or `with (var e = r.Get(id))` in an `S-`-free scope, or mark the region `[Monotonic]`",
        "DK-E319" => "consume `[Frame]` handles before calling `FlipFrame()`, and do not store them in structs, columns, constants, or escaping returns",
        "DK-E321" => "respect declared `phase` ordering, do not write after `Freeze`/`AdvancePhase`, and do not access a region after `Reclaim`",
        "DK-E322" => "use valid `[PackedBits(1..64)]`, `[Compressed]` integer columns, `[FuseBits]` groups summing to <= 64 bits, and compatible layout attributes",
        "DK-E323" => "migrate only `[Persistent]` regions and cover every source and target physical column exactly once with type-compatible clauses",
        "DK-E324" => "resolve conflicting silicon/storage/isolation attributes (`[HardenedGuard]` vs `Deterministic`, pointer-free `[Persistent]`/`[SharedMem]`/`[SharedCap]`, `[Capability(Fs)]`, or `[Tcm]` on `[Static]`)",
        "DK-E326" => "ensure specification contracts are pure and well-typed (`bool` for `requires`/`ensures`/`invariant`, integer for `decreases`), and keep `ghost` verification state non-interfering with runtime code",
        "DK-E502" => "pass distinct region variables when any aliased parameter is mutable, or mark all aliased parameters `in`",
        "DK-E503" => "ensure no handles or cursors to the region survive `Compact()`, avoid calling `Compact()` inside `foreach`/`parallel`, and pass every dependent region holding `Id<R>` columns uniquely by `ref`",
        "DK-E706" => "add `[Capability(Fs)]` to the function, and allow `Fs` in `[ModulePolicy]`",
        "DK-E707" => "remove `[Resizable]` for fixed-capacity regions, or allow dynamic growth (`NoDynamicGrowth = false`) and drop `[Static]`",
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
        "DK-E311" => "keep the `Span<T>` / `ReadOnlySpan<T>` local to its owner's lexical scope".into(),
        "DK-E315" => "remove the use after `move` / `Release` / `Drop` / `PageFlip`".into(),
        "DK-E316" => "release with `r.Release(move id)`, drop with `island.Drop()`, or return/transfer with `move`".into(),
        "DK-E317" => "use a valid `[Transition(Proto.Event)]` and drive every `OwnedId<R, Proto.State>` to a terminal state".into(),
        "DK-E318" => "validate with `if (r.TryGet(id, out var e))` or `with (var e = r.Get(id))` in an `S-`-free scope, or mark the region `[Monotonic]`".into(),
        "DK-E319" => "spawn a fresh handle after `FlipFrame()` or finish using the handle before calling `FlipFrame()`".into(),
        "DK-E321" => "complete all mutations before `Freeze()`/`AdvancePhase()`, ensure target phases outlive sources, and remove accesses after `Reclaim()`".into(),
        "DK-E322" => "adjust `[PackedBits(W)]`, `[Compressed]`, `[AoSoA(16)]`, or `[FuseBits(Group)]` attributes or access the column without `ColumnSpan`/`ref`".into(),
        "DK-E323" => "mark both regions `[Persistent]` and cover every source and target physical column exactly once with type-compatible `migrate region` clauses".into(),
        "DK-E324" => "remove the conflicting storage/isolation attribute or add `[Static]`/`[Persistent]`/`[SharedMem]`/`[SharedCap]`".into(),
        "DK-E326" => "fix the contract type/purity or move `ghost` accesses into `ghost` / contract scope".into(),
        "DK-E502" => "pass distinct region variables or declare all aliased parameters `in`".into(),
        "DK-E503" => "finish using all `Id<R>`/`Cursor<R>` handles before calling `r.Compact(ref dep, ...)` and pass every dependent region holding `Id<R>` columns uniquely by `ref`".into(),
        "DK-E707" => "remove `[Resizable]` from the region declaration".into(),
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

fn is_lvalue_expr(module: &Module, mut eid: ExprId) -> bool {
    while let Expr::Grouped(inner) = module.arena.expr(eid) {
        eid = *inner;
    }
    matches!(
        module.arena.expr(eid),
        Expr::Ident(_) | Expr::Field { .. } | Expr::BitIndex { .. }
    )
}

fn expr_label(module: &Module, eid: ExprId) -> String {
    match module.arena.expr(eid) {
        Expr::Ident(sym) => module.arena.text.resolve(*sym).to_string(),
        Expr::Ref(inner) => format!("ref {}", expr_label(module, *inner)),
        Expr::Move(inner) => format!("move {}", expr_label(module, *inner)),
        Expr::Grouped(inner) => expr_label(module, *inner),
        Expr::Field { base, field } => format!(
            "{}.{}",
            expr_label(module, *base),
            module.arena.text.resolve(*field)
        ),
        Expr::OptionalField { base, field } => format!(
            "{}?.{}",
            expr_label(module, *base),
            module.arena.text.resolve(*field)
        ),
        Expr::BitIndex { base, bit } => format!(
            "{}[{}]",
            expr_label(module, *base),
            expr_label(module, *bit)
        ),
        _ => "value".into(),
    }
}

fn integer_literal_value(module: &Module, eid: ExprId) -> Option<i128> {
    match module.arena.expr(eid) {
        Expr::IntLit(raw) => {
            let clean = raw.replace('_', "");
            if let Some(hex) = clean
                .strip_prefix("0x")
                .or_else(|| clean.strip_prefix("0X"))
            {
                i128::try_from(u128::from_str_radix(hex, 16).ok()?).ok()
            } else if let Some(binary) = clean
                .strip_prefix("0b")
                .or_else(|| clean.strip_prefix("0B"))
            {
                i128::try_from(u128::from_str_radix(binary, 2).ok()?).ok()
            } else {
                clean.parse().ok()
            }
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
        Ty::ProvenId { .. } => "validate with `TryGet(id, out var e)` or `with (var e = r.Get(id))` in an `S-`-free scope, or mark the region `[Monotonic]`".into(),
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
            | Ty::FloatLit { .. }
            | Ty::Unknown
    )
}

fn is_mutating_region_method(method: &str) -> bool {
    matches!(
        method,
        "Spawn"
            | "TrySpawn"
            | "SpawnDefault"
            | "TrySpawnDefault"
            | "AcquireOwned"
            | "TryAcquireOwned"
            | "Release"
            | "Destroy"
            | "Compact"
            | "FlipFrame"
            | "Freeze"
            | "AdvancePhase"
            | "Reclaim"
            | "Drop"
            | "Clear"
            | "Merge"
            | "MergeFrom"
            | "MigrateTo"
            | "Send"
            | "TrySend"
            | "Recv"
            | "TryRecv"
            | "Close"
            | "Push"
            | "Commit"
            | "Sync"
            | "FlushDeltas"
            | "DiscardDeltas"
            | "FreezeBase"
            | "ZeroGrads"
            | "PageFlip"
            | "PageFlipSwap"
            | "Intern"
            | "TryIntern"
            | "SweepOrphans"
            | "Rollback"
            | "AdviseCold"
            | "DelegateCap"
    )
}

fn is_impure_builtin(name: &str) -> bool {
    matches!(
        name,
        "Print"
            | "PrintStr"
            | "PrintU64"
            | "PrintI64"
            | "PrintF32"
            | "Assert"
            | "FsReadFile"
            | "FsWriteFile"
            | "FsWriteArena"
            | "CliArgCount"
            | "CliArgAt"
            | "Merge"
            | "GradBackward"
    )
}

fn is_known_pure_builtin(name: &str) -> bool {
    matches!(
        name,
        "StrLen"
            | "StrByteAt"
            | "StrEq"
            | "old"
            | "Min"
            | "Max"
            | "Abs"
            | "Sqrt"
            | "Sin"
            | "Cos"
            | "Exp"
            | "Log"
            | "Grad"
            | "einsum"
    )
}

fn is_known_pure_builtin_method(method: &str) -> bool {
    matches!(
        method,
        "Init"
            | "Get"
            | "TryGet"
            | "TryGetAt"
            | "IsAlive"
            | "Find"
            | "Sum"
            | "Slice"
            | "AsReadOnly"
            | "AsBytes"
            | "Iter"
            | "Mark"
            | "New"
            | "Scratch"
            | "TryDecode"
            | "TryTo"
            | "ClampTo"
            | "ProvenTo"
            | "Chunk"
    )
}

fn einsum_writes_output(arena: &dekker_front::ast::AstArena, args: &[ExprId]) -> bool {
    let Some(&first) = args.first() else {
        return true;
    };
    let mut cur = first;
    while let Expr::Grouped(inner) = arena.expr(cur) {
        cur = *inner;
    }
    let Expr::StrLit(spec) = arena.expr(cur) else {
        return true;
    };
    match spec.split_once("->") {
        Some((_, rhs)) => !rhs.trim().is_empty(),
        None => true,
    }
}

fn is_integer_operand(ty: &Ty) -> bool {
    matches!(ty, Ty::Int { .. } | Ty::IntLit | Ty::Unknown)
}

fn is_arithmetic_numeric(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Int { .. } | Ty::Float { .. } | Ty::IntLit | Ty::FloatLit { .. } | Ty::Unknown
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

fn split_float_lit_unit(raw: &str) -> (&str, Option<&str>) {
    if let Some(lt) = raw.find('<') {
        if raw.ends_with('>') && lt + 1 < raw.len() - 1 {
            return (&raw[..lt], Some(&raw[lt + 1..raw.len() - 1]));
        }
    }
    (raw, None)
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
        "u8" => Some(Ty::Int {
            signed: false,
            bits: 8,
        }),
        "u32" => Some(Ty::Int {
            signed: false,
            bits: 32,
        }),
        "str" => Some(Ty::Str),
        _ => None,
    }
}

fn expr_contains_out_var_call(module: &Module, expr_id: ExprId) -> bool {
    match module.arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            if args
                .iter()
                .any(|&a| matches!(module.arena.expr(a), Expr::OutVar(_)))
            {
                if let Expr::Field { field, .. } = module.arena.expr(*callee) {
                    if module.arena.text.resolve(*field) == "TryRecv" {
                        return true;
                    }
                }
            }
            expr_contains_out_var_call(module, *callee)
                || args.iter().any(|&a| expr_contains_out_var_call(module, a))
        }
        Expr::Grouped(inner) | Expr::Unary { rhs: inner, .. } => {
            expr_contains_out_var_call(module, *inner)
        }
        Expr::Binary { lhs, rhs, .. } => {
            expr_contains_out_var_call(module, *lhs) || expr_contains_out_var_call(module, *rhs)
        }
        _ => false,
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
        | Expr::Ref(e)
        | Expr::Move(e)
        | Expr::Unary { rhs: e, .. }
        | Expr::Try(e)
        | Expr::Field { base: e, .. }
        | Expr::OptionalField { base: e, .. }
        | Expr::OkVal(Some(e))
        | Expr::ErrVal(e)
        | Expr::IsPattern { scrutinee: e, .. }
        | Expr::NumericConversion { receiver: e, .. } => {
            expr_contains_wire_try_decode(module, wire_structs, *e)
        }
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => {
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

fn extract_try_get_handles(
    module: &Module,
    expr_id: ExprId,
    positive: bool,
) -> Vec<(String, String)> {
    match module.arena.expr(expr_id) {
        Expr::Grouped(g) => extract_try_get_handles(module, *g, positive),
        Expr::Unary {
            op: UnaryOp::Not,
            rhs,
        } => extract_try_get_handles(module, *rhs, !positive),
        Expr::Binary {
            op: BinaryOp::And,
            lhs,
            rhs,
        } if positive => {
            let mut out = extract_try_get_handles(module, *lhs, true);
            out.extend(extract_try_get_handles(module, *rhs, true));
            out
        }
        Expr::Binary {
            op: BinaryOp::Or,
            lhs,
            rhs,
        } if !positive => {
            let mut out = extract_try_get_handles(module, *lhs, false);
            out.extend(extract_try_get_handles(module, *rhs, false));
            out
        }
        Expr::Call { callee, args } if positive && args.len() == 2 => {
            if let Expr::Field { base, field } = module.arena.expr(*callee) {
                if module.arena.text.resolve(*field) == "TryGet" {
                    let mut h_expr = args[0];
                    while let Expr::Grouped(g) = module.arena.expr(h_expr) {
                        h_expr = *g;
                    }
                    if let (Expr::Ident(reg), Expr::Ident(h_sym), Expr::OutVar(_)) = (
                        module.arena.expr(*base),
                        module.arena.expr(h_expr),
                        module.arena.expr(args[1]),
                    ) {
                        return vec![(
                            module.arena.text.resolve(*reg).to_string(),
                            module.arena.text.resolve(*h_sym).to_string(),
                        )];
                    }
                }
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

fn extract_region_get(module: &Module, mut expr: ExprId) -> Option<(ExprId, Option<String>)> {
    while let Expr::Grouped(inner) = module.arena.expr(expr) {
        expr = *inner;
    }
    if let Expr::Call { callee, args } = module.arena.expr(expr) {
        if let Expr::Field { base, field } = module.arena.expr(*callee) {
            if module.arena.text.resolve(*field) == "Get" && args.len() == 1 {
                let mut arg = args[0];
                while let Expr::Grouped(inner) = module.arena.expr(arg) {
                    arg = *inner;
                }
                let handle = if let Expr::Ident(sym) = module.arena.expr(arg) {
                    Some(module.arena.text.resolve(*sym).to_string())
                } else {
                    None
                };
                return Some((*base, handle));
            }
        }
    }
    None
}

fn extract_region_index_in_lvalue(
    module: &Module,
    mut target: ExprId,
) -> Option<(ExprId, ExprId, Span)> {
    loop {
        match module.arena.expr(target) {
            Expr::Field { base, .. } | Expr::Grouped(base) => target = *base,
            Expr::BitIndex { base, bit } => {
                return Some((*base, *bit, module.arena.expr_span(target)));
            }
            _ => return None,
        }
    }
}

fn block_returns(
    stmts: &[StmtId],
    module: &Module,
    comptime_branches: &BTreeMap<StmtId, bool>,
) -> bool {
    for &sid in stmts {
        if module.arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match module.arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::Return(_) | Stmt::Break | Stmt::Continue => return true,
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
            Stmt::With {
                body, else_body, ..
            } if !else_body.is_empty()
                && block_returns(body, module, comptime_branches)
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
            Stmt::Snapshot { body, .. } if block_returns(body, module, comptime_branches) => {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn collect_derived_col_refs(
    module: &Module,
    eid: ExprId,
    col_names: &BTreeSet<String>,
    out: &mut BTreeSet<String>,
) {
    match module.arena.expr(eid) {
        Expr::Ident(sym) => {
            let name = module.arena.text.resolve(*sym);
            if col_names.contains(name) {
                out.insert(name.to_string());
            }
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Grouped(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        } => {
            collect_derived_col_refs(module, *base, col_names, out);
        }
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => {
            collect_derived_col_refs(module, *lhs, col_names, out);
            collect_derived_col_refs(module, *rhs, col_names, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_derived_col_refs(module, *base, col_names, out);
            collect_derived_col_refs(module, *hi, col_names, out);
            collect_derived_col_refs(module, *lo, col_names, out);
        }
        Expr::Call { callee, args } => {
            collect_derived_col_refs(module, *callee, col_names, out);
            for &a in args {
                collect_derived_col_refs(module, a, col_names, out);
            }
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                collect_derived_col_refs(module, v, col_names, out);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_derived_col_refs(module, *scrutinee, col_names, out);
            for arm in arms {
                if let SwitchPattern::Expr(pe) = arm.pattern {
                    collect_derived_col_refs(module, pe, col_names, out);
                }
                collect_derived_col_refs(module, arm.value, col_names, out);
            }
        }
        Expr::InterpStr(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    collect_derived_col_refs(module, *e, col_names, out);
                }
            }
        }
        _ => {}
    }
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
    using var scratch = Arena.Scratch(16.KB);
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
    using var scratch = Arena.Scratch(16.KB);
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
    using var scratch = Arena.Scratch(16.KB);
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
    fn proven_id_direct_index_monotonic_with_and_optional_field_typecheck() {
        let ok_src = r#"namespace Ok.P21;

struct Pair {
    u32 A;
    u32 B;
}

region Nodes[16] {
    u32 Val;
    Pair Info;
}

[Monotonic]
region Events[16] {
    u32 Kind;
}

u32 TakePlainId(Id<Nodes> id) {
    return id.Slot;
}

u32 ReadProven(in Nodes r, ProvenId<Nodes> p) {
    u32 slotIdx = p.Slot;
    u32 plain = TakePlainId(p);
    return r[p].Val + slotIdx + plain;
}

u32 ReadViaTryGet(Nodes r, Id<Nodes> raw) {
    u32 acc = 0;
    if (r.TryGet(raw, out var cur)) {
        r[raw].Val = cur.Val + 1;
        acc = ReadProven(r, raw);
    }
    if (!r.TryGet(raw, out var dom)) {
        return acc;
    }
    return acc + r[raw].Val + dom.Val;
}

u32 ReadViaWith(Nodes r, Id<Nodes> raw) {
    with (var e = r.Get(raw)) {
        e.Val = e.Val + 2;
        u32 direct = r[raw].Val;
        return direct + ReadProven(r, raw);
    } else {
        return 0;
    }
}

u32 ReadMonotonic(Events ev, Id<Events> raw) {
    ev[raw].Kind = 7;
    ProvenId<Events> promoted = raw;
    return ev[promoted].Kind;
}

void Main() {
    using var nodes = Nodes.Init();
    using var events = Events.Init();
    var h = nodes.Spawn();
    var h2 = nodes.SpawnDefault();
    defer {
        nodes.Destroy(h2);
    }
    nodes[h].Val = 10;
    nodes[h2].Val = 20;
    u32 directSpawn = ReadProven(nodes, h);
    u32 viaTry = ReadViaTryGet(nodes, h);
    u32 viaWith = ReadViaWith(nodes, h);
    u32 viaOpt = nodes.Get(h)?.Val ?? 99;
    u32 viaNested = nodes.Get(h)?.Info?.A ?? 0;
    Pair? maybePair = Pair { A = 3, B = 4 };
    u32 structOpt = maybePair?.B ?? 0;
    var evId = events.SpawnDefault();
    u32 monoVal = ReadMonotonic(events, evId);
    Print(directSpawn + viaTry + viaWith + viaOpt + viaNested + structOpt + monoVal);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        let info = typecheck_module(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ok_p21.dk"));

        let opt_field_ids: Vec<ExprId> = module
            .arena
            .exprs
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                matches!(e, Expr::OptionalField { .. }).then_some(ExprId(i as u32))
            })
            .collect();
        assert_eq!(opt_field_ids.len(), 4);
        for eid in opt_field_ids {
            let tr = info
                .expr_types
                .get(&eid)
                .expect("OptionalField must record concrete TypeRef in expr_types");
            assert!(
                tr.optional,
                "OptionalField TypeRef must be optional: {tr:?}"
            );
        }
    }

    #[test]
    fn proven_id_rejects_unproven_and_invalidated_handles_with_dk_e318() {
        let bad_src = r#"namespace Bad.P21;

region Nodes[16] {
    u32 Val;
}

void TakeProven(ProvenId<Nodes> p) {
    Print(p.Slot);
}

void LeafDestroy(Nodes r, Id<Nodes> victim) {
    r.Destroy(victim);
}

void TransitiveDestroy(Nodes r, Id<Nodes> victim) {
    LeafDestroy(r, victim);
}

void UnprovenIndexAndArg(Nodes r, Id<Nodes> raw) {
    u32 a = r[raw].Val;
    TakeProven(raw);
    ProvenId<Nodes> badLocal = raw;
    Print(a + badLocal.Slot);
}

void DirectDestroyInvalidates(Nodes r, Id<Nodes> other, ProvenId<Nodes> p) {
    var h = r.SpawnDefault();
    r.Destroy(other);
    u32 x = r[h].Val;
    u32 y = r[p].Val;
    TakeProven(p);
    Print(x + y);
}

void TransitiveDestroyInvalidates(Nodes r, Id<Nodes> other) {
    var h = r.SpawnDefault();
    TransitiveDestroy(r, other);
    u32 x = r[h].Val;
    Print(x);
}

void LoopDestroyInvalidatesOuter(Nodes r, Id<Nodes> other, bool run) {
    var h = r.SpawnDefault();
    while (run) {
        u32 x = r[h].Val;
        Print(x);
        r.Destroy(other);
    }
}

void BranchDestroyInvalidatesAfterIf(Nodes r, Id<Nodes> other, bool cond) {
    var h = r.SpawnDefault();
    if (cond) {
        r.Destroy(other);
    }
    u32 x = r[h].Val;
    Print(x);
}

void ReassignInvalidates(Nodes r, Id<Nodes> raw) {
    var h = r.SpawnDefault();
    h = raw;
    u32 x = r[h].Val;
    Print(x);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e318: Vec<_> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E318")
            .collect();
        assert_eq!(
            e318.len(),
            10,
            "expected 10 DK-E318 diagnostics:\n{}",
            diags.to_human("bad_p21.dk")
        );
        let rendered = diags.to_human_with_source("bad_p21.dk", Some(bad_src));
        assert!(rendered.contains("TryGet"), "{rendered}");
        assert!(rendered.contains("[Monotonic]"), "{rendered}");
    }

    #[test]
    fn region_index_with_and_monotonic_reject_read_only_and_destroy_with_dk_e306() {
        let bad_src = r#"namespace Bad.P21Write;

region Nodes[16] {
    u32 Val;
}

region Other[16] {
    u32 X;
}

[Monotonic]
region Events[16] {
    u32 Kind;
}

void ReadOnlyIndexWrite(in Nodes r, ProvenId<Nodes> p) {
    r[p].Val = 1;
}

void ReadOnlyWithWrite(in Nodes r, Id<Nodes> raw) {
    with (var e = r.Get(raw)) {
        e.Val = 2;
    }
}

void MonotonicDestroyForbidden(Events ev, Id<Events> id) {
    ev.Destroy(id);
}

void WrongHandleAndMissingField(Nodes r, Id<Other> otherId, Id<Nodes> nodeId) {
    u32 a = r[otherId].Val;
    u32 b = r.Get(otherId)?.Val ?? 0;
    u32 c = r.Get(nodeId)?.Missing ?? 0;
    Print(a + b + c);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e306 = diags.items().iter().filter(|d| d.code == "DK-E306").count();
        let e303 = diags.items().iter().filter(|d| d.code == "DK-E303").count();
        let e308 = diags.items().iter().filter(|d| d.code == "DK-E308").count();
        assert_eq!(e306, 3, "{}", diags.to_human("bad_p21_write.dk"));
        assert_eq!(e303, 2, "{}", diags.to_human("bad_p21_write.dk"));
        assert_eq!(e308, 1, "{}", diags.to_human("bad_p21_write.dk"));
    }

    #[test]
    fn proven_id_forbids_storage_laundering_and_deferred_return_escape() {
        let bad_src = r#"namespace Bad.P21Storage;

region Nodes[16] {
    u32 Val;
}

type LiveNode = ProvenId<Nodes>;

struct Holder {
    ProvenId<Nodes> P;
    LiveNode? OptP;
}

columns BadSchema {
    ProvenId<Nodes> ColP;
}

region BadReg[8] {
    ProvenId<Nodes> RegP;
}

variant region BadVar[8] {
    case A {
        ProvenId<Nodes> CaseP;
    }
}

const ProvenId<Nodes> ModBadConst = 0;

void LocalBadConst(Nodes r) {
    var h = r.SpawnDefault();
    const ProvenId<Nodes> localC = h;
    Print(localC.Slot);
}

ProvenId<Nodes> ReturnWithDeferredDestroy(Nodes r) {
    var h = r.SpawnDefault();
    defer {
        r.Destroy(h);
    }
    return h;
}

void BoxLaundering(Nodes r, Holder box) {
    u32 x = r[box.P].Val;
    Print(x);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e318 = diags.items().iter().filter(|d| d.code == "DK-E318").count();
        assert_eq!(
            e318,
            9,
            "expected 9 DK-E318 diagnostics:\n{}",
            diags.to_human("bad_p21_storage.dk")
        );
    }

    #[test]
    fn proven_id_handles_branch_defers_opaque_closures_ref_mutation_and_assign_rhs() {
        let bad_src = r#"namespace Bad.P21Soundness;

region Nodes[16] {
    u32 Val;
}

[Monotonic]
region Events[16] {
    u32 Kind;
}

void InvokeOpaque(fn() -> void cb) {
    cb();
}

bool SwapHandle(ref Id<Nodes> id, Id<Nodes> other) {
    id = other;
    return true;
}

u32 KillAndVal(Nodes r, Id<Nodes> victim) {
    r.Destroy(victim);
    return 42;
}

void DeferInIfDestroysPromoted(Nodes r, Id<Nodes> raw) {
    if (r.TryGet(raw, out var cur)) {
        defer {
            r.Destroy(raw);
        }
        Print(cur.Val);
    } else {
        return;
    }
    u32 x = r[raw].Val;
    Print(x);
}

void DeferInWithDestroysPromoted(Nodes r, Id<Nodes> raw) {
    with (var e = r.Get(raw)) {
        defer {
            r.Destroy(raw);
        }
        Print(e.Val);
    } else {
        return;
    }
    u32 x = r[raw].Val;
    Print(x);
}

void DirectClosureInvalidates(Nodes r, Events ev, fn() -> void cb) {
    var h = r.SpawnDefault();
    var evId = ev.SpawnDefault();
    cb();
    u32 okMono = ev[evId].Kind;
    u32 x = r[h].Val;
    Print(okMono + x);
}

void TransitiveClosureInvalidates(Nodes r, fn() -> void cb) {
    var h = r.SpawnDefault();
    InvokeOpaque(cb);
    u32 x = r[h].Val;
    Print(x);
}

void LoopClosureInvalidates(Nodes r, fn() -> void cb, bool run) {
    var h = r.SpawnDefault();
    while (run) {
        u32 x = r[h].Val;
        Print(x);
        cb();
    }
}

void LoopRefMutationInvalidates(Nodes r, Id<Nodes> raw, bool run) {
    var h = r.SpawnDefault();
    while (run) {
        u32 x = r[h].Val;
        Print(x);
        SwapHandle(h, raw);
    }
}

void CondRefMutationBlocksTryGetProof(Nodes r, Id<Nodes> raw, Id<Nodes> other) {
    if (r.TryGet(raw, out var cur) && SwapHandle(raw, other)) {
        u32 x = r[raw].Val;
        Print(x);
    }
}

void GroupedAssignInLoopInvalidates(Nodes r, Id<Nodes> raw, bool run) {
    var h = r.SpawnDefault();
    while (run) {
        u32 x = r[h].Val;
        Print(x);
        (h) = raw;
    }
}

void AssignRhsInvalidatesLvalue(Nodes r, Id<Nodes> other) {
    var h = r.SpawnDefault();
    r[h].Val = KillAndVal(r, other);
}

void CompoundAssignRhsInvalidatesLvalue(Nodes r, Id<Nodes> other) {
    var h = r.SpawnDefault();
    r[h].Val += KillAndVal(r, other);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e318 = diags.items().iter().filter(|d| d.code == "DK-E318").count();
        assert_eq!(
            e318,
            10,
            "expected 10 DK-E318 diagnostics:\n{}",
            diags.to_human("bad_p21_soundness.dk")
        );
    }

    #[test]
    fn frame_region_valid_spawn_direct_index_flip_and_respawn() {
        let ok_src = r#"namespace Ok.P22Frame;

[Frame]
region Scratch[16] {
    u32 Val;
}

u32 ReadProven(in Scratch s, ProvenId<Scratch> p) {
    return s[p].Val;
}

Id<Scratch> SpawnInCaller(Scratch s) {
    return s.SpawnDefault();
}

void Main() {
    using var scratch = Scratch.Init();
    var id = scratch.Spawn();
    scratch[id].Val = 10;
    var id2 = scratch.SpawnDefault();
    scratch[id2].Val = 20;
    u32 sum = scratch[id].Val + ReadProven(scratch, id2);
    var fromHelper = SpawnInCaller(scratch);
    with (var e = scratch.Get(fromHelper)) {
        sum += e.Val;
    }
    if (scratch.TryGet(fromHelper, out var cur)) {
        sum += scratch[fromHelper].Val + cur.Val;
    }
    scratch.FlipFrame();
    id = scratch.SpawnDefault();
    scratch[id].Val = 30;
    sum += scratch[id].Val;
    for (var i in 0..3) {
        scratch.FlipFrame();
        id = scratch.SpawnDefault();
        scratch[id].Val = i.ClampTo<u32>();
        sum += scratch[id].Val;
    }
    Print(sum + scratch[id].Val);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        typecheck_module(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("ok_p22_frame.dk"));
    }

    #[test]
    fn frame_region_rejects_post_flip_use_across_control_flow_with_dk_e319() {
        let bad_src = r#"namespace Bad.P22FrameUse;

[Frame]
region Scratch[16] {
    u32 Val;
}

void HelperFlip(Scratch s) {
    s.FlipFrame();
}

void TransitiveFlip(Scratch s) {
    HelperFlip(s);
}

void InvokeOpaque(fn() -> void cb) {
    cb();
}

void TakeId(Id<Scratch> id) {
    Print(id.Slot);
}

void DirectFlipInvalidates(Scratch s) {
    var h = s.SpawnDefault();
    s.FlipFrame();
    u32 a = s[h].Val;
    u32 b = s.Get(h)?.Val ?? 0;
    TakeId(h);
    Print(a + b);
}

void HelperFlipInvalidates(Scratch s) {
    var h = s.SpawnDefault();
    TransitiveFlip(s);
    u32 x = s[h].Val;
    Print(x);
}

void LoopBackEdgeFlipInvalidates(Scratch s, bool run) {
    var h = s.SpawnDefault();
    while (run) {
        u32 x = s[h].Val;
        Print(x);
        s.FlipFrame();
    }
}

void BranchFlipInvalidatesAfterIf(Scratch s, bool cond) {
    var h = s.SpawnDefault();
    if (cond) {
        s.FlipFrame();
    }
    u32 x = s[h].Val;
    Print(x);
}

void DeferFlipInBranchInvalidatesAfterIf(Scratch s, bool cond) {
    var h = s.SpawnDefault();
    if (cond) {
        defer {
            s.FlipFrame();
        }
        Print(s[h].Val);
    }
    u32 x = s[h].Val;
    Print(x);
}

Id<Scratch> ReturnWithDeferredFlip(Scratch s) {
    var h = s.SpawnDefault();
    defer {
        s.FlipFrame();
    }
    return h;
}

void OpaqueClosureFlipInvalidates(Scratch s, fn() -> void cb) {
    var h = s.SpawnDefault();
    InvokeOpaque(cb);
    u32 x = s[h].Val;
    Print(x);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e319 = diags.items().iter().filter(|d| d.code == "DK-E319").count();
        let e318 = diags.items().iter().filter(|d| d.code == "DK-E318").count();
        assert_eq!(
            e319,
            9,
            "expected 9 DK-E319 diagnostics:\n{}",
            diags.to_human("bad_p22_frame_use.dk")
        );
        assert_eq!(
            e318,
            0,
            "expected 0 redundant DK-E318 diagnostics on stale frame handles:\n{}",
            diags.to_human("bad_p22_frame_use.dk")
        );
    }

    #[test]
    fn frame_region_rejects_storage_escape_and_invalid_combinations_with_dk_e319() {
        let bad_src = r#"namespace Bad.P22FrameEscape;

[Frame]
region Scratch[16] {
    u32 Val;
}

[Frame, Monotonic]
region BadCombo[16] {
    u32 Val;
}

region Plain[16] {
    u32 Val;
}

type FrameAlias = Id<Scratch>;

struct BadBox {
    Id<Scratch> Direct;
    FrameAlias? OptAlias;
}

columns BadCols {
    Id<Scratch> ColId;
}

region BadReg[8] {
    Id<Scratch> StoredId;
}

const Id<Scratch> BadConst = 0;

Id<Scratch> LeakLocalFrame() {
    using var local = Scratch.Init();
    return local.SpawnDefault();
}

void DestroyOnFrame(Scratch s, Id<Scratch> id) {
    s.Destroy(id);
}

void FlipOnNonFrameAndReadOnly(Plain p, in Scratch ro, Scratch rw) {
    p.FlipFrame();
    ro.FlipFrame();
    rw.FlipFrame(1);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e319 = diags.items().iter().filter(|d| d.code == "DK-E319").count();
        let e308 = diags.items().iter().filter(|d| d.code == "DK-E308").count();
        let e306 = diags.items().iter().filter(|d| d.code == "DK-E306").count();
        let e304 = diags.items().iter().filter(|d| d.code == "DK-E304").count();
        assert_eq!(
            e319,
            8,
            "expected 8 DK-E319 diagnostics:\n{}",
            diags.to_human("bad_p22_frame_escape.dk")
        );
        assert_eq!(e308, 1, "{}", diags.to_human("bad_p22_frame_escape.dk"));
        assert_eq!(e306, 1, "{}", diags.to_human("bad_p22_frame_escape.dk"));
        assert_eq!(e304, 1, "{}", diags.to_human("bad_p22_frame_escape.dk"));
    }

    #[test]
    fn resizable_region_policy_and_attribute_validation() {
        let ok_src = r#"namespace Ok.P22Resizable;

[Resizable]
region DynA[16] {
    u32 Val;
}

[Resizable(1024)]
region DynB[16] {
    u32 Val;
}

[Resizable(Max = 2048)]
region DynC[16] {
    u32 Val;
}

void Main() {
    using var a = DynA.Init();
    var h = a.SpawnDefault();
    a[h].Val = 1;
    Print(a[h].Val);
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("ok_p22_resizable.dk")
        );

        let policy_src = r#"[ModulePolicy(NoDynamicGrowth = true)]
namespace Bad.P22ResizablePolicy;

[Resizable]
region BlockedByPolicy[16] {
    u32 Val;
}

[Static, Resizable(Max = 64)]
region BlockedByBoth[16] {
    u32 Val;
}

[Resizable(0)]
region BadZero[16] {
    u32 Val;
}

[Resizable(-4)]
region BadNeg[16] {
    u32 Val;
}

[Resizable(Min = 32)]
region BadKey[16] {
    u32 Val;
}
"#;
        let mut policy_diags = DiagnosticBag::new();
        let policy_mod = parse_module(policy_src, &mut policy_diags);
        typecheck_module(&policy_mod, &mut policy_diags);
        let e707 = policy_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E707")
            .count();
        let e303 = policy_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E303")
            .count();
        assert_eq!(
            e707,
            6,
            "expected 6 DK-E707 diagnostics:\n{}",
            policy_diags.to_human("bad_p22_resizable_policy.dk")
        );
        assert_eq!(
            e303,
            3,
            "expected 3 DK-E303 diagnostics:\n{}",
            policy_diags.to_human("bad_p22_resizable_policy.dk")
        );

        let static_src = r#"namespace Bad.P22StaticResizable;

[Static, Resizable]
region StaticDyn[16] {
    u32 Val;
}
"#;
        let mut static_diags = DiagnosticBag::new();
        let static_mod = parse_module(static_src, &mut static_diags);
        typecheck_module(&static_mod, &mut static_diags);
        let static_e707 = static_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E707")
            .count();
        assert_eq!(
            static_e707,
            1,
            "expected 1 DK-E707 diagnostic:\n{}",
            static_diags.to_human("bad_p22_static_resizable.dk")
        );
    }

    #[test]
    fn loop_break_and_cond_side_effects_invalidate_handles_after_loop() {
        let bad_src = r#"namespace Bad.P22LoopExit;

[Frame]
region Scratch[16] {
    u32 Val;
}

region Nodes[16] {
    u32 Val;
}

bool FlipAndFalse(Scratch s) {
    s.FlipFrame();
    return false;
}

void BreakAfterFlipBeforeRespawn(Scratch s, bool stop) {
    var id = s.SpawnDefault();
    for (var i in 0..3) {
        s.FlipFrame();
        if (stop) {
            break;
        }
        id = s.SpawnDefault();
    }
    Print(s[id].Val);
}

void DeferFlipBeforeBreak(Scratch s, bool stop) {
    var id = s.SpawnDefault();
    for (var i in 0..3) {
        s.FlipFrame();
        id = s.SpawnDefault();
        if (stop) {
            defer {
                s.FlipFrame();
            }
            break;
        }
    }
    Print(s[id].Val);
}

void CondFlipInvalidatesZeroIterExit(Scratch s) {
    var id = s.SpawnDefault();
    while (FlipAndFalse(s)) {
        id = s.SpawnDefault();
    }
    Print(s[id].Val);
}

void BreakAfterDestroyBeforeRespawn(Nodes r, Id<Nodes> other, bool stop) {
    var id = r.SpawnDefault();
    for (var i in 0..3) {
        r.Destroy(other);
        if (stop) {
            break;
        }
        id = r.SpawnDefault();
    }
    Print(r[id].Val);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e319 = diags.items().iter().filter(|d| d.code == "DK-E319").count();
        let e318 = diags.items().iter().filter(|d| d.code == "DK-E318").count();
        assert_eq!(
            e319,
            3,
            "expected 3 DK-E319 diagnostics:\n{}",
            diags.to_human("bad_p22_loop_exit.dk")
        );
        assert_eq!(
            e318,
            1,
            "expected 1 DK-E318 diagnostic:\n{}",
            diags.to_human("bad_p22_loop_exit.dk")
        );
    }

    #[test]
    fn continue_after_flip_and_destroy_invalidate_handles_after_loop() {
        let bad_src = r#"namespace Bad.P22Continue;

[Frame]
region Scratch[16] {
    u32 Val;
}

region Nodes[16] {
    u32 Val;
}

void ContinueAfterFlipInForRange(Scratch s, bool skip) {
    var id = s.SpawnDefault();
    for (var i in 0..3) {
        s.FlipFrame();
        if (skip) {
            continue;
        }
        id = s.SpawnDefault();
    }
    Print(s[id].Val);
}

void ContinueAfterFlipInWhile(Scratch s, bool run, bool skip) {
    var id = s.SpawnDefault();
    while (run) {
        s.FlipFrame();
        if (skip) {
            continue;
        }
        id = s.SpawnDefault();
    }
    Print(s[id].Val);
}

void DeferFlipBeforeContinue(Scratch s, bool skip) {
    var id = s.SpawnDefault();
    for (var i in 0..3) {
        s.FlipFrame();
        id = s.SpawnDefault();
        if (skip) {
            defer {
                s.FlipFrame();
            }
            continue;
        }
    }
    Print(s[id].Val);
}

void ContinueAfterDestroyInForRange(Nodes r, Id<Nodes> other, bool skip) {
    var id = r.SpawnDefault();
    for (var i in 0..3) {
        r.Destroy(other);
        if (skip) {
            continue;
        }
        id = r.SpawnDefault();
    }
    Print(r[id].Val);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e319 = diags.items().iter().filter(|d| d.code == "DK-E319").count();
        let e318 = diags.items().iter().filter(|d| d.code == "DK-E318").count();
        assert_eq!(
            e319,
            3,
            "expected 3 DK-E319 diagnostics for continue-after-flip:\n{}",
            diags.to_human("bad_p22_continue.dk")
        );
        assert_eq!(
            e318,
            1,
            "expected 1 DK-E318 diagnostic for continue-after-destroy:\n{}",
            diags.to_human("bad_p22_continue.dk")
        );
    }

    #[test]
    fn closure_capturing_frame_handle_invalidated_by_flip_with_dk_e319() {
        let bad_src = r#"namespace Bad.P22ClosureCapture;

[Frame]
region Scratch[16] {
    u32 Val;
}

u32 RunGetter(fn() -> u32 getter) {
    return getter();
}

void DirectCaptureAfterFlip(Scratch s) {
    var h = s.SpawnDefault();
    fn() -> u32 getter = () => s[h].Val;
    s.FlipFrame();
    Print(getter());
}

void NestedCaptureAfterFlip(Scratch s) {
    var h = s.SpawnDefault();
    fn() -> u32 inner = () => s[h].Val;
    fn() -> u32 outer = () => inner();
    s.FlipFrame();
    Print(outer());
}

void PassCapturedClosureAfterFlip(Scratch s) {
    var h = s.SpawnDefault();
    fn() -> u32 getter = () => s[h].Val;
    s.FlipFrame();
    Print(RunGetter(getter));
}

void CaptureCursorAfterFlip(Scratch s, Id<Scratch> raw) {
    with (var e = s.Get(raw)) {
        fn() -> u32 getter = () => e.Val;
        s.FlipFrame();
        Print(getter());
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e319_msgs: Vec<String> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E319")
            .map(|d| format!("{}:{}", d.span.line, d.message))
            .collect();
        let e318 = diags.items().iter().filter(|d| d.code == "DK-E318").count();
        assert!(
            e319_msgs.iter().any(|m| m.contains("closure `getter`")),
            "expected DK-E319 on stale `getter()`:\n{}",
            diags.to_human("bad_p22_closure_capture.dk")
        );
        assert!(
            e319_msgs.iter().any(|m| m.contains("closure `outer`")),
            "expected DK-E319 on stale `outer()`:\n{}",
            diags.to_human("bad_p22_closure_capture.dk")
        );
        assert!(
            e319_msgs
                .iter()
                .any(|m| m.contains("cannot use `[Frame]` handle `getter`")),
            "expected DK-E319 on passing stale `getter` to `RunGetter`:\n{}",
            diags.to_human("bad_p22_closure_capture.dk")
        );
        assert!(
            e319_msgs.len() >= 4,
            "expected at least 4 DK-E319 diagnostics for stale captured closures:\n{}",
            diags.to_human("bad_p22_closure_capture.dk")
        );
        assert_eq!(
            e318,
            0,
            "expected 0 DK-E318 diagnostics:\n{}",
            diags.to_human("bad_p22_closure_capture.dk")
        );
    }

    #[test]
    fn out_and_ref_params_reject_local_and_deferred_frame_escape_with_dk_e319() {
        let bad_src = r#"namespace Bad.P22OutRefEscape;

[Frame]
region Scratch[16] {
    u32 Val;
}

void SmuggleLocalOut(out Id<Scratch> dst) {
    using var local = Scratch.Init();
    dst = local.SpawnDefault();
}

void SmuggleLocalRef(ref Id<Scratch> dst) {
    using var local = Scratch.Init();
    dst = local.SpawnDefault();
}

void SmuggleDeferThenAssign(Scratch s, out Id<Scratch> dst) {
    defer {
        s.FlipFrame();
    }
    dst = s.SpawnDefault();
}

void SmuggleAssignThenDefer(Scratch s, out Id<Scratch> dst) {
    dst = s.SpawnDefault();
    defer {
        s.FlipFrame();
    }
}

void SmuggleAssignThenFlip(Scratch s, out Id<Scratch> dst) {
    dst = s.SpawnDefault();
    s.FlipFrame();
}

void ValidFlipAndRespawnOut(Scratch s, out Id<Scratch> dst) {
    s.FlipFrame();
    dst = s.SpawnDefault();
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e319 = diags.items().iter().filter(|d| d.code == "DK-E319").count();
        assert_eq!(
            e319,
            5,
            "expected 5 DK-E319 diagnostics for out/ref frame smuggling:\n{}",
            diags.to_human("bad_p22_out_ref_escape.dk")
        );
    }

    #[test]
    fn multi_region_result_tracks_all_frame_regions_with_dk_e319() {
        let bad_src = r#"namespace Bad.P22MultiFrame;

[Frame]
region FrameA[16] {
    u32 Val;
}

[Frame]
region FrameB[16] {
    u32 Val;
}

[Frame]
region FrameC[16] {
    u32 Val;
}

Id<FrameA> ! Id<FrameB> Pick(FrameA a, FrameB b, bool chooseA) {
    if (chooseA) {
        return ok a.SpawnDefault();
    }
    return err b.SpawnDefault();
}

void FlipSecondRegion(FrameA a, FrameB b, bool chooseA) {
    var res = Pick(a, b, chooseA);
    b.FlipFrame();
    Print(res is ok);
}

void FlipFirstRegion(FrameA a, FrameB b, bool chooseA) {
    var res = Pick(a, b, chooseA);
    a.FlipFrame();
    Print(res is ok);
}

void FlipUnrelatedRegionAllowed(FrameA a, FrameB b, FrameC c, bool chooseA) {
    var res = Pick(a, b, chooseA);
    c.FlipFrame();
    Print(res is ok);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e319 = diags.items().iter().filter(|d| d.code == "DK-E319").count();
        assert_eq!(
            e319,
            2,
            "expected 2 DK-E319 diagnostics for multi-region result flips:\n{}",
            diags.to_human("bad_p22_multi_frame.dk")
        );
    }

    #[test]
    fn resizable_region_const_bound_and_max_lt_capacity_validation() {
        let ok_src = r#"namespace Ok.P22ResizableConst;

const u32 MaxCap = 256;
const u32 InitCap = 16;

[Resizable(MaxCap)]
region DynConstA[16] {
    u32 Val;
}

[Resizable(Max = MaxCap)]
region DynConstB[InitCap] {
    u32 Val;
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("ok_p22_resizable_const.dk")
        );

        let bad_src = r#"namespace Bad.P22ResizableConst;

const u32 TooSmall = 8;
const u32 ZeroCap = 0;

[Resizable(TooSmall)]
region SmallConst[16] {
    u32 Val;
}

[Resizable(Max = 8)]
region SmallLit[16] {
    u32 Val;
}

[Resizable(ZeroCap)]
region ZeroConst[16] {
    u32 Val;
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
        assert_eq!(
            e303,
            3,
            "expected 3 DK-E303 diagnostics for invalid resizable bounds:\n{}",
            bad_diags.to_human("bad_p22_resizable_const.dk")
        );
    }

    #[test]
    fn try_spawn_strict_epoch_and_retired_count_valid() {
        let ok_src = r#"namespace Ok.P23TrySpawn;

protocol Door {
    [Initial] state Open {
        on Close -> Closed;
    }
    [Terminal] state Closed;
}

[StrictEpoch]
region StrictNodes[16] {
    u32 Val;
}

region Nodes[16] {
    u32 Val;
}

variant region Exprs[16] {
    case Lit {
        u32 Num;
    }
    case Neg {
        u32 Sub;
    }
}

[Frame]
region Scratch[16] {
    u32 Val;
}

[Transition(Door.Close)]
void CloseDoor(Nodes r, move OwnedId<Nodes, Door.Open> h) {
    r.Destroy(h);
}

void ReadProven(in Nodes r, ProvenId<Nodes> p) {
    Print(r[p].Val);
}

void Main() {
    using var strict = StrictNodes.Init();
    using var nodes = Nodes.Init();
    using var exprs = Exprs.Init();
    using var scratch = Scratch.Init();

    if (strict.TrySpawn() is some var sid) {
        strict[sid].Val = 11;
        strict.Destroy(sid);
    }
    u32 retired = strict.RetiredCount;
    u32 cap = strict.Capacity;
    u32 live = strict.LiveCount;
    Print(retired + cap + live);

    if (nodes.TrySpawn() is some var id1) {
        nodes[id1].Val = 1;
        ReadProven(nodes, id1);
    }
    if (nodes.TrySpawnDefault() is some var id2) {
        nodes[id2].Val = 2;
    }

    var opt = nodes.TrySpawn();
    if (opt is some var id3) {
        nodes[id3].Val = 3;
        ReadProven(nodes, id3);
    }

    switch (nodes.TrySpawn()) {
        case some var swId: {
            nodes[swId].Val = 4;
        }
        case none: {
        }
    }

    u32 swExprVal = switch (opt) {
        case some var swOptId: nodes[swOptId].Val;
        case none: 0;
    };
    Print(swExprVal);

    Assert(nodes.TrySpawn() is some var assertId1);
    nodes[assertId1].Val = 5;
    var opt2 = nodes.TrySpawnDefault();
    Assert(opt2 is some var assertId2);
    nodes[assertId2].Val = 6;

    if (exprs.TrySpawn(ExprsTag.Lit) is some var eid) {
        exprs[eid].Num = 42;
    }

    OwnedId<Nodes, Door.Open>? protoOpt = nodes.TrySpawn();
    if (protoOpt is some var ph) {
        CloseDoor(nodes, ph);
    }

    if (scratch.TrySpawn() is some var fid1) {
        scratch[fid1].Val = 7;
        Print(scratch[fid1].Val);
    }
    scratch.FlipFrame();
    var fopt = scratch.TrySpawnDefault();
    if (fopt is some var fid2) {
        scratch[fid2].Val = 8;
        Print(scratch[fid2].Val);
    }
    scratch.FlipFrame();
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        typecheck_module(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("ok_p23_try_spawn.dk")
        );
    }

    #[test]
    fn strict_epoch_and_try_spawn_reject_invalid_attrs_mutability_and_arity() {
        let bad_src = r#"namespace Bad.P23AttrsAndCalls;

[StrictEpoch(1)]
region BadArg[16] {
    u32 Val;
}

[StrictEpoch, Monotonic]
region BadMono[16] {
    u32 Val;
}

[StrictEpoch, Frame]
region BadFrame[16] {
    u32 Val;
}

region Plain[16] {
    u32 Val;
}

variant region Kind[16] {
    case A {
        u32 X;
    }
}

enum OtherTag : u8 {
    Z = 1,
}

void ReadOnlySpawns(in Plain p, in Kind k) {
    var a = p.Spawn();
    var b = p.TrySpawn();
    var c = p.TrySpawnDefault();
    var d = k.TrySpawn(KindTag.A);
    Print(a.Slot);
    Print(b is some);
    Print(c is some);
    Print(d is some);
}

void BadArityAndTags(Plain p, Kind k) {
    var a = p.Spawn(1);
    var b = p.TrySpawn(1);
    var c = p.TrySpawnDefault(1);
    var d = k.Spawn();
    var e = k.TrySpawn();
    var f = k.TrySpawn(OtherTag.Z);
    var g = k.Spawn(42);
    var h = k.TrySpawnDefault();
    Print(a.Slot + d.Slot + g.Slot);
    Print(b is some);
    Print(c is some);
    Print(e is some);
    Print(f is some);
    Print(h is some);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e303 = diags.items().iter().filter(|d| d.code == "DK-E303").count();
        let e304 = diags.items().iter().filter(|d| d.code == "DK-E304").count();
        let e306 = diags.items().iter().filter(|d| d.code == "DK-E306").count();
        let e308 = diags.items().iter().filter(|d| d.code == "DK-E308").count();
        let e319 = diags.items().iter().filter(|d| d.code == "DK-E319").count();
        assert_eq!(
            e303,
            4,
            "expected 4 DK-E303 diagnostics:\n{}",
            diags.to_human("bad_p23_attrs.dk")
        );
        assert_eq!(
            e304,
            5,
            "expected 5 DK-E304 diagnostics:\n{}",
            diags.to_human("bad_p23_attrs.dk")
        );
        assert_eq!(
            e306,
            4,
            "expected 4 DK-E306 diagnostics:\n{}",
            diags.to_human("bad_p23_attrs.dk")
        );
        assert_eq!(
            e308,
            1,
            "expected 1 DK-E308 diagnostic:\n{}",
            diags.to_human("bad_p23_attrs.dk")
        );
        assert_eq!(
            e319,
            1,
            "expected 1 DK-E319 diagnostic:\n{}",
            diags.to_human("bad_p23_attrs.dk")
        );
    }

    #[test]
    fn try_spawn_invalidates_proven_and_frame_handles_across_destroy_closure_and_flip() {
        let bad_src = r#"namespace Bad.P23FlowInvalidation;

region Nodes[16] {
    u32 Val;
}

[Frame]
region Scratch[16] {
    u32 Val;
}

void HelperDestroy(Nodes r, Id<Nodes> victim) {
    r.Destroy(victim);
}

void DestroyBetweenTrySpawnAndIf(Nodes r, Id<Nodes> other) {
    var opt = r.TrySpawn();
    r.Destroy(other);
    if (opt is some var id) {
        u32 v = r[id].Val;
        Print(v);
    }
}

void HelperDestroyBetweenTrySpawnAndSwitch(Nodes r, Id<Nodes> other) {
    var opt = r.TrySpawnDefault();
    HelperDestroy(r, other);
    switch (opt) {
        case some var id: {
            u32 v = r[id].Val;
            Print(v);
        }
        case none: {
        }
    }
}

void DestroyBetweenTrySpawnAndSwitchExpr(Nodes r, Id<Nodes> other) {
    var opt = r.TrySpawn();
    r.Destroy(other);
    u32 v = switch (opt) {
        case some var id: r[id].Val;
        case none: 0;
    };
    Print(v);
}

void DestroyBetweenTrySpawnAndAssert(Nodes r, Id<Nodes> other) {
    var opt = r.TrySpawn();
    r.Destroy(other);
    Assert(opt is some var id);
    u32 v = r[id].Val;
    Print(v);
}

void ClosureInvalidatesOpt(Nodes r, fn() -> void cb) {
    var opt = r.TrySpawn();
    cb();
    if (opt is some var id) {
        u32 v = r[id].Val;
        Print(v);
    }
}

void FrameFlipInsideTrySpawnIf(Scratch s) {
    if (s.TrySpawn() is some var id) {
        s[id].Val = 1;
        s.FlipFrame();
        u32 v = s[id].Val;
        Print(v);
    }
}

void FrameFlipBetweenTrySpawnAndIf(Scratch s) {
    var opt = s.TrySpawn();
    s.FlipFrame();
    if (opt is some var id) {
        u32 v = s[id].Val;
        Print(v);
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e318 = diags.items().iter().filter(|d| d.code == "DK-E318").count();
        let e319 = diags.items().iter().filter(|d| d.code == "DK-E319").count();
        assert_eq!(
            e318,
            5,
            "expected 5 DK-E318 diagnostics:\n{}",
            diags.to_human("bad_p23_flow.dk")
        );
        assert_eq!(
            e319,
            3,
            "expected 3 DK-E319 diagnostics:\n{}",
            diags.to_human("bad_p23_flow.dk")
        );
    }

    #[test]
    fn coalesce_optional_fallback_preserves_optional_and_blocks_proven_id_forgery() {
        let src = r#"namespace Regress.P23F1;

region Nodes[16] {
    u32 Val;
}

void ValidOptionalCoalesce(Nodes r) {
    Id<Nodes>? optNone = none;
    var stillOpt = r.TrySpawn() ?? optNone;
    ProvenId<Nodes>? okProvenOpt = r.TrySpawn() ?? optNone;
    if (stillOpt is some var id1) {
        r[id1].Val = 1;
    }
    if (okProvenOpt is some var id2) {
        r[id2].Val = 2;
    }
    var unwrapped = r.TrySpawn() ?? r.SpawnDefault();
    r[unwrapped].Val = 3;
}

void BadOptionalCoalesce(Nodes r, Id<Nodes>? rawOpt) {
    Id<Nodes>? optNone = none;
    var forged = r.TrySpawn() ?? optNone;
    u32 badIdx = r[forged].Val;
    ProvenId<Nodes> badProven = r.TrySpawn() ?? optNone;
    ProvenId<Nodes>? badProvenOpt = r.TrySpawn() ?? rawOpt;
    u32? optU32 = none;
    str? optStr = none;
    var badMismatch = optU32 ?? optStr;
    Print(badIdx + badProven.Slot);
    Print(badProvenOpt is some);
    Print(badMismatch is some);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e303 = diags.items().iter().filter(|d| d.code == "DK-E303").count();
        let e318 = diags.items().iter().filter(|d| d.code == "DK-E318").count();
        assert_eq!(
            e303,
            3,
            "expected 3 DK-E303 diagnostics:\n{}",
            diags.to_human("regress_p23_f1.dk")
        );
        assert_eq!(
            e318,
            1,
            "expected 1 DK-E318 diagnostic:\n{}",
            diags.to_human("regress_p23_f1.dk")
        );
    }

    #[test]
    fn non_region_try_spawn_method_cannot_forge_proto_or_bypass_loop_invalidation() {
        let src = r#"namespace Regress.P23F4;

protocol Door {
    [Initial] state Open {
        on Close -> Closed;
    }
    [Terminal] state Closed;
}

region Sockets[16] {
    u32 Val;
}

interface FakeSpawner {
    Id<Sockets>? TrySpawn();
    Id<Sockets> Spawn();
}

struct Pool {
    u32 Dummy;
}

implement FakeSpawner for Pool {
    Id<Sockets>? TrySpawn() {
        return none;
    }
    Id<Sockets> Spawn() {
        return 0;
    }
}

void ForgeProtoFromStruct(Pool pool) {
    OwnedId<Sockets, Door.Open>? badOpt = pool.TrySpawn();
    OwnedId<Sockets, Door.Open> badDirect = pool.Spawn();
    Print(badOpt is some);
    Print(badDirect.Slot);
}

void StructSpawnNotProvenAndInvalidatesLoop(Sockets s, Pool pool, bool run) {
    var fakeH = pool.Spawn();
    u32 v1 = s[fakeH].Val;
    var opt = s.TrySpawn();
    while (run) {
        if (opt is some var id) {
            u32 v2 = s[id].Val;
            Print(v2);
        }
        opt = pool.TrySpawn();
    }
    Print(v1);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e317 = diags.items().iter().filter(|d| d.code == "DK-E317").count();
        let e318 = diags.items().iter().filter(|d| d.code == "DK-E318").count();
        let e308 = diags.items().iter().filter(|d| d.code == "DK-E308").count();
        assert_eq!(
            e317,
            2,
            "expected 2 DK-E317 diagnostics:\n{}",
            diags.to_human("regress_p23_f4.dk")
        );
        assert_eq!(
            e318,
            2,
            "expected 2 DK-E318 diagnostics:\n{}",
            diags.to_human("regress_p23_f4.dk")
        );
        assert_eq!(
            e308,
            0,
            "expected 0 DK-E308 diagnostics:\n{}",
            diags.to_human("regress_p23_f4.dk")
        );
    }

    #[test]
    fn switch_expr_preserves_proven_id_and_rejects_invalidated_arm() {
        let ok_src = r#"namespace Regress.P23F6Ok;

region Nodes[16] {
    u32 Val;
}

void ValidSwitchProven(Nodes r, bool cond) {
    ProvenId<Nodes>? p = switch (cond) {
        case true: r.TrySpawn();
        case false: none;
    };
    if (p is some var id) {
        r[id].Val = 1;
    }

    var inferredOpt = switch (cond) {
        case true: none;
        case false: r.TrySpawnDefault();
    };
    if (inferredOpt is some var id2) {
        r[id2].Val = 2;
    }

    ProvenId<Nodes> nonOpt = switch (r.TrySpawn()) {
        case some var fresh: fresh;
        case none: r.SpawnDefault();
    };
    r[nonOpt].Val = 3;
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("regress_p23_f6_ok.dk")
        );

        let bad_src = r#"namespace Regress.P23F6Bad;

region Nodes[16] {
    u32 Val;
}

void InvalidSwitchProven(Nodes r, Id<Nodes> other, bool cond) {
    var opt = r.TrySpawn();
    r.Destroy(other);
    ProvenId<Nodes>? badP = switch (cond) {
        case true: opt;
        case false: none;
    };
    var badInferred = switch (cond) {
        case true: opt;
        case false: none;
    };
    if (badInferred is some var id) {
        u32 v = r[id].Val;
        Print(v);
    }
    Print(badP is some);
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        typecheck_module(&bad_mod, &mut bad_diags);
        let e318 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E318")
            .count();
        assert_eq!(
            e318,
            3,
            "expected 3 DK-E318 diagnostics:\n{}",
            bad_diags.to_human("regress_p23_f6_bad.dk")
        );
    }

    #[test]
    fn compact_valid_quiescent_self_fk_cross_region_respawn_and_ref_params() {
        let ok_src = r#"namespace Ok.P24Compact;

region Solo[16] {
    u32 X;
}

region Nodes[16] {
    u32 Val;
    Id<Nodes>? Parent;
}

region Edges[16] {
    Id<Nodes> Src;
    Id<Nodes>? Dst;
    u32 Weight;
}

void Inc(ref u32 v) {
    v += 1;
}

void SpawnInto(Solo s, out Id<Solo> dst) {
    dst = s.Spawn();
}

void Main() {
    using var solo = Solo.Init();
    using var nodes = Nodes.Init();
    using var edges = Edges.Init();

    var sid = solo.Spawn();
    solo[sid].X = 10;
    Print(solo[sid].X);
    Id<Solo>? optNone = none;
    Id<Solo>? optCleared = solo.Spawn();
    optCleared = none;
    solo.Compact();
    Print(optNone is some);
    Print(optCleared is some);

    sid = solo.Spawn();
    solo[sid].X = 20;
    Print(solo[sid].X);
    solo.Compact();
    SpawnInto(solo, sid);
    with (var cur = solo.Get(sid)) {
        Print(cur.X);
    }

    var n1 = nodes.Spawn();
    var n2 = nodes.Spawn();
    nodes[n1].Val = 1;
    nodes[n1].Parent = none;
    nodes[n2].Val = 2;
    nodes[n2].Parent = n1;
    var e1 = edges.Spawn();
    edges[e1].Src = n2;
    edges[e1].Dst = n1;
    edges[e1].Weight = 5;
    nodes.Destroy(n1);
    nodes.Compact(ref edges);

    var n3 = nodes.Spawn();
    nodes[n3].Val = 3;
    Print(nodes[n3].Val);
    foreach (var edge in edges) {
        Print(edge.Weight);
    }
    edges.Compact();

    u32 count = 0;
    Inc(ref count);
    Inc(count);
    Print(count);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        typecheck_module(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("ok_p24_compact.dk")
        );
    }

    #[test]
    fn compact_rejects_stale_handles_cursors_structs_closures_and_control_flow() {
        let bad_src = r#"namespace Bad.P24CompactQuiescence;

region Nodes[16] {
    u32 Val;
}

struct Holder {
    Id<Nodes> Target;
    u32 Tag;
}

void HelperCompact(Nodes r) {
    r.Compact();
}

void StaleId(Nodes r) {
    var id = r.Spawn();
    r.Compact();
    Print(r[id].Val);
}

void StaleOptId(Nodes r) {
    Id<Nodes>? opt = r.TrySpawn();
    r.Compact();
    Print(opt is some);
}

void StaleCursorWith(Nodes r, Id<Nodes> id) {
    with (var e = r.Get(id)) {
        r.Compact();
        Print(e.Val);
    }
}

void StaleCursorTryGet(Nodes r, Id<Nodes> id) {
    if (r.TryGet(id, out var e)) {
        r.Compact();
        Print(e.Val);
    }
}

void StaleProvenId(Nodes r, ProvenId<Nodes> p) {
    r.Compact();
    Print(r[p].Val);
}

void StaleStruct(Nodes r) {
    var id = r.Spawn();
    var h = Holder { Target = id, Tag = 7 };
    r.Compact();
    Print(h.Tag);
}

void StaleClosure(Nodes r) {
    var id = r.Spawn();
    var cb = () => {
        Print(r[id].Val);
    };
    r.Compact();
    cb();
}

void LoopBackEdgeContinue(Nodes r) {
    var id = r.Spawn();
    for (var i in 0..2) {
        if (i == 0) {
            r.Compact();
            continue;
        }
        id = r.Spawn();
    }
    Print(id.Slot);
}

void LoopBreak(Nodes r) {
    var id = r.Spawn();
    for (var i in 0..2) {
        if (i == 0) {
            r.Compact();
            break;
        }
    }
    Print(id.Slot);
}

void IfBranch(Nodes r, bool cond) {
    var id = r.Spawn();
    if (cond) {
        r.Compact();
    }
    Print(id.Slot);
}

Id<Nodes> DeferReturn(Nodes r) {
    defer {
        r.Compact();
    }
    var id = r.Spawn();
    return id;
}

void InterproceduralHelper(Nodes r) {
    var id = r.Spawn();
    HelperCompact(r);
    Print(r[id].Val);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e503 = diags.items().iter().filter(|d| d.code == "DK-E503").count();
        let e318 = diags.items().iter().filter(|d| d.code == "DK-E318").count();
        assert_eq!(
            e503,
            12,
            "expected 12 DK-E503 diagnostics:\n{}",
            diags.to_human("bad_p24_quiescence.dk")
        );
        assert_eq!(
            e318,
            0,
            "expected 0 duplicate DK-E318 diagnostics:\n{}",
            diags.to_human("bad_p24_quiescence.dk")
        );
    }

    #[test]
    fn compact_rejects_fk_completeness_arguments_and_nesting_violations() {
        let bad_src = r#"namespace Bad.P24CompactFk;

region Nodes[16] {
    u32 Val;
    Id<Nodes>? Parent;
}

region Edges[16] {
    Id<Nodes> Src;
}

region Other[16] {
    u32 Data;
}

void MissingRef(Nodes n, Edges e) {
    n.Compact(e);
}

void MissingDepSchema(Nodes n) {
    n.Compact();
}

void MissingSecondInstance(Nodes n, Edges edgesA, Edges edgesB) {
    n.Compact(ref edgesA);
}

void DuplicateDep(Nodes n, Edges e) {
    n.Compact(ref e, ref e);
}

void SelfArg(Nodes n, Edges e) {
    n.Compact(ref n, ref e);
}

void UnrelatedDep(Nodes n, Edges e, Other o) {
    n.Compact(ref e, ref o);
}

void InsideForeachRecv(Nodes n, Edges e) {
    foreach (var x in n) {
        n.Compact(ref e);
    }
}

void InsideForeachDep(Nodes n, Edges e) {
    foreach (var x in e) {
        n.Compact(ref e);
    }
}

void InsideParallel(Nodes n, Edges e) {
    parallel {
        n.Compact(ref e);
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e503 = diags.items().iter().filter(|d| d.code == "DK-E503").count();
        assert_eq!(
            e503,
            9,
            "expected 9 DK-E503 diagnostics:\n{}",
            diags.to_human("bad_p24_fk.dk")
        );

        let nested_src = r#"namespace Bad.P24NestedFk;

region Nodes[16] {
    u32 Val;
}

struct EdgeRef {
    Id<Nodes> Target;
}

region BadEdges[16] {
    EdgeRef Ref;
}

void CompactWithNestedFk(Nodes n) {
    n.Compact();
}
"#;
        let mut nested_diags = DiagnosticBag::new();
        let nested_mod = parse_module(nested_src, &mut nested_diags);
        typecheck_module(&nested_mod, &mut nested_diags);
        let nested_e503 = nested_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E503")
            .count();
        assert_eq!(
            nested_e503,
            1,
            "expected 1 DK-E503 diagnostic for nested struct FK:\n{}",
            nested_diags.to_human("bad_p24_nested_fk.dk")
        );
    }

    #[test]
    fn compact_rejects_mutability_monotonic_frame_and_bad_ref_positions() {
        let bad_src = r#"namespace Bad.P24CompactModes;

region Nodes[16] {
    u32 Val;
}

region Edges[16] {
    Id<Nodes> Src;
}

[Monotonic]
region Mono[16] {
    u32 Val;
}

[Frame]
region Fr[16] {
    u32 Val;
}

void TakesVal(u32 x) {
    Print(x);
}

void TakesRef(ref u32 x) {
    x += 1;
}

void BadInRecv(in Nodes n, Edges e) {
    n.Compact(ref e);
}

void BadInDep(Nodes n, in Edges e) {
    n.Compact(ref e);
}

void BadMono(Mono m) {
    m.Compact();
}

void BadFrame(Fr f) {
    f.Compact();
}

void BadRefUsage(in u32 ro) {
    u32 v = 1;
    TakesVal(ref v);
    TakesRef(ref 42);
    TakesRef(ref ro);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad_src, &mut diags);
        typecheck_module(&module, &mut diags);
        let e306 = diags.items().iter().filter(|d| d.code == "DK-E306").count();
        let e319 = diags.items().iter().filter(|d| d.code == "DK-E319").count();
        let e303 = diags.items().iter().filter(|d| d.code == "DK-E303").count();
        let e503 = diags.items().iter().filter(|d| d.code == "DK-E503").count();
        assert_eq!(
            e306,
            4,
            "expected 4 DK-E306 diagnostics:\n{}",
            diags.to_human("bad_p24_modes.dk")
        );
        assert_eq!(
            e319,
            1,
            "expected 1 DK-E319 diagnostic:\n{}",
            diags.to_human("bad_p24_modes.dk")
        );
        assert_eq!(
            e303,
            2,
            "expected 2 DK-E303 diagnostics:\n{}",
            diags.to_human("bad_p24_modes.dk")
        );
        assert_eq!(
            e503,
            0,
            "expected 0 DK-E503 diagnostics:\n{}",
            diags.to_human("bad_p24_modes.dk")
        );
    }

    #[test]
    fn compact_verifier_soundness_regressions() {
        // Valid LIFO defer order: Print runs BEFORE Compact.
        let ok_src = r#"namespace Ok.P24Verifier;

region Nodes[16] {
    u32 Val;
}

void ValidLifoDefer(Nodes r) {
    var id = r.Spawn();
    defer {
        r.Compact();
    }
    defer {
        Print(r[id].Val);
    }
}

void ValidInnerScopeDeferBeforeCompact(Nodes r, bool cond) {
    var id = r.Spawn();
    if (cond) {
        defer {
            Print(r[id].Val);
        }
    }
    r.Compact();
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("ok_p24_verifier.dk")
        );

        // All 4 verifier soundness regressions must fail closed with DK-E503.
        let bad_src = r#"namespace Bad.P24Verifier;

columns Pos {
    u32 Val;
}

region Nodes[16] {
    include Pos;
}

struct NodeRef {
    Id<Nodes> Handle;
}

interface RefOps {
    u32 CompactAndRead(Nodes n);
    void RunCb(fn() -> void cb);
}

implement RefOps for NodeRef {
    u32 CompactAndRead(Nodes n) {
        n.Compact();
        return n[self.Handle].Val;
    }

    void RunCb(fn() -> void cb) {
        cb();
    }
}

void HelperCompact(Nodes r) {
    r.Compact();
}

void Invoke(fn() -> void cb) {
    cb();
}

void DeferBeforeCompactDirect(Nodes r) {
    var id = r.Spawn();
    defer {
        Print(r[id].Val);
    }
    r.Compact();
}

void DeferBeforeCompactHelper(Nodes r) {
    var id = r.Spawn();
    defer {
        Print(r[id].Val);
    }
    HelperCompact(r);
}

void DeferBeforeLifoCompactDefer(Nodes r) {
    var id = r.Spawn();
    defer {
        Print(r[id].Val);
    }
    defer {
        r.Compact();
    }
}

void PassInlineCompactingLambda(Nodes r) {
    var id = r.Spawn();
    Invoke(() => {
        r.Compact();
    });
    Print(id.Slot);
}

void PassLocalCompactingLambdaInForeach(Nodes r) {
    var doCompact = () => {
        r.Compact();
    };
    foreach (var e in r) {
        Invoke(doCompact);
        Print(e.Val);
    }
}

void PassCompactingLambdaToImplMethod(Nodes r, NodeRef nr) {
    nr.RunCb(() => {
        r.Compact();
    });
}

void GenericSchemaCompact<R>(R r) where R : has Pos {
    r.Compact();
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        typecheck_module(&bad_mod, &mut bad_diags);
        let e503 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E503")
            .count();
        let e318 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E318")
            .count();
        assert_eq!(
            e503,
            8,
            "expected 8 DK-E503 diagnostics (1 implement self + 3 defer-before-compact + 3 compacting closure args + 1 generic schema):\n{}",
            bad_diags.to_human("bad_p24_verifier.dk")
        );
        assert_eq!(
            e318,
            0,
            "expected 0 duplicate DK-E318 diagnostics:\n{}",
            bad_diags.to_human("bad_p24_verifier.dk")
        );
    }

    #[test]
    fn owned_id_typing_methods_and_error_cases() {
        let ok_src = r#"namespace Ok.P25OwnedId;

region Items[16] {
    u32 Val;
}

void ConsumeOwned(Items r, move OwnedId<Items> h) {
    r[h].Val += 1;
    if (r.TryGet(h, out var cur)) {
        cur.Val += 1;
    }
    r.Release(move h);
}

void Main() {
    using var items = Items.Init();
    OwnedId<Items> a = items.AcquireOwned();
    items[a].Val = 10;
    u32 slotIdx = a.Slot;
    with (var e = items.Get(a)) {
        e.Val += slotIdx;
    }
    ConsumeOwned(items, move a);

    if (items.TryAcquireOwned() is some var b) {
        items[b].Val = 20;
        items.Release(move b);
    }
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("ok_p25_owned_id.dk")
        );

        let bad_src = r#"namespace Bad.P25OwnedId;

region Items[16] {
    u32 Val;
}

[Monotonic]
region Mono[16] {
    u32 Val;
}

[Frame]
region Fr[16] {
    u32 Val;
}

void BadOwnedId(Items r, in Items ro, Mono m, Fr f, Id<Items> rawId, ProvenId<Items> p) {
    var owned = r.AcquireOwned();
    Id<Items> badCoerce1 = owned;
    OwnedId<Items> badCoerce2 = rawId;
    r.Release(owned);
    u32 badProvenAfterRelease = r[p].Val;
    r.Destroy(owned);
    var badIn = ro.AcquireOwned();
    var badMono = m.AcquireOwned();
    var badFrame = f.TryAcquireOwned();
    Print(badCoerce1.Slot + badCoerce2.Slot + badProvenAfterRelease + badIn.Slot + badMono.Slot);
    Print(badFrame is some);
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
        let e306 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .count();
        let e318 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E318")
            .count();
        let e319 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E319")
            .count();
        assert_eq!(e303, 4, "{}", bad_diags.to_human("bad_p25_owned_id.dk"));
        assert_eq!(e306, 2, "{}", bad_diags.to_human("bad_p25_owned_id.dk"));
        assert_eq!(e318, 1, "{}", bad_diags.to_human("bad_p25_owned_id.dk"));
        assert_eq!(e319, 1, "{}", bad_diags.to_human("bad_p25_owned_id.dk"));
    }

    #[test]
    fn span_and_readonly_span_methods_indexing_wire_and_column_span() {
        let ok_src = r#"namespace Ok.P25Span;

[Endian(Little)]
wire struct Header {
    u32 Magic;
    u32 Len;
}

[Monotonic]
region Data[32] {
    u32 Val;
}

[Frame]
region FrameData[16] {
    u32 Val;
}

u32 SumReadOnly(ReadOnlySpan<u8> bytes) {
    u32 total = 0;
    for (var i in 0..bytes.Len) {
        total += bytes[i.ClampTo<u32>()].ProvenTo<u32>();
    }
    return total;
}

void Inspect(in Arena roArena, in Data roData, Data rwData, FrameData frData, str label) {
    ReadOnlySpan<u8> aRo = roArena.AsBytes();
    ReadOnlySpan<u8> aRo2 = roArena.AsReadOnlyBytes();
    ReadOnlySpan<u8> aSlice = roArena.SliceBytes(0, 4);
    ReadOnlySpan<u8> sBytes = label.AsBytes();
    ReadOnlySpan<u8> sSpan = label.AsSpan();
    ReadOnlySpan<u32> colRo = roData.ColumnSpan(Val);
    Span<u32> colRw = rwData.ColumnSpan(Val);
    Span<u32> frameRw = frData.ColumnSpan(Val);
    frameRw[0] = colRo[0];
    colRw[0] = colRo[0] + 1;
    colRw[0] += 2;
    ReadOnlySpan<u32> coerced = colRw;
    ReadOnlySpan<u32> narrowed = colRw.AsReadOnly();
    Span<u32> sub = colRw.Slice(0, 4);
    sub[1] = coerced[0] + narrowed[0];
    using var scratch = Arena.Scratch(16.KB);
    Span<u8> buf = scratch.AsBytes();
    buf[0] = 7;
    Header hdr = Header { Magic = 1, Len = 8 };
    bool encOk = Header.Encode(buf, hdr);
    if (Header.TryDecode(buf.AsReadOnly(), out var decoded)) {
        Print(decoded.Magic + SumReadOnly(buf) + SumReadOnly(aRo) + aRo2.Len + aSlice.Len + sBytes.Len + sSpan.Len);
    }
    Print(encOk);
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("ok_p25_span.dk")
        );

        let bad_src = r#"namespace Bad.P25Span;

[Endian(Little)]
wire struct Header {
    u32 Magic;
}

[Monotonic]
region Data[32] {
    u32 Val;
    [Tmr] u32 Safe;
}

region Sparse[32] {
    u32 Val;
}

void BadSpanOps(ReadOnlySpan<u8> ro, Data d, in Data roData, Sparse sp) {
    ro[0] = 1;
    ro.Slice(0, 2)[0] += 1;
    Span<u8> badMut = ro;
    var badTmr = d.ColumnSpan(Safe);
    var badSparse = sp.ColumnSpan(Val);
    var badMissing = d.ColumnSpan(NoSuchCol);
    Span<u32> badInCol = roData.ColumnSpan(Val);
    Header hdr = Header { Magic = 1 };
    bool badEnc = Header.Encode(ro, hdr);
    Print(badMut.Len + badTmr.Len + badSparse.Len + badMissing.Len + badInCol.Len);
    Print(badEnc);
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        typecheck_module(&bad_mod, &mut bad_diags);
        let e306 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .count();
        let e303 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E303")
            .count();
        let e308 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E308")
            .count();
        assert_eq!(e306, 3, "{}", bad_diags.to_human("bad_p25_span.dk"));
        assert_eq!(e303, 4, "{}", bad_diags.to_human("bad_p25_span.dk"));
        assert_eq!(e308, 1, "{}", bad_diags.to_human("bad_p25_span.dk"));
    }

    #[test]
    fn owned_region_cyclic_island_and_page_flip_typecheck_and_reject_invalid() {
        let ok_src = r#"namespace Ok.P25IslandPageFlip;

columns NodeCols {
    u32 Value;
    Id<Self>? Next;
}

[PageFlip]
region FrameBuf[32] {
    u32 Pixel;
}

OwnedRegion<NodeCols, 64> BuildCycle() {
    var g = OwnedRegion<NodeCols, 64>.Init();
    var a = g.Spawn();
    var b = g.Spawn();
    g[a].Value = 1;
    g[b].Value = 2;
    g[a].Next = b;
    g[b].Next = a;
    return move g;
}

void Main() {
    var g = BuildCycle();
    Print(g.LiveCount);
    g.Drop();

    using var front = FrameBuf.Init();
    using var back = FrameBuf.Init();
    var p = back.Spawn();
    back[p].Pixel = 255;
    front.PageFlipSwap(ref back);
    using var staging = FrameBuf.Init();
    front.PageFlip(move staging);
    Print(front.LiveCount);
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        crate::lower_to_dir(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("ok_p25_island_pageflip.dk")
        );

        let bad_src = r#"namespace Bad.P25IslandPageFlip;

columns NodeCols {
    u32 Value;
}

region Plain[16] {
    u32 X;
}

[PageFlip, Static]
region BadStatic[16] {
    u32 X;
}

[PageFlip, Frame]
region BadFrame[16] {
    u32 X;
}

[PageFlip, Monotonic]
region BadMono[16] {
    u32 X;
}

[PageFlip(1)]
region BadArgs[16] {
    u32 X;
}

[PageFlip]
region GoodFlip[16] {
    u32 X;
}

void BadOps(
    Plain p1,
    Plain p2,
    GoodFlip g1,
    GoodFlip g2,
    in GoodFlip roFlip,
    in OwnedRegion<NodeCols, 16> roIsland
) {
    p1.Drop();
    roIsland.Drop();
    p1.PageFlip(move p2);
    g1.PageFlip(g2);
    g1.PageFlip(move g1);
    g1.PageFlipSwap(g2);
    g1.PageFlipSwap(ref g1);
    roFlip.PageFlip(move g2);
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
        let e306 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .count();
        let e308 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E308")
            .count();
        let e319 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E319")
            .count();
        assert_eq!(
            e303,
            7,
            "{}",
            bad_diags.to_human("bad_p25_island_pageflip.dk")
        );
        assert_eq!(
            e306,
            3,
            "{}",
            bad_diags.to_human("bad_p25_island_pageflip.dk")
        );
        assert_eq!(
            e308,
            1,
            "{}",
            bad_diags.to_human("bad_p25_island_pageflip.dk")
        );
        assert_eq!(
            e319,
            1,
            "{}",
            bad_diags.to_human("bad_p25_island_pageflip.dk")
        );
    }

    #[test]
    fn p26_dk_e502_mutable_region_aliasing_checks() {
        let ok_src = r#"
namespace P26.AliasOk;

columns Pos {
    u32 X;
}

region Accounts[16] {
    include Pos;
    u32 Bal;
}

struct Helper {
    u32 Dummy;
}

interface CompareApi {
    void Compare(in Accounts x, in Accounts y);
}

interface HelperApi {
    void ReadBoth(in Accounts x, in Accounts y);
}

implement CompareApi for Accounts {
    void Compare(in Accounts x, in Accounts y) {
        var _a = x.LiveCount + y.LiveCount;
    }
}

implement HelperApi for Helper {
    void ReadBoth(in Accounts x, in Accounts y) {
        var _a = x.LiveCount + y.LiveCount;
    }
}

void ReadOnly(in Accounts a, in Accounts b) {
    var _n = a.LiveCount + b.LiveCount;
}

void ReadGeneric<P>(in P a, in P b) where P : has Pos {
    var _n = a.LiveCount + b.LiveCount;
}

void MutDistinct(Accounts a, Accounts b) {
    var _n = a.LiveCount + b.LiveCount;
}

void OkCaller<Q>(Q q, Accounts a, Accounts b, Helper h) where Q : has Pos {
    ReadOnly(a, a);
    ReadGeneric(q, q);
    MutDistinct(a, b);
    a.Compare(b, b);
    h.ReadBoth(a, a);
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("p26_alias_ok.dk")
        );

        let bad_src = r#"
namespace P26.AliasBad;

columns Pos {
    u32 X;
}

region Accounts[16] {
    include Pos;
    u32 Bal;
}

interface SelfAliasApi {
    void CopyFrom(in Accounts other);
    void MutTwo(Accounts x, in Accounts y);
}

implement SelfAliasApi for Accounts {
    void CopyFrom(in Accounts other) {
        var _n = other.LiveCount;
    }
    void MutTwo(Accounts x, in Accounts y) {
        var _n = x.LiveCount + y.LiveCount;
    }
}

void MutBoth(Accounts a, Accounts b) {
    var _n = a.LiveCount + b.LiveCount;
}

void MutAndIn(Accounts a, in Accounts b) {
    var _n = a.LiveCount + b.LiveCount;
}

void InAndMut(in Accounts a, Accounts b) {
    var _n = a.LiveCount + b.LiveCount;
}

void MutGeneric<P>(P a, in P b) where P : has Pos {
    var _n = a.LiveCount + b.LiveCount;
}

pipeline TwoStep(Accounts a, Accounts b) {
    MutBoth(a, b);
}

void BadCalls<Q>(Q q, Accounts r, Accounts other) where Q : has Pos {
    MutBoth(r, r);
    MutAndIn(r, r);
    InAndMut((r), r);
    MutGeneric(q, q);
    TwoStep(r, r);
    r.CopyFrom(r);
    r.MutTwo(other, other);
    var cl = (Accounts x, Accounts y) => {
        var _n = x.LiveCount + y.LiveCount;
    };
    cl(r, r);
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        typecheck_module(&bad_mod, &mut bad_diags);
        let e502 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E502")
            .count();
        assert_eq!(e502, 8, "{}", bad_diags.to_human("p26_alias_bad.dk"));
    }

    #[test]
    fn p26_m3_cascade_from_and_sweep_orphans() {
        let ok_src = r#"
namespace P26.CascadeOk;

region Users[16] {
    u32 Score;
}

region Orders[32] {
    [CascadeFrom(Users)]
    Id<Users> User;
    u32 Total;
}

u32 Clean(Orders orders, in Users users) {
    return orders.SweepOrphans(users);
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("p26_cascade_ok.dk")
        );

        let bad_src = r#"
namespace P26.CascadeBad;

region Parent[8] {
    u32 Val;
}

region Other[8] {
    u32 Val;
}

region SelfCascade[8] {
    [CascadeFrom(SelfCascade)]
    Id<SelfCascade> Me;
}

region SelfKwCascade[8] {
    [CascadeFrom(Self)]
    Id<SelfKwCascade> Me;
}

region BadTypes[8] {
    [CascadeFrom(Parent)]
    Id<Parent>? OptFk;
    [CascadeFrom(Parent)]
    Id<Other> WrongFk;
    [CascadeFrom(Parent)]
    u32 ScalarFk;
    [CascadeFrom(Missing)]
    Id<Parent> MissingParent;
    u32 OkCol;
}

[Monotonic]
region MonoChild[8] {
    [CascadeFrom(Parent)]
    Id<Parent> P;
}

[Frame]
region FrameChild[8] {
    [CascadeFrom(Parent)]
    Id<Parent> P;
}

[Interned]
region InternChild[8] {
    [CascadeFrom(Parent)]
    Id<Parent> P;
}

[AppendDelta]
region DeltaChild[8] {
    [CascadeFrom(Parent)]
    Id<Parent> P;
}

region GoodChild[8] {
    [CascadeFrom(Parent)]
    Id<Parent> P;
    u32 V;
}

u32 BadSweep(in GoodChild roChild, GoodChild child, Parent parent, Other other) {
    var a = roChild.SweepOrphans(parent);
    var b = child.SweepOrphans(other);
    ProvenId<GoodChild> h = child.Spawn();
    var c = child.SweepOrphans(parent);
    var v = child[h].V;
    return a + b + c + v;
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
        let e306 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .count();
        let e318 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E318")
            .count();
        let e319 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E319")
            .count();
        assert_eq!(e303, 10, "{}", bad_diags.to_human("p26_cascade_bad.dk"));
        assert_eq!(e306, 1, "{}", bad_diags.to_human("p26_cascade_bad.dk"));
        assert_eq!(e318, 1, "{}", bad_diags.to_human("p26_cascade_bad.dk"));
        assert_eq!(e319, 1, "{}", bad_diags.to_human("p26_cascade_bad.dk"));
    }

    #[test]
    fn p26_m4_snapshot_and_rollback() {
        let ok_src = r#"
namespace P26.SnapOk;

[Snapshot]
region World[16] {
    u32 Hp;
}

void Run(World w1, World w2, bool fail) {
    snapshot (w1) {
        var id = w1.Spawn();
        w1[id].Hp = 10;
        snapshot (w2) {
            if (fail) {
                w2.Rollback();
            }
        }
        if (fail) {
            w1.Rollback();
        }
    }
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("p26_snap_ok.dk")
        );

        let bad_src = r#"
namespace P26.SnapBad;

[Snapshot, Monotonic]
region BadMono[8] { u32 X; }

[Snapshot, Frame]
region BadFrame[8] { u32 X; }

[Snapshot, Interned]
region BadInterned[8] { u32 X; }

[Snapshot, AppendDelta]
region BadDelta[8] { u32 X; }

[Snapshot, Resizable]
region BadResize[8] { u32 X; }

[Snapshot, Static]
region BadStatic[8] { u32 X; }

region Plain[8] { u32 X; }

[Snapshot]
region World[8] { u32 X; }

u32 BadOps(World w, in World roW, Plain p) {
    snapshot (roW) { }
    snapshot (p) { }
    snapshot (w) {
        snapshot (w) { }
        w.Compact();
        ProvenId<World> h = w.Spawn();
        w.Rollback();
        var stale = w[h].X;
        Print(stale);
    }
    parallel {
        snapshot (w) { }
    }
    w.Rollback();
    roW.Rollback();
    return 0;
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
        let e306 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .count();
        let e318 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E318")
            .count();
        let e319 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E319")
            .count();
        let e501 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E501")
            .count();
        let e503 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E503")
            .count();
        assert_eq!(e303, 8, "{}", bad_diags.to_human("p26_snap_bad.dk"));
        assert_eq!(e306, 2, "{}", bad_diags.to_human("p26_snap_bad.dk"));
        assert_eq!(e318, 1, "{}", bad_diags.to_human("p26_snap_bad.dk"));
        assert_eq!(e319, 1, "{}", bad_diags.to_human("p26_snap_bad.dk"));
        assert_eq!(e501, 1, "{}", bad_diags.to_human("p26_snap_bad.dk"));
        assert_eq!(e503, 1, "{}", bad_diags.to_human("p26_snap_bad.dk"));
    }

    #[test]
    fn p26_m5_chunk_pool_chunk_range_slice_builder() {
        let ok_src = r#"
namespace P26.ChunkOk;

region Nodes[32] {
    u32 Weight;
    ChunkRange<Nodes> Edges;
}

struct AdjSummary {
    ChunkRange<Nodes> List;
}

u32 UseCollections(Nodes nodes, in ChunkPool<Nodes> roPool, in SliceBuilder<Nodes> roSb) {
    using var pool = ChunkPool<Nodes>.Init(16);
    using var sb = SliceBuilder<Nodes>.Init(32);
    var range = ChunkRange<Nodes>.Empty();
    ProvenId<Nodes> n0 = nodes.Spawn();
    Id<Nodes> n1 = nodes.Spawn();
    bool p0 = pool.Push(ref range, n0);
    bool p1 = pool.Push(ref range, n1);
    Id<Nodes>? first = pool.Get(range, 0);
    Id<Nodes>? roFirst = roPool.Get(range, 0);
    u32 acc = range.Len;
    foreach (var id in pool.Iter(range)) {
        with (var e = nodes.Get(id)) {
            acc += e.Weight;
        }
    }
    pool.Clear(ref range);

    bool s0 = sb.Push(n0);
    bool s1 = sb.Push(n1);
    Id<Nodes>? sbFirst = sb.Get(0);
    Id<Nodes>? roSbFirst = roSb.Get(0);
    SliceRange<Nodes> sr = sb.AsSliceRange(0);
    SliceRange<Nodes> roSr = roSb.AsSliceRange(0);
    acc += sb.Len + sb.Capacity + roSb.Len + roSb.Capacity;
    foreach (var id in sb) {
        with (var e = nodes.Get(id)) {
            acc += e.Weight;
        }
    }
    sb.Reset();
    var summary = AdjSummary { List = range };
    var _keep = p0 && p1 && s0 && s1;
    var _opt = first ?? roFirst ?? sbFirst ?? roSbFirst;
    var _sr = sr;
    var _rosr = roSr;
    return acc + summary.List.Len;
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("p26_chunk_ok.dk")
        );

        let bad_src = r#"
namespace P26.ChunkBad;

region Nodes[16] { u32 Val; }
region Other[16] { u32 Val; }

struct BadStruct {
    ChunkPool<Nodes> P;
    SliceBuilder<Nodes> S;
}

void BadOps(
    in ChunkPool<Nodes> roPool,
    in SliceBuilder<Nodes> roSb,
    ChunkPool<Nodes> pool,
    SliceBuilder<Nodes> sb,
    Id<Nodes> okId,
    Id<Other> wrongId
) {
    var range = ChunkRange<Nodes>.Empty();
    var badPool = ChunkPool<Missing>.Init(4);
    pool.Push(range, wrongId);
    pool.Clear(range);
    roPool.Push(ref range, okId);
    roPool.Clear(ref range);
    roSb.Push(okId);
    roSb.Reset();
    sb.Push(wrongId);
    var _k = badPool;
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        typecheck_module(&bad_mod, &mut bad_diags);
        let e301 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E301")
            .count();
        let e303 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E303")
            .count();
        let e306 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .count();
        assert_eq!(e301, 1, "{}", bad_diags.to_human("p26_chunk_bad.dk"));
        assert_eq!(e303, 6, "{}", bad_diags.to_human("p26_chunk_bad.dk"));
        assert_eq!(e306, 4, "{}", bad_diags.to_human("p26_chunk_bad.dk"));
    }

    #[test]
    fn p26_m14_interned_regions() {
        let ok_src = r#"
namespace P26.InternOk;

[Interned]
region Points[32] {
    u32 X;
    u32 Y;
    derived u32 Sum = X + Y;
}

u32 UseInterned(Points pts, in Points roPts) {
    Id<Points> p0 = pts.Intern(3, 4);
    Id<Points>? p1 = pts.TryIntern(5, 6);
    Id<Points>? f0 = pts.Find(3, 4);
    Id<Points>? f1 = roPts.Find(3, 4);
    u32 total = pts[p0].X + pts[p0].Y + pts[p0].Sum;
    if (f1 is some var fid) {
        total += roPts[fid].Sum;
    }
    var _opt = p1 ?? f0;
    return total;
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("p26_intern_ok.dk")
        );

        let bad_src = r#"
namespace P26.InternBad;

[Interned, Frame]
region BadFrame[8] { u32 X; }

[Interned, PageFlip]
region BadFlip[8] { u32 X; }

[Interned, AppendDelta]
region BadDelta[8] { u32 X; }

[Interned, Resizable]
region BadResize[8] { u32 X; }

[Interned, StrictEpoch]
region BadStrict[8] { u32 X; }

[Interned]
region Syms[16] {
    u32 Hash;
    u32 Len;
}

void BadOps(Syms s, in Syms ro) {
    var a = s.Spawn();
    var b = s.SpawnDefault();
    var c = s.TrySpawn();
    var d = s.TrySpawnDefault();
    var e = s.AcquireOwned();
    var f = s.TryAcquireOwned();
    s.Destroy(a);
    s.Release(move e);
    s.Compact();
    s.FlipFrame();
    s[a].Hash = 1;
    foreach (var cur in s) {
        cur.Len = 2;
    }
    var r = ro.Intern(1, 2);
    var badArity = s.Intern(1);
    var badTy = s.Intern("oops", 2);
    var _keep = (b.Slot + r.Slot + badArity.Slot + badTy.Slot);
    var _opt = c ?? d;
    var _f = f;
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
        let e306 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .count();
        let e319 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E319")
            .count();
        assert_eq!(e303, 5, "{}", bad_diags.to_human("p26_intern_bad.dk"));
        assert_eq!(e304, 1, "{}", bad_diags.to_human("p26_intern_bad.dk"));
        assert_eq!(e306, 13, "{}", bad_diags.to_human("p26_intern_bad.dk"));
        assert_eq!(e319, 1, "{}", bad_diags.to_human("p26_intern_bad.dk"));
    }

    #[test]
    fn p26_m15_derived_virtual_columns() {
        let ok_src = r#"
namespace P26.DerivedOk;

const u32 Scale = 2;

[Monotonic]
region Bodies[32] {
    f32 Vx;
    f32 Vy;
    u32 Mass;
    derived f32 Speed = Sqrt(Vx * Vx + Vy * Vy);
    derived u32 ScaledMass = Mass * Scale;
}

f32 ReadDerived(Bodies bodies, Id<Bodies> id) {
    f32 s = bodies[id].Speed;
    f32 optS = bodies.Get(id)?.Speed ?? 0.0f;
    f32 sumS = bodies.Sum(Speed);
    u32 sumM = bodies.Sum(ScaledMass);
    foreach (var b in bodies) {
        s += b.Speed;
    }
    var q = query(bodies) |> where(b => b.Speed > 1.0f);
    var _q = q;
    return s + optS + sumS + sumM.ClampTo<f32>();
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("p26_derived_ok.dk")
        );

        let bad_src = r#"
namespace P26.DerivedBad;

u32 ImpureHelper(u32 x) {
    return x + 1;
}

region Parent[8] { u32 V; }

region OnlyDerived[8] {
    derived u32 X = 1;
}

[Monotonic]
region BadDerived[16] {
    u32 Base;
    [Tmr]
    derived u32 BadTmr = Base + 1;
    [CascadeFrom(Parent)]
    derived Id<Parent> BadCascade = 0;
    derived u32 CycA = CycB + 1;
    derived u32 CycB = CycA + 1;
    derived u32 BadType = 1.5f;
    derived u32 BadCall = ImpureHelper(Base);
    derived u32 Good = Base * 2;
}

void BadUses(BadDerived r, Id<BadDerived> id) {
    r[id].Good = 10;
    foreach (var e in r) {
        e.Good = 20;
    }
    var sp = r.ColumnSpan(Good);
    var _s = sp;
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
        let e306 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .count();
        assert_eq!(e303, 8, "{}", bad_diags.to_human("p26_derived_bad.dk"));
        assert_eq!(e306, 2, "{}", bad_diags.to_human("p26_derived_bad.dk"));
    }

    #[test]
    fn p26_m18_append_delta_regions() {
        let ok_src = r#"
namespace P26.DeltaOk;

const u32 DeltaCap = 64;

[AppendDelta]
region BaseA[32] {
    u32 Val;
}

[AppendDelta(16)]
region BaseB[32] {
    u32 Val;
}

[AppendDelta(DeltaCap)]
region BaseC[32] {
    u32 Val;
}

u32 UseDelta(BaseA a, in BaseA roA, BaseB b, BaseC c) {
    a.FreezeBase();
    u32 flushed = a.FlushDeltas();
    a.DiscardDeltas();
    return flushed + a.DeltaCount + roA.DeltaCount + b.DeltaCount + c.DeltaCount;
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("p26_delta_ok.dk")
        );

        let bad_src = r#"
namespace P26.DeltaBad;

[AppendDelta(0)]
region BadCap[8] { u32 X; }

[AppendDelta, Static]
region BadStatic[8] { u32 X; }

[AppendDelta, Frame]
region BadFrame[8] { u32 X; }

[AppendDelta, PageFlip]
region BadFlip[8] { u32 X; }

[AppendDelta, Resizable]
region BadResize[8] { u32 X; }

region Plain[8] { u32 X; }

[AppendDelta]
region Good[16] { u32 X; }

void BadOps(Good g, in Good roG, Plain p) {
    roG.FreezeBase();
    var n = roG.FlushDeltas();
    roG.DiscardDeltas();
    var sp = g.ColumnSpan(X);
    p.FreezeBase();
    var _n = n;
    var _sp = sp;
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
        let e306 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .count();
        let e319 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E319")
            .count();
        assert_eq!(e303, 6, "{}", bad_diags.to_human("p26_delta_bad.dk"));
        assert_eq!(e306, 3, "{}", bad_diags.to_human("p26_delta_bad.dk"));
        assert_eq!(e319, 1, "{}", bad_diags.to_human("p26_delta_bad.dk"));
    }

    #[test]
    fn p26_fix_wave1_regressions() {
        let ok_src = r#"
namespace P26.FixWave1Ok;

region Nodes[16] {
    u32 Val;
}

interface ReadAliasApi {
    u32 Compare(in Nodes other);
}

implement ReadAliasApi for Nodes {
    u32 Compare(in Nodes other) {
        return other.LiveCount;
    }
}

u32 ReadPools(in ChunkPool<Nodes> a, in ChunkPool<Nodes> b) {
    var r = ChunkRange<Nodes>.Empty();
    var _x = a.Get(r, 0);
    var _y = b.Get(r, 0);
    return r.Len;
}

u32 ReadBuilders(in SliceBuilder<Nodes> a, in SliceBuilder<Nodes> b) {
    return a.Len + b.Len;
}

u32 ReadTexts(in Text a, in Text b) {
    return a.Count + b.Count;
}

u32 ReadArenas(in Arena a, in Arena b) {
    return a.UsedBytes + b.UsedBytes;
}

u32 OkCalls(
    in Nodes ro,
    in ChunkPool<Nodes> roPool,
    in SliceBuilder<Nodes> roSb,
    in Text roText,
    in Arena roArena
) {
    var a = ro.Compare(ro);
    var b = ReadPools(roPool, roPool);
    var c = ReadBuilders(roSb, roSb);
    var d = ReadTexts(roText, roText);
    var e = ReadArenas(roArena, roArena);
    return a + b + c + d + e;
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("p26_fix_wave1_ok.dk")
        );

        let alias_bad_src = r#"
namespace P26.FixWave1AliasBad;

region Nodes[16] {
    u32 Val;
}

void MutPools(ChunkPool<Nodes> a, ChunkPool<Nodes> b) {
    var r = ChunkRange<Nodes>.Empty();
    var _x = a.Get(r, 0);
    var _y = b.Get(r, 0);
}

void MutBuilders(SliceBuilder<Nodes> a, in SliceBuilder<Nodes> b) {
    var _n = a.Len + b.Len;
}

void MutTexts(in Text a, Text b) {
    var _n = a.Count + b.Count;
}

void MutArenas(Arena a, Arena b) {
    var _n = a.UsedBytes + b.UsedBytes;
}

void BadAlias(
    ChunkPool<Nodes> pool,
    SliceBuilder<Nodes> sb,
    Text text,
    Arena arena
) {
    MutPools(pool, pool);
    MutBuilders(sb, sb);
    MutTexts(text, text);
    MutArenas(arena, arena);
}
"#;
        let mut alias_bad_diags = DiagnosticBag::new();
        let alias_bad_mod = parse_module(alias_bad_src, &mut alias_bad_diags);
        typecheck_module(&alias_bad_mod, &mut alias_bad_diags);
        let e502 = alias_bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E502")
            .count();
        assert_eq!(
            e502,
            4,
            "{}",
            alias_bad_diags.to_human("p26_fix_wave1_alias_bad.dk")
        );
        assert_eq!(
            alias_bad_diags.items().len(),
            4,
            "{}",
            alias_bad_diags.to_human("p26_fix_wave1_alias_bad.dk")
        );

        let bad_src = r#"
namespace P26.FixWave1Bad;

[AppendDelta, Monotonic]
region BadDeltaMono[8] {
    u32 X;
}

region Items[16] {
    u32 V;
}

region Parents[16] {
    u32 V;
}

[AppendDelta]
region DeltaItems[16] {
    Id<Parents> Parent;
    ChunkRange<Items> Children;
    u32 Val;
}

region TmrColItems[16] {
    [Tmr]
    ChunkRange<Items> Children;
    [Tmr]
    u32 Val;
    u32 Plain;
}

[Tmr]
region WholeTmrItems[16] {
    u32 Val;
}

void Bump(ref u32 x) {
    x = x + 1;
}

void BadOps(
    Items items,
    Parents parents,
    DeltaItems delta,
    TmrColItems tmrCols,
    WholeTmrItems wholeTmr,
    ChunkPool<Items> pool
) {
    delta.Compact();
    parents.Compact(ref delta);

    var iid = items.Spawn();
    var did = delta.Spawn();
    foreach (var e in delta) {
        var _ok = pool.Push(ref e.Children, iid);
        Bump(ref e.Val);
    }
    pool.Clear(ref delta[did].Children);

    var tid = tmrCols.Spawn();
    foreach (var e in tmrCols) {
        var _ok = pool.Push(ref e.Children, iid);
        Bump(ref e.Val);
        Bump(ref e.Plain);
    }
    pool.Clear(ref tmrCols[tid].Children);
    var wid = wholeTmr.Spawn();
    Bump(ref wholeTmr[wid].Val);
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
        let e306 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .count();
        assert_eq!(e303, 1, "{}", bad_diags.to_human("p26_fix_wave1_bad.dk"));
        assert_eq!(e306, 9, "{}", bad_diags.to_human("p26_fix_wave1_bad.dk"));
        assert_eq!(
            bad_diags.items().len(),
            10,
            "{}",
            bad_diags.to_human("p26_fix_wave1_bad.dk")
        );
    }

    #[test]
    fn p27_phase_flow_freeze_advance_reclaim() {
        let ok_src = r#"
namespace P27.PhaseOk;

phase Frame { Build -> Read -> Done; }

region Nodes[64] in Frame.Build
{
    u32 Val;
}

u32 ReadAfterFreeze(Nodes n, Id<Nodes> id)
{
    n.Freeze();
    ProvenId<Nodes> p = id;
    var v = n[id].Val + n[p].Val;
    n.AdvancePhase();
    return v;
}

u32 AdvanceAndReclaim(Id<Nodes> id)
{
    var n = Nodes.Init();
    n.AdvancePhase();
    var v = n[id].Val;
    n.Reclaim();
    return v;
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("p27_phase_ok.dk")
        );

        let bad_src = r#"
namespace P27.PhaseBad;

phase Frame { Build -> Read -> Done; }

region Nodes[64] in Frame.Build { u32 Val; }
region Plain[64] { u32 Val; }

void BadWriteAfterFreeze(Nodes n, Id<Nodes> id)
{
    n.Freeze();
    n[id].Val = 1;
    var s1 = n.Spawn();
}

u32 BadReadAfterReclaim(Nodes n, Id<Nodes> id)
{
    n.Reclaim();
    return n[id].Val;
}

void BadFreezeIn(in Nodes n, Plain p)
{
    n.Freeze();
    p.Freeze();
}

void BadBranchFreeze(Nodes n, bool flag)
{
    if (flag) {
        n.Freeze();
    }
    var s2 = n.Spawn();
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        typecheck_module(&bad_mod, &mut bad_diags);
        let e321 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E321")
            .count();
        let e306 = bad_diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E306")
            .count();
        assert!(
            e321 >= 5,
            "expected >= 5 DK-E321:\n{}",
            bad_diags.to_human("p27_phase_bad.dk")
        );
        assert_eq!(
            e306,
            1,
            "expected 1 DK-E306:\n{}",
            bad_diags.to_human("p27_phase_bad.dk")
        );
    }

    #[test]
    fn p27_persistent_shared_cold_column_span_and_migrate() {
        let ok_src = r#"
namespace P27.SiliconOk;

[Persistent]
region StoreV1[64]
{
    u64 Key;
    u32 Val;
    [Cold] u64 Audit;
}

[Persistent]
region StoreV2[64]
{
    u64 Key;
    u64 BigVal;
    u32 Extra;
}

[SharedCap]
region SharedBus[64]
{
    u32 Msg;
}

migrate region StoreV1 -> StoreV2
{
    keep Key;
    transform Val -> BigVal = Val.ProvenTo<u64>() * 2;
    drop Audit;
    add Extra = 42;
}

[Capability(Fs)]
bool RunOk(in SharedBus roBus, SharedBus rwBus)
{
    var s1 = StoreV1.OpenPersistent("v1.dkreg");
    var s2 = StoreV2.OpenPersistent("v2.dkreg");
    s1.AdviseCold(Audit);
    var migrated = s1.MigrateTo(s2);
    var synced = s2.Sync();
    var committed = s2.Commit();
    var sh = SharedBus.OpenShared("bus0");
    var roCap = roBus.DelegateCap(false);
    var rwCap = rwBus.DelegateCap(true);
    return migrated && synced && committed && roCap && rwCap;
}
"#;
        let mut ok_diags = DiagnosticBag::new();
        let ok_mod = parse_module(ok_src, &mut ok_diags);
        typecheck_module(&ok_mod, &mut ok_diags);
        assert!(
            !ok_diags.has_errors(),
            "{}",
            ok_diags.to_human("p27_silicon_ok.dk")
        );

        let bad_src = r#"
namespace P27.SiliconBad;

[Monotonic]
region Packed[64]
{
    [BitPacked] bool Flag;
    [Compressed(FoR)] u64 Seq;
    [FuseBits(G)] bool A;
    u32 Normal;
}

[Monotonic, AoSoA(16)]
region Tiled[64]
{
    f32 PosX;
}

[Persistent]
region StoreV1[64] { u32 Val; }

[Persistent]
region StoreV2[64] { u32 Val; u32 Extra; }

migrate region StoreV1 -> StoreV2
{
    keep Val;
    add Extra = "bad_type";
}

[SharedCap]
region SharedBus[64] { u32 Msg; }

void BadCalls(Packed p, Tiled t, in SharedBus roBus, StoreV1 s1)
{
    var noFs = StoreV1.OpenPersistent("no_cap.dkreg");
    var notPersist = Packed.OpenPersistent("bad.dkreg");
    var notShared = Packed.OpenShared("bad_shm");
    var badCap = roBus.DelegateCap(true);
    p.AdviseCold(Normal);
    var sp1 = p.ColumnSpan(Flag);
    var sp2 = p.ColumnSpan(Seq);
    var sp3 = p.ColumnSpan(A);
    var sp4 = t.ColumnSpan(PosX);
    var badMig = s1.MigrateTo(s1);
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        typecheck_module(&bad_mod, &mut bad_diags);
        assert!(
            bad_diags.items().iter().any(|d| d.code == "DK-E706"),
            "expected DK-E706:\n{}",
            bad_diags.to_human("p27_silicon_bad.dk")
        );
        assert!(
            bad_diags
                .items()
                .iter()
                .filter(|d| d.code == "DK-E322")
                .count()
                >= 5,
            "expected >= 5 DK-E322:\n{}",
            bad_diags.to_human("p27_silicon_bad.dk")
        );
        assert!(
            bad_diags
                .items()
                .iter()
                .filter(|d| d.code == "DK-E323")
                .count()
                >= 2,
            "expected >= 2 DK-E323:\n{}",
            bad_diags.to_human("p27_silicon_bad.dk")
        );
        assert!(
            bad_diags
                .items()
                .iter()
                .filter(|d| d.code == "DK-E324")
                .count()
                >= 3,
            "expected >= 3 DK-E324:\n{}",
            bad_diags.to_human("p27_silicon_bad.dk")
        );
        assert!(
            bad_diags.items().iter().any(|d| d.code == "DK-E502"),
            "expected DK-E502 for self-aliasing MigrateTo:\n{}",
            bad_diags.to_human("p27_silicon_bad.dk")
        );
    }

    #[test]
    fn fix_wave1_m6_phase_flow_and_compact_regressions() {
        let src = r#"
namespace FixWave1.M6AndCompact;

phase Frame { Build -> Read -> Done; }

region Nodes[64] in Frame.Build
{
    u32 Val;
}

interface NodeOps
{
    void Bump();
}

implement NodeOps for Nodes
{
    void Bump()
    {
        var _id = self.Spawn();
    }
}

void MutateNodes(Nodes n)
{
    var _id = n.Spawn();
}

void ReadNodes(in Nodes n)
{
    var _c = n.LiveCount;
}

void FreezeHelper(Nodes n)
{
    n.Freeze();
}

void ReclaimHelper(Nodes n)
{
    n.Reclaim();
}

void BadFrozenArg(Nodes a)
{
    a.Freeze();
    MutateNodes(a);
}

void BadFrozenReceiver(Nodes a)
{
    a.Freeze();
    a.Bump();
}

void BadReclaimedArg(Nodes a)
{
    a.Reclaim();
    ReadNodes(a);
}

void BadCalleeFreeze(Nodes a)
{
    FreezeHelper(a);
    var _id = a.Spawn();
}

u32 BadCalleeReclaim(Nodes a, ProvenId<Nodes> id)
{
    ReclaimHelper(a);
    return a[id].Val;
}

void BadMoveFrozen(Nodes a)
{
    a.Freeze();
    var b = move a;
    var _id = b.Spawn();
}

void BadLoopFreeze(Nodes a, ProvenId<Nodes> id)
{
    for (var i in 0..2)
    {
        a[id].Val = 1;
        a.Freeze();
    }
}

u32 BadLoopReclaim(Nodes a, ProvenId<Nodes> id)
{
    u32 acc = 0;
    for (var i in 0..2)
    {
        acc += a[id].Val;
        a.Reclaim();
    }
    return acc;
}

[SharedMem]
region Bus[64]
{
    u32 Msg;
}

void BadOpenSharedNoCap()
{
    var _b = Bus.OpenShared("bus_no_cap");
}

region CompReg[64]
{
    [Compressed(Delta)] u64 Seq;
}

void BadCompactCompressed(CompReg c)
{
    c.Compact();
}
"#;
        let mut diags = DiagnosticBag::new();
        let m = parse_module(src, &mut diags);
        typecheck_module(&m, &mut diags);
        let e321 = diags.items().iter().filter(|d| d.code == "DK-E321").count();
        let e322 = diags.items().iter().filter(|d| d.code == "DK-E322").count();
        let e706 = diags.items().iter().filter(|d| d.code == "DK-E706").count();
        assert!(
            e321 >= 8,
            "expected >= 8 DK-E321 across frozen/reclaimed arg, receiver, callee, move, and loop tests:\n{}",
            diags.to_human("fix_wave1_m6.dk")
        );
        assert_eq!(
            e322,
            1,
            "expected 1 DK-E322 for Compact() on [Compressed] region:\n{}",
            diags.to_human("fix_wave1_m6.dk")
        );
        assert_eq!(
            e706,
            1,
            "expected 1 DK-E706 for OpenShared without [Capability(Fs)]:\n{}",
            diags.to_human("fix_wave1_m6.dk")
        );
    }

    #[test]
    fn p31_typed_contracts_valid_functions_interfaces_migrations_and_loops() {
        let src = r#"
namespace Test.P31.ContractsValid;

enum TxErr : u8 {
    Insufficient = 1,
}

[Persistent]
region AccountsV1[64] {
    u64 Dollars;
}

[Persistent]
region AccountsV2[64] {
    u64 Cents;
}

[AppendDelta]
region Ledger[64] {
    u64 Balance;
}

interface Counter {
    u32 Count()
        requires(true)
        ensures(result >= 0);
}

migrate region AccountsV1 -> AccountsV2
    requires(Dollars > 0)
    ensures(New.Sum(Cents) == Old.Sum(Dollars) * 100)
    ensures(AccountsV2.Sum(Cents) == AccountsV1.Sum(Dollars) * 100)
{
    transform Dollars -> Cents = Dollars * 100;
}

implement Counter for Ledger {
    u32 Count()
        requires(self.LiveCount <= self.Capacity)
        ensures(result == self.LiveCount)
    {
        return self.LiveCount;
    }
}

u64 PureDouble(u64 x) {
    return x + x;
}

void ! TxErr Transfer(Ledger a, Id<Ledger> from, Id<Ledger> to, u64 amt)
    requires(amt > 0 && a.IsAlive(from) && a.IsAlive(to))
    requires(a.DeltaCount <= a.Capacity && a.RetiredCount <= a.Capacity)
    requires(a[from].Balance >= amt && PureDouble(amt) >= amt)
    ensures(ok => a.Sum(Balance) == old(a.Sum(Balance)))
    ensures(ok => a[from].Balance == old(a[from].Balance) - amt)
{
    return err TxErr.Insufficient;
}

u32 LexRec(u32 a, u32 b)
    requires(a <= 10 && b <= 10)
    ensures(result >= 0)
    decreases(a, b)
{
    if (b > 0) {
        return LexRec(a, b - 1);
    }
    if (a > 0) {
        return LexRec(a - 1, 10);
    }
    return 0;
}

u32 LoopContracts(Ledger a, u32 n)
    requires(n <= 100)
    ensures(result >= 0)
{
    u32 i = 0;
    while (i < n)
        invariant(i <= n)
        decreases(n - i)
    {
        i += 1;
    }
    for (u32 j = 0; j < n; j += 1)
        invariant(j <= n)
        decreases(n - j)
    {
        i += 0;
    }
    for (var k in 0..n)
        invariant(k <= n)
    {
        i += 0;
    }
    foreach (var e in a)
        invariant(e.Balance >= 0)
    {
        i += 0;
    }
    return i;
}
"#;
        let mut diags = DiagnosticBag::new();
        let m = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("p31_valid.dk"));
        typecheck_module(&m, &mut diags);
        assert!(
            !diags.has_errors(),
            "expected valid typed contracts to pass check.rs:\n{}",
            diags.to_human("p31_valid.dk")
        );
    }

    #[test]
    fn p31_typed_contracts_reject_ill_typed_scoping_and_impure_with_dk_e326() {
        let cases: &[(&str, &str)] = &[
            (
                "non_bool_requires",
                "namespace T; void F() requires(42) { return; }",
            ),
            (
                "non_bool_ensures",
                "namespace T; u32 F() ensures(42) { return 0; }",
            ),
            (
                "non_bool_invariant",
                "namespace T; void F(u32 n) { u32 i = 0; while (i < n) invariant(42) { i += 1; } }",
            ),
            (
                "non_int_decreases",
                "namespace T; void F(bool b) decreases(b) { return; }",
            ),
            (
                "non_int_lex_decreases",
                "namespace T; void F(u32 a, bool b) decreases(a, b) { return; }",
            ),
            (
                "result_in_requires",
                "namespace T; u32 F() requires(result > 0) { return 1; }",
            ),
            (
                "result_in_void_ensures",
                "namespace T; void F() ensures(result == 0) { return; }",
            ),
            (
                "result_in_old",
                "namespace T; u32 F() ensures(old(result) == 0) { return 0; }",
            ),
            (
                "old_in_requires",
                "namespace T; void F(u32 x) requires(old(x) > 0) { return; }",
            ),
            (
                "nested_old",
                "namespace T; void F(u32 x) ensures(old(old(x)) == x) { return; }",
            ),
            (
                "old_wrong_arity",
                "namespace T; void F(u32 x, u32 y) ensures(old(x, y) == x) { return; }",
            ),
            (
                "implies_non_bool_lhs",
                "namespace T; void F() requires(42 => true) { return; }",
            ),
            (
                "implies_non_bool_rhs",
                "namespace T; void F() requires(true => 42) { return; }",
            ),
            (
                "ok_on_non_result_ensures",
                "namespace T; void F() ensures(ok => true) { return; }",
            ),
            (
                "impure_spawn_in_requires",
                "namespace T; region R[8] { u32 V; } void F(R r, Id<R> id) requires(r.Spawn() == id) { return; }",
            ),
            (
                "cap_fn_in_requires",
                "namespace T; [Capability(Fs)] u32 ReadFs() { return 1; } void F() requires(ReadFs() > 0) { return; }",
            ),
            (
                "impure_writer_in_requires",
                "namespace T; region R[8] { u32 V; } u32 Mut(R r, ProvenId<R> id) { r[id].V = 1; return 1; } void F(R r, ProvenId<R> id) requires(Mut(r, id) > 0) { return; }",
            ),
        ];

        for &(label, src) in cases {
            let mut diags = DiagnosticBag::new();
            let m = parse_module(src, &mut diags);
            assert!(
                !diags.has_errors(),
                "case `{label}` failed to parse:\n{}",
                diags.to_human(label)
            );
            typecheck_module(&m, &mut diags);
            assert!(
                diags.items().iter().any(|d| d.code == "DK-E326"),
                "case `{label}` must emit DK-E326, got:\n{}",
                diags.to_human(label)
            );
        }
    }

    #[test]
    fn p31_ghost_layer_valid_vars_blocks_columns_functions_and_contracts() {
        let src = r#"
namespace Test.P31.GhostValid;

columns AuditCols {
    ghost u64 AuditTag;
}

region Accounts[64] {
    include AuditCols;
    u64 Balance;
    ghost u64 Shadow;
}

ghost u64 TotalShadow(Accounts a) {
    return a.Sum(Shadow) + a.Sum(AuditTag);
}

u64 PureAdd(u64 x, u64 y) {
    return x + y;
}

void Deposit(Accounts a, Id<Accounts> id, u64 amt)
    requires(amt > 0)
    ensures(TotalShadow(a) >= old(TotalShadow(a)))
{
    ghost u64 steps = 0;
    ghost steps = PureAdd(steps, 1);
    with (var e = a.Get(id)) {
        e.Balance += amt;
        ghost e.Shadow = e.Balance;
        ghost {
            var snap = e.Balance;
            e.AuditTag = snap;
            steps = PureAdd(steps, snap);
            var _t = TotalShadow(a);
        }
    }
    u32 i = 0;
    while (i < 4)
        invariant(i <= 4 && steps >= 0)
        decreases(4 - i)
    {
        i += 1;
        ghost steps = steps + 1;
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let m = parse_module(src, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("p31_ghost_valid.dk")
        );
        typecheck_module(&m, &mut diags);
        assert!(
            !diags.has_errors(),
            "expected valid ghost layer program to pass check.rs:\n{}",
            diags.to_human("p31_ghost_valid.dk")
        );
    }

    #[test]
    fn p31_ghost_layer_rejects_non_interference_and_attr_violations_with_dk_e326() {
        let cases: &[(&str, &str)] = &[
            (
                "nonghost_reads_ghost_var",
                "namespace T; u64 F() { ghost u64 g = 1; return g; }",
            ),
            (
                "nonghost_writes_ghost_var",
                "namespace T; void F() { ghost u64 g = 1; g = 2; }",
            ),
            (
                "nonghost_reads_ghost_col_cursor",
                "namespace T; region R[8] { u64 V; ghost u64 G; } u64 F(R r, Id<R> id) { with (var e = r.Get(id)) { return e.G; } return 0; }",
            ),
            (
                "nonghost_reads_ghost_col_index",
                "namespace T; [Monotonic] region R[8] { u64 V; ghost u64 G; } u64 F(R r, Id<R> id) { return r[id].G; }",
            ),
            (
                "nonghost_reads_ghost_col_optfield",
                "namespace T; region R[8] { u64 V; ghost u64 G; } u64? F(R r, Id<R> id) { return r.Get(id)?.G; }",
            ),
            (
                "nonghost_sums_ghost_col",
                "namespace T; region R[8] { u64 V; ghost u64 G; } u64 F(R r) { return r.Sum(G); }",
            ),
            (
                "nonghost_calls_ghost_fn",
                "namespace T; ghost u64 Helper() { return 1; } u64 F() { return Helper(); }",
            ),
            (
                "column_span_on_ghost_col_in_ghost",
                "namespace T; [Monotonic] region R[8] { u64 V; ghost u64 G; } void F(R r) { ghost { var _s = r.ColumnSpan(G); } }",
            ),
            (
                "ghost_mutates_nonghost_var",
                "namespace T; void F() { u64 x = 0; ghost x = 1; }",
            ),
            (
                "ghost_block_mutates_nonghost_var",
                "namespace T; void F() { u64 x = 0; ghost { x = 1; } }",
            ),
            (
                "ghost_mutates_nonghost_col",
                "namespace T; region R[8] { u64 V; ghost u64 G; } void F(R r, Id<R> id) { with (var e = r.Get(id)) { ghost e.V = 1; } }",
            ),
            (
                "ghost_passes_nonghost_by_ref",
                "namespace T; ghost void Bump(ref u64 v) { v = v + 1; } void F() { u64 x = 0; ghost { Bump(ref x); } }",
            ),
            (
                "ghost_moves_nonghost_var",
                "namespace T; void F() { u64 x = 0; ghost { var _y = move x; } }",
            ),
            (
                "ghost_calls_spawn",
                "namespace T; region R[8] { u64 V; } void F(R r) { ghost { var _id = r.Spawn(); } }",
            ),
            (
                "ghost_calls_cap_fn",
                "namespace T; [Capability(Fs)] u64 ReadFs() { return 1; } void F() { ghost { var _x = ReadFs(); } }",
            ),
            (
                "ghost_calls_impure_fn",
                "namespace T; region R[8] { u64 V; } void Mut(R r) { var _id = r.Spawn(); } void F(R r) { ghost { Mut(r); } }",
            ),
            (
                "ghost_col_with_tmr_attr",
                "namespace T; region R[8] { [Tmr] ghost u64 G; }",
            ),
            (
                "ghost_col_with_cold_attr",
                "namespace T; region R[8] { [Cold] ghost u64 G; }",
            ),
            (
                "ghost_fn_with_capability",
                "namespace T; [Capability(Fs)] ghost u64 Bad() { return 0; }",
            ),
            (
                "ghost_fn_with_diff",
                "namespace T; [Diff] ghost f32 Bad(f32 x) { return x; }",
            ),
        ];

        for &(label, src) in cases {
            let mut diags = DiagnosticBag::new();
            let m = parse_module(src, &mut diags);
            assert!(
                !diags.has_errors(),
                "case `{label}` failed to parse:\n{}",
                diags.to_human(label)
            );
            typecheck_module(&m, &mut diags);
            assert!(
                diags.items().iter().any(|d| d.code == "DK-E326"),
                "case `{label}` must emit DK-E326, got:\n{}",
                diags.to_human(label)
            );
        }
    }

    #[test]
    fn p31_wave2_fix_regressions_derived_ghost_try_span_impurity_result_invariant_generics() {
        // 1. Valid cases: unwrapped `result` on `T ! E`, pure impl wrapper, scalar einsum in ghost
        let valid_src = r#"
namespace Test.P31.Wave2Valid;

enum MathErr : u8 {
    Overflow = 1,
}

[Shape(4)]
region Vec4[4] {
    f32 V;
}

region Ledger[16] {
    u64 Balance;
    ghost u64 Shadow;
}

interface Counter {
    u32 Count();
}

implement Counter for Ledger {
    u32 Count() {
        return self.LiveCount;
    }
}

u32 WrapPureCount(Ledger a) {
    return a.Count();
}

u64 ! MathErr SafeDouble(u64 x)
    requires(x < 1000)
    ensures(ok => result == x + x)
{
    return ok x + x;
}

void UsePureInContractsAndGhost(Ledger a, in Vec4 v)
    requires(WrapPureCount(a) <= a.Capacity)
{
    ghost {
        var _c = WrapPureCount(a);
        var _dot = einsum("i,i->", v, v);
    }
}
"#;
        let mut valid_diags = DiagnosticBag::new();
        let valid_m = parse_module(valid_src, &mut valid_diags);
        assert!(
            !valid_diags.has_errors(),
            "valid Wave 2 cases failed to parse:\n{}",
            valid_diags.to_human("p31_wave2_valid.dk")
        );
        typecheck_module(&valid_m, &mut valid_diags);
        assert!(
            !valid_diags.has_errors(),
            "valid Wave 2 cases must pass check.rs:\n{}",
            valid_diags.to_human("p31_wave2_valid.dk")
        );

        // 2. Rejected cases (all must emit DK-E326)
        let e326_cases: &[(&str, &str)] = &[
            // A-C6: derived column reading ghost column in region & schema
            (
                "derived_reads_ghost_in_region",
                "namespace T; region R[8] { u64 V; ghost u64 G; derived u64 D = G + 1; }",
            ),
            (
                "derived_reads_ghost_in_schema",
                "namespace T; columns S { u64 V; ghost u64 G; derived u64 D = G + 1; }",
            ),
            // A-H1a: `?` escaping ghost block in non-ghost function
            (
                "try_escapes_ghost_block",
                "namespace T; enum E : u8 { Fail = 1, } u64 ! E Maybe() { return ok 1; } u64 ! E F() { ghost { var _v = Maybe()?; } return ok 0; }",
            ),
            // A-H1b: ColumnSpan on physical column in ghost & mutable Span write through ghost alias
            (
                "column_span_physical_in_ghost",
                "namespace T; [Monotonic] region R[8] { u64 V; } void F(R r) { ghost { var _sp = r.ColumnSpan(V); } }",
            ),
            (
                "mutable_span_write_through_ghost_alias",
                "namespace T; [Monotonic] region R[8] { u64 V; } void F(R r) { var sp = r.ColumnSpan(V); ghost { var gsp = sp; gsp[0] = 99; } }",
            ),
            // A-H1c: impure impl method wrapper, indirect fn param wrapper, mutating einsum direct & wrapped
            (
                "wrapper_calling_impure_impl_in_ghost",
                "namespace T; region R[8] { u64 V; } interface Mut { void Bump(); } implement Mut for R { void Bump() { var _id = self.Spawn(); } } void Wrap(R r) { r.Bump(); } void F(R r) { ghost { Wrap(r); } }",
            ),
            (
                "wrapper_calling_fn_param_in_requires",
                "namespace T; u32 WrapCb(fn() -> u32 cb) { return cb(); } void F(fn() -> u32 cb) requires(WrapCb(cb) > 0) { return; }",
            ),
            (
                "mutating_einsum_in_ghost",
                "namespace T; [Shape(2, 2)] region Mat[4] { f32 V; } void F(in Mat a, in Mat b, Mat c) { ghost { einsum(\"ik,kj->ij\", a, b, c); } }",
            ),
            (
                "wrapper_calling_mutating_einsum_in_ghost",
                "namespace T; [Shape(2, 2)] region Mat[4] { f32 V; } void RunMul(in Mat a, in Mat b, Mat c) { einsum(\"ik,kj->ij\", a, b, c); } void F(in Mat a, in Mat b, Mat c) { ghost { RunMul(a, b, c); } }",
            ),
            // A-H1d: non-ghost calling ghost impl method & ghost passing non-ghost via move to impl method
            (
                "nonghost_calls_ghost_impl_method",
                "namespace T; region R[8] { u64 V; } interface Spec { u64 Check(); } implement Spec for R { ghost u64 Check() { return 1; } } u64 F(R r) { return r.Check(); }",
            ),
            (
                "ghost_moves_nonghost_to_impl_method",
                "namespace T; region R[8] { u64 V; } interface Sink { void Take(move u64 x); } implement Sink for R { ghost void Take(move u64 x) { return; } } void F(R r) { u64 x = 1; ghost { r.Take(x); } }",
            ),
            // A-M1: bare `result` on `void ! E` function
            (
                "result_on_void_result_fn",
                "namespace T; enum E : u8 { Bad = 1, } void ! E F() ensures(ok => result == 0) { return ok; }",
            ),
            // A-M3: invariant(...) on non-loops (function and interface method)
            (
                "invariant_on_function",
                "namespace T; void F() invariant(true) { return; }",
            ),
            (
                "invariant_on_interface_method",
                "namespace T; interface I { void M() invariant(true); }",
            ),
            // A-L2: generic call ref/move enforcement inside ghost
            (
                "generic_ref_non_ghost_in_ghost",
                "namespace T; ghost void GenRef<T>(ref T v) { return; } void F() { u64 x = 0; ghost { GenRef(ref x); } }",
            ),
            (
                "generic_move_non_ghost_in_ghost",
                "namespace T; ghost void GenMove<T>(move T v) { return; } void F() { u64 x = 0; ghost { GenMove(x); } }",
            ),
        ];

        for &(label, src) in e326_cases {
            let mut diags = DiagnosticBag::new();
            let m = parse_module(src, &mut diags);
            assert!(
                !diags.has_errors(),
                "Wave 2 case `{label}` failed to parse:\n{}",
                diags.to_human(label)
            );
            typecheck_module(&m, &mut diags);
            assert!(
                diags.items().iter().any(|d| d.code == "DK-E326"),
                "Wave 2 case `{label}` must emit DK-E326, got:\n{}",
                diags.to_human(label)
            );
        }

        // 3. B-L2: zero-physical-column message mentions non-ghost
        let ghost_only_src = "namespace T; region GhostOnly[8] { ghost u64 G; }";
        let mut b_diags = DiagnosticBag::new();
        let b_m = parse_module(ghost_only_src, &mut b_diags);
        typecheck_module(&b_m, &mut b_diags);
        assert!(
            b_diags
                .items()
                .iter()
                .any(|d| d.code == "DK-E303" && d.message.contains("non-derived, non-ghost")),
            "expected DK-E303 mentioning `non-derived, non-ghost`, got:\n{}",
            b_diags.to_human("ghost_only.dk")
        );
    }
}
